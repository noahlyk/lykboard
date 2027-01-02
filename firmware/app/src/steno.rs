//! Steno with the brain (rev B, ARCHITECTURE.md 5) and the tag-team reports to keymux (vendor protocol 6).
//!
//! - [`filter`] (every scan, before keys reach the keymap): in the steno profile, with the brain alive, the steno
//!   keys are taken out of the keyboard and make strokes (`steno_hands::capture`), queued for the brain. Without the
//!   brain they stay plain keys, so keymux's own steno layer can do steno on the host. The switch happens only with
//!   every key up (`steno_hands::mode`).
//! - [`typing`] (every scan, on the report): while the brain's text is being typed, the keyboard report is the
//!   typer's (US QWERTY keycodes, `steno_hands::typing`); what becomes of a character US QWERTY lacks is
//!   `steno_hands::unicode`'s decision (keymux, the host's hex entry or an ASCII spelling).
//! - [`usb_setup`] / [`bus_reset`] (the USB task): host OS detection, and the typer starting over with the bus.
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
use core::sync::atomic::{AtomicU8, Ordering};
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
use steno_common::hid::NkroReport;
use steno_common::keytable::NUM_KEYS;
use steno_hands::link::HandsLink;
pub use steno_hands::scankeys::Scan;
use steno_hands::scankeys::{KeymapLayers, ScanKeys};
use steno_hands::tagteam::TagTeam;
use steno_hands::typing::Typer;
use steno_hands::typist::Typist;
use steno_hands::unicode::{Detector, LED_CAPS};
use steno_protocol::tagteam::REPORT_LEN;

/// The profile slot steno runs in (`profile::SLOT_NAMES`), the one a stroke leaves it for, and the one whose keys
/// are not text.
pub const STENO_SLOT: usize = 2;
pub const TYPING_SLOT: u8 = 1;
pub const GAMING_SLOT: usize = 0;

pub struct Steno {
    pub keys: ScanKeys,
    pub link: HandsLink,
    pub typer: Typer,
    pub tagteam: TagTeam,
    /// Follows plain typing for the brain
    pub typist: Typist,
    /// Guesses the host's OS from its enumeration
    pub detector: Detector,
}

/// The steno state lives in SRAM (`.sram`, memory.x), not in the DTCM: it is 13 KB of link buffers and queues that the
/// scan touches only through [`filter`] and [`typing`] (a few fields a scan), and the DTCM is for the scan, the
/// filter, the rapid-trigger engine and the keyboard. `STENO` is the handle (one pointer in the DTCM); it derefs to
/// the state, so `STENO.lock(|s| s.borrow_mut().typer...)` reads as before. [`init`] must run first, in `main`.
pub struct StenoRef(Option<core::ptr::NonNull<Steno>>);

// SAFETY: the pointer is only dereferenced through the thread-mode mutex below, so by one thread at a time.
unsafe impl Send for StenoRef {}

impl core::ops::Deref for StenoRef {
    type Target = Steno;
    fn deref(&self) -> &Steno {
        // SAFETY: set once by `init` to a `'static` object nothing else names; access is serialised by the mutex.
        unsafe { self.0.expect("steno::init not called").as_ref() }
    }
}

impl core::ops::DerefMut for StenoRef {
    fn deref_mut(&mut self) -> &mut Steno {
        // SAFETY: as above, and `&mut self` comes from the `RefCell` borrow, so it is the only one.
        unsafe { self.0.expect("steno::init not called").as_mut() }
    }
}

pub static STENO: Mutex<ThreadModeRawMutex, RefCell<StenoRef>> =
    Mutex::new(RefCell::new(StenoRef(None)));

#[unsafe(link_section = ".sram")]
static mut STENO_MEM: core::mem::MaybeUninit<Steno> = core::mem::MaybeUninit::uninit();

/// Builds the steno state in SRAM. Call once, first thing in `main`.
#[allow(unsafe_code)]
pub fn init() {
    // SAFETY: called once; nothing else names STENO_MEM; `.sram` is not initialised by the loader, so it is written
    // before the pointer is handed out.
    let r = unsafe { (*core::ptr::addr_of_mut!(STENO_MEM)).write(new_steno()) };
    STENO.lock(|s| s.borrow_mut().0 = Some(core::ptr::NonNull::from(r)));
}

const fn new_steno() -> Steno {
    Steno {
        keys: ScanKeys::new(),
        link: HandsLink::new(env!("STENO_FW_VERSION").as_bytes(), 0),
        typer: Typer::new(),
        tagteam: TagTeam::new(cfg!(feature = "brain")),
        typist: Typist::new(),
        detector: Detector::new(),
    }
}

/// A tag-team report waits in the outbox: the vendor task sends it.
pub static OUT: Signal<ThreadModeRawMutex, ()> = Signal::new();

/// The scan left something for the brain (a stroke, a chord's first key up): the brain's task clocks it now, not at
/// its next millisecond tick (half a millisecond sooner on average, on every stroke and on every stroke read ahead).
#[cfg(feature = "brain")]
static TO_BRAIN: Signal<ThreadModeRawMutex, ()> = Signal::new();

/// What a scan pass reads of the steno side before it knows whether it rests (`steno_common::rest`).
#[derive(Clone, Copy)]
pub struct Before {
    /// Strokes have somewhere to go at `ms` (the brain, or keymux).
    pub brain: bool,
    /// A stroke asked to leave steno (`take_leave` not called yet).
    pub leave: bool,
    /// The steno filter's settings or state were changed since its last scan (`ScanKeys::touched`, the setters
    /// below included): this pass cannot rest.
    pub touched: bool,
    /// What the filter would read of the depths on this pass (`ScanKeys::depths_read`).
    pub depths: steno_hands::scankeys::DepthsRead,
    /// The steno side's part in a key edge's report going first (`steno_common::early`): outside the steno profile
    /// the filter hands the keys on (`ScanKeys::passes_keys`), the typer has nothing to type (`Typer::rests`) and
    /// no stroke asks to leave steno.
    pub first: bool,
}

/// Every scan pass, before [`filter`] and on a pass that rests too: what the typer's decisions are made from, dry
/// mode (`quiet`: no strokes and no Plover keys, the other keys as ever), the pacing of strokes by the typer, and
/// keymux's wish for the steno keys, all as they are now.
///
/// `slot` and `stroke` as [`filter`] will get them: the profile slot and the steno slot's stroke settings.
pub fn before_scan(
    boot: bool,
    quiet: bool,
    ms: u32,
    slot: usize,
    stroke: Option<&steno_common::strokecfg::DepthStrokeCfg>,
) -> Before {
    STENO.lock(|s| {
        let s: &mut Steno = &mut s.borrow_mut();
        s.tagteam.os = s.detector.os();
        s.typer.env = s.tagteam.unicode_env(boot, leds(), ms);
        s.keys.set_quiet(quiet);
        pace_strokes(s);
        // keymux's overlay asks for the steno keys as they change: Plover HID mirrors them
        s.keys.set_keys_mirror(s.tagteam.keys_mirror(ms));
        // A lookup or add window takes typed text (keymux's, or the brain's own): the steno keys are plain keys
        if s.link.brain_window(ms) || s.keys.window_up() {
            board_window(s, slot, ms);
        }
        let board = s.link.brain_text_entry(ms) && hosts_window(slot);
        s.keys.set_text_entry(s.tagteam.text_entry(ms), board);
        Before {
            brain: s.link.takes_strokes(ms) || s.link.diverting(),
            leave: s.tagteam.leave_pending(),
            touched: s.keys.touched(),
            depths: s.keys.depths_read(slot == STENO_SLOT, stroke),
            first: s.keys.passes_keys() && s.typer.rests() && !s.tagteam.leave_pending(),
        }
    })
}

/// The brain's own window (add, lookup) is for the steno and typing profiles: in gaming and raw the keys are a game's.
const fn hosts_window(slot: usize) -> bool {
    slot == STENO_SLOT || slot == TYPING_SLOT as usize
}

/// The brain's own window is up (or was at the last scan): one a game's profile came on over is over, and what is still
/// being typed of it is dropped, so nothing of it goes into the game.
#[cold]
#[inline(never)]
fn board_window(s: &mut Steno, slot: usize, ms: u32) {
    let up = s.link.brain_window(ms);
    if s.keys.set_window(&mut s.link, up, hosts_window(slot), ms) && !s.typer.rests() {
        s.typer.interrupt();
        fence_if_dropped(s);
    }
}

/// The keyboard report is the keymap's own as far as the steno side goes: the keys pass through, the typer has nothing to
/// type. For the WASD fast path, before the engine and again before the typer's turn.
#[cfg_attr(
    not(all(feature = "sof_follow", feature = "wireless")),
    allow(dead_code)
)]
#[cold]
#[inline(never)]
pub fn report_is_the_keys() -> bool {
    STENO.lock(|s| {
        let s = s.borrow();
        s.keys.passes_keys() && s.typer.rests() && !s.tagteam.leave_pending()
    })
}

/// The steno filter would do nothing on the same keys at any later time (`ScanKeys::calm`).
pub fn keys_calm() -> bool {
    STENO.lock(|s| s.borrow().keys.calm())
}

/// The scan's keys with the steno keys taken out while steno runs, and every key while calibrating
/// (`steno_hands::scankeys`). `slot` is the active profile, `ms` the clock. [`before_scan`] runs first.
///
/// `stroke`: the calibrated depths and actuations with the steno slot's stroke settings; they matter only in the steno
/// profile with depth strokes or crack assist on (`steno_hands::scankeys`, both default off).
/// `plover`: the steno slot's Plover HID mode (off, mirror, machine).
pub fn filter(
    slot: usize,
    calibrating: bool,
    down: [bool; NUM_KEYS],
    stroke: Option<steno_hands::scankeys::Depths<'_>>,
    plover: steno_common::plover::Mode,
    layers: &mut KeymapLayers<'_>,
    ms: u32,
) -> Scan {
    STENO.lock(|s| {
        let s: &mut Steno = &mut s.borrow_mut();
        // a stroke or a first key up that this scan leaves for the brain wakes its task (`TO_BRAIN`)
        #[cfg(feature = "brain")]
        let due = s.link.wants_transfer(ms);
        let scan = s.keys.scan_layers(
            &mut s.link,
            slot == STENO_SLOT,
            calibrating,
            down,
            stroke,
            plover,
            layers,
            ms,
        );
        #[cfg(feature = "brain")]
        if !due && s.link.wants_transfer(ms) {
            TO_BRAIN.signal(());
        }
        scan
    })
}

/// A lookup or add window takes typed text (`ScanKeys::text_mode`): the steno profile's keys go through the typing
/// profile's keymap (`ProfileService::set_text_keys`).
pub fn text_keys() -> bool {
    STENO.lock(|s| s.borrow().keys.text_mode())
}

/// The keys of the stroke being held (`ScanKeys::in_stroke`): the Fn + thumb gestures leave them alone.
pub fn stroke_keys() -> [bool; NUM_KEYS] {
    STENO.lock(|s| {
        let s = s.borrow();
        core::array::from_fn(|k| s.keys.in_stroke(k))
    })
}

/// Strokes go no faster than their text is typed: a held stroke repeats only once the output so far is typed, and no
/// stroke goes to the brain while the typer has a backlog (`steno_hands::typing::BACKLOG`), so its queue never fills
/// and cuts text. The strokes wait in the link's queue meanwhile.
fn pace_strokes(s: &mut Steno) {
    s.keys
        .set_output_busy(!s.typer.idle() || s.link.pending() > 0);
    s.link.set_hold_strokes(s.typer.backlogged());
}

/// The Plover HID report the last scan made, once (`steno_common::plover`).
pub fn take_plover() -> Option<[u8; steno_common::plover::REPORT_LEN]> {
    STENO.lock(|s| s.borrow_mut().keys.take_plover())
}

/// The host asked the depth-stroke engine to forget the stroke in progress.
pub fn reset_engine() {
    STENO.lock(|s| s.borrow_mut().keys.reset_engine());
}

/// Text the typer dropped (interrupted, the host gone) is not on screen, though the brain typed it: the brain forgets
/// the text before the caret, so its next backspaces and spaces do not go by what is not there.
fn fence_if_dropped(s: &mut Steno) {
    if s.typer.take_dropped() {
        let _ = s.link.key(steno_protocol::link::keys::FENCE);
    }
}

/// Forgets the chord being held and any text being typed (the scan failed).
pub fn release_all() {
    STENO.lock(|s| {
        let s: &mut Steno = &mut s.borrow_mut();
        s.keys.clear();
        s.typer.interrupt();
        fence_if_dropped(s);
        s.typist = Typist::new();
    });
}

/// The keys' output must not reach the host now (calibration): the typing stops, cleanly.
pub fn interrupt() {
    STENO.lock(|s| {
        let s: &mut Steno = &mut s.borrow_mut();
        s.typer.interrupt();
        fence_if_dropped(s);
    });
}

/// A SETUP packet on the control endpoint (OS detection).
pub fn usb_setup(packet: [u8; 8]) {
    let ms = super::now_ms();
    STENO.lock(|s| s.borrow_mut().detector.setup(packet, ms));
}

/// A bus reset: the host (maybe another one) starts over and has released every key.
pub fn bus_reset() {
    let ms = super::now_ms();
    LEDS.store(0xFF, Ordering::Relaxed);
    STENO.lock(|s| {
        let s: &mut Steno = &mut s.borrow_mut();
        s.typer.reset();
        fence_if_dropped(s);
        s.detector.bus_reset(ms);
    });
}

/// The host's keyboard LEDs as last set (bit 0 Num Lock, bit 1 Caps Lock), 0xFF before it set any.
pub static LEDS: AtomicU8 = AtomicU8::new(0xFF);

/// The host has Caps Lock on (as last set through the keyboard LED report).
pub fn caps_lock() -> bool {
    leds().is_some_and(|l| l & LED_CAPS != 0)
}

/// The brain link, for the LED effects.
pub fn brain_state() -> steno_leds::engine::Brain {
    use steno_leds::engine::Brain;
    if !cfg!(feature = "brain") {
        return Brain::NotFitted;
    }
    let ms = super::now_ms();
    if STENO.lock(|s| s.borrow().link.alive(ms)) {
        Brain::Up
    } else {
        Brain::Down
    }
}

fn leds() -> Option<u8> {
    Some(LEDS.load(Ordering::Relaxed)).filter(|&l| l != 0xFF)
}

/// What this scan sends the PC from the keys themselves (before the typer's text), for the brain's record of what
/// was typed by hand. `gaming`: the gaming profile, whose keys are not text (keymux's game mode). Neither are keys
/// typed into keymux's lookup or add window (`ScanKeys::typing_elsewhere`): they never reach the screen.
/// While the brain's own window takes them the report itself changes (`ScanKeys::window_report`).
pub fn observe(report: &mut NkroReport, buttons: u8, gaming: bool, ms: u32) {
    STENO.lock(|s| {
        let Steno {
            link, typist, keys, ..
        } = &mut **s.borrow_mut();
        if keys.follows_held() {
            keys.window_report(report, link.window_typed(), ms);
        }
        let gaming = gaming || keys.typing_elsewhere();
        let caps = leds().map(|l| l & LED_CAPS != 0);
        let report = if gaming {
            NkroReport::default()
        } else {
            *report
        };
        typist.observe(&report, if gaming { 0 } else { buttons }, caps, ms, |c| {
            link.key(c);
        });
    });
}

/// Whether a stroke asked to leave steno (`{:engine:suspend}` / `{:engine:toggle}`), once.
pub fn take_leave() -> bool {
    STENO.lock(|s| s.borrow_mut().tagteam.take_leave())
}

/// The Unicode input mode to save, once after a stroke or a request changed it.
pub fn take_save() -> Option<u8> {
    STENO.lock(|s| s.borrow_mut().tagteam.unicode.take_save())
}

/// The Unicode input mode stored at boot.
pub fn restore_unicode_mode(mode: u8) {
    STENO.lock(|s| {
        let s: &mut Steno = &mut s.borrow_mut();
        s.tagteam.unicode.restore(mode);
    });
}

/// While the typer has something going, the keyboard report is its report. `delivered`: the report it gave last has
/// been taken by the USB task (the reports are a latest-value signal: a press and release written over before the
/// host polls are never seen), so the typer moves on only then, and no faster than the host's readers take it (48
/// input events in 16 ms, as keymux's own typing: `steno_hands::typing`). True when text arrived for a suspended host: it is
/// dropped (typing it whenever the PC next wakes would put it who knows where), but the host is to be woken.
pub fn typing(
    report: &mut NkroReport,
    consumer: &mut u16,
    ms: u32,
    delivered: bool,
    suspended: bool,
) -> bool {
    STENO.lock(|s| {
        let s: &mut Steno = &mut s.borrow_mut();
        if suspended {
            let text = s.typer.queued() > 0;
            // What undoes a half-typed sequence waits for the host to be back
            s.typer.interrupt();
            fence_if_dropped(s);
            return text;
        }
        s.typer.env.mods = report.0[0];
        let typed = s.typer.poll_paced(delivered, ms);
        // A host that stopped taking reports: the typer gave up on its text
        fence_if_dropped(s);
        if let Some((r, unicode)) = typed {
            *report = r;
            if s.typer.media() != 0 {
                *consumer = s.typer.media();
            }
            if let Some(c) = unicode {
                unicode_out(s, c, ms);
            }
        }
        false
    })
}

/// A character the typer could not type goes to keymux. A character in a stroke's text now and then: in flash, not in
/// the ITCM with the pass (`typing` is compiled into `scan_pass`).
#[cold]
#[inline(never)]
fn unicode_out(s: &mut Steno, c: char, ms: u32) {
    s.tagteam.unicode_char(c, ms);
    OUT.signal(());
}

/// The typer's self-test (`lykboard-calib typetest`, tag-team 0x93): the keyboard-report counters, and when asked
/// with the key and nothing else is being typed, the test text once through the typer, as a stroke's text goes.
fn type_test(s: &mut Steno, buf: &[u8; REPORT_LEN]) -> [u8; REPORT_LEN] {
    use super::diag;
    use steno_protocol::tagteam::{TYPE_TEST_TEXT, TypeTest, status};
    let busy = |s: &Steno| !s.typer.idle() || s.link.pending() > 0;
    let st = match TypeTest::asks(buf) {
        None => status::BAD_ARGUMENT,
        Some(false) => status::OK,
        Some(true) if busy(s) => status::BUSY,
        Some(true) => {
            // The queue is empty: it fits
            let _ = s.typer.text(TYPE_TEST_TEXT);
            // Text the brain did not type is on screen now: it forgets the text before the caret
            let _ = s.link.key(steno_protocol::link::keys::FENCE);
            status::OK
        }
    };
    TypeTest {
        busy: busy(s),
        queued: u16::try_from(s.typer.queued()).unwrap_or(u16::MAX),
        given: diag::REPORTS_GIVEN.load(Ordering::Relaxed),
        sent: diag::REPORTS_SENT.load(Ordering::Relaxed),
        write_errors: diag::REPORT_WRITE_ERRORS.load(Ordering::Relaxed),
        overwritten: diag::REPORT_DROPS.load(Ordering::Relaxed),
        radio: diag::REPORTS_RADIO.load(Ordering::Relaxed),
    }
    .encode(st)
}

/// A request in the tag-team range (0x80-0xBF): the answer to write now, if any.
pub fn vendor_request(buf: &[u8; REPORT_LEN], ms: u32) -> Option<[u8; REPORT_LEN]> {
    STENO.lock(|s| {
        let s: &mut Steno = &mut s.borrow_mut();
        if buf[0] == steno_protocol::tagteam::cmd::TYPE_TEST {
            return Some(type_test(s, buf));
        }
        let Steno {
            link,
            tagteam,
            keys,
            ..
        } = s;
        let answer = tagteam.request(
            link,
            buf,
            env!("STENO_FW_VERSION").as_bytes(),
            keys.dropped,
            ms,
        );
        tagteam.poll(link, ms);
        // A request relayed to the brain (a status page, the overlay, keymux's race answer) wakes its task now:
        // left to its next tick it waited half a millisecond on average
        #[cfg(feature = "brain")]
        if link.wants_transfer(ms) {
            TO_BRAIN.signal(());
        }
        answer
    })
}

/// The stored settings' fingerprint, for the next 0x8D (the vendor task reads it from the store just before).
pub fn set_settings(fp: steno_protocol::dict::Fingerprint) {
    STENO.lock(|s| s.borrow_mut().tagteam.settings = fp);
}

/// Steno output is on its way: strokes the brain has not answered, or text the typer has not typed. A store save
/// (`autocal`) waits: its erase stalls the whole F723 for 0.25-0.5 s, and a key the typer pressed would stay down on
/// the host that long, long enough for the host to repeat it.
pub fn steno_busy() -> bool {
    STENO.lock(|s| {
        let s = s.borrow();
        !s.typer.idle() || s.link.pending() > 0
    })
}

/// A brain update or a ROM-loader recovery runs (`TagTeam::busy`): the board's own store saves wait (`autocal`).
pub fn brain_update_running() -> bool {
    STENO.lock(|s| s.borrow().tagteam.busy())
}

/// The brain is being updated or recovered (`TagTeam::flashing`): T3 blinks magenta.
/// The PC's levels keymux sent since the last call (tag-team `HOST_LEVELS`) and when they came, for the knob meters
/// (`knob_ui::MeterKnob::host_index` order).
pub fn host_levels() -> Option<(
    [Option<steno_leds::knob_ui::HostLevel>; steno_leds::knob_ui::HOST_KNOBS],
    u32,
)> {
    let (l, at) = STENO.lock(|s| s.borrow_mut().tagteam.take_host_levels())?;
    Some((
        l.levels
            .map(|v| v.map(|(permille, muted)| steno_leds::knob_ui::HostLevel { permille, muted })),
        at,
    ))
}

pub fn brain_flashing(now_ms: u32) -> bool {
    STENO.lock(|s| s.borrow().tagteam.flashing(now_ms))
}

/// A step that writes the brain's flash is in flight (`TagTeam::flash_busy`): a shutdown or a restart waits for it,
/// at most `power::DRAIN_MAX_MS`.
#[cfg(feature = "wireless")]
pub fn brain_flash_busy() -> bool {
    STENO.lock(|s| s.borrow().tagteam.flash_busy())
}

/// A shutdown or a restart waits for the brain's flash work: no new work is taken meanwhile (`TagTeam::set_closing`).
#[cfg(feature = "wireless")]
pub fn set_closing(on: bool) {
    STENO.lock(|s| s.borrow_mut().tagteam.set_closing(on));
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
    #[cfg(feature = "wireless")]
    use steno_common::power::{Drain, Go};
    use steno_hands::link::Event;
    use steno_hands::tagteam::RomCmd;
    use steno_hands::watch::BrainWatch;
    use steno_protocol::link::{CommandKind, FRAME_LEN, GRANT_MS};

    /// Wireless: the power plan lets the brain run.
    #[cfg(feature = "wireless")]
    fn wanted() -> bool {
        crate::wireless::BRAIN_WANTED.load(core::sync::atomic::Ordering::Relaxed)
    }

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

    /// Until the USB budget allows the brain (`steno_common::usbpower`): it stays in reset (EN low since power-up)
    /// until the host has configured the board (or no host showed up: a charger), then comes up after the sensors.
    /// On the cell the power plan alone decides.
    async fn wait_for_usb_budget() {
        #[cfg(feature = "wireless")]
        while !crate::wireless::staged().brain {
            Timer::after_millis(10).await;
        }
        #[cfg(not(feature = "wireless"))]
        {
            let start = super::super::now_ms();
            while !crate::leds::USB_CONFIGURED.load(core::sync::atomic::Ordering::Relaxed)
                && super::super::now_ms().wrapping_sub(start) < steno_common::power::ENUMERATE_MS
            {
                Timer::after_millis(10).await;
            }
        }
    }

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
        wait_for_usb_budget().await;
        restart(&mut link, false).await;
        let mut watch = BrainWatch::new();
        // Whether the brain's line was high since the last transfer, and when that was
        let (mut released, mut clocked_ms) = (true, 0u32);
        // The brain's reset waits for a flash step in flight (at most `power::DRAIN_MAX_MS`)
        #[cfg(feature = "wireless")]
        let mut drain = Drain::new();
        loop {
            // Wireless on the cell: the brain is in reset unless the steno profile needs it. A flash step in flight
            // finishes first: the link keeps running below until it is answered.
            #[cfg(feature = "wireless")]
            {
                let busy = STENO.lock(|s| s.borrow().tagteam.flash_busy());
                if drain.step(super::super::now_ms(), !wanted(), busy) == Go::Now {
                    link.hold_reset();
                    while !wanted() {
                        Timer::after_millis(20).await;
                    }
                    drain = Drain::new();
                    restart(&mut link, false).await;
                    watch = BrainWatch::new();
                    continue;
                }
            }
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
            // ROM loader (recovery): the host's bytes to the UART and back, the SPI link kept going (below)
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
                // The link keeps going (Hello every 200 ms while the brain is not up): `brain bootlog` then shows
                // the brain's own view of a link being clocked (its `link:` lines), not of an idle bus. The ROM loader
                // ignores its SPI pads; the UART is DMA-fed, so the ~150 us of a frame loses nothing.
                let now = super::super::now_ms();
                if STENO.lock(|s| s.borrow().link.wants_transfer(now)) {
                    let _ = exchange(&mut link, tx, rx).await;
                }
                continue;
            }

            let now = super::super::now_ms();
            let due = STENO.lock(|s| {
                let s: &mut Steno = &mut s.borrow_mut();
                s.tagteam.poll(&mut s.link, now);
                if s.tagteam.reports_waiting() > 0 {
                    OUT.signal(());
                }
                s.link.wants_transfer(now)
            });
            // The brain's line asks for a transfer once it has been let go since the last one: the brain lets go when
            // it has seen the transfer and pulls again with its next frame armed. Still low straight after a transfer
            // it is the old request (the brain is reading the frame, or a slow stroke): clocking then gets nothing
            // (its slave is not armed) and throws away whatever this side sent. A line that is never let go counts
            // again after [`IRQ_STUCK_MS`], so a brain that only ever holds it low is still served.
            let asked = link.wants() && (released || now.wrapping_sub(clocked_ms) >= IRQ_STUCK_MS);
            if !due && !asked {
                // Idle: wake on the brain's line (let go, then pulled) or after a millisecond (heartbeat, resends,
                // new strokes)
                // ... or at once when the scan has a stroke or a first key up for the brain ([`TO_BRAIN`])
                let tick = select(
                    super::TO_BRAIN.wait(),
                    Timer::after(Duration::from_millis(1)),
                );
                if link.wants() {
                    select(link.wait_released(), tick).await;
                } else {
                    released = true;
                    select(link.wait_irq(), tick).await;
                }
                continue;
            }
            // A frame of the F723's own (the brain's line did not ask): a brain whose line grants is asked first and
            // clocked when its slave is armed (`steno_brain_core::turn`). Clocked at once, the frame is lost
            // whenever the brain is reading the frame before or has not armed the next (the 0.3 ms after every
            // transfer, a stroke's first go), and went again only after the resend time: 45 % of the requests
            // relayed to the brain took 100 ms so. A brain without the line, or one that never grants, is clocked as
            // before, after [`GRANT_MS`] at the latest
            if !asked && STENO.lock(|s| s.borrow().link.handshake()) {
                let began = embassy_time::Instant::now();
                link.request();
                let ok = with_timeout(Duration::from_millis(u64::from(GRANT_MS)), async {
                    // An old request first lets go (the brain saw the last transfer), then the grant
                    if !released {
                        link.wait_released().await;
                    }
                    link.wait_irq().await;
                })
                .await
                .is_ok();
                let waited = u32::try_from(began.elapsed().as_micros()).unwrap_or(u32::MAX);
                STENO.lock(|s| s.borrow_mut().link.granted(ok, waited));
            }
            let stale = exchange(&mut link, tx, rx).await;
            clocked_ms = super::super::now_ms();
            released = !stale;
        }
    }

    /// The brain's line still low this long after a transfer is taken as a new request (see [`brain_task`]).
    const IRQ_STUCK_MS: u32 = 3;

    /// One frame each way with the brain, and what came back handled: typed text, engine commands, offload
    /// questions, update acks. True: the brain's line was still low at the transfer's end (an old request,
    /// `BrainLink::transfer`).
    #[allow(clippy::future_not_send)]
    async fn exchange(
        link: &mut BrainLink<'static>,
        tx: &mut [u8; FRAME_LEN],
        rx: &mut [u8; FRAME_LEN],
    ) -> bool {
        let now = super::super::now_ms();
        STENO.lock(|s| s.borrow_mut().link.next_frame(now, tx));
        let Ok(stale) = link.transfer(&tx[..], &mut rx[..]).await else {
            return false;
        };
        // The clock again: the vendor task may have run during the transfer and taken a request with a later
        // reading (an update step, keymux's heartbeat); judged by the earlier one its wait would be negative
        let now = super::super::now_ms();
        STENO.lock(|s| {
            let Steno {
                link: hands,
                typer,
                tagteam,
                keys,
                ..
            } = &mut **s.borrow_mut();
            let ev = hands.on_frame(now, rx);
            match ev {
                Event::Output {
                    backspaces, text, ..
                } => {
                    // A full queue cuts the text (the brain is told: `fence_if_dropped`); strokes are held back
                    // before it comes to that (`pace_strokes`)
                    let _ = typer.output(hands.answered_stroke(), backspaces, text);
                }
                Event::Command {
                    kind: CommandKind::KeyCombo,
                    text,
                    ..
                } => {
                    let _ = typer.combo(text);
                }
                Event::SendEarly { stroke, send, rule } => {
                    keys.send_early(hands, stroke, send, rule, now);
                }
                _ => {}
            }
            // Engine commands, offload questions, update acks, the brain's state
            tagteam.on_event(hands, &ev, now);
            // A brain lost in this exchange: what it never got goes to keymux, if it takes strokes
            tagteam.poll(hands, now);
            // The vendor task sends reports and saves a changed setting
            if tagteam.reports_waiting() > 0 || matches!(ev, Event::Command { .. }) {
                OUT.signal(());
            }
            // A lost brain: strokes struck while it is away wait for it a while (it restarts or the link recovers),
            // older ones are dropped
            while !hands.alive(now)
                && let Some(_) = hands.take_stale(now)
            {
                keys.dropped += 1;
            }
        });
        stale
    }
}
