//! The one-key proof of concept (`docs/poc-one-key.md`): the logic of the temporary image that proves
//! sensor -> mux -> ADC -> LED -> level shifter on a single key (R1C1, LED1) with no calibration, and types every
//! fitted key's name when it is pressed (bench test while the keys are fitted).
//!
//! Everything here is a pure function of the samples and the millisecond clock it is given, so it is tested on the
//! host. The image itself (`app/src/poc/main.rs`) only feeds it the ADC values once per millisecond, sends the frame
//! it returns to the whole LED chain and the characters to type to the USB keyboard interface.
//!
//! - [`Poc`]: baseline (the rest reading), on-the-fly travel learning, depth, depth colour and the key state. The
//!   baseline and the learner are the full firmware's (`steno_common::learn`); only the timing, the LED and the key
//!   state's thresholds are the image's own. The key state is printed on the UART line; it types nothing.
//! - [`KeyDetect`]: per key, fitted or not (rest level), press and release with hysteresis, for the bench test;
//!   [`KeyBench`] runs one per key, drops the ghost presses of empty sockets ([`PREDECESSORS`]) and gives each
//!   fitted key a depth ([`KeyBench::depth`]); [`typed`] and [`char_report`] turn a pressed key's name into boot
//!   keyboard reports.
//! - [`ChainShow`]: the frame for all 76 LEDs, chain order: the pastel wave (`steno_leds::fx::wave`) at rest, and per
//!   key ([`LedShow`]) the blue -> red [`depth_gradient`] once pressed past [`GRADIENT_ENTER`], back to the wave
//!   after [`AMBIENT_RETURN_MS`] at rest. (The image shows this, not [`Poc::update`]'s red -> green
//!   [`depth_colour`].) [`encode_frame`] puts it on the wire.
//! - [`SupplyGuard`]: when the LED supply may be on (the `LED_FAULT` pin switches it off).
//! - [`format_line`]: the line printed on the UART test pads.
//!
//! **Every number in [`Tuning`] is a proof-of-concept value, not a decision.**

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::similar_names,
    clippy::uninlined_format_args
)]

use steno_common::keytable::{MUX_CHANNELS, NUM_KEYS};
use steno_common::learn::{Baseline, RestLimits, Travel};
use steno_common::ledmap::{LED_COUNT, LED_POS};
use steno_leds::NUM_LEDS;
use steno_leds::color::{Frame, Rgb};

/// Largest value of the 12-bit ADC.
pub const ADC_MAX: u16 = 4095;

/// Every constant of the image, in one place.
///
/// **Proof-of-concept values, not decisions.** The SC4702's polarity, swing and noise under a Jade magnet are unknown
/// (`docs/bringup.md` "Sensor range and polarity"), so nothing here assumes them: the rest is measured at start, the
/// bottom is learned from what the key actually does, either direction. Change them here and rebuild.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tuning {
    /// Samples before this long after the first one are ignored (the ADC, the sensor rail and the 22 nF filter settle).
    pub startup_ms: u32,
    /// Hands-off window that gives the rest reading (the top of the travel, depth 0) and the rest noise.
    pub baseline_ms: u32,
    /// A rest reading within this many counts of 0 or 4095 is a dead, unfitted or railed sensor, not a rest.
    pub rail_margin: u16,
    /// Noise floor: a baseline whose peak-to-peak spread is above this was not hands-off (or the input floats):
    /// measure again after `retry_ms`.
    pub max_rest_noise: u16,
    pub retry_ms: u32,
    /// Minimum travel, counts: until the farthest reading from rest is at least this far away there is no learned
    /// bottom, the depth is 0 and the key cannot press. The calibration's `MIN_SPAN` (`common/src/calib.rs`, 200 LSB,
    /// the `docs/bringup.md` pass mark); the image asserts they are equal.
    pub min_span: u16,
    /// The key goes down at this percentage of the learned travel (4 % above the learned bottom) ...
    pub press_percent: u16,
    /// ... and up again below this one (4 points of hysteresis).
    pub release_percent: u16,
    /// Largest value of any colour channel of a pressed key's depth gradient (of 255, linear, no gamma). 40 is 15.7 %,
    /// well under a quarter.
    pub brightness: u8,
    /// Level of the wave at rest (of 255, before the gamma 2.2 table): 64 gives final channel values of about 2 to 13
    /// of 255, about 1.6 mA per LED with its quiescent current, about 120 mA for the 76 (estimate).
    pub ambient: u8,
    /// The frame's estimated current is scaled down to at most this (mA, `steno_leds::power`; quiescent included).
    pub cap_ma: u32,
    /// `LED_FAULT` low for this long switches the LED supply off ...
    pub fault_ms: u32,
    /// ... and it is tried again after this long.
    pub fault_retry_ms: u32,
}

impl Tuning {
    /// The proof-of-concept values (see the struct).
    pub const POC: Self = Self {
        startup_ms: 50,
        baseline_ms: 500,
        rail_margin: 32,
        max_rest_noise: 150,
        retry_ms: 2000,
        min_span: 200,
        press_percent: 96,
        release_percent: 92,
        brightness: 40,
        ambient: 64,
        cap_ma: 150,
        fault_ms: 10,
        fault_retry_ms: 2000,
    };
}

impl Default for Tuning {
    fn default() -> Self {
        Self::POC
    }
}

/// What the machine is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The first `startup_ms`: samples ignored.
    Startup,
    /// Measuring rest and noise.
    Baseline,
    /// Rest known, the travel not yet `min_span`: depth 0, the key cannot press.
    Learning,
    /// The travel is learned (it keeps growing if the key goes deeper): depth and key follow the reading.
    Ready,
    /// The baseline was railed or not still: measures again after `retry_ms`.
    BadRest,
}

impl Phase {
    /// One letter for the UART line.
    pub const fn letter(self) -> u8 {
        match self {
            Self::Startup => b'S',
            Self::Baseline => b'C',
            Self::Learning => b'L',
            Self::Ready => b'R',
            Self::BadRest => b'X',
        }
    }
}

/// Depth is reported in thousandths of the learned travel (the firmware's `TRAVEL_FULL`, which the learner uses).
pub const DEPTH_FULL: u16 = 1000;
const _: () = assert!(DEPTH_FULL == steno_common::settings::TRAVEL_FULL);

/// The state machine: a raw ADC sample and a millisecond tick in, an LED colour and the key state out.
#[derive(Clone, Copy, Debug)]
pub struct Poc {
    t: Tuning,
    phase: Phase,
    first_ms: Option<u32>,
    /// Start of the current phase: anchors the baseline window and the retry.
    phase_ms: u32,
    base: Baseline,
    noise: u16,
    /// Rest and the learned bottom (`steno_common::learn::Travel`).
    travel: Travel,
    depth: u16,
    down: bool,
    /// The first baseline has finished: the LED is wanted from here on, for good.
    shown: bool,
}

impl Poc {
    pub const fn new(t: Tuning) -> Self {
        Self {
            t,
            phase: Phase::Startup,
            first_ms: None,
            phase_ms: 0,
            base: Baseline::new(),
            noise: 0,
            travel: Travel::new(0, t.min_span),
            depth: 0,
            down: false,
            shown: false,
        }
    }

    pub const fn phase(&self) -> Phase {
        self.phase
    }

    /// Rest reading from the baseline (0 before it): the top of the travel.
    pub const fn rest(&self) -> u16 {
        self.travel.rest()
    }

    /// Peak-to-peak noise of the baseline.
    pub const fn noise(&self) -> u16 {
        self.noise
    }

    /// The learned bottom reading: the farthest reading from rest seen (equal to rest before any travel).
    pub const fn bottom(&self) -> u16 {
        self.travel.bottom()
    }

    /// The learned travel, counts: |bottom - rest|. Only grows.
    pub const fn travel(&self) -> u16 {
        self.travel.travel()
    }

    /// The travel has reached `min_span`: depth and key are live.
    pub const fn learned(&self) -> bool {
        self.travel.learned()
    }

    /// Depth of the last sample, 0..=[`DEPTH_FULL`] of the learned travel (0 until it is learned).
    pub const fn depth(&self) -> u16 {
        self.depth
    }

    /// R1C1's key state (96 / 92 % of the learned travel) is down; only printed on the UART line.
    pub const fn key_down(&self) -> bool {
        self.down
    }

    /// The LED has something to show (the supply is wanted): from the end of the first baseline on, always.
    pub const fn lit(&self) -> bool {
        self.shown
    }

    /// Feeds one sample (clamped to the ADC range) taken at `now_ms`; returns the LED colour, final brightness.
    /// Black only before the first baseline has finished; from then on never black.
    pub fn update(&mut self, raw: u16, now_ms: u32) -> Rgb {
        let s = raw.min(ADC_MAX);
        if self.phase == Phase::Startup {
            let first = *self.first_ms.get_or_insert(now_ms);
            if now_ms.wrapping_sub(first) >= self.t.startup_ms {
                self.start_baseline(now_ms);
            }
        }
        if self.phase == Phase::BadRest && now_ms.wrapping_sub(self.phase_ms) >= self.t.retry_ms {
            self.start_baseline(now_ms);
        }
        if self.phase == Phase::Baseline {
            self.base.add(s);
            if now_ms.wrapping_sub(self.phase_ms) >= self.t.baseline_ms {
                self.finish_baseline(now_ms);
            }
        }
        if matches!(self.phase, Phase::Learning | Phase::Ready) {
            self.follow(s);
        }
        if self.shown {
            depth_colour(self.depth).scale(self.t.brightness)
        } else {
            Rgb::BLACK
        }
    }

    const fn start_baseline(&mut self, now_ms: u32) {
        self.phase = Phase::Baseline;
        self.phase_ms = now_ms;
        self.base = Baseline::new();
    }

    const fn finish_baseline(&mut self, now_ms: u32) {
        self.phase_ms = now_ms;
        self.shown = true;
        let rest = self.base.level();
        self.noise = self.base.noise();
        self.travel = Travel::new(rest, self.t.min_span);
        self.depth = 0;
        self.down = false;
        let limits = RestLimits::off_the_rails(self.t.rail_margin, self.t.max_rest_noise);
        self.phase = if limits.credible(rest, self.noise) {
            Phase::Learning
        } else {
            Phase::BadRest
        };
    }

    fn follow(&mut self, s: u16) {
        self.travel.feed(s);
        if !self.learned() {
            self.depth = 0;
            return;
        }
        self.phase = Phase::Ready;
        // Position along the learned direction: 0 at rest, `travel` at the bottom; the other way counts as rest.
        let along = self.travel.along(s);
        let travel = u32::from(self.travel());
        self.depth = self.travel.depth(s);
        // Compared on the counts, not the rounded depth: down at `press_percent` of the travel, up below `release_percent`.
        if self.down {
            self.down = along * 100 >= u32::from(self.t.release_percent) * travel;
        } else {
            self.down = along * 100 >= u32::from(self.t.press_percent) * travel;
        }
    }
}

/// Full-scale colour of a depth in thousandths: red at 0, yellow at half, green at [`DEPTH_FULL`] or more. One channel
/// is always at 255, so the LED is never dark.
pub fn depth_colour(depth: u16) -> Rgb {
    let t = (u32::from(depth) * 510 / u32::from(DEPTH_FULL)).min(510);
    if t <= 255 {
        Rgb::new(255, t as u8, 0)
    } else {
        Rgb::new((510 - t) as u8, 255, 0)
    }
}

/// The encoding of every frame: the one whose times are all inside the SK6812 datasheet. The original
/// (`Symbols::LONG_ONE`, T1H 889 ns) left the first board's LED dark.
pub const DEPTH_SYMBOLS: Symbols = Symbols::IN_SPEC;
/// A depth at or past this (thousandths of the learned travel, 6 %) shows the depth gradient at once.
pub const GRADIENT_ENTER: u16 = 60;
/// Below this depth (4 %) the key is at rest; at rest for [`AMBIENT_RETURN_MS`] without a break brings the wave back.
pub const REST_BELOW: u16 = 40;
/// How long the key must stay at rest after a press before its LED goes back to the wave ...
pub const AMBIENT_RETURN_MS: u32 = 1000;
/// ... over this long (a crossfade from its last depth colour).
pub const AMBIENT_FADE_MS: u32 = 300;
/// How often the image sends a frame (the wave moves; 50 frames a second).
pub const FRAME_MS: u32 = 20;
const _: () = assert!(REST_BELOW < GRADIENT_ENTER && GRADIENT_ENTER < DEPTH_FULL);

/// What one key's LED shows: the wave at rest, its depth while pressed.
///
/// `ambient` (the wave) while the key rests, the blue -> red [`depth_gradient`] from [`GRADIENT_ENTER`] on, and back
/// to `ambient` once the depth has stayed below [`REST_BELOW`] for [`AMBIENT_RETURN_MS`], fading over
/// [`AMBIENT_FADE_MS`].
#[derive(Clone, Copy, Debug)]
pub struct LedShow {
    brightness: u8,
    /// Showing the depth (pressed, or not yet at rest for `AMBIENT_RETURN_MS`).
    deep: bool,
    /// Start of the current unbroken rest while `deep`.
    rest_since: Option<u32>,
    /// Left the depth view at this time, from this colour: fading into the wave.
    fade: Option<(u32, Rgb)>,
    /// The last depth colour shown.
    last: Rgb,
}

impl LedShow {
    pub const fn new(t: &Tuning) -> Self {
        Self {
            brightness: t.brightness,
            deep: false,
            rest_since: None,
            fade: None,
            last: Rgb::BLACK,
        }
    }

    /// The depth gradient is showing.
    pub const fn deep(&self) -> bool {
        self.deep
    }

    /// One call per frame: `depth` the key's depth (thousandths), `now_ms` the clock, `ambient` what the LED shows at
    /// rest now (final drive values). Returns the LED's colour.
    pub fn update(&mut self, depth: u16, now_ms: u32, ambient: Rgb) -> Rgb {
        if depth >= GRADIENT_ENTER {
            self.deep = true;
            self.rest_since = None;
            self.fade = None;
        } else if self.deep {
            if depth < REST_BELOW {
                let since = *self.rest_since.get_or_insert(now_ms);
                if now_ms.wrapping_sub(since) >= AMBIENT_RETURN_MS {
                    self.deep = false;
                    self.rest_since = None;
                    self.fade = Some((now_ms, self.last));
                }
            } else {
                self.rest_since = None;
            }
        }
        if self.deep {
            self.last = depth_gradient(depth).scale(self.brightness);
            return self.last;
        }
        if let Some((at, from)) = self.fade {
            let e = now_ms.wrapping_sub(at);
            if e < AMBIENT_FADE_MS {
                return from.mix(ambient, (e * 255 / AMBIENT_FADE_MS) as u8);
            }
            self.fade = None;
        }
        ambient
    }
}

/// The frame for the whole chain (`LED_COUNT` LEDs, chain order).
///
/// Every LED the wave at [`Tuning::ambient`] through the gamma table, each key's own LED its [`LedShow`], then the
/// current cap ([`Tuning::cap_ma`]). An LED whose key is not fitted just shows the wave.
#[derive(Clone, Copy, Debug)]
pub struct ChainShow {
    leds: [LedShow; NUM_LEDS],
    ambient: u8,
    cap_ma: u32,
}

impl ChainShow {
    pub const fn new(t: &Tuning) -> Self {
        Self {
            leds: [LedShow::new(t); NUM_LEDS],
            ambient: t.ambient,
            cap_ma: t.cap_ma,
        }
    }

    /// LED `led`'s [`LedShow`].
    pub const fn led(&self, led: usize) -> &LedShow {
        &self.leds[led]
    }

    /// The wave on LED `led` at `now_ms`, final drive values (level [`Tuning::ambient`], gamma 2.2; never black).
    pub const fn ambient(&self, led: usize, now_ms: u32) -> Rgb {
        let c = steno_leds::fx::wave(LED_POS[led], now_ms).scale(self.ambient);
        Rgb::new(
            steno_leds::gamma::correct(c.r),
            steno_leds::gamma::correct(c.g),
            steno_leds::gamma::correct(c.b),
        )
    }

    /// Fills `out` (chain order; past `LED_COUNT` black) for `now_ms` from each LED's key depth (thousandths, chain
    /// order, 0 for a key that is not fitted). Returns the estimated current after the cap, mA.
    pub fn frame(&mut self, depth: &[u16; NUM_LEDS], now_ms: u32, out: &mut Frame) -> u32 {
        for i in 0..NUM_LEDS {
            out.0[i] = if i < LED_COUNT {
                let a = self.ambient(i, now_ms);
                self.leds[i].update(depth[i], now_ms, a)
            } else {
                Rgb::BLACK
            };
        }
        steno_leds::power::limit(out, self.cap_ma);
        steno_leds::power::frame_ma(out)
    }
}

/// Full-scale colour of a pressed depth in thousandths.
///
/// Blue at [`GRADIENT_ENTER`] or less, magenta halfway to the bottom, red at [`DEPTH_FULL`] or more. Red only rises
/// and blue only falls with depth; one channel is always at 255, the same level as [`depth_colour`].
pub fn depth_gradient(depth: u16) -> Rgb {
    let past = u32::from(depth.saturating_sub(GRADIENT_ENTER));
    let span = u32::from(DEPTH_FULL - GRADIENT_ENTER);
    let t = (past * 510 / span).min(510);
    if t <= 255 {
        Rgb::new(t as u8, 0, 255)
    } else {
        Rgb::new(255, 0, (510 - t) as u8)
    }
}

/// Decides when the LED supply (`LED_EN`) is on.
///
/// On only while the LED has something to show, and not while `LED_FAULT` has been low for [`Tuning::fault_ms`]
/// (it then stays off for [`Tuning::fault_retry_ms`] and is tried again).
#[derive(Clone, Copy, Debug)]
pub struct SupplyGuard {
    fault_ms: u32,
    retry_ms: u32,
    fault_since: Option<u32>,
    off_until: Option<u32>,
}

impl SupplyGuard {
    pub const fn new(t: &Tuning) -> Self {
        Self {
            fault_ms: t.fault_ms,
            retry_ms: t.fault_retry_ms,
            fault_since: None,
            off_until: None,
        }
    }

    /// The supply should be on now. `fault_low` is the level of `LED_FAULT` (low = the load switch reports a fault).
    pub fn update(&mut self, want: bool, fault_low: bool, now_ms: u32) -> bool {
        if !want {
            self.fault_since = None;
            return false;
        }
        if let Some(until) = self.off_until {
            if (until.wrapping_sub(now_ms) as i32) > 0 {
                return false;
            }
            self.off_until = None;
        }
        if fault_low {
            let since = *self.fault_since.get_or_insert(now_ms);
            if now_ms.wrapping_sub(since) >= self.fault_ms {
                self.fault_since = None;
                self.off_until = Some(now_ms.wrapping_add(self.retry_ms));
                return false;
            }
        } else {
            self.fault_since = None;
        }
        true
    }

    /// The supply is off because of a fault, waiting to try again.
    pub const fn tripped(&self) -> bool {
        self.off_until.is_some()
    }
}

/// Longest line [`format_line`] writes.
pub const LINE_MAX: usize = 40;

/// The fields of one UART line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub raw: u16,
    pub rest: u16,
    pub bottom: u16,
    /// Depth, thousandths ([`Poc::depth`]); printed as a whole percentage.
    pub depth: u16,
    pub down: bool,
    pub letter: u8,
}

impl Line {
    /// The machine's state with the sample `raw` and a phase letter (the image prints `F` for a tripped supply).
    pub const fn of(p: &Poc, raw: u16, letter: u8) -> Self {
        Self {
            raw,
            rest: p.rest(),
            bottom: p.bottom(),
            depth: p.depth(),
            down: p.key_down(),
            letter,
        }
    }
}

/// `"<raw> <rest> <bottom> <depth>% <down|up> <letter>\r\n"`, for example `1730 2048 1650 81% up R`. Returns the
/// length.
pub fn format_line(l: &Line, out: &mut [u8; LINE_MAX]) -> usize {
    let mut n = 0;
    for v in [l.raw, l.rest, l.bottom] {
        n = put_u32(out, n, u32::from(v));
        out[n] = b' ';
        n += 1;
    }
    n = put_u32(out, n, u32::from(l.depth / 10));
    out[n] = b'%';
    out[n + 1] = b' ';
    n += 2;
    let key: &[u8] = if l.down { b"down" } else { b"up" };
    out[n..n + key.len()].copy_from_slice(key);
    n += key.len();
    out[n] = b' ';
    out[n + 1] = l.letter;
    out[n + 2] = b'\r';
    out[n + 3] = b'\n';
    n + 4
}

const fn put_u32(out: &mut [u8; LINE_MAX], mut at: usize, v: u32) -> usize {
    let mut digits = [0u8; 10];
    let mut len = 0;
    let mut v = v;
    loop {
        digits[len] = b'0' + (v % 10) as u8;
        len += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    while len > 0 {
        len -= 1;
        out[at] = digits[len];
        at += 1;
    }
    at
}

/// How one LED data bit is sent as SPI bits (MSB first, at 3.375 MHz one SPI bit is 296.3 ns).
///
/// The SK6812 datasheet gives T0H 300 ns, T1H 600 ns, T0L 900 ns, T1L 600 ns, each +-150 ns, and a reset of 80 us
/// or more low. On the first board the LED stayed dark with [`Symbols::LONG_ONE`] (T1H 889 ns, over the 750 ns limit)
/// although the chip sent correct frames: the power-up test tries all three so the one that works shows its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Symbols {
    /// SPI bits per LED bit.
    pub bits: u8,
    /// The pattern for a 0, right-aligned in `bits`.
    pub zero: u8,
    /// The pattern for a 1, right-aligned in `bits`.
    pub one: u8,
}

impl Symbols {
    /// T0H 296, T0L 1185, T1H 889, T1L 593 ns (period 1481): the encoding of `steno_leds::encode`.
    pub const LONG_ONE: Self = Self {
        bits: 5,
        zero: 0b1_0000,
        one: 0b1_1100,
    };
    /// T0H 296, T0L 889, T1H 593, T1L 593 ns (period 1185): every time within the datasheet's +-150 ns.
    pub const IN_SPEC: Self = Self {
        bits: 4,
        zero: 0b1000,
        one: 0b1100,
    };
    /// T0H 296, T0L 1185, T1H 593, T1L 889 ns: in-spec high times on the original 1481 ns period.
    pub const SHORT_ONE: Self = Self {
        bits: 5,
        zero: 0b1_0000,
        one: 0b1_1000,
    };
    /// All three, in the order of the power-up test (shown red, green, blue).
    pub const ALL: [Self; 3] = [Self::LONG_ONE, Self::IN_SPEC, Self::SHORT_ONE];

    /// Bytes one pixel takes (24 LED bits, padded with low bits to a whole byte).
    pub const fn pixel_bytes(self) -> usize {
        (24 * self.bits as usize).div_ceil(8)
    }
}

/// Bytes of the longest pixel encoding.
pub const PIXEL_MAX: usize = 15;

/// `pixels` one after the other with `s` into the start of `out`; returns the bytes written.
///
/// Every encoding is a whole number of bytes per pixel, so they join with no gap. The rest of `out` is not touched;
/// `out` must hold them.
pub fn encode_frame(pixels: &[Rgb], s: Symbols, out: &mut [u8]) -> usize {
    let n = s.pixel_bytes();
    let mut px = [0u8; PIXEL_MAX];
    for (i, &c) in pixels.iter().enumerate() {
        encode_pixel(c, s, &mut px);
        out[i * n..(i + 1) * n].copy_from_slice(&px[..n]);
    }
    pixels.len() * n
}
const _: () = {
    let mut i = 0;
    while i < Symbols::ALL.len() {
        assert!(
            (24 * Symbols::ALL[i].bits as usize).is_multiple_of(8)
                && Symbols::ALL[i].pixel_bytes() <= PIXEL_MAX
        );
        i += 1;
    }
};

/// One pixel in the SK6812's order (green, red, blue; most significant bit first) with `s`. Returns the bytes
/// written; any padding bits at the end are low.
pub fn encode_pixel(rgb: Rgb, s: Symbols, out: &mut [u8; PIXEL_MAX]) -> usize {
    *out = [0; PIXEL_MAX];
    let mut bit = 0usize;
    for byte in [rgb.g, rgb.r, rgb.b] {
        for i in (0..8).rev() {
            let sym = if byte >> i & 1 == 1 { s.one } else { s.zero };
            for k in (0..s.bits).rev() {
                if sym >> k & 1 == 1 {
                    out[bit / 8] |= 0x80 >> (bit % 8);
                }
                bit += 1;
            }
        }
    }
    s.pixel_bytes()
}

/// Bench guess: after the settle samples, a key's rest is the mean of this many 1 ms samples.
pub const KEY_REST_SAMPLES: u16 = 64;
/// Bench guess: samples ignored at start before the rest is measured (ADC, sensor rail and filter settle).
pub const KEY_SETTLE_SAMPLES: u16 = 50;
/// Bench guess: a key is fitted when its rest reads at least this. First board: a fitted SC4702 rests at about
/// 1400-1750 counts, an empty socket floats about 430-1100, a GND-tied input reads 0.
pub const FITTED_REST: u16 = 1300;
/// Bench guess: pressed when the reading is at least this far below rest (bottomed out reads about 300-400) ...
pub const PRESS_DROP: u16 = 500;
/// ... and released again once it is back within this much of rest (hysteresis).
pub const RELEASE_DROP: u16 = 250;
/// A press or release counts after this many consecutive samples that meet it.
pub const CONFIRM_SAMPLES: u8 = 2;
/// Bench guess: a fitted key's rest follows the reading only while it is within this band of rest and not pressed.
pub const REST_BAND: u16 = 60;
/// Rest filter of a fitted key: each in-band sample moves rest by 1/2^10 of the difference (about 1 s).
pub const REST_SHIFT_FITTED: u32 = 10;
/// Rest filter of a key not (yet) fitted: every sample moves rest by 1/2^6 of the difference (about 64 ms).
///
/// So a key held down at power-up, or a sensor that comes alive later, becomes fitted once it rests at
/// [`FITTED_REST`].
pub const REST_SHIFT_UNFITTED: u32 = 6;
const _: () =
    assert!(RELEASE_DROP < PRESS_DROP && REST_BAND < RELEASE_DROP && PRESS_DROP < FITTED_REST);

/// A change of a key's state from [`KeyDetect::update`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEdge {
    Press,
    Release,
}

/// Press detection of one key without calibration, for the every-key bench test.
///
/// The rest is measured at start ([`KEY_SETTLE_SAMPLES`], then the mean of [`KEY_REST_SAMPLES`]); a key is fitted if
/// its rest is at least [`FITTED_REST`] (empty sockets and GND-tied inputs read lower) and stays fitted. Only a fitted
/// key presses: at [`PRESS_DROP`] below rest, released within [`RELEASE_DROP`] of rest, each confirmed by
/// [`CONFIRM_SAMPLES`] samples in a row. One press is one [`KeyEdge::Press`], however long it is held.
#[derive(Clone, Copy, Debug)]
pub struct KeyDetect {
    samples: u16,
    sum: u32,
    /// Rest in 16.16 fixed point.
    rest_q: u32,
    /// The rest measured at start (kept, unlike `rest_q`, which an unfitted key tracks fast).
    start_rest: u16,
    fitted: bool,
    down: bool,
    run: u8,
}

impl Default for KeyDetect {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyDetect {
    pub const fn new() -> Self {
        Self {
            samples: 0,
            sum: 0,
            rest_q: 0,
            start_rest: 0,
            fitted: false,
            down: false,
            run: 0,
        }
    }

    /// The rest is measured (until then nothing is fitted).
    pub const fn ready(&self) -> bool {
        self.samples >= KEY_SETTLE_SAMPLES + KEY_REST_SAMPLES
    }

    /// The rest reading (0 until [`Self::ready`]).
    pub const fn rest(&self) -> u16 {
        (self.rest_q >> 16) as u16
    }

    pub const fn fitted(&self) -> bool {
        self.fitted
    }

    pub const fn down(&self) -> bool {
        self.down
    }

    /// How far `s` is below this key's rest, counts (0 above it, and before [`Self::ready`]): the fitted key's
    /// tracked rest, or for a key that is not fitted the rest it had at start (its tracked rest follows it down
    /// within about 64 ms, which would hide how far a floating copy moved).
    pub const fn drop(&self, s: u16) -> u16 {
        let rest = if self.fitted {
            self.rest()
        } else {
            self.start_rest
        };
        rest.saturating_sub(s)
    }

    /// Feeds one sample (the mean of a millisecond's scans); returns a press or release when one is confirmed.
    pub fn update(&mut self, raw: u16) -> Option<KeyEdge> {
        let s = raw.min(ADC_MAX);
        if !self.ready() {
            self.samples += 1;
            if self.samples > KEY_SETTLE_SAMPLES {
                self.sum += u32::from(s);
            }
            if self.ready() {
                self.rest_q = (self.sum / u32::from(KEY_REST_SAMPLES)) << 16;
                self.start_rest = self.rest();
                self.fitted = self.rest() >= FITTED_REST;
            }
            return None;
        }
        if !self.fitted {
            self.track(s, REST_SHIFT_UNFITTED);
            self.fitted = self.rest() >= FITTED_REST;
            return None;
        }
        let rest = self.rest();
        let met = if self.down {
            s >= rest.saturating_sub(RELEASE_DROP)
        } else {
            s <= rest.saturating_sub(PRESS_DROP)
        };
        if met {
            self.run += 1;
            if self.run >= CONFIRM_SAMPLES {
                self.run = 0;
                self.down = !self.down;
                return Some(if self.down {
                    KeyEdge::Press
                } else {
                    KeyEdge::Release
                });
            }
        } else {
            self.run = 0;
        }
        if !self.down && s.abs_diff(rest) <= REST_BAND {
            self.track(s, REST_SHIFT_FITTED);
        }
        None
    }

    const fn track(&mut self, s: u16, shift: u32) {
        let target = (s as i32) << 16;
        let rest = self.rest_q as i32;
        self.rest_q = (rest + ((target - rest) >> shift)) as u32;
    }
}

/// Bench guess: a press is a ghost when one of the key's predecessors ([`PREDECESSORS`]) has dropped at least as
/// far as the key, less this margin (noise).
pub const GHOST_BAND: u16 = 80;
/// Bench guess: a key that typed does not type again for this many samples (1 ms each), whatever its detector does.
pub const REPRESS_MS: u32 = 60;
/// Bench guess: a key's drop from rest to the bottom before it has gone deeper.
///
/// First board: rest about 1400-1750, bottomed out about 300-400. [`KeyBench::depth`] learns each key's own: the
/// deepest real drop seen.
pub const FULL_DROP_GUESS: u16 = 1000;

/// Per key, the scan slots whose charge an empty (floating) socket in the key's slot copies.
///
/// The conversion just before it on the same mux output (the previous select step: channel - 1; channel 0 follows channel 7 of the
/// previous scan) and the conversion just before it on the same ADC (the previous mux of the ADC's sequence in the
/// same step, or for the first mux of the sequence the last one of the previous step). As key indices; `None` for a
/// slot without a key (spare or GND-tied input), which counts as never moving.
///
/// Bench, first board (`docs/poc-one-key.md` 1a): an empty socket has no 22 nF cap, so the mux output and the ADC's
/// sample capacitor still hold the previous conversion's charge and the floating input reads a mix of the two: a
/// copy that drops when they drop.
pub const PREDECESSORS: [[Option<u8>; 2]; NUM_KEYS] = predecessors();

const fn predecessors() -> [[Option<u8>; 2]; NUM_KEYS] {
    use steno_common::keytable::{
        ADC_SEQ, ADC_SEQ_LEN, KEY_SLOTS, MUX_INPUTS, SCAN_MATRIX, seq_position,
    };
    let mut out = [[None; 2]; NUM_KEYS];
    let mut k = 0;
    while k < NUM_KEYS {
        let mux = KEY_SLOTS[k].mux as usize;
        let ch = KEY_SLOTS[k].channel as usize;
        let prev_ch = (ch + MUX_CHANNELS - 1) % MUX_CHANNELS;
        let adc = (MUX_INPUTS[mux].adc - 1) as usize;
        let pos = seq_position(mux);
        let (adc_mux, adc_ch) = if pos == 0 {
            (ADC_SEQ[adc][ADC_SEQ_LEN[adc] - 1] as usize, prev_ch)
        } else {
            (ADC_SEQ[adc][pos - 1] as usize, ch)
        };
        out[k] = [SCAN_MATRIX[mux][prev_ch], SCAN_MATRIX[adc_mux][adc_ch]];
        k += 1;
    }
    out
}

/// [`KeyBench::socket`]: the socket reads like an empty one (rest below [`FITTED_REST`]) or a press of it was a
/// ghost and it has made no real press since.
pub const SOCKET_FLOATING: u8 = 0;
/// [`KeyBench::socket`]: the key has made a real (typed) press.
pub const SOCKET_FITTED: u8 = 1;
/// [`KeyBench::socket`]: not decided yet (rest not measured, or it rests like a fitted key but has not been pressed).
pub const SOCKET_UNKNOWN: u8 = 2;

/// Every key's [`KeyDetect`] with ghost suppression and a re-press guard: what the bench test types.
///
/// A press is a **ghost** (not typed) when a predecessor slot's key ([`PREDECESSORS`]) has dropped from its rest at
/// least as far as the pressed key has, less [`GHOST_BAND`], in this sample or the one before (channel 0 copies
/// channel 7 of the previous scan, so it lags a fast release by one scan). A floating copy always drops less
/// than what it copies (it is a mix of its predecessors and its own float level), whichever key's press is detected
/// first, so the rule needs no ordering; chains of copies are caught link by link. A real key pressed alone is never
/// a ghost: its predecessors are at rest. A ghost is checked again every sample while it stays down and types once it
/// is past [`PRESS_DROP`] and has dropped more than [`GHOST_BAND`] farther than every predecessor (a copy never
/// does): so a real key pressed
/// together with its real predecessor still types if it ends up deeper. Known risk: one that stays no deeper than
/// its pressed predecessor is not typed (one key at a time on the bench). A typed key does not type again within
/// [`REPRESS_MS`].
#[derive(Clone, Copy, Debug)]
pub struct KeyBench {
    detect: [KeyDetect; NUM_KEYS],
    /// Sample number of each key's last typed press.
    typed_at: [Option<u32>; NUM_KEYS],
    /// Down, but suppressed as a ghost (so far).
    ghost_down: [bool; NUM_KEYS],
    /// What each key's presses so far say about its socket: [`SOCKET_UNKNOWN`], a ghost made it
    /// [`SOCKET_FLOATING`], a real press [`SOCKET_FITTED`].
    seen: [u8; NUM_KEYS],
    /// Every key's drop below its rest in the previous sample ([`KeyDetect::drop`]).
    last_drop: [u16; NUM_KEYS],
    /// Each key's deepest real drop so far (at least [`FULL_DROP_GUESS`]): its depth's full scale.
    deepest: [u16; NUM_KEYS],
    /// Each key's depth in the last sample, thousandths ([`Self::depth`]).
    depth: [u16; NUM_KEYS],
    now: u32,
    ghosts: u32,
}

impl Default for KeyBench {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyBench {
    pub const fn new() -> Self {
        Self {
            detect: [KeyDetect::new(); NUM_KEYS],
            typed_at: [None; NUM_KEYS],
            ghost_down: [false; NUM_KEYS],
            seen: [SOCKET_UNKNOWN; NUM_KEYS],
            last_drop: [0; NUM_KEYS],
            deepest: [FULL_DROP_GUESS; NUM_KEYS],
            depth: [0; NUM_KEYS],
            now: 0,
            ghosts: 0,
        }
    }

    pub const fn key(&self, k: usize) -> &KeyDetect {
        &self.detect[k]
    }

    /// What the readings say about key `k`'s socket so far: [`SOCKET_FITTED`] once it has made a real press,
    /// [`SOCKET_FLOATING`] while it rests below [`FITTED_REST`] or its last press was a ghost, [`SOCKET_UNKNOWN`]
    /// before that. Known gap: a real key whose only presses were with a pressed predecessor and no deeper reads
    /// floating.
    pub const fn socket(&self, k: usize) -> u8 {
        let d = &self.detect[k];
        if !d.ready() {
            SOCKET_UNKNOWN
        } else if !d.fitted() {
            SOCKET_FLOATING
        } else {
            self.seen[k]
        }
    }

    /// Presses suppressed as ghosts so far.
    pub const fn ghosts(&self) -> u32 {
        self.ghosts
    }

    /// Key `k`'s depth in the last sample, thousandths of its learned drop (the deepest real drop seen, at least
    /// [`FULL_DROP_GUESS`]): 0 for a key that is not fitted, and 0 while its drop is explained by a predecessor's (a
    /// floating copy, the same rule as the ghost presses), so only a real key's LED shows a depth.
    pub const fn depth(&self, k: usize) -> u16 {
        self.depth[k]
    }

    /// Feeds one sample of every key (by key index); calls `press` with the index of each key that should type, in
    /// key order.
    pub fn update(&mut self, s: &[u16; NUM_KEYS], mut press: impl FnMut(usize)) {
        self.now = self.now.wrapping_add(1);
        let mut drop = [0u16; NUM_KEYS];
        for ((d, det), &v) in drop.iter_mut().zip(&self.detect).zip(s) {
            *d = det.drop(v);
        }
        for k in 0..NUM_KEYS {
            let pressed = match self.detect[k].update(s[k]) {
                Some(KeyEdge::Press) => {
                    self.ghost_down[k] = self.ghost(k, &drop);
                    self.ghosts += u32::from(self.ghost_down[k]);
                    if self.ghost_down[k] {
                        self.seen[k] = SOCKET_FLOATING;
                    }
                    !self.ghost_down[k]
                }
                Some(KeyEdge::Release) => {
                    self.ghost_down[k] = false;
                    false
                }
                // a suppressed key that has gone clearly deeper than what it could copy is a real press after all
                None if self.ghost_down[k] && drop[k] >= PRESS_DROP && !self.ghost(k, &drop) => {
                    self.ghost_down[k] = false;
                    true
                }
                None => false,
            };
            if !pressed {
                continue;
            }
            self.seen[k] = SOCKET_FITTED;
            if let Some(t) = self.typed_at[k]
                && self.now.wrapping_sub(t) < REPRESS_MS
            {
                continue;
            }
            self.typed_at[k] = Some(self.now);
            press(k);
        }
        for k in 0..NUM_KEYS {
            self.depth[k] = if self.detect[k].fitted() && !self.ghost(k, &drop) {
                self.deepest[k] = self.deepest[k].max(drop[k]);
                (u32::from(drop[k]) * u32::from(DEPTH_FULL) / u32::from(self.deepest[k])) as u16
            } else {
                0
            };
        }
        self.last_drop = drop;
    }

    /// Key `k`'s drop is explained by a predecessor's drop (this sample or the previous one).
    fn ghost(&self, k: usize, drop: &[u16; NUM_KEYS]) -> bool {
        PREDECESSORS[k].iter().flatten().any(|&p| {
            let p = p as usize;
            drop[p].max(self.last_drop[p]).saturating_add(GHOST_BAND) >= drop[k]
        })
    }
}

/// The boot keyboard report (modifiers, reserved, six keys) that types `c`.
///
/// `A`-`Z` with left Shift, `a`-`z`, `0`-`9` and space; `None` for anything else (key names use nothing else).
pub const fn char_report(c: u8) -> Option<[u8; steno_common::hid::BOOT_REPORT_LEN]> {
    use steno_common::hid::key;
    /// Left Shift in the modifier byte.
    const SHIFT: u8 = 0x02;
    let (modifiers, usage) = match c {
        b'A'..=b'Z' => (SHIFT, key::A + (c - b'A')),
        b'a'..=b'z' => (0, key::A + (c - b'a')),
        b'1'..=b'9' => (0, key::N1 + (c - b'1')),
        b'0' => (0, key::N0),
        b' ' => (0, key::SPACE),
        _ => return None,
    };
    let mut r = [0u8; steno_common::hid::BOOT_REPORT_LEN];
    r[0] = modifiers;
    r[2] = usage;
    Some(r)
}

/// What a press of the key named `name` types: its name and a space.
pub fn typed(name: &str) -> impl Iterator<Item = u8> + '_ {
    name.bytes().chain(core::iter::once(b' '))
}
