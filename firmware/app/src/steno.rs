//! Steno with the brain (rev B, ARCHITECTURE.md 5) and the tag-team reports to keymux (vendor protocol 6).
//!
//! - [`filter`] (every scan, before keys reach the keymap): in the steno profile, with the brain alive, the steno
//!   keys are taken out of the keyboard and make strokes (`steno_hands::capture`), queued for the brain. Without the
//!   brain they stay plain keys, so keymux's own steno layer can do steno on the host. The switch happens only with
//!   every key up (`steno_hands::mode`).
//! - [`typing`] (every scan, on the report): while the brain's text is being typed, the keyboard report is the
//!   typer's (US QWERTY keycodes, `steno_hands::typing`); a character US QWERTY lacks goes to keymux as a Unicode
//!   report when keymux agreed, else it is typed as its ASCII spelling.
//! - [`vendor_request`] / [`take_report`] (the vendor task): the tag-team range 0x80-0xBF, answered by
//!   `steno_hands::tagteam` (keymux's hello, brain updates, brain status, ROM loader); reports the board sends
//!   unasked (Unicode, solver offload questions, engine commands) wait in its outbox, [`OUT`] wakes the vendor task.
//! - `brain_task` (feature `brain`): the SPI link (a transfer when the brain's IRQ line asks or the link has
//!   something due, at most one a millisecond while idle), every link event through the tag-team handler, and the
//!   ROM loader (EN / GPIO0 and USART2) when the host asks for recovery. A brain that stops answering is reset
//!   (`steno_hands::watch`).
//!
//! Without the feature nothing drives the brain's pins; the tag-team handler still answers (no brain fitted).

use core::cell::RefCell;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
use steno_common::hid::NkroReport;
use steno_common::keytable::NUM_KEYS;
use steno_hands::capture::{Capture, StenoMap};
use steno_hands::link::HandsLink;
use steno_hands::mode::{Mode, ModeSwitch};
use steno_hands::tagteam::TagTeam;
use steno_hands::typing::{Typer, Unicode};
use steno_protocol::tagteam::REPORT_LEN;

/// The profile slot steno runs in (`profile::SLOT_NAMES`).
pub const STENO_SLOT: usize = 2;

pub struct Steno {
    pub mode: ModeSwitch,
    pub capture: Capture,
    pub link: HandsLink,
    pub typer: Typer,
    pub tagteam: TagTeam,
    /// The steno keys' state last scan
    down: [bool; NUM_KEYS],
    /// Strokes the brain never got (it was lost), dropped
    pub dropped: u32,
}

pub static STENO: Mutex<ThreadModeRawMutex, RefCell<Steno>> = Mutex::new(RefCell::new(Steno {
    mode: ModeSwitch::new(),
    capture: Capture::new(StenoMap::LYK),
    link: HandsLink::new(env!("STENO_FW_VERSION").as_bytes(), 0),
    typer: Typer::new(Unicode::Ascii),
    tagteam: TagTeam::new(cfg!(feature = "brain")),
    down: [false; NUM_KEYS],
    dropped: 0,
}));

/// A tag-team report waits in the outbox: the vendor task sends it.
pub static OUT: Signal<ThreadModeRawMutex, ()> = Signal::new();

/// The scan's keys with the steno keys taken out while steno runs. `slot` is the active profile, `ms` the clock.
pub fn filter(slot: usize, mut down: [bool; NUM_KEYS], ms: u32) -> [bool; NUM_KEYS] {
    STENO.lock(|s| {
        let s = &mut *s.borrow_mut();
        s.typer.unicode = s.tagteam.unicode_policy(ms);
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

/// Forgets the chord being held and any text being typed (the scan failed).
pub fn release_all() {
    STENO.lock(|s| {
        let s = &mut *s.borrow_mut();
        s.capture.clear();
        s.down = [false; NUM_KEYS];
        s.typer = Typer::new(Unicode::Ascii);
    });
}

/// While the typer has something going, the keyboard report is its report. `delivered`: the report it gave last has
/// been taken by the USB task (the reports are a latest-value signal: a press and release written over before the
/// host polls are never seen), so the typer moves on only then.
pub fn typing(report: &mut NkroReport, ms: u32, delivered: bool) {
    STENO.lock(|s| {
        let s = &mut *s.borrow_mut();
        if let Some((r, unicode)) = s.typer.poll(delivered) {
            *report = r;
            if let Some(c) = unicode {
                s.tagteam.unicode_char(c, ms);
                OUT.signal(());
            }
        } else if !s.typer.idle() {
            // Waiting (after a Unicode request): nothing held
            *report = NkroReport::default();
        }
    });
}

/// A request in the tag-team range (0x80-0xBF): the answer to write now, if any.
pub fn vendor_request(buf: &[u8; REPORT_LEN], ms: u32) -> Option<[u8; REPORT_LEN]> {
    STENO.lock(|s| {
        let s = &mut *s.borrow_mut();
        let Steno {
            link,
            tagteam,
            dropped,
            ..
        } = s;
        let answer = tagteam.request(link, buf, env!("STENO_FW_VERSION").as_bytes(), *dropped, ms);
        tagteam.poll(link, ms);
        answer
    })
}

/// keymux's heartbeat (0x62) counts as keymux being there.
pub fn host_seen(ms: u32) {
    STENO.lock(|s| s.borrow_mut().tagteam.host_seen(ms));
}

/// The next report the tag-team handler has for the host.
pub fn take_report() -> Option<[u8; REPORT_LEN]> {
    STENO.lock(|s| s.borrow_mut().tagteam.take_report())
}

#[cfg(feature = "brain")]
pub use task::{BrainBufs, BrainIrqs, brain_bufs, brain_task};

#[cfg(feature = "brain")]
mod task {
    use super::{OUT, STENO, Steno};
    use embassy_futures::select::select;
    use embassy_stm32::usart::{RingBufferedUartRx, UartTx};
    use embassy_stm32::{bind_interrupts, dma, exti, interrupt, mode::Async, peripherals, usart};
    use embassy_time::{Duration, Timer, with_timeout};
    use lykboard_board::brain_link::{BrainLink, ROM_BAUD};
    use steno_hands::link::Event;
    use steno_hands::tagteam::RomCmd;
    use steno_hands::watch::BrainWatch;
    use steno_protocol::link::{CommandKind, FRAME_LEN};

    /// What DMA1 moves for the brain: SPI frames both ways, the ROM loader's UART out and its receive ring. In
    /// SRAM1 (section `.dma`, memory.x): DMA1 cannot reach the DTCM where statics and task state live.
    pub struct BrainBufs {
        pub tx: [u8; FRAME_LEN],
        pub rx: [u8; FRAME_LEN],
        pub uart_tx: [u8; 64],
        pub uart_rx: [u8; 256],
    }

    #[unsafe(link_section = ".dma")]
    static mut BRAIN_BUFS: core::mem::MaybeUninit<BrainBufs> = core::mem::MaybeUninit::uninit();

    /// The brain's DMA buffers, zeroed. Call once (from `main`, before the brain task runs).
    #[allow(unsafe_code)]
    pub fn brain_bufs() -> &'static mut BrainBufs {
        // SAFETY: called once, so this is the only reference; nothing else touches BRAIN_BUFS, and all-zero bytes
        // are a valid `BrainBufs` (byte arrays only). `.dma` is not initialised by the loader, hence the zeroing.
        unsafe {
            let p = core::ptr::addr_of_mut!(BRAIN_BUFS);
            p.write(core::mem::MaybeUninit::zeroed());
            (*p).assume_init_mut()
        }
    }

    bind_interrupts!(pub struct BrainIrqs {
        DMA1_STREAM0 => dma::InterruptHandler<peripherals::DMA1_CH0>;
        DMA1_STREAM7 => dma::InterruptHandler<peripherals::DMA1_CH7>;
        DMA1_STREAM5 => dma::InterruptHandler<peripherals::DMA1_CH5>;
        DMA1_STREAM6 => dma::InterruptHandler<peripherals::DMA1_CH6>;
        EXTI15_10 => exti::InterruptHandler<interrupt::typelevel::EXTI15_10>;
        USART2 => usart::InterruptHandler<peripherals::USART2>;
    });

    /// Reset the brain (EN low 10 ms) and start it, in its ROM loader or its application.
    async fn restart(link: &mut BrainLink<'static>, rom: bool) {
        link.hold_reset();
        Timer::after_millis(10).await;
        link.run(rom);
        Timer::after_millis(50).await;
        link.release_strap();
    }

    #[embassy_executor::task]
    pub async fn brain_task(
        mut link: BrainLink<'static>,
        mut uart_tx: UartTx<'static, Async>,
        mut uart_rx: RingBufferedUartRx<'static>,
        tx: &'static mut [u8; FRAME_LEN],
        rx: &'static mut [u8; FRAME_LEN],
        out: &'static mut [u8; 64],
    ) -> ! {
        restart(&mut link, false).await;
        let mut watch = BrainWatch::new();
        loop {
            // A brain that stopped answering is reset (bounded, and never during an update or recovery)
            let now = super::super::now_ms();
            let (alive, busy) = STENO.lock(|s| {
                let s = s.borrow();
                (s.link.alive(now), s.tagteam.busy())
            });
            if watch.poll(now, alive, busy) {
                restart(&mut link, false).await;
                continue;
            }
            // ROM loader (recovery): the host's bytes to the UART and back, the SPI link stopped
            let cmd = STENO.lock(|s| s.borrow_mut().tagteam.take_rom_cmd());
            if let Some(cmd) = cmd {
                match cmd {
                    RomCmd::Enter { baud } => {
                        let _ = uart_tx.set_baudrate(baud);
                        let _ = uart_rx.set_baudrate(baud);
                        restart(&mut link, true).await;
                    }
                    RomCmd::Baud { baud } => {
                        let _ = uart_tx.set_baudrate(baud);
                        let _ = uart_rx.set_baudrate(baud);
                    }
                    RomCmd::Exit => {
                        let _ = uart_tx.set_baudrate(ROM_BAUD);
                        let _ = uart_rx.set_baudrate(ROM_BAUD);
                        restart(&mut link, false).await;
                    }
                }
                continue;
            }
            if STENO.lock(|s| s.borrow().tagteam.rom_active()) {
                let n = STENO.lock(|s| s.borrow_mut().tagteam.rom_tx.pop(&mut out[..]));
                if n > 0 {
                    let _ = uart_tx.write(&out[..n]).await;
                }
                let mut got = [0u8; 64];
                if let Ok(Ok(m)) =
                    with_timeout(Duration::from_millis(1), uart_rx.read(&mut got)).await
                {
                    // A host that does not read loses what does not fit (it reads every few ms)
                    STENO.lock(|s| s.borrow_mut().tagteam.rom_rx_push(&got[..m]));
                }
                continue;
            }

            let now = super::super::now_ms();
            let due = STENO.lock(|s| {
                let s = &mut *s.borrow_mut();
                s.tagteam.poll(&mut s.link, now);
                if s.tagteam.reports_waiting() > 0 {
                    OUT.signal(());
                }
                s.link.wants_transfer(now)
            });
            if !due && !link.wants() {
                // Idle: wake on the brain's IRQ or after a millisecond (heartbeat, resends, new strokes)
                select(link.wait_irq(), Timer::after(Duration::from_millis(1))).await;
                continue;
            }
            let now = super::super::now_ms();
            STENO.lock(|s| s.borrow_mut().link.next_frame(now, tx));
            if link.transfer(&tx[..], &mut rx[..]).await.is_err() {
                continue;
            }
            STENO.lock(|s| {
                let Steno {
                    link: hands,
                    typer,
                    tagteam,
                    dropped,
                    ..
                } = &mut *s.borrow_mut();
                let ev = hands.on_frame(now, rx);
                match ev {
                    Event::Output {
                        backspaces, text, ..
                    } => {
                        // A full queue cuts the text; the next stroke's answer types on
                        let _ = typer.backspaces(usize::from(backspaces));
                        let _ = typer.text(text);
                    }
                    Event::Command {
                        kind: CommandKind::KeyCombo,
                        text,
                    } => {
                        let _ = typer.combo(text);
                    }
                    _ => {}
                }
                // Engine commands, offload questions, update acks, the brain's state
                tagteam.on_event(hands, &ev, now);
                if tagteam.reports_waiting() > 0 {
                    OUT.signal(());
                }
                while !hands.alive(now)
                    && let Some(_) = hands.take_unsent()
                {
                    *dropped += 1;
                }
            });
        }
    }
}
