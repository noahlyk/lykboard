//! How long the brain takes to answer the strokes its solver reads, since it started: a histogram small enough to
//! keep for ever, read back as percentiles in the brain's status (`steno_protocol::dict::SolverStats`,
//! `lykboard-calib brain status`), so the solver's speed on the chip is a number and not an estimate.

/// The buckets' upper edges, ms: a time falls in the first bucket whose edge it does not pass, and past the last
/// edge in one more bucket.
pub const EDGES_MS: [u16; 23] = [
    1, 2, 3, 4, 6, 8, 10, 15, 20, 30, 40, 50, 60, 80, 100, 150, 200, 300, 500, 750, 1000, 1500,
    2000,
];

/// Times by bucket, the longest, and how many.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    buckets: [u32; EDGES_MS.len() + 1],
    count: u32,
    max_ms: u32,
}

impl Timing {
    pub const fn new() -> Self {
        Self {
            buckets: [0; EDGES_MS.len() + 1],
            count: 0,
            max_ms: 0,
        }
    }

    /// One more time, in microseconds (rounded up to a millisecond).
    pub fn record(&mut self, us: u64) {
        let ms = u32::try_from(us.div_ceil(1000)).unwrap_or(u32::MAX);
        let at = EDGES_MS
            .iter()
            .position(|&edge| ms <= u32::from(edge))
            .unwrap_or(EDGES_MS.len());
        self.buckets[at] = self.buckets[at].saturating_add(1);
        self.count = self.count.saturating_add(1);
        self.max_ms = self.max_ms.max(ms);
    }

    pub const fn count(&self) -> u32 {
        self.count
    }

    pub const fn max_ms(&self) -> u32 {
        self.max_ms
    }

    /// The time `percent` of the times recorded do not pass, ms: the upper edge of its bucket, or the longest time
    /// when that is less (and for the bucket past the last edge). 0 with nothing recorded.
    pub fn percentile(&self, percent: u32) -> u32 {
        if self.count == 0 {
            return 0;
        }
        // The rank of the time asked for, 1-based, rounded up
        let rank = (u64::from(self.count) * u64::from(percent.min(100)))
            .div_ceil(100)
            .max(1);
        let mut seen = 0u64;
        for (at, &n) in self.buckets.iter().enumerate() {
            seen += u64::from(n);
            if seen >= rank {
                return EDGES_MS
                    .get(at)
                    .map_or(self.max_ms, |&edge| u32::from(edge).min(self.max_ms));
            }
        }
        self.max_ms
    }
}

#[cfg(test)]
mod tests {
    use super::Timing;

    #[test]
    fn percentiles_are_bucket_edges_capped_by_the_longest() {
        let mut t = Timing::new();
        assert_eq!((t.count(), t.percentile(50), t.max_ms()), (0, 0, 0));
        // 90 quick strokes, 9 slower, one very slow
        for _ in 0..90 {
            t.record(7_200);
        }
        for _ in 0..9 {
            t.record(35_000);
        }
        t.record(2_600_000);
        assert_eq!(t.count(), 100);
        assert_eq!(t.percentile(50), 8);
        assert_eq!(t.percentile(90), 8);
        assert_eq!(t.percentile(95), 40);
        assert_eq!(t.percentile(99), 40);
        assert_eq!(t.percentile(100), 2600);
        assert_eq!(t.max_ms(), 2600);
        // A single time: every percentile is that time, not its bucket's edge
        let mut one = Timing::new();
        one.record(12_001);
        assert_eq!((one.percentile(50), one.percentile(99)), (13, 13));
    }
}
