//! The WASD fast path: the four movement keys of the gaming profile read once more just before the host asks, and
//! their report made there and then, in the scan timer's interrupt.
//!
//! The scan samples every key once a period and a pass of the scan task makes the report, at best the whole scan and
//! its pass later. Here the timer's chain, when its scan is done, reads W A S D again, **only their inputs, only their
//! select states** ([`Visit`]), decides the four keys on the spot ([`Fast::visit`]) and hands a changed report over.
//! With the scan steered to the host's frames (`sof`, `app/src/sof.rs`) that is a set time before the host's IN token.
//! Off unless switched on ([`flag`]), and only while everything it relies on holds ([`plan`], `early::Gate::own_output`,
//! the lock on the host's frames at high speed); anything else is the ordinary scan, as ever.
//!
//! # Who decides a key
//!
//! **While the fast path is armed it alone decides the four keys**, and the scan's pass takes its word. Nothing is
//! decided twice, so nothing can be sent and taken back:
//!
//! - rapid trigger's state of the four keys moves from the engine to [`Fast`] when it is armed (only while all four
//!   are up) and back when it is disarmed (at any time, a held key stays held);
//! - the pass runs the engine on a depth of the whole travel or none for them ([`feed`]), so the engine, the keymap,
//!   the learner and everything after them see the keys go down and up as the fast path said, a scan later;
//! - the keyboard report has two halves: the usages of the four keys, which are the fast path's, and all the rest,
//!   the pass's. Either side changes its half and [`Fast::compose`] makes the report of both, sent only when it is not
//!   the one sent last. The pass does that with interrupts masked, so a report never carries an old half.
//!
//! In analog and Rocket League modes the keys on the pad work the same way: the gamepad report is the fast path's
//! alone while it is armed (the engine's own stick runs on, unused, on the filtered depths).
//!
//! # What a reading does
//!
//! A still key costs **one compare**: after every step the range of readings in which nothing can happen is worked out
//! ([`Key::rewindow`]), and a reading inside it only goes into the filter. Outside it the key takes a step
//! (`KeyState::update_ahead`): the press at the actuation point is the newest reading's, on trial until the filter is
//! there too (a key that stops and rebounds right at the point is one press), a release needs the filtered
//! depth with it, or the reading alone well past the step. A step that would press or let go is made only when **a
//! second conversion of the same input agrees**: one bad conversion cannot type or drop a key. A key noisier than its
//! steps allow is read through the filter alone.
//!
//! Releases and presses inside the rapid trigger zone wait for the filter because a key rebounds: over the grid of
//! assumed rebounds (`common/tests/wasd.rs`) this doubles no key that the filter alone does not. It costs a release
//! about a period. [`flag::QUICK`] takes that back for releases (the newest reading alone, twice converted) at the
//! price of more doubled keys on such rebounds: for the board to say whether its keys rebound like that.
//!
//! With [`flag::RC`] the lag of the input's own RC filter (2.2 k x 22 nF, 48 us) is undone for the press of a moving
//! key (and its release, with `QUICK`): `x + (tau / W) * (x - x_before)`, delay removed. With [`flag::PREDICT`] a press
//! is judged by where the key will be [`PREDICT_US`] from now, at most [`PREDICT_CAP`] further: **that is
//! prediction**, a press reported before the key is at its point. Neither ever touches the filter or the points rapid
//! trigger measures from.

use crate::engine::Engine;
use crate::extras::{A, D, S, W, WasdKeys, WasdMode, WasdTarget};
use crate::frontend::{Frontend, Geometry, LEAD_SLOTS, Led};
use crate::gamepad::{GamepadReport, stick_from_axes, trigger};
use crate::hid::{NkroReport, key as hid_key};
use crate::keymap::{Action, Keyboard};
use crate::keymaps::{KeyMode, Keymap};
use crate::keytable::{KEY_SLOTS, MUX_INPUTS, NUM_KEYS};
use crate::rt::{KeyState, RtConfig, Scaler};
use crate::settings::TRAVEL_FULL;
use crate::socd::{MAX_SOCD_PAIRS, PairState, SocdMode, SocdPair};
use crate::stick::{AxisRule, AxisState};

/// W A S D, in `extras::WasdKeys` order.
pub const KEYS: usize = 4;

/// The switches (RAM only, all off at power-up).
pub mod flag {
    /// The fast path (and the scan locked to the host's frames with it).
    pub const FAST: u8 = 1;
    /// The input's RC filter undone for a moving key.
    pub const RC: u8 = 2;
    /// A press judged by where the key will be (prediction).
    pub const PREDICT: u8 = 4;
    /// The latency meter (`crate::wasd_meter`).
    pub const METER: u8 = 8;
    /// A release judged by the newest reading alone.
    pub const QUICK: u8 = 16;
    pub const ALL: u8 = FAST | RC | PREDICT | METER | QUICK;
}

/// tau / W in 1/256: the RC's 48.4 us over the 125 us between two visits.
pub(crate) const RC_Q8: i32 = 99;
/// How far ahead [`flag::PREDICT`] looks, and the most it adds, thousandths of the travel (0.1 mm of 4).
pub const PREDICT_US: i32 = 50;
pub const PREDICT_CAP: i32 = 25;
const WINDOW_US: i32 = 125;

/// One input a visit reads: which of the four keys, the ADC (0 to 2), its channel, and its place in that ADC's
/// injected sequence.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub slot: u8,
    pub adc: u8,
    pub channel: u8,
    pub rank: u8,
}

/// One select state of a visit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stop {
    /// The mux select state.
    pub step: u8,
    /// How many of `reads` count.
    pub n: u8,
    pub reads: [Read; KEYS],
    /// The injected sequence register (JSQR) of each ADC; an ADC without an input here is not in `adcs` (bit 0:
    /// ADC1).
    pub jsqr: [u32; 3],
    pub adcs: u8,
}

/// The select states of four keys and the inputs to convert in each, in the scan's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Visit {
    pub stops: [Stop; KEYS],
    pub n: u8,
}

impl Visit {
    /// For the keys as they are bound (`Extras::wasd`), from the board's generated key table.
    pub fn of(keys: &WasdKeys) -> Self {
        let mut v = Self::default();
        for step in 0..crate::keytable::SCAN_STEPS as u8 {
            let mut stop = Stop {
                step,
                ..Stop::default()
            };
            let mut count = [0u8; 3];
            for (slot, &key) in keys.iter().enumerate() {
                let at = KEY_SLOTS[usize::from(key) % NUM_KEYS];
                if at.channel != step {
                    continue;
                }
                let input = MUX_INPUTS[usize::from(at.mux)];
                let adc = input.adc - 1;
                stop.reads[usize::from(stop.n)] = Read {
                    slot: slot as u8,
                    adc,
                    channel: input.channel,
                    rank: count[usize::from(adc)],
                };
                stop.n += 1;
                count[usize::from(adc)] += 1;
                stop.adcs |= 1 << adc;
            }
            if stop.n == 0 {
                continue;
            }
            for (adc, &n) in count.iter().enumerate().filter(|(_, n)| **n != 0) {
                // RM0431: a sequence of n (JL = n - 1) converts JSQ(5-n) to JSQ4 into JDR1 to JDRn
                let mut r = u32::from(n - 1) << 20;
                for read in &stop.reads[..usize::from(stop.n)] {
                    if usize::from(read.adc) == adc {
                        r |= u32::from(read.channel) << (5 * (4 - n + read.rank));
                    }
                }
                stop.jsqr[adc] = r;
            }
            v.stops[usize::from(v.n)] = stop;
            v.n += 1;
        }
        v
    }

    pub fn stops(&self) -> &[Stop] {
        &self.stops[..usize::from(self.n).min(KEYS)]
    }
}

/// What a visit needs of the hardware (`app/src/scan.rs`: the registers; `common/tests/wasd.rs`: a model).
pub trait Hw {
    /// The stop's select state, the settle time, its injected sequences started.
    fn convert(&mut self, stop: &Stop);
    /// Every sequence of the stop has converted (waited for, bounded).
    ///
    /// # Errors
    /// The index of the ADC that never finished.
    fn wait(&mut self, stop: &Stop) -> Result<(), usize>;
    fn reading(&self, read: Read) -> u16;
}

/// Reads the four keys.
///
/// # Errors
/// The index of an ADC that never finished: the readings are not to be used.
#[allow(clippy::inline_always)] // compiled into the chain's handler, which is linked into the ITCM
#[inline(always)]
pub fn sample<H: Hw>(visit: &Visit, hw: &mut H) -> Result<[u16; KEYS], usize> {
    let mut x = [0; KEYS];
    for stop in visit.stops() {
        hw.convert(stop);
        hw.wait(stop)?;
        for r in &stop.reads[..usize::from(stop.n).min(KEYS)] {
            x[usize::from(r.slot) % KEYS] = hw.reading(*r);
        }
    }
    Ok(x)
}

/// Reads one of the four keys once more (its whole stop is converted). `None`: an ADC never finished.
pub fn sample_one<H: Hw>(visit: &Visit, slot: u8, hw: &mut H) -> Option<u16> {
    let (stop, read) = visit.stops().iter().find_map(|s| {
        let r = s.reads[..usize::from(s.n).min(KEYS)]
            .iter()
            .find(|r| r.slot == slot)?;
        Some((s, *r))
    })?;
    hw.convert(stop);
    hw.wait(stop).ok()?;
    Some(hw.reading(read))
}

/// One of the four keys.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    /// The filter (`frontend`'s, Q8) over this path's own readings, and the reading before.
    acc: i32,
    prev: u16,
    /// Readings from `lo` on, `width` of them, change nothing.
    lo: u16,
    width: u16,
    pub(crate) geo: Geometry,
    pub(crate) cfg: RtConfig,
    scaler: Scaler,
    rt: KeyState,
    /// The filtered travel at rapid trigger's extreme, LSB from rest.
    ext: i32,
    /// The actuation point, LSB from rest.
    act: i32,
    /// Visits left in which a press waits for the filtered depth (`KeyState::update_ahead`).
    trial: u8,
    /// Visits the key has been at rest since it was last down, up to `READY`: from there on a reading may press it.
    ready: u8,
    /// The smallest step in force, LSB.
    step: i32,
    /// The key is quiet enough to be judged by its newest reading, and the reading's change in a period from which it
    /// moves, LSB.
    ahead: bool,
    /// ... and quiet enough for a release by its newest reading alone (`flag::QUICK`): a held key is never let go by
    /// its noise, one and a half times over.
    quiet: bool,
    pub(crate) moving: i32,
    /// On the pad: its scaled depth there.
    pad: bool,
    depth: u16,
    /// The keyboard usage the key types (0: none, it is on the pad), and the one that a keymap `Socd` sets against it
    /// (0: none).
    pub(crate) usage: u8,
    against: u8,
}

impl Key {
    const NONE: Self = Self {
        acc: 0,
        prev: 0,
        lo: 0,
        width: 0,
        geo: Geometry::NONE,
        cfg: crate::settings::RT,
        scaler: Scaler::new(&crate::settings::RT),
        rt: KeyState::new(),
        ext: 0,
        act: 0,
        trial: 0,
        ready: 0,
        step: 0,
        ahead: false,
        quiet: false,
        moving: 0,
        pad: false,
        depth: 0,
        usage: 0,
        against: 0,
    };

    /// `types`: the usage and the one against it. `filtered`: the front end's filtered reading now.
    fn new(geo: Geometry, cfg: RtConfig, types: (u8, u8), filtered: u16, rt: KeyState) -> Self {
        let usable = i32::from(TRAVEL_FULL - cfg.top_deadzone - cfg.bottom_deadzone);
        let full = i32::from(TRAVEL_FULL);
        let span = i32::from(geo.span);
        let lsb = |scaled: u16| i32::from(scaled) * usable / full * span / full;
        let mut step = cfg.release_hysteresis;
        if cfg.rapid_trigger {
            step = step
                .min(cfg.rt_press_sensitivity)
                .min(cfg.rt_release_sensitivity);
        }
        let step = lsb(step);
        let noise = i32::from(geo.noise);
        let mut k = Self {
            acc: i32::from(filtered) << 8,
            prev: filtered,
            geo,
            cfg,
            rt,
            scaler: Scaler::new(&cfg),
            act: lsb(cfg.actuation) + i32::from(cfg.top_deadzone) * span / full,
            step,
            // (peak to peak: a still key's readings stay well inside its smallest step)
            ahead: noise * 5 <= step * 3,
            quiet: noise * 2 <= lsb(cfg.rt_release_sensitivity),
            moving: (noise / 2).max(4),
            pad: types.0 == 0,
            usage: types.0,
            against: types.1,
            ..Self::NONE
        };
        if k.pad {
            // its first reading makes the pad's report anew, whatever the engine's was
            k.depth = u16::MAX;
            (k.lo, k.width) = (u16::MAX, 0);
        } else {
            k.rewindow();
        }
        k
    }

    #[inline]
    const fn filtered(&self) -> i32 {
        (self.acc + 128) >> 8
    }

    /// The travel in LSB of a scaled depth.
    pub(crate) fn lsb(&self, scaled: u16) -> i32 {
        let c = &self.cfg;
        let usable = i64::from(TRAVEL_FULL - c.top_deadzone - c.bottom_deadzone);
        let full = i64::from(TRAVEL_FULL);
        let millionths = i64::from(c.top_deadzone) * full + i64::from(scaled) * usable;
        ((millionths * i64::from(self.geo.span) + full * full / 2) / (full * full)) as i32
    }

    /// LSB from rest towards a press.
    pub(crate) const fn travel(&self, reading: i32) -> i32 {
        let t = reading - self.geo.rest as i32;
        if self.geo.rising { t } else { -t }
    }

    pub(crate) fn scaled(&self, travel: i32) -> u16 {
        let d = (travel.max(0) as u64 * self.geo.recip) >> 32;
        self.scaler.apply(d.min(u64::from(TRAVEL_FULL)) as u16)
    }

    /// A reading in the filter, and whether the key has to take a step for it. A still key's whole cost.
    #[allow(clippy::inline_always)] // compiled into the chain's handler, which is linked into the ITCM
    #[inline(always)]
    const fn still(&mut self, x: u16) -> bool {
        if x.wrapping_sub(self.lo) > self.width {
            return false;
        }
        self.acc += (((x as i32) << 8) - self.acc) >> 1;
        self.prev = x;
        true
    }

    /// A step on the reading `x`. Returns whether it pressed the key or let it go.
    fn step(&mut self, x: u16, flags: u8) -> bool {
        self.acc += ((i32::from(x) << 8) - self.acc) >> 1;
        let f = self.travel(self.filtered());
        let mut t = self.travel(i32::from(x));
        let slope = t - self.travel(i32::from(self.prev));
        self.prev = x;
        let df = self.scaled(f);
        let mut ahead = 0;
        let quick = flags & flag::QUICK != 0 && self.quiet && self.rt.pressed() && self.trial == 0;
        if self.ahead {
            if flags & flag::RC != 0
                && slope.abs() > self.moving
                && (quick || self.pad || !self.rt.in_zone())
            {
                t += (slope * RC_Q8) >> 8;
            }
            if flags & flag::PREDICT != 0 && slope > self.moving {
                ahead = slope * PREDICT_US / WINDOW_US;
            }
        } else {
            t = f;
        }
        let mut now = self.scaled(t);
        if self.pad {
            // the stick: where the key is once it moves faster than its noise, else the filtered depth
            self.depth = if (t - f).abs() > self.moving { now } else { df };
        }
        if ahead != 0 && !self.rt.in_zone() {
            now +=
                (i32::from(self.scaled(t + ahead)) - i32::from(now)).clamp(0, PREDICT_CAP) as u16;
        }
        let margin = if self.ahead && !quick { MARGIN } else { 0 };
        let ready = self.ready == READY;
        let edge = self
            .rt
            .update_ahead(&self.cfg, df, now, margin, ready, &mut self.trial);
        // (a key on its way down from there stays ready until it is pressed; one that springs back at the top is not)
        if !self.rt.idle() {
            self.ready = 0;
        } else if !ready {
            self.ready = if df == 0 { self.ready + 1 } else { 0 };
        }
        let deeper = if self.rt.pressed() {
            f > self.ext
        } else {
            f < self.ext
        };
        if edge.is_some() || deeper {
            self.ext = f;
        }
        edge.is_some()
    }

    /// The readings from which nothing can come but a change of the filter.
    fn rewindow(&mut self) {
        const OPEN: i32 = 4095;
        let (from, to) = if !self.rt.in_zone() {
            if self.pad {
                // (a key on the pad is on it from the top dead zone on, and its filter has to be there too)
                let top = i32::from(self.cfg.top_deadzone) * i32::from(self.geo.span)
                    / i32::from(TRAVEL_FULL);
                if self.depth == 0 && self.travel(self.filtered()) <= top / 2 {
                    (-OPEN, top / 2)
                } else {
                    (1, 0)
                }
            } else if self.ready == READY {
                // half way to the actuation point: from there the RC's undoing and the prediction do not reach it
                (-OPEN, self.act / 2)
            } else {
                // it has to be seen at rest first
                (1, 0)
            }
        } else if self.pad || !self.cfg.rapid_trigger {
            (1, 0)
        } else if self.rt.pressed() && self.trial == 0 && self.scaled(self.ext) == self.rt.extreme()
        {
            (self.ext - self.step / 2, self.ext)
        } else {
            (1, 0)
        };
        let (lo, hi) = if self.geo.rising {
            (
                i32::from(self.geo.rest) + from,
                i32::from(self.geo.rest) + to,
            )
        } else {
            (
                i32::from(self.geo.rest) - to,
                i32::from(self.geo.rest) - from,
            )
        };
        let (lo, hi) = (lo.max(0), hi.min(OPEN));
        // (`from` past `to`: a range no 12-bit reading is in)
        (self.lo, self.width) = if hi < lo {
            (u16::MAX, 0)
        } else {
            (lo as u16, (hi - lo) as u16)
        };
    }
}

/// Visits (5 ms) at depth 0 after which a key is at rest: longer than a key's rebounds, which reach into the top dead
/// zone when its point is low (`gametune`).
const READY: u8 = 40;

/// How far past its step a reading alone lets a key go or presses it again inside the zone, thousandths.
///
/// The least at which the assumed rebounds double no key that the filter does not (30 doubles 1 in 5,000 of them).
pub const MARGIN: u16 = 45;

/// What the fast path runs on while it is armed, made by [`plan`].
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    pub visit: Visit,
    pub(crate) keys: [Key; KEYS],
    /// The SOCD pairs among the four keys: places in `keys`, and the pair with those as its keys.
    pairs: [SocdPair; 2],
    n_pairs: u8,
    /// The pairs of keymap `Socd` keys among them: of two, the one pressed last types.
    keymap_pairs: [SocdPair; 2],
    n_keymap_pairs: u8,
    axis_rule: [AxisRule; 2],
    map: crate::extras::WasdMap,
    pad: bool,
    pub(crate) keys_at: WasdKeys,
    pub(crate) stamp: u8,
    pub(crate) keymap_gen: u32,
}

/// The fast path for the profile as it runs now; `None` when it cannot stand in for it.
///
/// It can when the gaming slot runs with nothing pending, all four keys are up and calibrated, each types a plain key
/// or a keymap `Socd` (the gaming default) on the layers that are on, or is on the pad, and no other key of the keymap types the same, none is the host's
/// (raw), has a depth bind or an SOCD partner outside the four, and nothing in the keymap waits on the clock. SOCD by
/// depth stays with the engine.
pub fn plan(
    engine: &Engine,
    front: &Frontend,
    kb: &Keyboard,
    map: &Keymap,
    raw: &[bool; NUM_KEYS],
    keymap_gen: u32,
) -> Option<Plan> {
    let run = engine.wasd_run()?;
    let keys_at = run.extras.wasd;
    let mut keys = [Key::NONE; KEYS];
    for (slot, k) in keys.iter_mut().enumerate() {
        let i = usize::from(keys_at[slot]);
        let cfg = engine.running_config(i)?;
        // (held over: a tuned key that waits, on the plain thresholds, for a finger resting on it to lift)
        if !run.rt[i].idle() || kb.is_pressed(i) || engine.held_over(i) {
            return None;
        }
        let types = if run.extras.mode == WasdMode::Analog && run.extras.map.on_pad(slot) {
            (0, 0)
        } else {
            typed(kb, map, raw, i)?
        };
        *k = Key::new(
            front.geometry(i)?,
            *cfg,
            types,
            front.filtered(i),
            run.rt[i],
        );
    }
    let mut pairs = [SocdPair::default(); 2];
    let mut n_pairs = 0;
    for p in run.pairs.iter().filter(|p| p.is_active()) {
        let at = |key: u8| keys_at.iter().position(|&k| k == key);
        match (at(p.key_a), at(p.key_b)) {
            (None, None) => {}
            (Some(a), Some(b)) if p.mode != SocdMode::DepthWins => {
                pairs[usize::from(n_pairs)] = SocdPair {
                    key_a: a as u8,
                    key_b: b as u8,
                    ..*p
                };
                n_pairs += 1;
            }
            _ => return None,
        }
    }
    let (keymap_pairs, n_keymap_pairs) = keymap_pairs(&keys)?;
    // a depth bind on one of the four, or one elsewhere that types what one of them does
    let types = |u: u8| keys.iter().any(|k| !k.pad && k.usage == u);
    if run
        .extras
        .binds
        .iter()
        .any(|b| b.enabled() && (keys_at.contains(&b.key) || types(b.usage)))
    {
        return None;
    }
    let plan = Plan {
        visit: Visit::of(&keys_at),
        pad: keys.iter().any(|k| k.pad),
        keys,
        pairs,
        n_pairs,
        keymap_pairs,
        n_keymap_pairs,
        axis_rule: engine.stick_rules(),
        map: run.extras.map,
        keys_at,
        stamp: engine.steps_stamp(),
        keymap_gen,
    };
    (plan.bound().holds(kb, map, raw, keymap_gen) && plan.alone(map)).then_some(plan)
}

/// The pairs of keys that a keymap `Socd` sets against each other; `None` when they are not each other's.
fn keymap_pairs(keys: &[Key; KEYS]) -> Option<([SocdPair; 2], u8)> {
    let mut pairs = [SocdPair::default(); 2];
    let mut n = 0;
    for a in 0..KEYS {
        for b in a + 1..KEYS {
            let (k, l) = (&keys[a], &keys[b]);
            // (a plain key is no `Socd` key's opponent, whatever it types)
            if k.against == 0 || l.against == 0 {
                continue;
            }
            match (k.against == l.usage, l.against == k.usage) {
                (true, true) if n < 2 => {
                    pairs[n] = SocdPair {
                        key_a: a as u8,
                        key_b: b as u8,
                        mode: SocdMode::LastInputWins,
                        hysteresis: 0,
                    };
                    n += 1;
                }
                (false, false) => {}
                _ => return None,
            }
        }
    }
    Some((pairs, n as u8))
}

/// The keyboard usage key `i` would type if it went down now, and the one a keymap `Socd` sets against it (0: none).
fn typed(kb: &Keyboard, map: &Keymap, raw: &[bool; NUM_KEYS], i: usize) -> Option<(u8, u8)> {
    use keyengine::engine::Action;
    if raw[i] || map.modes[i] == KeyMode::Raw {
        return None;
    }
    let plain = |u| (hid_key::A..=crate::hid::NKRO_MAX_USAGE).contains(&u);
    match kb.engine().lookup(map, i as u8) {
        // (a plain key decides the mod-taps that are held; `Socd` keys do not)
        Action::Key(u) if plain(u) && !kb.engine().mt().any_undecided() => Some((u, 0)),
        Action::Socd(u, other) if plain(u) && plain(other) => Some((u, other)),
        _ => None,
    }
}

/// What the keymap had the four keys type when the plan was made.
#[derive(Clone, Copy, Debug)]
pub struct Bound {
    /// Key, usage, and the usage a keymap `Socd` sets against it; `None`: on the pad.
    keys: [Option<(u8, u8, u8)>; KEYS],
    keymap_gen: u32,
}

impl Bound {
    /// The keymap still has the four keys type what they did when the plan was made, and nothing in it waits: asked
    /// after every pass that ran in full (a layer, an edit, a one-shot modifier). `keymap_gen`:
    /// `ProfileService::keymap_gen`.
    pub fn holds(
        &self,
        kb: &Keyboard,
        map: &Keymap,
        raw: &[bool; NUM_KEYS],
        keymap_gen: u32,
    ) -> bool {
        // (time_idle: no one-shot or tap dance in flight that one of the four keys would use up or end)
        keymap_gen == self.keymap_gen
            && kb.engine().time_idle()
            && self
                .keys
                .iter()
                .flatten()
                .all(|&(i, u, against)| typed(kb, map, raw, usize::from(i)) == Some((u, against)))
    }
}

impl Plan {
    fn pairs(&self) -> &[SocdPair] {
        &self.pairs[..usize::from(self.n_pairs).min(2)]
    }

    fn keymap_pairs(&self) -> &[SocdPair] {
        &self.keymap_pairs[..usize::from(self.n_keymap_pairs).min(2)]
    }

    /// Some of the four keys are on the pad: the gamepad report is the fast path's.
    pub const fn has_pad(&self) -> bool {
        self.pad
    }

    /// What the keymap has to go on saying, for the scan task to keep: asking needs nothing of the visits' state.
    pub fn bound(&self) -> Bound {
        Bound {
            keys: core::array::from_fn(|n| {
                let k = &self.keys[n];
                (!k.pad).then_some((self.keys_at[n], k.usage, k.against))
            }),
            keymap_gen: self.keymap_gen,
        }
    }

    fn typing_keys(&self) -> impl Iterator<Item = (usize, &Key)> + '_ {
        self.keys_at
            .iter()
            .zip(&self.keys)
            .filter(|(_, k)| !k.pad)
            .map(|(&i, k)| (usize::from(i), k))
    }

    /// No other key of the keymap can type one of the four keys' usages: the report's bit is the fast path's alone.
    fn alone(&self, map: &Keymap) -> bool {
        let ours = |u: u8| self.typing_keys().any(|(_, k)| k.usage == u);
        map.layers.iter().all(|l| {
            (0..NUM_KEYS)
                .filter(|&i| !self.keys_at.contains(&(i as u8)))
                .all(|i| !l.get(i).copied().is_some_and(|a| may_type(a, &ours)))
        })
    }
}

/// Action `a` may put a usage that is `ours` into the report.
fn may_type(a: Action, ours: &impl Fn(u8) -> bool) -> bool {
    use crate::keymap::Sub;
    let sub = |s: Sub| matches!(s, Sub::Key(u) if ours(u));
    match a {
        Action::Key(u) | Action::KeyMods(u, _) => ours(u),
        Action::ModTap(t, h) => ours(t) || ours(h),
        Action::TapDance(t, d) => sub(t) || sub(d),
        Action::Socd(u, v) => ours(u) || ours(v),
        Action::Knob(code) => crate::knob::usage(code).is_some_and(ours),
        _ => false,
    }
}

/// The places of a pair's keys among the four.
fn pair_of(pair: SocdPair) -> (usize, usize) {
    (
        usize::from(pair.key_a) % KEYS,
        usize::from(pair.key_b) % KEYS,
    )
}

/// From the keys that are down to the usages in the report: the profile's SOCD pairs, the keys on the pad out, the
/// keymap's `Socd` pairs, as the engine and then the keymap do it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Socd {
    pairs: [PairState; 2],
    keymap: [PairState; 2],
}

impl Socd {
    pub(crate) const fn new() -> Self {
        Self {
            pairs: [PairState::new(); 2],
            keymap: [PairState::new(); 2],
        }
    }

    /// What the keymap gets, and what is typed. `depth` decides between two that go down at once.
    pub(crate) fn resolve(
        &mut self,
        plan: &Plan,
        down: [bool; KEYS],
        depth: [u16; KEYS],
    ) -> ([bool; KEYS], [bool; KEYS]) {
        let through = |pairs: &[SocdPair], state: &mut [PairState], down: [bool; KEYS]| {
            let mut out = down;
            for (pair, s) in pairs.iter().zip(state) {
                let (a, b) = pair_of(*pair);
                (out[a], out[b]) = s.resolve(pair, down[a], down[b], depth[a], depth[b]);
            }
            out
        };
        let mut out = through(plan.pairs(), &mut self.pairs, down);
        for (o, k) in out.iter_mut().zip(&plan.keys) {
            *o &= !k.pad;
        }
        (out, through(plan.keymap_pairs(), &mut self.keymap, out))
    }
}

/// What a visit or the pass left to send.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Out {
    pub keyboard: Option<NkroReport>,
    pub pad: Option<GamepadReport>,
}

/// What goes back to the engine and the pass when the fast path is disarmed.
#[derive(Clone, Copy, Debug)]
pub struct Back {
    pub keys: WasdKeys,
    pub rt: [KeyState; KEYS],
    /// What is left of each key's trial.
    pub trial: [u8; KEYS],
    pub pad_keys: [bool; KEYS],
    /// The keyboard report sent last, and the gamepad's if the pad was the fast path's.
    pub keyboard: NkroReport,
    pub pad: Option<GamepadReport>,
}

impl Back {
    /// The keys that type go back to `engine` (those on the pad never left it). One that is down stays down until the
    /// engine's own filtered depth is where the fast path's readings were (`Engine::set_state`).
    pub fn hand_back(&self, engine: &mut Engine) {
        for n in 0..KEYS {
            if !self.pad_keys[n] {
                engine.set_state(usize::from(self.keys[n]), self.rt[n], self.trial[n]);
            }
        }
    }
}

/// Which keys the four are, and which of them are on the pad.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Lanes {
    pub keys: WasdKeys,
    pub pad: [bool; KEYS],
}

/// The four keys as the fast path has them, for the engine's next pass.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Said {
    /// Down by rapid trigger, before SOCD.
    pub down: [bool; KEYS],
    /// Let through by the profile's SOCD, and not on the pad: what the keymap gets.
    pub out: [bool; KEYS],
    /// What the report has: `out` after the keymap's own `Socd`.
    pub typed: [bool; KEYS],
}

/// The fast path's whole state: the interrupt's while armed; the scan task reaches it with interrupts masked.
#[derive(Clone, Copy, Debug)]
pub struct Fast {
    armed: bool,
    flags: u8,
    plan: Plan,
    socd: Socd,
    axis: [AxisState; 2],
    said: Said,
    /// The keys the pass has been told are down (`tell`), and when each last went down (`edges`).
    told: [bool; KEYS],
    went: [u32; KEYS],
    /// The pass's half of the keyboard report, and the reports sent last.
    base: NkroReport,
    sent: NkroReport,
    sent_pad: GamepadReport,
    /// Counts, wrapping: keys that took a step, edges, edges a second conversion did not confirm.
    pub steps: u32,
    pub edges: u32,
    pub refuted: u32,
}

impl Default for Fast {
    fn default() -> Self {
        Self::new()
    }
}

impl Fast {
    pub const fn new() -> Self {
        Self {
            armed: false,
            flags: 0,
            plan: Plan {
                visit: Visit {
                    stops: [Stop {
                        step: 0,
                        n: 0,
                        reads: [Read {
                            slot: 0,
                            adc: 0,
                            channel: 0,
                            rank: 0,
                        }; KEYS],
                        jsqr: [0; 3],
                        adcs: 0,
                    }; KEYS],
                    n: 0,
                },
                keys: [Key::NONE; KEYS],
                pairs: [SocdPair {
                    key_a: 0,
                    key_b: 0,
                    mode: SocdMode::Off,
                    hysteresis: 0,
                }; 2],
                n_pairs: 0,
                keymap_pairs: [SocdPair {
                    key_a: 0,
                    key_b: 0,
                    mode: SocdMode::Off,
                    hysteresis: 0,
                }; 2],
                n_keymap_pairs: 0,
                axis_rule: [AxisRule::LAST; 2],
                map: crate::extras::WasdMap::STICK,
                pad: false,
                keys_at: [0; KEYS],
                stamp: 0,
                keymap_gen: 0,
            },
            socd: Socd::new(),
            axis: [AxisState::new(); 2],
            said: Said {
                down: [false; KEYS],
                out: [false; KEYS],
                typed: [false; KEYS],
            },
            told: [false; KEYS],
            went: [0; KEYS],
            base: NkroReport([0; crate::hid::NKRO_REPORT_LEN]),
            sent: NkroReport([0; crate::hid::NKRO_REPORT_LEN]),
            sent_pad: GamepadReport::ZERO,
            steps: 0,
            edges: 0,
            refuted: 0,
        }
    }

    #[inline]
    pub const fn armed(&self) -> bool {
        self.armed
    }

    pub const fn visit_plan(&self) -> &Visit {
        &self.plan.visit
    }

    pub fn lanes(&self) -> Lanes {
        Lanes {
            keys: self.plan.keys_at,
            pad: self.plan.keys.map(|k| k.pad),
        }
    }

    /// The switches change while it runs.
    pub const fn set_flags(&mut self, flags: u8) {
        self.flags = flags;
    }

    /// The gamepad report is the fast path's.
    pub const fn has_pad(&self) -> bool {
        self.armed && self.plan.pad
    }

    /// Takes the four keys over, all of them up. `sent`, `pad`: the reports sent last.
    pub fn arm(&mut self, plan: &Plan, flags: u8, sent: NkroReport, pad: GamepadReport) {
        let (steps, edges, refuted) = (self.steps, self.edges, self.refuted);
        *self = Self {
            armed: true,
            flags,
            plan: *plan,
            base: sent,
            sent,
            sent_pad: pad,
            steps,
            edges,
            refuted,
            ..Self::new()
        };
        self.base = self.without_ours(sent);
    }

    /// Gives them back as they are.
    pub fn disarm(&mut self) -> Option<Back> {
        if !self.armed {
            return None;
        }
        self.armed = false;
        Some(Back {
            keys: self.plan.keys_at,
            rt: self.plan.keys.map(|k| k.rt),
            trial: self.plan.keys.map(|k| k.trial),
            pad_keys: self.plan.keys.map(|k| k.pad),
            keyboard: self.sent,
            pad: self.plan.pad.then_some(self.sent_pad),
        })
    }

    pub const fn said(&self) -> Said {
        self.said
    }

    /// What the pass's engine is to be told now.
    ///
    /// Two opposing keys that went down since the pass before are told one after the other, a pass apart, in the order
    /// they came: the engine's SOCD and the keymap's would otherwise see them at once and settle it by the depth or by
    /// the keys' places on the board, and a hand-back would change the direction under the fingers. The profile's pair
    /// says which comes first when the keymap sets the same two against each other: a key held back is not weighed
    /// again, so of any keys that went down one at least is told in every pass.
    pub fn tell(&mut self) -> Said {
        let mut said = self.said;
        let profile = self.plan.pairs().len();
        let all = self.plan.pairs().iter().chain(self.plan.keymap_pairs());
        for (n, pair) in all.enumerate() {
            let (a, b) = pair_of(*pair);
            let new = |n: usize| said.down[n] && !self.told[n] && !self.plan.keys[n].pad;
            // (the keymap sets against each other only what the profile lets through to it)
            if !(new(a) && new(b)) || (n >= profile && !(said.out[a] && said.out[b])) {
                continue;
            }
            // read in one visit: the one that wins is the later one, or under first input wins the earlier
            let a_later = match self.went[a].wrapping_sub(self.went[b]) as i32 {
                0 => {
                    let first_wins = pair.mode == SocdMode::FirstInputWins;
                    let won = if self.said.out[a] == self.said.out[b] {
                        self.said.typed[a]
                    } else {
                        self.said.out[a]
                    };
                    won != first_wins
                }
                d => d > 0,
            };
            let later = if a_later { a } else { b };
            said.down[later] = false;
            said.out[later] = false;
        }
        self.told = said.down;
        said
    }

    /// The fast path is about to be let go: what the engine is to be told for one pass more when two opposing keys went
    /// down since it was last told, so that it hears of them in their order. The hand-back is the pass after.
    pub fn last_word(&mut self) -> Option<Said> {
        if !self.armed {
            return None;
        }
        let said = self.tell();
        (said.down != self.said.down).then_some(said)
    }

    /// Whether the engine's thresholds and the keys' rest levels are the ones the fast path runs on. A rest level that
    /// drifted is taken over here.
    pub fn follow(&mut self, engine: &Engine, front: &Frontend) -> bool {
        if engine.steps_stamp() != self.plan.stamp {
            return false;
        }
        for (k, &i) in self.plan.keys.iter_mut().zip(&self.plan.keys_at) {
            if engine.held_over(usize::from(i)) {
                return false;
            }
            let rest = front.rest(usize::from(i));
            if rest != k.geo.rest {
                let Some(geo) = front.geometry(usize::from(i)) else {
                    return false;
                };
                if geo.recip != k.geo.recip || geo.rising != k.geo.rising {
                    return false;
                }
                k.geo = geo;
                k.rewindow();
            }
        }
        true
    }

    /// The pass's keyboard report is `r`: the report of both halves goes to `send`, if it is not the one sent last.
    /// Returns whether it did.
    ///
    /// `send` has to hand it over there and then, while the caller still keeps the visits out: a visit between the
    /// making of a report and its hand-over would be overtaken by the older one.
    pub fn give(&mut self, r: &NkroReport, send: impl FnOnce(NkroReport)) -> bool {
        self.base = self.without_ours(*r);
        let new = self.keyboard();
        let any = new.is_some();
        if let Some(r) = new {
            send(r);
        }
        any
    }

    /// The report to send again when `host`, the one that last reached the endpoint with none on its way, is not the
    /// one sent last: whatever was lost on the way (a failed write, a bus reset), a key is never left down or up.
    pub fn heal(&self, host: &NkroReport) -> Option<NkroReport> {
        (self.armed && *host != self.sent).then_some(self.sent)
    }

    fn without_ours(&self, mut r: NkroReport) -> NkroReport {
        for (_, k) in self.plan.typing_keys() {
            r.clear(k.usage);
        }
        r
    }

    /// The report of both halves, when it is not the one sent last.
    fn keyboard(&mut self) -> Option<NkroReport> {
        let mut r = self.base;
        for (k, &on) in self.plan.keys.iter().zip(&self.said.typed) {
            if on {
                r.set(k.usage);
            }
        }
        (r != self.sent).then(|| {
            self.sent = r;
            r
        })
    }

    /// The readings of a visit: which keys must take a step (bits), the others are done.
    #[allow(clippy::inline_always)] // compiled into the chain's handler, which is linked into the ITCM
    #[inline(always)]
    pub fn still(&mut self, x: &[u16; KEYS]) -> u8 {
        let mut busy = 0;
        for (n, (k, &x)) in self.plan.keys.iter_mut().zip(x).enumerate() {
            if !k.still(x) {
                busy |= 1 << n;
            }
        }
        busy
    }

    /// The keys in `busy` take their step. `again(visit, slot)`: a second conversion of that key's input
    /// ([`sample_one`]; `None`: it failed), asked for only when the first would press the key or let it go.
    #[inline(never)]
    pub fn moving(
        &mut self,
        x: &[u16; KEYS],
        busy: u8,
        mut again: impl FnMut(&Visit, u8) -> Option<u16>,
    ) -> Out {
        let mut out = Out::default();
        let now = self.edges;
        let mut edge = false;
        let mut pad = false;
        for n in 0..KEYS {
            if busy & (1 << n) == 0 {
                continue;
            }
            self.steps = self.steps.wrapping_add(1);
            let k = &mut self.plan.keys[n];
            // a reading further from the last than half a step is a fast key or a bad conversion, which would move the
            // filter, and with it the points rapid trigger measures from, and the next reading's slope: the nearer of
            // two is taken
            let mut x = x[n];
            let prev = k.prev;
            if i32::from(x.abs_diff(prev)) > k.step / 2
                && let Some(second) = again(&self.plan.visit, n as u8)
                && second.abs_diff(prev) < x.abs_diff(prev)
            {
                x = second;
            }
            let (before, depth) = (*k, k.depth);
            if k.step(x, self.flags) {
                // the reading that says the less of the two decides
                let second = again(&self.plan.visit, n as u8).unwrap_or(before.prev);
                let press = k.rt.pressed();
                let (a, b) = (k.travel(i32::from(x)), k.travel(i32::from(second)));
                *k = before;
                if k.step(if (b < a) == press { second } else { x }, self.flags) {
                    edge = true;
                    self.edges = self.edges.wrapping_add(1);
                } else {
                    self.refuted = self.refuted.wrapping_add(1);
                }
            }
            k.rewindow();
            if k.rt.pressed() && !self.said.down[n] {
                self.went[n] = now;
            }
            self.said.down[n] = k.rt.pressed();
            pad |= k.pad && (k.depth != depth || edge);
        }
        if edge {
            let depth = self.plan.keys.map(|k| k.rt.extreme());
            (self.said.out, self.said.typed) = self.socd.resolve(&self.plan, self.said.down, depth);
            out.keyboard = self.keyboard();
        }
        if pad {
            let r = self.gamepad();
            if r != self.sent_pad {
                self.sent_pad = r;
                out.pad = Some(r);
            }
        }
        out
    }

    /// The stick and the triggers, as `Engine` makes them.
    fn gamepad(&mut self) -> GamepadReport {
        let (mut stick, mut down, mut lt, mut rt) = ([0u16; KEYS], [false; KEYS], 0u16, 0u16);
        for (n, k) in self.plan.keys.iter().enumerate() {
            match self.plan.map.target(n) {
                WasdTarget::Stick => {
                    stick[n] = k.depth;
                    down[n] = k.rt.pressed();
                }
                WasdTarget::LeftTrigger => lt = lt.max(k.depth),
                WasdTarget::RightTrigger => rt = rt.max(k.depth),
                WasdTarget::Off => {}
            }
        }
        let rule = self.plan.axis_rule;
        let x = self.axis[0].step(rule[0], [stick[A], stick[D]], [down[A], down[D]]);
        let y = self.axis[1].step(rule[1], [stick[W], stick[S]], [down[W], down[S]]);
        let (x, y) = stick_from_axes(i32::from(x), i32::from(y));
        GamepadReport {
            x,
            y,
            lt: trigger(lt),
            rt: trigger(rt),
            ..GamepadReport::ZERO
        }
    }
}

/// The engine's pass while the fast path is armed.
///
/// `process` runs it on the scan's `depths`, in which each of the four keys that types is all the way down or up as
/// `said`. The other keys' leading readings as ever; returns the ones it pressed (`Frontend::led`).
pub fn feed(
    engine: &mut Engine,
    lanes: &Lanes,
    said: &Said,
    leads: &[Led],
    depths: &[u16; NUM_KEYS],
    process: impl FnOnce(&mut Engine, &[u16; NUM_KEYS]),
) -> u128 {
    let mut others = [Led::default(); LEAD_SLOTS];
    let mut n_others = 0;
    for l in leads.iter().filter(|l| !lanes.keys.contains(&l.key)) {
        others[n_others] = *l;
        n_others += 1;
    }
    let mut fed = *depths;
    let led = engine.lead_begin(&others[..n_others], &mut fed);
    for n in 0..KEYS {
        if !lanes.pad[n] {
            fed[usize::from(lanes.keys[n])] = if said.down[n] { TRAVEL_FULL } else { 0 };
        }
    }
    process(engine, &fed);
    engine.lead_end();
    for n in 0..KEYS {
        if !lanes.pad[n] {
            engine.set_output(usize::from(lanes.keys[n]), said.out[n]);
        }
    }
    led
}

const _: () = assert!(MAX_SOCD_PAIRS >= 2);
