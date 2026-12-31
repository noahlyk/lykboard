//! The LED task: reads the keyboard's state, runs the effects (`steno_common::ledsvc`), encodes the frame and sends it
//! over SPI1 + DMA2 stream 5. Never touches the scan's ADC DMA streams.
//!
//! Hot path: the scan task is not changed except for a relaxed atomic load per scan (`SCAN_WAIT`: signal that a scan
//! has finished while a `gapped` frame waits for one) and one on a key edge (`LED_KEYS`, only a send). The LED
//! task runs on the same thread-mode executor, so it is written as short slices with an `await` between them: the
//! scan can start at most one slice late. The slices were four of 19 LEDs, "about 10 us (counted, not measured)";
//! measured on the board (2026-12-29, `lykboard-calib diag`, tasks) every tick had a poll of 50 us or more and the
//! longest was 914 us, each of them a late scan. Now a slice is 4 LEDs, the tick's reading of the keyboard and its
//! bookkeeping are slices of their own, and the longest of each kind is on the diag's passes page (`part`). The
//! reading's 0.9 ms that was left (2026-12-29, round four) was the roles of new layers: now 19 keys a slice
//! (`roles_slice`, `ledsvc::RolesBuild`), counted under the same part.
//!
//! Timeline: a tick every 4 ms on a fixed schedule (16 ms while the LEDs are off) reads the key depths into a peak per
//! key (a tap shorter than a frame still glows). Every fourth tick renders new content: the effects in four slices
//! into a frame in 1/256 counts, the current cap in slices (counted for the dither). **Every tick** then sends one
//! dither step of that content (`steno_leds::dither`, 250 Hz; with no channel between two counts the same frame again,
//! so a chain garbled by a glitch is rewritten within 4 ms):
//! dither and encode in four slices, then the whole frame in ONE DMA transfer: the 303 us low lead, the chain's LEDs
//! in the in-spec 4-bit encoding, the latch (`steno_leds::encode::frame_len`, 2.59 ms), byte for byte the layout the
//! one-key image sends (it drives all 76 LEDs on the first board). Only the work is sliced, never the send: a frame
//! sent in pieces with the line low between them reset the chain at every gap, so only the first LEDs lit and
//! flickered (2026-12-27).
//!
//! `firmware/docs/leds.md`.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, Ordering};

use embassy_futures::yield_now;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Instant, Timer, with_timeout};
use lykboard_board::leds::Leds;
use steno_common::calib::{KeyCalibration, Phase};
use steno_common::diag::{DiagLeds, SLOW_SEND_US, SLOW_WAKE_US, StopReason, led_part, sat16};
use steno_common::extras::WasdMode;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::ledmap::{LED_COUNT, mask_by_led};
use steno_common::ledsvc::{KeyboardState, LedService, Roles, RolesBuild, wasd_pad_mask};
use steno_hands::capture::StenoMap;
use steno_leds::color::{Frame, Frame16};
use steno_leds::config::{LedConfig, Sync};
use steno_leds::dither::{self, Dither};
use steno_leds::encode::{FRAME_BYTES, encode_range, frame_len};
use steno_leds::engine::{Alert, CalState, HostState, Usb};
use steno_leds::power::Load;

/// Sample period: key depths are read into a peak this often, and one dithered frame goes out (`dither::FRAME_MS`).
const TICK_MS: u64 = dither::FRAME_MS as u64;
/// Ticks per content frame (4 x 4 ms = 16 ms, 62 a second); the ticks between send further dither steps of it.
const TICKS_PER_FRAME: u32 = dither::FRAMES_PER_CONTENT;
/// A frame on the wire fits in a tick with room for the slices (2.59 ms of 4).
const _: () = match steno_leds::encode::spi_hz(steno_common::clocks::PCLK2_HZ) {
    Some(hz) => {
        assert!(steno_leds::encode::wire_us(FRAME_LEN, hz) + 1_000 <= TICK_MS as u32 * 1000);
    }
    None => panic!("no SPI clock for the LEDs"),
};
/// Tick while the LEDs are off: only waking on a key matters.
const OFF_TICK_MS: u64 = 16;
const SLICES: usize = 19;
/// LEDs per slice.
const SLICE: usize = LED_COUNT.div_ceil(SLICES);

/// LEDs `first..last` of slice `i` (the last slice ends with the chain).
const fn slice(i: usize) -> (usize, usize) {
    let (first, last) = (i * SLICE, (i + 1) * SLICE);
    (
        if first < LED_COUNT { first } else { LED_COUNT },
        if last < LED_COUNT { last } else { LED_COUNT },
    )
}

/// The longest stretch of each kind between two of the task's `await`s, cycles (`steno_common::diag::led_part`).
static PART_MAX: [AtomicU32; led_part::COUNT] = [const { AtomicU32::new(0) }; led_part::COUNT];

/// Ends a stretch of kind `part` that began at `*since` (the cycle counter), and begins the next.
#[inline]
fn part(part: usize, since: &mut u32) {
    let now = cortex_m::peripheral::DWT::cycle_count();
    PART_MAX[part].fetch_max(now.wrapping_sub(*since), Ordering::Relaxed);
    *since = now;
}

/// The longest stretch of each kind since boot, microseconds (saturating).
pub fn parts_us() -> [u16; led_part::COUNT] {
    core::array::from_fn(|n| sat16(PART_MAX[n].load(Ordering::Relaxed) / CYCLES_PER_US))
}
/// Bytes sent per frame, in one transfer: the low lead, the chain's LEDs and the latch (the buffer holds 76 LEDs).
const FRAME_LEN: usize = frame_len(LED_COUNT);

/// The one LED state; the LED task is its only writer except for the vendor task (`handle`).
/// In SRAM (2.3 KB: `load` puts it there): a frame's work, not the scan's.
static SVC: Mutex<ThreadModeRawMutex, RefCell<Option<&'static mut LedService>>> =
    Mutex::new(RefCell::new(None));

/// `f` on the LED state. [`load`] has run: it is called at boot, before any task.
fn svc<R>(f: impl FnOnce(&mut LedService) -> R) -> R {
    SVC.lock(|s| {
        f(s.borrow_mut()
            .as_deref_mut()
            .expect("leds::load runs before the tasks"))
    })
}
/// LED key codes (`keymap::led`) from the scan task, as bit flags: bit n = code n pressed since the task last looked.
static LED_KEYS: AtomicU8 = AtomicU8::new(0);
/// 0 none, 1 error, 2 DFU, 3 host (slot in bits 8-15, `HostState` in bits 16-23, milliseconds in `ALERT_MS`).
static ALERT: AtomicU32 = AtomicU32::new(0);
static ALERT_MS: AtomicU32 = AtomicU32::new(0);
/// A `gapped` frame waits for the end of a scan: the scan task signals after each scan.
static SCAN_WAIT: AtomicBool = AtomicBool::new(false);
static SCAN_DONE: Signal<ThreadModeRawMutex, ()> = Signal::new();
/// The LED task wants a frame sent now / LEDs are on (for the DFU path to wait for a frame).
static LIGHT: AtomicBool = AtomicBool::new(false);
/// The rescue light is held (`steno_common::fnlight`, set by the scan task).
static RESCUE: AtomicBool = AtomicBool::new(false);
/// The host configured the USB device (0 / 1).
pub static USB_CONFIGURED: AtomicBool = AtomicBool::new(false);

/// Counted since boot for `Request::Diag` page 2 (`diag`).
static FRAMES: AtomicU32 = AtomicU32::new(0);
static SEND_ERRORS: AtomicU32 = AtomicU32::new(0);
static SLOW_SENDS: AtomicU32 = AtomicU32::new(0);
static MAX_SEND_US: AtomicU32 = AtomicU32::new(0);
static SLOW_WAKES: AtomicU32 = AtomicU32::new(0);
static MAX_WAKE_US: AtomicU32 = AtomicU32::new(0);
static POWER_ONS: AtomicU32 = AtomicU32::new(0);
static MAX_MA: AtomicU32 = AtomicU32::new(0);
static MAX_BURST_NC: AtomicU32 = AtomicU32::new(0);
static CAPPED: AtomicU32 = AtomicU32::new(0);
static BURST_CAPPED: AtomicU32 = AtomicU32::new(0);
/// The cycle counter's rate (`SYSCLK`), per microsecond.
const CYCLES_PER_US: u32 = steno_common::clocks::SYSCLK_HZ / 1_000_000;
/// The frame on the wire, microseconds (lead, LEDs, latch).
const WIRE_US: u32 = match steno_leds::encode::spi_hz(steno_common::clocks::PCLK2_HZ) {
    Some(hz) => steno_leds::encode::wire_us(FRAME_LEN, hz),
    None => 0,
};

/// The LED page of the diagnostics.
pub fn diag() -> DiagLeds {
    let l = |a: &AtomicU32| a.load(Ordering::Relaxed);
    DiagLeds {
        frames: l(&FRAMES),
        send_errors: l(&SEND_ERRORS),
        slow_sends: l(&SLOW_SENDS),
        max_send_us: l(&MAX_SEND_US),
        slow_wakes: l(&SLOW_WAKES),
        max_wake_us: l(&MAX_WAKE_US),
        power_ons: sat16(l(&POWER_ONS)),
        max_ma: sat16(l(&MAX_MA)),
        max_burst_nc: l(&MAX_BURST_NC),
        capped: l(&CAPPED),
        burst_capped: l(&BURST_CAPPED),
    }
}

/// What the brown-out guard records if it trips now (`lykboard_board::leds::ON_WIRE`).
fn on_wire(powered: bool, ma: u32) {
    lykboard_board::leds::ON_WIRE.store(StopReason::led_detail(powered, ma), Ordering::Relaxed);
}

const ERROR_MS: u32 = 3000;
const DFU_MS: u32 = 2000;

/// A frame buffer the SPI DMA reaches (SRAM1, section `.dma`), not the CPU-only DTCM.
#[unsafe(link_section = ".dma")]
static mut FRAME_BUF: core::mem::MaybeUninit<[u8; FRAME_BYTES]> = core::mem::MaybeUninit::uninit();

/// The settings from the store, once, at boot.
pub fn load(page: &[u8]) {
    let svc = crate::sram::place!(LED_SERVICE: LedService = LedService::from_page(page));
    // the steno profile's look lights the keys of the map the capture uses (`ScanKeys`)
    svc.engine.steno.keys = steno_hands::lights::steno_keys(&StenoMap::LYK);
    SVC.lock(|s| *s.borrow_mut() = Some(svc));
}

/// Knob steps of the LED brightness not yet applied (scan task adds, the LED task takes them all at its tick).
static KNOB_STEPS: AtomicI32 = AtomicI32::new(0);

/// `n` steps of the LED brightness knob (scan task): every step counts, however many come between two ticks.
pub fn knob(n: i8) {
    KNOB_STEPS.fetch_add(i32::from(n), Ordering::Relaxed);
}

/// The brightness is being edited (`LedService::editing`, set by the LED task).
static EDITING: AtomicBool = AtomicBool::new(false);

/// The brightness is being edited: it may light off the cable like a host indication (`wireless::indicating`).
#[cfg(feature = "wireless")]
pub fn editing() -> bool {
    EDITING.load(Ordering::Relaxed)
}

/// The LED knob keys held now: the up end's depth in the low half, the down end's in the high half.
static KNOB_HELD: AtomicU32 = AtomicU32::new(0);

/// `knob::KnobOut::led_held` of this scan (scan task).
pub fn knob_held(held: [u16; 2]) {
    let v = u32::from(held[0]) | u32::from(held[1]) << 16;
    if KNOB_HELD.load(Ordering::Relaxed) != v {
        KNOB_HELD.store(v, Ordering::Relaxed);
    }
}

/// The PC's knobs held this scan, bits of `knob_ui::MeterKnob::host_index` (scan task adds, the LED task takes them).
static HOST_KNOBS: AtomicU8 = AtomicU8::new(0);

/// `knob::KnobOut::meter` of this scan (scan task): kept until the LED task's tick, so a tap between two ticks counts.
#[inline]
pub fn knob_meter(held: u8) {
    if held != 0 {
        HOST_KNOBS.fetch_or(held, Ordering::Relaxed);
    }
}

/// An LED key went down (scan task).
pub fn key(code: u8) {
    if code < 8 {
        LED_KEYS.fetch_or(1 << code, Ordering::Relaxed);
    }
}

/// The rescue light on or off (scan task, every scan).
#[inline]
pub fn set_rescue(on: bool) {
    RESCUE.store(on, Ordering::Relaxed);
}

/// The rescue light is held: it may light off the cable like a host indication (`wireless::indicating`).
#[cfg(feature = "wireless")]
pub fn rescue() -> bool {
    RESCUE.load(Ordering::Relaxed)
}

/// Show an alert (error: red blink; DFU: white / blue).
pub fn alert(a: Alert) {
    ALERT.store(
        match a {
            Alert::Error => 1,
            Alert::Dfu => 2,
            Alert::Host { slot, state } => 3 | u32::from(slot) << 8 | (state as u32) << 16,
        },
        Ordering::Relaxed,
    );
}

/// Show the host indication for `ms` milliseconds.
#[cfg(feature = "wireless")]
pub fn alert_host(slot: u8, state: HostState, ms: u32) {
    ALERT_MS.store(ms, Ordering::Relaxed);
    alert(Alert::Host { slot, state });
}

/// Called by the scan task after every scan: lets a `gapped` frame start (one relaxed load when none waits).
#[inline]
pub fn scan_finished() {
    if SCAN_WAIT.load(Ordering::Relaxed) {
        SCAN_DONE.signal(());
    }
}

/// The LEDs are lit now (the DFU path waits a frame's time before it reboots).
pub fn lit() -> bool {
    LIGHT.load(Ordering::Relaxed)
}

/// A vendor request (`protocol_led`).
pub fn handle(req: steno_common::protocol_led::Request, now: u32) -> steno_common::ledsvc::Reply {
    svc(|s| s.handle(req, now))
}

/// The store has these settings.
pub fn saved(cfg: LedConfig) {
    svc(|s| s.saved(cfg));
}

struct Snapshot {
    depth: [u16; NUM_KEYS],
    state: KeyboardState,
}

/// Cached roles: recomputed when the layers, the slot or the keymap change.
struct RoleCache {
    layers: [u8; 8],
    len: usize,
    slot: u8,
    keymap_gen: u32,
    roles: Roles,
    valid: bool,
    /// The roles of the layers, slot and keymap above, being worked out a few keys a slice (`roles_slice`); until
    /// they are, `roles` are those of the layers before.
    build: Option<RolesBuild>,
    /// Builds started over because the layers changed under one (bounded: `ROLE_RESTARTS`).
    restarts: u8,
}

/// Keys per slice of a roles build (four slices), and how often a build may start over within one tick.
const ROLE_KEYS: usize = NUM_KEYS.div_ceil(4);
const ROLE_RESTARTS: u8 = 3;

impl RoleCache {
    const fn new() -> Self {
        Self {
            layers: [0; 8],
            len: 0,
            slot: 0xFF,
            keymap_gen: 0,
            roles: Roles {
                layer: steno_leds::engine::Layer::Base,
                layer_keys: 0,
                hints: steno_leds::engine::Hints {
                    caps: 0,
                    f12: 0,
                    game: 0,
                    wasd: 0,
                    knob: 0,
                    profile: [0; steno_leds::config::SLOTS],
                },
                mod_keys: 0,
                led_keys: 0,
            },
            valid: false,
            build: None,
            restarts: 0,
        }
    }

    /// The layers, slot and keymap the cache was made for are not the keyboard's any more.
    fn stale(&self, slot: u8, keymap_gen: u32, layers: &[u8]) -> bool {
        !self.valid
            || self.slot != slot
            || self.keymap_gen != keymap_gen
            || self.layers[..self.len] != *layers
    }

    /// Starts the roles of these layers.
    fn begin(&mut self, slot: u8, keymap_gen: u32, layers: &[u8]) {
        self.len = layers.len().min(self.layers.len());
        self.layers[..self.len].copy_from_slice(&layers[..self.len]);
        self.slot = slot;
        self.keymap_gen = keymap_gen;
        self.valid = true;
        self.build = Some(RolesBuild::new(layers));
    }
}

/// One slice of the roles being built: `ROLE_KEYS` keys of the keymap, under the lock for that long. Started over
/// when the layers, the slot or the keymap changed since the slice before (a key edge between two slices). True
/// while there is more to do.
fn roles_slice(cache: &mut RoleCache) -> bool {
    super::peek_shared(|s| {
        let slot = s.profiles.engine.active_slot() as u8;
        let layers = s.kb.layers();
        let gen_ = s.profiles.keymap_gen();
        let mut keys = ROLE_KEYS;
        if cache.stale(slot, gen_, layers) {
            cache.begin(slot, gen_, layers);
            cache.restarts += 1;
            // layers that keep changing: the roles of the ones on now, in one go
            if cache.restarts > ROLE_RESTARTS {
                keys = NUM_KEYS;
            }
        }
        let Some(build) = cache.build.as_mut() else {
            return false;
        };
        if build.step(s.profiles.active_keymap(), layers, keys) {
            cache.roles = build.roles();
            cache.build = None;
        }
        cache.build.is_some()
    })
}

/// Reads the keyboard's state (scan task's `Shared`), under its lock for a moment.
fn snapshot(cache: &mut RoleCache, snap: &mut Snapshot) {
    super::peek_shared(|s| {
        snap.depth = s.distance;
        let st = &mut snap.state;
        st.pressed = mask_by_led(|k| s.pressed[k]);
        // the depth view's "no data": a disabled sensor, or (no page) a key whose rest level is not trusted yet (held
        // at plug-in, `frontend`); a learning key has a depth from the start (the learner's default span)
        st.has_depth = mask_by_led(|k| match s.cal.keys[k] {
            KeyCalibration::Calibrated(_) => true,
            KeyCalibration::Fallback { .. } => s.front.live(k),
            // no switch fitted: nothing to show (its depth is 0 without a magnet)
            KeyCalibration::Disabled | KeyCalibration::NoSwitch(_) => false,
        });
        let slot = s.profiles.engine.active_slot() as u8;
        st.slot = slot;
        // the game mode indicator (R1C1 pink), whichever way game mode came on
        st.game = s.profiles.game_mode();
        // the analog WASD indicator (the keys on the pad gold, or A and D in the Rocket colour): the gaming slot's
        // setting (keymux's for the game in front while it has one), the only one that runs; the LED engine shows
        // it in the normal view while gaming is the slot, and as a preview on the Fn layer in every profile
        let e = s.profiles.engine.gaming_wasd();
        st.wasd = e.mode == WasdMode::Analog;
        st.wasd_keys = wasd_pad_mask(&e.wasd, e.map);
        st.wasd_rocket = e.is_rocket();
        let layers = s.kb.layers();
        let gen_ = s.profiles.keymap_gen();
        // new layers, slot or keymap: their roles are worked out in slices after this one (`roles_slice`)
        if cache.stale(slot, gen_, layers) {
            cache.begin(slot, gen_, layers);
        }
        cache.restarts = 0;
        st.cal = match s.calibrator.phase() {
            Phase::Rest | Phase::RestDone | Phase::Press => {
                CalState::Running(mask_by_led(|k| s.calibrator.key_done(k)))
            }
            _ if s.cal.page_error.is_some() => CalState::Needed,
            _ => CalState::Ok,
        };
    });
}

fn usb_state() -> Usb {
    // not in this stage of the USB power budget, or the low-power profile after a brown-out (`usbpower::Session`)
    #[cfg(feature = "wireless")]
    if !super::wireless::staged().leds {
        return Usb::Unconfigured;
    }
    // Off the cable the LEDs are off unless the user turned them on and the power tier allows it
    #[cfg(feature = "wireless")]
    if !super::wireless::wired() {
        return if super::wireless::battery_leds() || super::wireless::indicating() {
            Usb::Configured
        } else {
            Usb::Unconfigured
        };
    }
    if super::SUSPENDED.load(Ordering::Relaxed) {
        Usb::Suspended
    } else if USB_CONFIGURED.load(Ordering::Relaxed) {
        Usb::Configured
    } else {
        Usb::Unconfigured
    }
}

#[embassy_executor::task]
pub async fn led_task(mut hw: Leds<'static>) -> ! {
    // SAFETY: the only reference to FRAME_BUF, taken once; the loader does not initialise `.dma`, so it is zeroed
    // here before the reference exists. Zero bytes are a valid (all low) stream; the lead and the latch stay zero.
    let buf: &'static mut [u8; FRAME_BYTES] = unsafe {
        let p = core::ptr::addr_of_mut!(FRAME_BUF);
        p.write(core::mem::MaybeUninit::new([0; FRAME_BYTES]));
        (*p).assume_init_mut()
    };
    // the content: final values in 1/256 counts, capped; and the 8-bit frame on the wire (one dither step of it)
    let mut hi = Frame16::BLACK;
    let mut frame = Frame::BLACK;
    let mut dither = Dither::new();
    let mut snap = Snapshot {
        depth: [0; NUM_KEYS],
        state: KeyboardState::default(),
    };
    let mut cache = RoleCache::new();
    let mut tick = 0u32;
    let mut powered = false;
    let mut tick_ms = TICK_MS;
    // the last content frame goes out: every tick between content frames sends it again (its next dither step)
    let mut sending = false;
    let mut sync = Sync::Gapped;
    let mut next = Instant::now();
    loop {
        // a fixed schedule: the tick does not slip by the 2.59 ms the send takes (never a burst to catch up either)
        next += Duration::from_millis(tick_ms);
        let now_at = Instant::now();
        if next < now_at {
            next = now_at;
        }
        Timer::at(next).await;
        let mut since = cortex_m::peripheral::DWT::cycle_count();
        tick = tick.wrapping_add(1);
        snapshot(&mut cache, &mut snap);
        // The roles of new layers, a few keys a slice, before anything of this tick uses them (in one go they were
        // the 0.9 ms this part's longest stretch showed on the board)
        while cache.build.is_some() {
            part(led_part::READ, &mut since);
            yield_now().await;
            since = cortex_m::peripheral::DWT::cycle_count();
            if !roles_slice(&mut cache) {
                break;
            }
        }
        snap.state.roles = cache.roles;
        snap.state.brain = super::steno::brain_state();
        snap.state.caps = super::steno::caps_lock();
        snap.state.rescue = RESCUE.load(Ordering::Relaxed);
        snap.state.usb = usb_state();
        snap.state.flashing = super::steno::brain_flashing(super::now_ms());
        part(led_part::READ, &mut since);
        yield_now().await;
        since = cortex_m::peripheral::DWT::cycle_count();
        // keys, alerts
        let codes = LED_KEYS.swap(0, Ordering::Relaxed);
        let knob_steps = KNOB_STEPS.swap(0, Ordering::Relaxed);
        let host_knobs = HOST_KNOBS.swap(0, Ordering::Relaxed);
        let host_levels = super::steno::host_levels();
        let alert = ALERT.swap(0, Ordering::Relaxed);
        let now = super::now_ms();
        svc(|s| {
            s.kb = snap.state;
            for code in 0..8 {
                if codes & (1 << code) != 0 {
                    s.on_key(code);
                }
            }
            if knob_steps != 0 {
                s.nudge(knob_steps);
            }
            let held = KNOB_HELD.load(Ordering::Relaxed);
            s.knob_held([held as u16, (held >> 16) as u16]);
            if let Some((levels, at)) = host_levels {
                s.host_levels(levels, at);
            }
            s.host_knobs(host_knobs);
            match alert & 0xFF {
                1 => s.raise(Alert::Error, ERROR_MS),
                2 => s.raise(Alert::Dfu, DFU_MS),
                3 => {
                    let state = match alert >> 16 & 0xFF {
                        0 => HostState::Searching,
                        1 => HostState::Connected,
                        _ => HostState::Pairing,
                    };
                    let slot = (alert >> 8 & 0xFF) as u8;
                    s.raise(
                        Alert::Host { slot, state },
                        ALERT_MS.load(Ordering::Relaxed),
                    );
                }
                _ => {}
            }
            s.sample(&snap.depth);
        });
        part(led_part::STATE, &mut since);
        yield_now().await;
        if !tick.is_multiple_of(TICKS_PER_FRAME) && powered {
            // between two content frames: the next dither step of the same one, or the same frame again when no channel
            // has a fraction, so a chain garbled by a glitch on its supply or data line is rewritten within a tick
            if sending {
                send(&mut hw, &mut dither, &hi, &mut frame, buf, sync).await;
            }
            continue;
        }
        // a content frame: begin, effects in slices, the cap in slices, then it goes out
        since = cortex_m::peripheral::DWT::cycle_count();
        let plan;
        (plan, sync) = svc(|s| {
            let plan = s.begin(now);
            EDITING.store(s.editing(), Ordering::Relaxed);
            (plan, s.cfg.sync)
        });
        if plan.power != powered {
            hw.power(plan.power);
            powered = plan.power;
            if powered {
                POWER_ONS.fetch_add(1, Ordering::Relaxed);
            }
            // the chips at rest until the first frame
            on_wire(powered, steno_leds::power::idle_ma());
        }
        LIGHT.store(plan.power, Ordering::Relaxed);
        tick_ms = if powered { TICK_MS } else { OFF_TICK_MS };
        if !plan.send {
            svc(|s| s.skip());
            sending = false;
            continue;
        }
        part(led_part::STATE, &mut since);
        yield_now().await;
        since = cortex_m::peripheral::DWT::cycle_count();
        let (mut load, mut base) = (Load::default(), Load::default());
        for i in 0..SLICES {
            let (first, last) = slice(i);
            let (l, b) = svc(|s| {
                s.render16(first, last, &mut hi);
                s.load_slice(&hi, first, last)
            });
            (load, base) = (load.add(l), base.add(b));
            part(led_part::RENDER, &mut since);
            yield_now().await;
            since = cortex_m::peripheral::DWT::cycle_count();
        }
        let k = svc(|s| s.cap16(load, base));
        let mut after = Load::default();
        for i in 0..SLICES {
            let (first, last) = slice(i);
            after = after.add(svc(|s| s.scale16_slice(&mut hi, first, last, k)));
            part(led_part::CAP, &mut since);
            yield_now().await;
            since = cortex_m::peripheral::DWT::cycle_count();
        }
        // the burst of what the cap left: rarely over, and then the whole frame is scaled
        let k = svc(|s| s.burst16());
        if k < steno_leds::power::FULL {
            after = Load::default();
            for i in 0..SLICES {
                let (first, last) = slice(i);
                after = after.add(svc(|s| s.burst_slice(&mut hi, first, last, k)));
                part(led_part::CAP, &mut since);
                yield_now().await;
                since = cortex_m::peripheral::DWT::cycle_count();
            }
        }
        let (ma, burst_nc, burst_limited, limit) = svc(|s| {
            let ma = s.done(after.peak_ua());
            let e = &s.engine;
            (ma, e.last_burst_nc, e.last_burst_limited, e.last_limit)
        });
        MAX_MA.fetch_max(ma, Ordering::Relaxed);
        MAX_BURST_NC.fetch_max(burst_nc, Ordering::Relaxed);
        if limit < 256 {
            CAPPED.fetch_add(1, Ordering::Relaxed);
            if burst_limited {
                BURST_CAPPED.fetch_add(1, Ordering::Relaxed);
            }
        }
        on_wire(true, ma);
        sending = true;
        send(&mut hw, &mut dither, &hi, &mut frame, buf, sync).await;
    }
}

/// One dither step of `hi`: dither and encode in slices (only the chain's LEDs: the lead before them and the latch
/// after them stay zero), then the whole frame in one transfer, in both `sync` modes: no gap inside it (see the module
/// comment).
async fn send(
    hw: &mut Leds<'static>,
    dither: &mut Dither,
    hi: &Frame16,
    frame: &mut Frame,
    buf: &mut [u8; FRAME_BYTES],
    sync: Sync,
) {
    for i in 0..SLICES {
        let mut since = cortex_m::peripheral::DWT::cycle_count();
        let (first, last) = slice(i);
        dither.step(hi, frame, first, last);
        encode_range(frame, buf, first, last);
        part(led_part::SEND, &mut since);
        yield_now().await;
    }
    if sync == Sync::Gapped {
        // the frame starts right after a scan; without scans (the scan failed) after 5 ms
        SCAN_DONE.reset();
        SCAN_WAIT.store(true, Ordering::Relaxed);
        let _ = with_timeout(Duration::from_millis(5), SCAN_DONE.wait()).await;
        SCAN_WAIT.store(false, Ordering::Relaxed);
    }
    // The transfer's time is from here to the DMA's end, stamped in its interrupt (`DmaDone`): the wire. The time
    // from that end to this task running again is the executor's (another task's slice), with the line low.
    lykboard_board::leds::dma_done_clear();
    let start = cortex_m::peripheral::DWT::cycle_count();
    let r = hw.send(&buf[..FRAME_LEN]).await;
    let end = cortex_m::peripheral::DWT::cycle_count();
    let us = |cycles: u32| cycles / CYCLES_PER_US;
    let (wire, wake) = lykboard_board::leds::dma_done_at().map_or_else(
        || (us(end.wrapping_sub(start)), 0),
        |done| (us(done.wrapping_sub(start)), us(end.wrapping_sub(done))),
    );
    FRAMES.fetch_add(1, Ordering::Relaxed);
    MAX_SEND_US.fetch_max(wire, Ordering::Relaxed);
    if wire > WIRE_US + SLOW_SEND_US {
        SLOW_SENDS.fetch_add(1, Ordering::Relaxed);
    }
    MAX_WAKE_US.fetch_max(wake, Ordering::Relaxed);
    if wake > SLOW_WAKE_US {
        SLOW_WAKES.fetch_add(1, Ordering::Relaxed);
    }
    if r.is_err() {
        SEND_ERRORS.fetch_add(1, Ordering::Relaxed);
    }
}

/// The key table must have the keys the effects name.
const _: () = assert!(key_index("R1C1").is_some());
