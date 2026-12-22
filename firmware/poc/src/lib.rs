//! The one-key proof of concept (`docs/poc-one-key.md`): the logic of the temporary image that proves
//! sensor -> mux -> ADC -> LED -> level shifter on a single key (R1C1, LED1) with no calibration.
//!
//! Everything here is a pure function of the samples and the millisecond clock it is given, so it is tested on the
//! host. The image itself (`app/src/poc/main.rs`) only feeds it the ADC value of R1C1 once per millisecond and
//! sends the colour it returns to LED1.
//!
//! - [`Poc`]: baseline, motion, blink and depth colour.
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
/// **Proof-of-concept values, not decisions.** They are guesses made without a measurement: the SC4702's polarity,
/// swing and noise under a Jade magnet are unknown (`docs/bringup.md` "Sensor range and polarity"), which is why the
/// span follows what the key actually does (auto-range). Change them here and rebuild; nothing else names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tuning {
    /// Samples before this long after the first one are ignored (the ADC, the sensor rail and the 22 nF filter settle).
    pub startup_ms: u32,
    /// Hands-off window that gives the rest value and the noise.
    pub baseline_ms: u32,
    /// A rest value within this many counts of 0 or 4095 is a dead, unfitted or railed sensor, not a rest.
    pub rail_margin: u16,
    /// A baseline whose peak-to-peak noise is above this was not hands-off (or the input floats): measure again.
    pub max_rest_noise: u16,
    /// Motion starts when the deflection exceeds `noise_k` x the baseline peak-to-peak noise.
    pub noise_k: u16,
    /// ... but never below this many counts (a very quiet baseline must not make the key a hair trigger).
    pub min_threshold: u16,
    /// Hysteresis: the key counts as back at rest below this percentage of the start threshold.
    pub release_percent: u16,
    /// The deflection must stay under the release threshold this long before the blue blink returns.
    pub still_ms: u32,
    /// The colour span is at least this many counts (green is reached at this deflection or at the largest seen).
    pub min_span: u16,
    /// Idle blink: blue on for this long, then off for `blink_off_ms`.
    pub blink_on_ms: u32,
    pub blink_off_ms: u32,
    /// A bad baseline (railed, or not still) blinks white, this long on and this long off, and tries again after
    /// `retry_ms`.
    pub bad_blink_ms: u32,
    pub retry_ms: u32,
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
        noise_k: 4,
        min_threshold: 24,
        release_percent: 50,
        still_ms: 300,
        min_span: 300,
        blink_on_ms: 500,
        blink_off_ms: 500,
        bad_blink_ms: 100,
        retry_ms: 2000,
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
    /// The first `startup_ms`: samples ignored, LED off.
    Startup,
    /// Measuring rest and noise, LED off.
    Baseline,
    /// At rest: the blue blink.
    Idle,
    /// Deflected (pressed, moving or held): the depth colour.
    Active,
    /// The baseline was railed or not still: white blink, measures again after `retry_ms`.
    BadRest,
}

impl Phase {
    /// One letter for the UART line.
    pub const fn letter(self) -> u8 {
        match self {
            Self::Startup => b'S',
            Self::Baseline => b'C',
            Self::Idle => b'I',
            Self::Active => b'A',
            Self::BadRest => b'X',
        }
    }

    /// The LED has something to show (the supply is wanted).
    pub const fn lit(self) -> bool {
        matches!(self, Self::Idle | Self::Active | Self::BadRest)
    }
}

/// The state machine: a raw ADC sample and a millisecond tick in, an LED colour out ([`Rgb::BLACK`] is off).
#[derive(Clone, Copy, Debug)]
pub struct Poc {
    t: Tuning,
    phase: Phase,
    first_ms: Option<u32>,
    /// Start of the current phase: anchors the baseline window, the blink and the retry.
    phase_ms: u32,
    sum: u32,
    n: u32,
    lo: u16,
    hi: u16,
    rest: u16,
    noise: u16,
    threshold: u16,
    release: u16,
    /// Largest deflection since boot.
    seen: u16,
    quiet_since: Option<u32>,
    dev: i32,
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
            threshold: 0,
            release: 0,
            seen: 0,
            quiet_since: None,
            dev: 0,
        }
    }

    pub const fn phase(&self) -> Phase {
        self.phase
    }

    /// Rest value from the baseline (0 before it).
    pub const fn rest(&self) -> u16 {
        self.rest
    }

    /// Peak-to-peak noise of the baseline.
    pub const fn noise(&self) -> u16 {
        self.noise
    }

    /// Deflection that starts motion.
    pub const fn threshold(&self) -> u16 {
        self.threshold
    }

    /// Deflection below which the key counts as back at rest.
    pub const fn release_threshold(&self) -> u16 {
        self.release
    }

    /// The colour span now: the fixed minimum or the largest deflection seen, whichever is larger.
    pub const fn span(&self) -> u16 {
        if self.seen > self.t.min_span {
            self.seen
        } else {
            self.t.min_span
        }
    }

    /// Signed deflection of the last sample from rest (0 outside `Idle` and `Active`).
    pub const fn deviation(&self) -> i32 {
        self.dev
    }

    /// Feeds one sample (clamped to the ADC range) taken at `now_ms`; returns the LED colour, final brightness.
    pub fn update(&mut self, raw: u16, now_ms: u32) -> Rgb {
        let s = raw.min(ADC_MAX);
        if self.phase == Phase::Startup {
            let first = *self.first_ms.get_or_insert(now_ms);
            if now_ms.wrapping_sub(first) < self.t.startup_ms {
                return Rgb::BLACK;
            }
            self.start_baseline(now_ms);
        }
        if self.phase == Phase::BadRest && now_ms.wrapping_sub(self.phase_ms) >= self.t.retry_ms {
            self.start_baseline(now_ms);
        }
        if self.phase == Phase::Baseline {
            self.sum += u32::from(s);
            self.n += 1;
            self.lo = self.lo.min(s);
            self.hi = self.hi.max(s);
            if now_ms.wrapping_sub(self.phase_ms) < self.t.baseline_ms {
                return Rgb::BLACK;
            }
            self.finish_baseline(now_ms);
        }
        match self.phase {
            Phase::BadRest => {
                let period = (2 * self.t.bad_blink_ms).max(1);
                if now_ms.wrapping_sub(self.phase_ms) % period < self.t.bad_blink_ms {
                    Rgb::WHITE.scale(self.t.brightness)
                } else {
                    Rgb::BLACK
                }
            }
            Phase::Idle | Phase::Active => self.follow(s, now_ms),
            Phase::Startup | Phase::Baseline => Rgb::BLACK,
        }
    }

    const fn start_baseline(&mut self, now_ms: u32) {
        self.phase = Phase::Baseline;
        self.phase_ms = now_ms;
        self.sum = 0;
        self.n = 0;
        self.lo = ADC_MAX;
        self.hi = 0;
        self.dev = 0;
    }

    fn finish_baseline(&mut self, now_ms: u32) {
        self.phase_ms = now_ms;
        self.rest = ((self.sum + self.n / 2) / self.n.max(1)) as u16;
        self.noise = self.hi.saturating_sub(self.lo);
        let railed = self.rest <= self.t.rail_margin || self.rest >= ADC_MAX - self.t.rail_margin;
        if railed || self.noise > self.t.max_rest_noise {
            self.phase = Phase::BadRest;
            return;
        }
        self.threshold = self
            .noise
            .saturating_mul(self.t.noise_k)
            .max(self.t.min_threshold);
        self.release = (u32::from(self.threshold) * u32::from(self.t.release_percent) / 100) as u16;
        self.seen = 0;
        self.quiet_since = None;
        self.phase = Phase::Idle;
    }

    fn follow(&mut self, s: u16, now_ms: u32) -> Rgb {
        self.dev = i32::from(s) - i32::from(self.rest);
        let dev = self.dev.unsigned_abs() as u16;
        self.seen = self.seen.max(dev);
        if self.phase == Phase::Idle {
            if dev > self.threshold {
                self.phase = Phase::Active;
                self.quiet_since = None;
            }
        } else if dev <= self.release {
            let since = *self.quiet_since.get_or_insert(now_ms);
            if now_ms.wrapping_sub(since) >= self.t.still_ms {
                self.phase = Phase::Idle;
                self.phase_ms = now_ms;
                self.quiet_since = None;
            }
        } else {
            self.quiet_since = None;
        }
        if self.phase == Phase::Active {
            depth_colour(dev, self.span()).scale(self.t.brightness)
        } else {
            let period = (self.t.blink_on_ms + self.t.blink_off_ms).max(1);
            if now_ms.wrapping_sub(self.phase_ms) % period < self.t.blink_on_ms {
                Rgb::new(0, 0, 255).scale(self.t.brightness)
            } else {
                Rgb::BLACK
            }
        }
    }
}

/// Full-scale colour of a deflection of `dev` counts in a `span`: red at 0, yellow at half, green at `span` or more.
pub fn depth_colour(dev: u16, span: u16) -> Rgb {
    let t = (u32::from(dev) * 510 / u32::from(span.max(1))).min(510);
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
pub const LINE_MAX: usize = 24;

/// `"<raw> <deviation> <phase letter>\r\n"`, for example `2048 -12 I`. Returns the length.
pub fn format_line(raw: u16, dev: i32, letter: u8, out: &mut [u8; LINE_MAX]) -> usize {
    let mut n = 0;
    n = put_u32(out, n, u32::from(raw));
    out[n] = b' ';
    n += 1;
    if dev < 0 {
        out[n] = b'-';
        n += 1;
    }
    n = put_u32(out, n, dev.unsigned_abs());
    out[n] = b' ';
    out[n + 1] = letter;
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
