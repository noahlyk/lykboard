//! The latency meter of the four movement keys.
//!
//! From the moment a key crossed the point that presses it or lets it
//! go to the moment the host took the report that says so, on the board, for whatever decides the keys (the ordinary
//! scan or `crate::wasd`). For `lykboard-calib latency wasd`; off unless switched on (`wasd::flag::METER`).
//!
//! **The crossing is an estimate** made from the ordinary scan's readings, the same way whichever path is timed:
//! rapid trigger runs on the filtered travel, and when it makes an edge a line is put through the readings around it
//! (as many as the key took for the last 80 LSB, 2 to 8), moved back by the lag of the input's RC filter; where that
//! line passes the threshold is the crossing. Its error is the noise over the speed and the RC's own tolerance (11 %
//! of 48 us), a few microseconds in the mean of many strokes (`common/examples/wasd_latency.rs` holds it against the
//! truth). **The report's moment is the USB core's** transfer-complete stamp. Prediction shows as what it is: a
//! report before the crossing counts as a negative time.
//!
//! **SOCD is not timed.** The meter runs the profile's and the keymap's SOCD on the crossings too: a crossing that does
//! not change its own key's letter (a key pressed under a held winner, a suppressed key let go) and the letter that
//! another key's crossing takes away or gives back are counted apart (`socd`). Any other report edge with no crossing
//! of its own, or a crossing no report came of, is dropped after [`PAIR_US`] and counted (`alone`).

use crate::frontend::Frontend;
use crate::rt::{Edge, KeyState};
use crate::wasd::{KEYS, Key, Plan, Socd};

/// A crossing and a report further apart than this are not the same edge.
pub const PAIR_US: u32 = 4_000;
/// Nor are a report and a crossing that comes more than this after it.
///
/// Nothing decides that far ahead (the meter's own filter shows it a crossing up to a few hundred microseconds late,
/// but dates it right).
pub const AHEAD_US: i32 = 1_000;
/// The upper edges of the histogram's buckets but the last, microseconds.
pub const HIST_US: [i32; 7] = [50, 100, 150, 200, 300, 400, 600];

/// What was timed of one kind of edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timed {
    pub n: u16,
    /// Microseconds: the sum (saturating), the least and the most.
    pub sum: i32,
    pub min: i16,
    pub max: i16,
    pub hist: [u16; HIST_US.len() + 1],
}

impl Timed {
    fn add(&mut self, us: i32) {
        let v = us.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        self.min = if self.n == 0 { v } else { self.min.min(v) };
        self.max = if self.n == 0 { v } else { self.max.max(v) };
        self.n = self.n.saturating_add(1);
        self.sum = self.sum.saturating_add(us);
        let bucket = HIST_US
            .iter()
            .position(|&e| us < e)
            .unwrap_or(HIST_US.len());
        self.hist[bucket] = self.hist[bucket].saturating_add(1);
    }

    pub const fn mean_us(&self) -> i32 {
        if self.n == 0 {
            0
        } else {
            self.sum / self.n as i32
        }
    }
}

/// When the host took a report, by its count of reports taken.
///
/// `before`, `after`: the count before the write to the endpoint was asked for and when it was done. A write waits for the
/// report before it to be taken: then the count moves under it, and the next completion seen may be either's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Completion {
    /// Not yet.
    Waiting,
    /// The last one the host took is this one.
    Last,
    /// Not known: another was taken around it.
    Unknown,
}

impl Completion {
    /// With `count` reports taken now.
    pub const fn of(before: u32, after: u32, count: u32) -> Self {
        if after != before {
            return Self::Unknown;
        }
        match count.wrapping_sub(before) {
            0 => Self::Waiting,
            1 => Self::Last,
            _ => Self::Unknown,
        }
    }
}

/// Readings kept of each key, and the travel whose readings the line goes through, LSB.
const KEPT: usize = 8;
const FIT_LSB: i32 = 80;
/// The input's RC filter, nanoseconds.
const RC_NS: i64 = 48_400;

#[derive(Clone, Copy, Debug, Default)]
struct Lane {
    rt: KeyState,
    /// The filter (Q8), and the last readings as (time, travel in LSB), the newest first.
    acc: i32,
    kept: [(u32, i32); KEPT],
    n: u8,
    crossed: Option<(bool, u32)>,
    sent: Option<(bool, u32)>,
    /// An edge that SOCD makes for another key's crossing: its report is still to come.
    due: Option<(bool, u32)>,
}

/// Times are the caller's ticks (the cycle counter), `per_us` of them a microsecond, wrapping.
#[derive(Clone, Copy, Debug)]
pub struct Meter {
    plan: Option<Plan>,
    lanes: [Lane; KEYS],
    /// The keys that are down by the crossings, and what SOCD lets them type.
    socd_state: Socd,
    down: [bool; KEYS],
    typed: [bool; KEYS],
    /// The four keys' bits in the last report the host took.
    bits: u8,
    pub press: Timed,
    pub release: Timed,
    /// Report edges and crossings that found no partner.
    pub alone: u16,
    /// Edges that SOCD made or took away.
    pub socd: u16,
    per_us: u32,
}

impl Meter {
    pub const fn new(per_us: u32) -> Self {
        const NONE: Timed = Timed {
            n: 0,
            sum: 0,
            min: 0,
            max: 0,
            hist: [0; HIST_US.len() + 1],
        };
        Self {
            plan: None,
            lanes: [Lane {
                rt: KeyState::new(),
                acc: 0,
                kept: [(0, 0); KEPT],
                n: 0,
                crossed: None,
                sent: None,
                due: None,
            }; KEYS],
            socd_state: Socd::new(),
            down: [false; KEYS],
            typed: [false; KEYS],
            bits: 0,
            press: NONE,
            release: NONE,
            alone: 0,
            socd: 0,
            per_us,
        }
    }

    /// It measures the keys of this plan (made while all four are up).
    pub fn set(&mut self, plan: Plan) {
        self.plan = Some(plan);
        self.lanes = [Lane::default(); KEYS];
        self.socd_state = Socd::new();
        self.down = [false; KEYS];
        self.typed = [false; KEYS];
        self.bits = 0;
    }

    /// The plan it has is for these thresholds and this keymap; otherwise it stops until it is given another.
    pub fn fits(&mut self, stamp: u8, keymap_gen: u32) -> bool {
        if self
            .plan
            .is_some_and(|p| p.stamp != stamp || p.keymap_gen != keymap_gen)
        {
            self.plan = None;
        }
        self.plan.is_some()
    }

    /// Counts from nothing again.
    pub const fn clear(&mut self) {
        let none = Self::new(self.per_us);
        self.press = none.press;
        self.release = none.release;
        self.alone = 0;
        self.socd = 0;
    }

    /// The usages of the four keys (0: on the pad, not timed).
    pub fn usages(&self) -> [u8; KEYS] {
        self.plan.map_or([0; KEYS], |p| p.keys.map(|k| k.usage))
    }

    /// A scan's readings (all keys', by index) and when each of the four was taken: `at(select state)`.
    pub fn scan(&mut self, readings: &[u16], front: &Frontend, at: impl Fn(u8) -> u32) {
        let per_us = self.per_us;
        let Some(plan) = self.plan.as_mut() else {
            return;
        };
        let mut done = [None; KEYS];
        for n in 0..KEYS {
            let i = usize::from(plan.keys_at[n]);
            let k = &mut plan.keys[n];
            k.geo.rest = front.rest(i);
            if k.usage == 0 {
                continue;
            }
            let t = at(crate::keytable::KEY_SLOTS[i].channel);
            let lane = &mut self.lanes[n];
            if let Some(press) = lane.step(k, i32::from(readings[i]), t, per_us) {
                done[n] = Some(press);
            }
        }
        // in the order they happened: that is what SOCD goes by
        while let Some((n, press, t)) = done
            .iter()
            .enumerate()
            .filter_map(|(n, d)| d.map(|(press, t)| (n, press, t)))
            .min_by_key(|&(_, _, t)| t.wrapping_sub(at(0)) as i32)
        {
            done[n] = None;
            self.crossed(n, press, t);
        }
    }

    /// Key `n` crossed its point at `t`: what SOCD makes of it, for it and for the others.
    fn crossed(&mut self, n: usize, press: bool, t: u32) {
        let Some(plan) = self.plan.as_ref() else {
            return;
        };
        self.down[n] = press;
        let before = self.typed;
        (_, self.typed) = self.socd_state.resolve(plan, self.down, [0; KEYS]);
        for m in 0..KEYS {
            if self.typed[m] == before[m] {
                if m == n {
                    // no report will come of it
                    self.socd = self.socd.saturating_add(1);
                }
                continue;
            }
            let edge = (self.typed[m], t);
            let lane = &mut self.lanes[m];
            if m == n {
                if lane.crossed.replace(edge).is_some() {
                    self.alone = self.alone.saturating_add(1);
                }
                self.pair(n, t);
            } else {
                self.socd = self.socd.saturating_add(1);
                // its report may have been here first
                if lane.sent.is_some_and(|(kind, _)| kind == edge.0) {
                    lane.sent = None;
                } else {
                    lane.due = Some(edge);
                }
            }
        }
    }

    /// The host took a report at `t` with these of the four keys down (bits).
    pub fn taken(&mut self, bits: u8, t: u32) {
        if self.plan.is_none() {
            return;
        }
        for n in 0..KEYS {
            let bit = 1 << n;
            if (bits ^ self.bits) & bit != 0 {
                let kind = bits & bit != 0;
                let limit = (PAIR_US * self.per_us) as i32;
                if let Some((due, since)) = self.lanes[n].due.take()
                    && due == kind
                    && (t.wrapping_sub(since) as i32) < limit
                {
                    continue;
                }
                if self.lanes[n].sent.replace((bits & bit != 0, t)).is_some() {
                    self.alone = self.alone.saturating_add(1);
                }
                self.pair(n, t);
            }
        }
        self.bits = bits;
    }

    /// A report the host took at a time not known (another came right after it): its edges are not timed.
    pub const fn missed(&mut self, bits: u8) {
        self.bits = bits;
    }

    /// The crossing and the report edge of key `n`, when it has both.
    fn pair(&mut self, n: usize, now: u32) {
        let limit = (PAIR_US * self.per_us) as i32;
        let lane = &mut self.lanes[n];
        // one that has waited too long, or is the other way round, has no partner
        for one in [&mut lane.crossed, &mut lane.sent] {
            if one.is_some_and(|(_, t)| now.wrapping_sub(t) as i32 > limit) {
                *one = None;
                self.alone = self.alone.saturating_add(1);
            }
        }
        let (Some((c, from)), Some((s, to))) = (lane.crossed, lane.sent) else {
            return;
        };
        if c != s {
            if (to.wrapping_sub(from) as i32) < 0 {
                lane.sent = None;
            } else {
                lane.crossed = None;
            }
            self.alone = self.alone.saturating_add(1);
            return;
        }
        lane.crossed = None;
        lane.sent = None;
        let us = to.wrapping_sub(from) as i32 / self.per_us as i32;
        if us < -AHEAD_US {
            self.alone = self.alone.saturating_add(2);
            return;
        }
        if c {
            self.press.add(us);
        } else {
            self.release.add(us);
        }
    }
}

impl Lane {
    /// One reading; the edge it makes (a press?) and when the key crossed the threshold.
    fn step(&mut self, k: &Key, x: i32, t: u32, per_us: u32) -> Option<(bool, u32)> {
        if self.n == 0 {
            self.acc = x << 8;
        }
        self.acc += ((x << 8) - self.acc) >> 1;
        self.kept.copy_within(..KEPT - 1, 1);
        self.kept[0] = (t, k.travel(x));
        self.n = (self.n + 1).min(KEPT as u8);
        let d = k.scaled(k.travel((self.acc + 128) >> 8));
        let point = self.rt.next_point(&k.cfg, d);
        let edge = self.rt.update_scaled(&k.cfg, d)?;
        Some((
            edge == Edge::Press,
            self.crossed_at(k.lsb(point), per_us).unwrap_or(t),
        ))
    }

    /// When the line through the last readings, the RC's lag taken off, passed `point` LSB.
    fn crossed_at(&self, point: i32, per_us: u32) -> Option<u32> {
        let kept = &self.kept[..usize::from(self.n)];
        let (now, x) = *kept.first()?;
        let far = kept
            .iter()
            .position(|(_, y)| (x - y).abs() >= FIT_LSB)
            .unwrap_or(KEPT - 1)
            .min(kept.len().saturating_sub(1))
            .max(1);
        let used = kept.get(..=far)?;
        // least squares, times as ticks before now
        let n = used.len() as i64;
        let back = |t: u32| i64::from(now.wrapping_sub(t));
        let st: i64 = used.iter().map(|(t, _)| back(*t)).sum();
        let sx: i64 = used.iter().map(|(_, x)| i64::from(*x)).sum();
        let stt: i64 = used.iter().map(|(t, _)| back(*t) * back(*t)).sum();
        let stx: i64 = used.iter().map(|(t, x)| back(*t) * i64::from(*x)).sum();
        let spread = n * stt - st.pow(2);
        let slope = n * stx - st * sx;
        if slope == 0 {
            return None;
        }
        // x(b) = (sx + slope / spread * (n b - st)) / n, b ticks before now; solved for `point`, and the key was
        // there the RC's lag before its reading was
        let off = i128::from(n * i64::from(point) - sx) * i128::from(spread) / i128::from(slope);
        let b = ((i128::from(st) + off) / i128::from(n)) as i64 + RC_NS * i64::from(per_us) / 1000;
        // (a line that puts it outside the last two milliseconds is noise)
        (0..=i64::from(per_us) * 2000)
            .contains(&b)
            .then(|| now.wrapping_sub(b as u32))
    }
}
