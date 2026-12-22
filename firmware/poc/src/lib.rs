//! The one-key proof of concept (`docs/poc-one-key.md`): the logic of the temporary image that proves
//! sensor -> mux -> ADC -> LED -> level shifter on a single key (R1C1, LED1) with no calibration, and types `b` with it.
//!
//! Everything here is a pure function of the samples and the millisecond clock it is given, so it is tested on the
//! host. The image itself (`app/src/poc/main.rs`) only feeds it the ADC value of R1C1 once per millisecond, sends the
//! colour it returns to LED1 and the key state to the USB keyboard interface.
//!
//! - [`Poc`]: baseline (the rest reading), on-the-fly travel learning, depth, depth colour and the key state.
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

use steno_leds::color::Rgb;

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
    /// Largest value of any colour channel sent to the LED (of 255). 40 is 15.7 %, well under a quarter.
    pub brightness: u8,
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

/// Depth is reported in thousandths of the learned travel.
pub const DEPTH_FULL: u16 = 1000;

/// The state machine: a raw ADC sample and a millisecond tick in, an LED colour and the key state out.
#[derive(Clone, Copy, Debug)]
pub struct Poc {
    t: Tuning,
    phase: Phase,
    first_ms: Option<u32>,
    /// Start of the current phase: anchors the baseline window and the retry.
    phase_ms: u32,
    sum: u32,
    n: u32,
    lo: u16,
    hi: u16,
    rest: u16,
    noise: u16,
    /// Signed distance of the learned bottom from rest. Its magnitude only grows; its sign (the direction the key
    /// moves the reading) is free until the magnitude reaches `min_span`, then fixed.
    far: i32,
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
            sum: 0,
            n: 0,
            lo: ADC_MAX,
            hi: 0,
            rest: 0,
            noise: 0,
            far: 0,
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
        self.rest
    }

    /// Peak-to-peak noise of the baseline.
    pub const fn noise(&self) -> u16 {
        self.noise
    }

    /// The learned bottom reading: the farthest reading from rest seen (equal to rest before any travel).
    pub const fn bottom(&self) -> u16 {
        (self.rest as i32 + self.far) as u16
    }

    /// The learned travel, counts: |bottom - rest|. Only grows.
    pub const fn travel(&self) -> u16 {
        self.far.unsigned_abs() as u16
    }

    /// The travel has reached `min_span`: depth and key are live.
    pub const fn learned(&self) -> bool {
        self.travel() >= self.t.min_span
    }

    /// Depth of the last sample, 0..=[`DEPTH_FULL`] of the learned travel (0 until it is learned).
    pub const fn depth(&self) -> u16 {
        self.depth
    }

    /// The key (`b`) is down.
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
            self.sum += u32::from(s);
            self.n += 1;
            self.lo = self.lo.min(s);
            self.hi = self.hi.max(s);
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
        self.sum = 0;
        self.n = 0;
        self.lo = ADC_MAX;
        self.hi = 0;
    }

    fn finish_baseline(&mut self, now_ms: u32) {
        self.phase_ms = now_ms;
        self.shown = true;
        self.rest = ((self.sum + self.n / 2) / self.n.max(1)) as u16;
        self.noise = self.hi.saturating_sub(self.lo);
        self.far = 0;
        self.depth = 0;
        self.down = false;
        let railed = self.rest <= self.t.rail_margin || self.rest >= ADC_MAX - self.t.rail_margin;
        self.phase = if railed || self.noise > self.t.max_rest_noise {
            Phase::BadRest
        } else {
            Phase::Learning
        };
    }

    fn follow(&mut self, s: u16) {
        let dev = i32::from(s) - i32::from(self.rest);
        // The bottom: the farthest reading from rest. Either direction until the travel reaches `min_span`, then
        // only further the same way.
        let same_way = !self.learned() || (dev > 0) == (self.far > 0);
        if same_way && dev.unsigned_abs() > self.far.unsigned_abs() {
            self.far = dev;
        }
        if !self.learned() {
            self.depth = 0;
            return;
        }
        self.phase = Phase::Ready;
        // Position along the learned direction: 0 at rest, `travel` at the bottom; the other way counts as rest.
        let along = if self.far > 0 { dev } else { -dev }.max(0) as u32;
        let travel = u32::from(self.travel());
        self.depth = (along * u32::from(DEPTH_FULL) / travel).min(u32::from(DEPTH_FULL)) as u16;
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
