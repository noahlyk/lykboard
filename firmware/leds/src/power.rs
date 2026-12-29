//! Current estimate and the budget.
//!
//! Figures, OPSCO SK6812MINI-E datasheet Rev 02 (the "12 mA" version of a "5 / 12 mA current version" part; if the 5 mA
//! one is fitted the estimate is conservative): constant-current channels at **12 mA** per colour at full duty (section
//! 9, no tolerance given), PWM **1.2 kHz** typical, static consumption **IDD 1 mA** typical (section 10). The estimate
//! takes [`CHANNEL_UA`] = 13 mA (the nominal 12 plus 1 mA of headroom for the spread the datasheet does not state; its
//! switching test runs at IOUT 13 mA) and [`QUIESCENT_UA`] = 1 mA, 40 mA for a white LED, 76 mA for the 76 chips with
//! every channel off. Until 2026-12-28 it took 12 mA and 0.6 mA (a distributor listing), about 30 mA under the
//! datasheet at every frame: at the 120 mA cap the chain could draw about 150 mA, and the board reset while typing at
//! normal brightness (the brown-out guard tripped, `lykboard_board::pvd`). The estimate is linear in the 8-bit channel
//! value (the chip dims by PWM, so average current follows the value).
//!
//! The cap ([`MAX_TOTAL_MA`], 120 mA, the chips' quiescent current included) is what the LEDs may add to the rest of
//! the board without going over the charger's input limit. On the wireless board (rev C) everything runs from the
//! BQ24075's OUT ("SYS"), and its input is fixed at USB500 (EN2 EN1 = 0 1, R703): [`INPUT_LIMIT_MIN_MA`] at the low end
//! of the datasheet range. The rest of the board takes about [`BOARD_TYPICAL_MA`] (F723 at 216 MHz with the HS PHY, 76
//! Hall sensors, the brain; `docs/wireless.md` 3.1, estimated, not measured). Over the limit the charger lets OUT sag
//! and only a fitted cell can make up the difference; without one the 3.3 V rail follows it down and the MCU faults or
//! browns out. The old 250 mA cap put the board at about 550 mA: over the limit (2026-12-28, the board reset when the
//! brightness was raised). A frame whose estimate is over the cap is scaled down uniformly (colours keep their ratios).
//!
//! **Bursts.** The cap holds the average; the instant is another matter. Each chip switches its channels by a 1.2 kHz
//! PWM that turns every lit channel on at the start of its period, and the chips' oscillators drift against each
//! other, so now and then many periods start together: for that moment every lit channel draws its full 13 mA at once
//! (only the load switch's current limit stops it, [`SWITCH_LIMIT_MA`]). Whatever the LEDs take above their share of
//! the input limit then comes out of the few tens of microfarads on SYS and LED_5V ([`RESERVE_NF`]), and SYS sags.
//! [`Counts::burst_nc`] adds that charge up over one PWM period for the worst case (every period starting together),
//! and [`burst_factor`] scales a frame whose burst would sag SYS by more than [`SAG_MV`].

use crate::NUM_LEDS;
use crate::color::{Frame, Frame16, Rgb16};
use crate::dither;

/// Per colour channel at value 255, microamps: the datasheet's 12 mA plus 1 mA of headroom (see the module text).
pub const CHANNEL_UA: u32 = 13_000;
/// Per LED with every channel at 0, microamps: the datasheet's static consumption, IDD 1 mA typical.
pub const QUIESCENT_UA: u32 = 1_000;
/// The LED current cap, milliamps. The one place to change it; the settings may only lower it (a higher value from a
/// stored page, a host or a config file is clamped to this).
pub const MAX_TOTAL_MA: u32 = 120;
/// The charger's input current limit in USB500 mode, the low end of its range (TI SLUS810, BQ24075).
pub const INPUT_LIMIT_MIN_MA: u32 = 450;
/// The board without its LEDs, typical (`docs/wireless.md` 3.1: MCU 99, ADCs 5, sensors 53, brain 100, radio and
/// leakage; estimated, not measured), rounded up.
pub const BOARD_TYPICAL_MA: u32 = 300;
/// Margin left under the input limit with the LEDs at the cap.
pub const BUDGET_MARGIN_MA: u32 = 30;
const _: () = assert!(BOARD_TYPICAL_MA + MAX_TOTAL_MA + BUDGET_MARGIN_MA <= INPUT_LIMIT_MIN_MA);
/// The LEDs' share of the input limit at any instant (the rest of the board and the margin taken off), milliamps.
pub const SHARE_MA: u32 = INPUT_LIMIT_MIN_MA - BOARD_TYPICAL_MA - BUDGET_MARGIN_MA;
// the cap lights the keys at all: more than the dark chips take
const _: () = assert!(MAX_TOTAL_MA * 1000 > NUM_LEDS as u32 * QUIESCENT_UA);

/// Estimated current of one LED, microamps.
pub const fn led_ua(c: crate::color::Rgb) -> u32 {
    QUIESCENT_UA + (c.r as u32 + c.g as u32 + c.b as u32) * CHANNEL_UA / 255
}

/// Estimated total of a frame (final channel values), milliamps, rounded up.
pub fn frame_ma(f: &Frame) -> u32 {
    let ua: u32 = f.0.iter().map(|&c| led_ua(c)).sum();
    ua.div_ceil(1000)
}

/// Current with every LED off (the chips alone), milliamps.
pub const fn idle_ma() -> u32 {
    (NUM_LEDS as u32 * QUIESCENT_UA).div_ceil(1000)
}

/// Estimated current of LEDs `first..last`, microamps.
pub fn range_ua(f: &Frame, first: usize, last: usize) -> u32 {
    f.0[first.min(NUM_LEDS)..last.min(NUM_LEDS)]
        .iter()
        .map(|&c| led_ua(c))
        .sum()
}

/// [`factor`] for "no scaling": the factor is in 1/65536, fine enough that a frame far over the cap still lands
/// close under it.
pub const FULL: u32 = 1 << 16;

/// The scale factor ([`FULL`] = none) that brings a frame of `total_ua` under `cap_ma` (never above [`MAX_TOTAL_MA`]).
/// If even all-off is over the cap nothing can help and the factor is 0.
pub fn factor(total_ua: u32, cap_ma: u32) -> u32 {
    let cap_ua = cap_ma.min(MAX_TOTAL_MA) * 1000;
    if total_ua <= cap_ua {
        return FULL;
    }
    let quiescent = NUM_LEDS as u32 * QUIESCENT_UA;
    // a partial frame (fewer LEDs than the chain) can be under the quiescent figure: nothing to drive then
    let drive = total_ua.saturating_sub(quiescent);
    let room = cap_ua.saturating_sub(quiescent);
    if drive == 0 {
        0
    } else {
        (u64::from(room) * u64::from(FULL) / u64::from(drive)) as u32
    }
}

/// Scales LEDs `first..last` by `k / FULL` (floor: the estimate only goes down); returns their new estimate.
pub fn scale_range(f: &mut Frame, first: usize, last: usize, k: u32) -> u32 {
    let mut ua = 0;
    for c in &mut f.0[first.min(NUM_LEDS)..last.min(NUM_LEDS)] {
        if k < FULL {
            c.r = (u32::from(c.r) * k / FULL) as u8;
            c.g = (u32::from(c.g) * k / FULL) as u8;
            c.b = (u32::from(c.b) * k / FULL) as u8;
        }
        ua += led_ua(*c);
    }
    ua
}

/// Scales `f` (final values) so the estimate is at most `cap_ma`. Returns the factor applied, [`FULL`] = unchanged.
pub fn limit(f: &mut Frame, cap_ma: u32) -> u32 {
    let k = factor(range_ua(f, 0, NUM_LEDS), cap_ma);
    scale_range(f, 0, NUM_LEDS, k);
    k
}

/// What a frame in 1/256 counts ([`Frame16`], or a slice of it) asks of the supply once dithered. Slices add up
/// ([`Load::add`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Load {
    pub leds: u32,
    /// Sum of every channel, 1/256 counts: the average current over the dither's frames.
    pub units: u32,
    /// Sum of every channel's largest dithered count ([`dither::peak`]): the current of the brightest frame the
    /// dither can send.
    pub peak: u32,
    /// Channels that are lit.
    pub lit: u32,
    /// Channels the dither moves between two counts.
    pub fractional: u32,
}

impl Load {
    pub const fn add(self, o: Self) -> Self {
        Self {
            leds: self.leds + o.leds,
            units: self.units + o.units,
            peak: self.peak + o.peak,
            lit: self.lit + o.lit,
            fractional: self.fractional + o.fractional,
        }
    }

    /// The brightest dithered frame, microamps (rounded up).
    pub const fn peak_ua(&self) -> u32 {
        self.leds * QUIESCENT_UA + (self.peak * CHANNEL_UA).div_ceil(255)
    }

    /// The average over the dither's frames, microamps (rounded up).
    pub const fn average_ua(&self) -> u32 {
        self.leds * QUIESCENT_UA + drive_ua(self.units)
    }
}

/// The drive current of `units` (1/256 counts), microamps, rounded up.
pub const fn drive_ua(units: u32) -> u32 {
    (units as u64 * CHANNEL_UA as u64).div_ceil(255 * 256) as u32
}

/// The drive current of channels that add up to `units` (1/256 counts), `lit` of them lit, in the brightest
/// dithered frame at most: the average plus a count per lit channel (what [`factor16`] allows for), microamps.
pub const fn drive_upper_ua(units: u32, lit: u32) -> u32 {
    drive_ua(units) + (lit * CHANNEL_UA).div_ceil(255)
}

/// What a look on the chain asks of the supply, for the LED knob's top and the meter's room: LEDs, the sum of their
/// channels as drawn (1/256 counts), the lit channels, and the sum of their colours' linear light at full brightness
/// (`gamma::LINEAR`, 1/2^24 each), which the drive follows at any brightness.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LookLoad {
    pub leds: u32,
    pub units: u32,
    pub lit: u32,
    pub linear: u64,
}

impl LookLoad {
    /// One LED of the look as drawn.
    pub const fn add(&mut self, c: Rgb16) {
        self.leds += 1;
        self.units += c.r as u32 + c.g as u32 + c.b as u32;
        self.lit += (c.r != 0) as u32 + (c.g != 0) as u32 + (c.b != 0) as u32;
    }

    /// The colour it was drawn from (before the brightness): what it takes at any brightness.
    pub const fn add_colour(&mut self, c: crate::color::Rgb) {
        let l = &crate::gamma::LINEAR;
        self.linear += l[c.r as usize] as u64 + l[c.g as usize] as u64 + l[c.b as usize] as u64;
    }

    /// The chips' quiescent current plus [`drive_upper_ua`], microamps: at least what its brightest dithered frame
    /// takes.
    pub const fn upper_ua(&self) -> u32 {
        self.leds * QUIESCENT_UA + drive_upper_ua(self.units, self.lit)
    }
}

/// The brightness level (1/256 steps, at most 255 * 256) at which a look reaches `cap_ma` (its brightest dithered
/// frame): the chips' quiescent current, a count per lit channel, and the drive, which follows the level's linear light
/// (`gamma::linear_of_level`) times the look's [`LookLoad::linear`]. It does not depend on the level the look was
/// drawn at. `None`: nothing lit, so no level reaches the cap.
pub fn top_level(look: LookLoad, cap_ma: u32) -> Option<u16> {
    if look.linear == 0 {
        return None;
    }
    let cap_ua = cap_ma.min(MAX_TOTAL_MA) * 1000;
    let margin = (look.lit * CHANNEL_UA).div_ceil(255);
    let room = u128::from(cap_ua.saturating_sub(look.leds * QUIESCENT_UA + margin));
    // drive(L) = linear * lin(L) / 2^48 * CHANNEL_UA (each channel's light in 1/2^24, the level's too)
    let want = (room << 48) / (u128::from(look.linear) * u128::from(CHANNEL_UA));
    if want >= u128::from(crate::gamma::LINEAR_ONE) {
        return Some(255 * 256);
    }
    let want = want as u32;
    // the highest level whose light is at most `want` (the light only grows with the level)
    let (mut lo, mut hi) = (0u32, 255 * 256);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if crate::gamma::linear_of_level(mid as u16) <= want {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Some(lo as u16)
}

/// The load of LEDs `first..last`.
pub fn range_load(f: &Frame16, first: usize, last: usize) -> Load {
    let mut l = Load::default();
    for c in &f.0[first.min(NUM_LEDS)..last.min(NUM_LEDS)] {
        l.leds += 1;
        for v in c.channels() {
            l.units += u32::from(v);
            l.peak += u32::from(dither::peak(v));
            l.lit += u32::from(v != 0);
            l.fractional += u32::from(dither::fractional(v));
        }
    }
    l
}

/// The scale factor ([`FULL`] = none) that keeps **every** dithered frame of a frame with `load` under `cap_ma`
/// (never above [`MAX_TOTAL_MA`]), not only their average.
///
/// A dithered channel shows its value rounded up at most ([`dither::peak`]), so a frame can ask up to one count
/// more per lit channel than its average. Under the cap already (counting that): no scaling. Over it: the factor
/// brings the average under the cap less one count per lit channel, so after the scaling (which rounds down, and
/// lights no channel that was dark) even the brightest dithered frame is under the cap. If even all-off is over the
/// cap the factor is 0.
pub fn factor16(load: Load, cap_ma: u32) -> u32 {
    let cap_ua = cap_ma.min(MAX_TOTAL_MA) * 1000;
    if load.peak_ua() <= cap_ua {
        return FULL;
    }
    let margin = (load.lit * CHANNEL_UA).div_ceil(255);
    let room = cap_ua.saturating_sub(load.leds * QUIESCENT_UA + margin);
    let drive = drive_ua(load.units);
    if drive == 0 {
        0
    } else {
        (u64::from(room) * u64::from(FULL) / u64::from(drive)).min(u64::from(FULL)) as u32
    }
}

/// Scales LEDs `first..last` by `k / FULL` (rounded down); returns their load after.
pub fn scale16_range(f: &mut Frame16, first: usize, last: usize, k: u32) -> Load {
    let (first, last) = (first.min(NUM_LEDS), last.min(NUM_LEDS));
    if k < FULL {
        let s = |v: u16| (u64::from(v) * u64::from(k) / u64::from(FULL)) as u16;
        for c in &mut f.0[first..last] {
            *c = Rgb16::new(s(c.r), s(c.g), s(c.b));
        }
    }
    range_load(f, first, last)
}

/// Scales `f` so that every dithered frame of it is at most `cap_ma`. Returns the factor applied, [`FULL`] =
/// unchanged.
pub fn limit16(f: &mut Frame16, cap_ma: u32) -> u32 {
    let k = factor16(range_load(f, 0, NUM_LEDS), cap_ma);
    scale16_range(f, 0, NUM_LEDS, k);
    k
}

/// The factors of a frame with a base under its effects.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Split {
    /// Of the base (the resting look).
    pub base: u32,
    /// Of what the effects put over it.
    pub effect: u32,
}

impl Split {
    pub const NONE: Self = Self {
        base: FULL,
        effect: FULL,
    };
}

/// What the effects cannot take from the resting look: it keeps this part (one in so many) of the light it would get
/// with no effect over it. A quarter of the light is about half as bright to the eye: the board dips while keys are
/// pressed, and never blinks dark as one types.
pub const BASE_KEEPS: u32 = 4;

/// [`factor16`] that favours the effects: `load` is the whole frame, `base` the part of it that is the resting look
/// (never more in any channel). Over the cap, the base is scaled first, down to one [`BASE_KEEPS`]th of what it would
/// get alone; only when the effects do not fit over that are they scaled. Every dithered frame stays under the cap, as
/// with [`factor16`].
pub fn split16(load: Load, base: Load, cap_ma: u32) -> Split {
    let cap_ua = cap_ma.min(MAX_TOTAL_MA) * 1000;
    if load.peak_ua() <= cap_ua {
        return Split::NONE;
    }
    let margin = (load.lit * CHANNEL_UA).div_ceil(255);
    let room = cap_ua.saturating_sub(load.leds * QUIESCENT_UA + margin);
    let under = drive_ua(base.units);
    let over = drive_ua(load.units.saturating_sub(base.units));
    let part = |room: u32, drive: u32| {
        if drive == 0 {
            FULL
        } else {
            (u64::from(room) * u64::from(FULL) / u64::from(drive)).min(u64::from(FULL)) as u32
        }
    };
    let keep = part(room, under) / BASE_KEEPS;
    let kept = (u64::from(under) * u64::from(keep)).div_ceil(u64::from(FULL)) as u32;
    if over <= room.saturating_sub(kept) {
        Split {
            base: part(room - over, under),
            effect: FULL,
        }
    } else {
        Split {
            base: keep,
            effect: part(room.saturating_sub(kept), over),
        }
    }
}

/// Scales LEDs `first..last`: what `base` has of each channel by `k.base`, the rest by `k.effect` (each rounded down).
pub fn scale_split(f: &mut Frame16, base: &Frame16, first: usize, last: usize, k: Split) {
    if k == Split::NONE {
        return;
    }
    let s = |v: u16, b: u16| {
        let b = b.min(v);
        let part = |v: u16, k: u32| (u64::from(v) * u64::from(k) / u64::from(FULL)) as u16;
        part(b, k.base) + part(v - b, k.effect)
    };
    for i in first.min(NUM_LEDS)..last.min(NUM_LEDS) {
        let (c, b) = (f.0[i], base.0[i]);
        f.0[i] = Rgb16::new(s(c.r, b.r), s(c.g, b.g), s(c.b, b.b));
    }
}

/// The chip's PWM frequency, hertz (datasheet section 10, typical).
pub const PWM_HZ: u32 = 1200;
/// One of the PWM's 256 steps, nanoseconds (3255).
pub const PWM_STEP_NS: u32 = 1_000_000_000 / PWM_HZ / 256;
/// The most the LED branch can take from SYS at any instant: the load switch's current limit at the top of its range
/// (TPS2553 with R500 = 75 k: 314 / 352 / 397 mA, `docs/leds.md` 5).
pub const SWITCH_LIMIT_MA: u32 = 397;
/// Capacitance that carries SYS and LED_5V through a burst (one node through the switch's 85 mOhm), what is left of it
/// at 5 V DC bias: C501 47 uF (about 25-30 uF left), C701 10 uF, C301 4.7 uF, C420 1 uF and the LEDs' 76 x 100 nF.
/// Assumed 35 uF (no capacitor curve checked, not measured), nanofarads.
pub const RESERVE_NF: u32 = 35_000;
/// How far SYS may sag in one PWM period while the LEDs take more than their share: from about 4.8 V to 4.0 V, still
/// above what the 3.3 V LDO needs (about 3.55 V) and the LEDs' 3.7 V minimum. Millivolts.
pub const SAG_MV: u32 = 800;
/// The charge the reservoir may give in one PWM period: [`RESERVE_NF`] x [`SAG_MV`], nanocoulombs (28 uC).
pub const BURST_NC: u32 = RESERVE_NF * SAG_MV / 1000;
/// What scaling a frame can add to its burst beyond the factor (each channel's count rounds up by about one step,
/// and the step grid adds one more): three PWM steps of the largest excess, nanocoulombs.
pub const BURST_SLACK_NC: u32 =
    ((3 * (SWITCH_LIMIT_MA - SHARE_MA) as u64 * 1000 * PWM_STEP_NS as u64).div_ceil(1_000_000))
        as u32;
const _: () = assert!(BURST_SLACK_NC < BURST_NC / 4);

/// The brightest count the dither can send on every channel of a frame, as a histogram: what a burst needs.
/// Slices add up ([`Self::add16`] per slice).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Counts {
    /// Channels per count.
    n: [u16; 256],
    leds: u32,
}

impl Default for Counts {
    fn default() -> Self {
        Self::new()
    }
}

impl Counts {
    pub const fn new() -> Self {
        Self {
            n: [0; 256],
            leds: 0,
        }
    }

    pub const fn clear(&mut self) {
        *self = Self::new();
    }

    /// LEDs `first..last` of a frame in 1/256 counts, at the count the dither shows at most ([`dither::peak`]).
    pub fn add16(&mut self, f: &Frame16, first: usize, last: usize) {
        for c in &f.0[first.min(NUM_LEDS)..last.min(NUM_LEDS)] {
            self.leds += 1;
            for v in c.channels() {
                self.n[usize::from(dither::peak(v))] += 1;
            }
        }
    }

    /// LEDs `first..last` of an 8-bit frame (as it goes out).
    pub fn add8(&mut self, f: &Frame, first: usize, last: usize) {
        for c in &f.0[first.min(NUM_LEDS)..last.min(NUM_LEDS)] {
            self.leds += 1;
            for v in [c.r, c.g, c.b] {
                self.n[usize::from(v)] += 1;
            }
        }
    }

    /// Channels that are lit (count above 0).
    pub fn lit(&self) -> u32 {
        self.n[1..].iter().map(|&n| u32::from(n)).sum()
    }

    /// The current at PWM step `s` of the worst case (every chip's period starting at the same instant) with `on`
    /// channels still on, microamps: the chips' quiescent draw plus the channels, at most the load switch's limit.
    const fn at(&self, on: u32) -> u32 {
        let i = self.leds * QUIESCENT_UA + on * CHANNEL_UA;
        if i > SWITCH_LIMIT_MA * 1000 {
            SWITCH_LIMIT_MA * 1000
        } else {
            i
        }
    }

    /// The charge the LEDs take above their share ([`SHARE_MA`]) in one PWM period when every chip's period starts at
    /// the same instant, nanocoulombs (rounded up): channel `c` with count `v` is on for steps `0..v`, so step `s`
    /// has every channel whose count is above `s` on.
    pub fn burst_nc(&self) -> u32 {
        let share = SHARE_MA * 1000;
        let mut on = self.lit();
        let mut fc = 0u64; // microamps x nanoseconds = femtocoulombs
        for s in 0..255 {
            let i = self.at(on);
            if i <= share {
                // the channels only go off from here on
                break;
            }
            fc += u64::from(i - share) * u64::from(PWM_STEP_NS);
            on -= u32::from(self.n[s + 1]);
        }
        fc.div_ceil(1_000_000) as u32
    }
}

/// The scale factor ([`FULL`] = none) that keeps the burst ([`Counts::burst_nc`]) of a frame under [`BURST_NC`],
/// from its counts before any scaling. Scaling every channel by `k` stretches the worst case's on-times by `k`, so
/// the burst shrinks with `k` too; [`BURST_SLACK_NC`] covers the rounding.
pub fn burst_factor(c: &Counts) -> u32 {
    burst_factor_nc(c.burst_nc())
}

/// [`burst_factor`] from the burst itself (nanocoulombs, before any scaling).
pub const fn burst_factor_nc(e: u32) -> u32 {
    if e <= BURST_NC {
        return FULL;
    }
    let room = BURST_NC - BURST_SLACK_NC;
    (room as u64 * FULL as u64 / e as u64) as u32
}
