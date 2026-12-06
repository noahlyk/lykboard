//! Steno with the brain (rev B, ARCHITECTURE.md 5): the scan task's two hooks and the link task.
//!
//! - [`filter`] (every scan, before keys reach the keymap): in the steno profile, with the brain alive, the steno
//!   keys are taken out of the keyboard and make strokes (`steno_hands::capture`), queued for the brain. Without the
//!   brain they stay plain keys, so keymux's own steno layer can do steno on the host. The switch happens only with
//!   every key up (`steno_hands::mode`).
//! - [`typing`] (every scan, on the report): while the brain's text is being typed, the keyboard report is the
//!   typer's (US QWERTY keycodes, `steno_hands::typing`).
//! - `brain_task` (feature `brain`): the SPI link. A transfer when the brain's IRQ line asks or the link has
//!   something due (a stroke, a resend, the heartbeat), at most one a millisecond while idle.
//!
//! Not wired yet: engine commands and Unicode requests to keymux (the reports are defined, `steno_protocol::
//! tagteam`; the vendor task does not send them), brain updates and ROM-loader recovery over HID (the board side is
//! `steno_board::brain_link`). Non-ASCII text is typed as its ASCII spelling meanwhile.

use core::cell::RefCell;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use steno_common::hid::NkroReport;
use steno_common::keytable::NUM_KEYS;
use steno_hands::capture::{Capture, StenoMap};
use steno_hands::link::HandsLink;
use steno_hands::mode::{Mode, ModeSwitch};
use steno_hands::typing::{Typer, Unicode};

/// The profile slot steno runs in (`profile::SLOT_NAMES`).
pub const STENO_SLOT: usize = 2;

pub struct Steno {
    pub mode: ModeSwitch,
    pub capture: Capture,
    pub link: HandsLink,
    pub typer: Typer,
    /// The steno keys' state last scan
    down: [bool; NUM_KEYS],
    /// Strokes the brain never got (it was lost), dropped
    pub dropped: u32,
    /// Engine commands the brain sent that nothing runs yet (read by the vendor task once it reports them)
    #[allow(dead_code)]
    pub unrun: u32,
}

pub static STENO: Mutex<ThreadModeRawMutex, RefCell<Steno>> = Mutex::new(RefCell::new(Steno {
    mode: ModeSwitch::new(),
    capture: Capture::new(StenoMap::LYK),
    link: HandsLink::new(env!("STENO_FW_VERSION").as_bytes(), 0),
    typer: Typer::new(Unicode::Ascii),
    down: [false; NUM_KEYS],
    dropped: 0,
    unrun: 0,
}));

/// The scan's keys with the steno keys taken out while steno runs. `slot` is the active profile, `ms` the clock.
pub fn filter(slot: usize, mut down: [bool; NUM_KEYS], ms: u32) -> [bool; NUM_KEYS] {
    STENO.lock(|s| {
        let s = &mut *s.borrow_mut();
        let all_up = !down.contains(&true);
        if s.mode.update(slot == STENO_SLOT, s.link.alive(ms), all_up) == Mode::Plain {
            s.capture.clear();
            s.down = [false; NUM_KEYS];
            return down;
        }
        for (i, d) in down.iter_mut().enumerate() {
            if !s.capture.map().is_steno(i) {
                continue;
            }
            if *d != s.down[i] {
                s.down[i] = *d;
                if *d {
                    s.capture.press(i);
                } else if let (_, Some(stroke)) = s.capture.release(i)
                    && !s.link.stroke(stroke, false, ms)
                {
                    s.dropped += 1;
                }
            }
            *d = false;
        }
        down
    })
}

/// While the typer has something going, the keyboard report is its report.
pub fn typing(report: &mut NkroReport) {
    STENO.lock(|s| {
        let s = &mut *s.borrow_mut();
        if let Some((r, _unicode)) = s.typer.next_report() {
            *report = r;
        } else if !s.typer.idle() {
            // Waiting (after a Unicode request): nothing held
            *report = NkroReport::default();
        }
    });
}

#[cfg(feature = "brain")]
pub use task::{BrainIrqs, brain_task};

#[cfg(feature = "brain")]
mod task {
    use super::STENO;
    use embassy_futures::select::select;
    use embassy_stm32::{bind_interrupts, dma, exti, interrupt, peripherals};
    use embassy_time::{Duration, Timer};
    use steno_board::brain_link::BrainLink;
    use steno_hands::link::Event;
    use steno_protocol::link::{CommandKind, FRAME_LEN};

    bind_interrupts!(pub struct BrainIrqs {
        DMA1_STREAM0 => dma::InterruptHandler<peripherals::DMA1_CH0>;
        DMA1_STREAM5 => dma::InterruptHandler<peripherals::DMA1_CH5>;
        EXTI15_10 => exti::InterruptHandler<interrupt::typelevel::EXTI15_10>;
    });

    #[embassy_executor::task]
    pub async fn brain_task(mut link: BrainLink<'static>) -> ! {
        // Start the brain: reset held 10 ms, then a normal boot
        link.hold_reset();
        Timer::after_millis(10).await;
        link.run(false);
        Timer::after_millis(50).await;
        link.release_strap();
        let mut tx = [0u8; FRAME_LEN];
        let mut rx = [0u8; FRAME_LEN];
        loop {
            let now = super::super::now_ms();
            let due = STENO.lock(|s| s.borrow().link.wants_transfer(now));
            if !due && !link.wants() {
                // Idle: wake on the brain's IRQ or after a millisecond (heartbeat, resends, new strokes)
                select(link.wait_irq(), Timer::after(Duration::from_millis(1))).await;
                continue;
            }
            let now = super::super::now_ms();
            STENO.lock(|s| s.borrow_mut().link.next_frame(now, &mut tx));
            if link.transfer(&tx, &mut rx).await.is_err() {
                continue;
            }
            STENO.lock(|s| {
                let s = &mut *s.borrow_mut();
                match s.link.on_frame(now, &rx) {
                    Event::Output {
                        backspaces, text, ..
                    } => {
                        // A full queue cuts the text; the next stroke's answer types on
                        let _ = s.typer.backspaces(usize::from(backspaces));
                        let _ = s.typer.text(text);
                    }
                    Event::Command {
                        kind: CommandKind::KeyCombo,
                        text,
                    } => {
                        let _ = s.typer.combo(text);
                    }
                    Event::Command { .. } | Event::Offload { .. } => s.unrun += 1,
                    _ => {}
                }
                while !s.link.alive(now)
                    && let Some(_) = s.link.take_unsent()
                {
                    s.dropped += 1;
                }
            });
        }
    }
}
