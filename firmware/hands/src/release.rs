#![allow(
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    clippy::too_long_first_doc_paragraph,
    clippy::missing_const_for_fn
)]

//! Candidate "v3" release evidence: direction-change detection per key, pooled over the stroke. **Not wired into the
//! engine** (see `docs/depth-strokes.md`, "v3: evaluated"); it exists so that `tests/depthstroke_release_eval.rs` can
//! compare it with the v2 seal on the same traces and noise draws.
//!
//! Per key: a bank of `BANK` one-sided sequential tests (CUSUM on the per-scan fall, driven by the key's own measured
//! noise), one per lift speed `spring / 2^j` (a log-uniform prior over speed: no scale preferred). Each accumulates the
//! log-likelihood ratio of "falling at that speed" against "held" in nats (fixed point, 1024 = one nat), floored at
//! `-FLOOR` (the hold hazard: a held key starts to lift with probability `dt / hold time` per scan, so the evidence of
//! being held saturates at `ln(hold time / dt)`). The key's log-odds of "letting go" is the best hypothesis less `ln BANK`.
//!
//! Pooled: the weighted mean of the keys' log-odds, each key capped at the level at which all but one lifted keys still
//! outweigh one firmly held laggard. The stroke is sealed when the pooled log-odds reaches `ln((1 - e) / e)`, with `e`
//! the false seals per stroke the owner accepts; an arriving key joins the open stroke while the pooled log-odds is
//! below zero (posterior odds 1: equal costs for a merge and a split).

/// Number of lift-speed hypotheses: 100 % of the spring speed, halved each time.
pub const BANK: usize = 7;
const ONE: i64 = 1024;
/// `ln(BANK)` in fixed point.
const LN_BANK: i32 = 1993;
/// Mean time a stroke is held (GUESS: 100 ms), in scans of 125 us.
pub const HOLD_SCANS: u32 = 800;
/// `ln(HOLD_SCANS)` in fixed point: the floor of the hold evidence.
pub const FLOOR: i32 = 6845;
/// False seals accepted per stroke: one per 4 h at 4 strokes/s is 1 in 57,600 (GUESS: rate and duration).
pub const EPS_INV: u32 = 57_600;
/// `ln((1 - e) / e)` in fixed point for `EPS_INV`.
pub const H_SEAL: i32 = 11_224;

/// A key's noise and spring, as the evidence needs them.
#[derive(Clone, Copy, Debug)]
pub struct Model {
    /// Variance of a one-scan difference times 1024^2: `2 (p^2 + 1) / 12` for held-down noise `p` (peak to peak, pm)
    /// read as uniform noise, plus one pm of quantisation.
    s2: i64,
    spring: u32,
    /// Fall from the peak below which the key counts as noise (pm).
    pub guard: u16,
}

impl Model {
    pub fn new(held_p2p_pm: u16, spring: u8, guard: u16) -> Self {
        let p = i64::from(held_p2p_pm);
        Self {
            s2: (2 * (p * p + 1) * ONE * ONE / 12).max(1),
            spring: u32::from(spring.max(1)),
            guard,
        }
    }
}

/// One member key's evidence.
#[derive(Clone, Copy, Debug)]
pub struct KeyEvidence {
    s: [i32; BANK],
    last: u16,
    peak: u16,
}

impl KeyEvidence {
    pub const fn new(d: u16) -> Self {
        Self {
            s: [-FLOOR; BANK],
            last: d,
            peak: d,
        }
    }

    pub fn step(&mut self, d: u16, dt_us: u32, m: &Model) {
        let dt = i64::from(dt_us.clamp(1, 2000));
        let x = (i64::from(self.last) - i64::from(d)) * ONE;
        self.last = d;
        self.peak = self.peak.max(d);
        for (j, s) in self.s.iter_mut().enumerate() {
            let u = (i64::from(m.spring) * ONE) >> j;
            let mu = u * dt / 1000;
            let z = mu * (2 * x - mu) * ONE / (2 * m.s2);
            *s = (i64::from(*s) + z).clamp(i64::from(-FLOOR), 40 * ONE) as i32;
        }
    }

    /// Log-odds of letting go, nats x 1024, floored at the hold evidence. Depth is the secondary evidence: while the key has
    /// not fallen beyond the noise of a held key from its peak, it cannot be above zero.
    pub fn log_odds(&self, m: &Model) -> i32 {
        let best = self.s.iter().copied().max().unwrap_or(-FLOOR) - LN_BANK;
        if self.peak.saturating_sub(self.last) < m.guard {
            best.min(0)
        } else {
            best
        }
    }
}

/// The cap on one key's log-odds in a stroke of `n` keys: all but one lifted keys must outweigh one held at the floor:
/// `(n H + F) / (n - 1)` (a single key: `H`).
pub fn cap(n: usize) -> i32 {
    if n <= 1 {
        H_SEAL
    } else {
        (n as i32 * H_SEAL + FLOOR) / (n as i32 - 1)
    }
}

/// Seal level of the summed evidence of `n` keys (index `n`, nats x 1024): `h` with `n ln(h / n) + n - h = ln e`, the
/// Chernoff bound of a sum of `n` independent evidences whose tails are `e^-x`; `n = 1`: `ln((1 - e) / e)`.
pub const H_SUM: [i32; 9] = [
    0, 11_224, 17_688, 20_061, 22_253, 24_323, 26_303, 28_214, 30_069,
];

/// Sum-pooled evidence of the stroke and its seal level: each key capped so that all but one lifted keys outweigh one held
/// at the floor, then added (several fingers each only beginning to let go add up).
pub fn pooled_sum(log_odds: &[i32]) -> (i32, i32) {
    let n = log_odds.len().min(8);
    let h = H_SUM[n.max(1)];
    let c = if n <= 1 {
        h
    } else {
        (h + FLOOR) / (n as i32 - 1)
    };
    (log_odds.iter().map(|&l| l.min(c)).sum(), h)
}

/// The pooled log-odds of the stroke: the mean of the keys' capped log-odds weighted by engagement.
pub fn pooled(log_odds: &[i32], q: &[u16]) -> i32 {
    let c = cap(log_odds.len());
    let (mut num, mut den) = (0i64, 0i64);
    for (l, &w) in log_odds.iter().zip(q) {
        num += i64::from((*l).min(c)) * i64::from(w);
        den += i64::from(w);
    }
    (num / den.max(1)) as i32
}

#[cfg(test)]
mod tests {
    #![allow(clippy::pedantic, clippy::nursery, clippy::needless_range_loop)]
    use super::*;

    #[test]
    fn the_constants_follow_from_their_formulas() {
        assert_eq!(
            H_SEAL,
            (((1.0 - 1.0 / 57_600.0) * 57_600.0_f64).ln() * 1024.0).round() as i32
        );
        assert_eq!(FLOOR, (f64::from(HOLD_SCANS).ln() * 1024.0).round() as i32);
        let eps = 1.0 / 57_600.0_f64;
        for n in 2..=8usize {
            let (mut lo, mut hi) = (1.0f64, 200.0f64);
            for _ in 0..100 {
                let h = (lo + hi) / 2.0;
                if n as f64 * (h / n as f64).ln() + n as f64 - h > eps.ln() {
                    lo = h
                } else {
                    hi = h
                }
            }
            assert_eq!(H_SUM[n], (lo * 1024.0).round() as i32, "n = {n}");
        }
        assert_eq!(LN_BANK, ((BANK as f64).ln() * 1024.0).round() as i32);
    }
}
