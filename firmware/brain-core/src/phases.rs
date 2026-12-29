//! Where a solver stroke's time goes on the chip, since the brain started: sums small enough to keep for ever, read
//! back as a page of the brain's status (`steno_protocol::dict::detail::solver`, `lykboard-calib brain status`), so
//! one look says whether a slow stroke is the solver's own work, the dictionary and the engine around it, the waits
//! between its goes, or the strokes before it.

use steno_protocol::dict::{Detail, detail::solver as at};

/// One solver stroke as it is measured while it is read ([`crate::steno::Brain`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct Track {
    /// When its first go began, on the stopwatch
    pub began: u64,
    /// Its goes, and what they took together
    pub goes: u32,
    pub going_us: u64,
    /// The longest of them
    pub longest_us: u64,
    /// The solver's counters when it began ([`Counters`])
    pub from: Counters,
}

/// What is counted while strokes are read: the solver's own time, questions, remembered answers and steps, and the
/// page windows' reads and remaps (lexicon, dictionary).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    pub solving_us: u64,
    pub questions: u64,
    pub remembered: u64,
    pub steps: u64,
    pub io: [u64; 4],
}

/// The sums.
#[derive(Clone, Copy, Debug, Default)]
pub struct Phases {
    strokes: u64,
    /// By goes: 1, 2, 3 or 4, 5 to 8, more
    by_goes: [u64; 5],
    max_goes: u32,
    pub out_one_question: u64,
    pub out_several: u64,
    pub cut_short: u64,
    total_us: u64,
    going_us: u64,
    longest_go_us: u64,
    sums: Counters,
    waited: u64,
    wait_us: u64,
    wait_max_us: u64,
}

impl Phases {
    pub const fn new() -> Self {
        Self {
            strokes: 0,
            by_goes: [0; 5],
            max_goes: 0,
            out_one_question: 0,
            out_several: 0,
            cut_short: 0,
            total_us: 0,
            going_us: 0,
            longest_go_us: 0,
            sums: Counters {
                solving_us: 0,
                questions: 0,
                remembered: 0,
                steps: 0,
                io: [0; 4],
            },
            waited: 0,
            wait_us: 0,
            wait_max_us: 0,
        }
    }

    /// A solver stroke's answer is queued at `now` with the counters at `to`.
    pub fn record(&mut self, track: &Track, now: u64, to: &Counters) {
        self.strokes += 1;
        let goes = track.goes.max(1);
        let bucket = match goes {
            1 => 0,
            2 => 1,
            3 | 4 => 2,
            5..=8 => 3,
            _ => 4,
        };
        self.by_goes[bucket] += 1;
        self.max_goes = self.max_goes.max(goes);
        self.total_us += now.saturating_sub(track.began);
        self.going_us += track.going_us;
        self.longest_go_us = self.longest_go_us.max(track.longest_us);
        let from = &track.from;
        self.sums.solving_us += to.solving_us.saturating_sub(from.solving_us);
        self.sums.questions += to.questions.saturating_sub(from.questions);
        self.sums.remembered += to.remembered.saturating_sub(from.remembered);
        self.sums.steps += to.steps.saturating_sub(from.steps);
        for (sum, (to, from)) in self.sums.io.iter_mut().zip(to.io.iter().zip(from.io)) {
            *sum += to.saturating_sub(from);
        }
    }

    /// A stroke waited `us` behind another before its first go.
    pub fn waited(&mut self, us: u64) {
        self.waited += 1;
        self.wait_us += us;
        self.wait_max_us = self.wait_max_us.max(us);
    }

    pub const fn strokes(&self) -> u64 {
        self.strokes
    }

    /// The page for the status. `longest_loop_ms`: the longest the brain's loop was held up (the glue's).
    pub fn page(&self, longest_loop_ms: u32) -> Detail {
        let mut d = Detail::new(at::PAGE);
        let n = self.strokes.max(1);
        // A mean time in tenths of a millisecond
        let tenths = |us: u64, of: u64| us / of.max(1) / 100;
        d.set(at::STROKES, self.strokes);
        d.set(at::MORE_GOES, self.strokes - self.by_goes[0]);
        for (i, &count) in self.by_goes.iter().enumerate() {
            d.set(at::GOES_1 + i, count);
        }
        d.set(at::MAX_GOES, u64::from(self.max_goes));
        d.set(at::OUT_ONE_QUESTION, self.out_one_question);
        d.set(at::OUT_SEVERAL, self.out_several);
        d.set(at::CUT_SHORT, self.cut_short);
        d.set(at::QUESTIONS, self.sums.questions);
        d.set(at::REMEMBERED, self.sums.remembered);
        d.set(at::TOTAL, tenths(self.total_us, n));
        d.set(at::SOLVING, tenths(self.sums.solving_us, n));
        d.set(
            at::TRANSLATING,
            tenths(self.going_us.saturating_sub(self.sums.solving_us), n),
        );
        d.set(
            at::BETWEEN,
            tenths(self.total_us.saturating_sub(self.going_us), n),
        );
        d.set(at::WAITED, self.waited);
        d.set(at::WAIT, tenths(self.wait_us, self.waited));
        d.set(at::WAIT_MAX_MS, self.wait_max_us / 1000);
        d.set(at::STEPS, self.sums.steps / n);
        d.set(at::LEXICON_READS, self.sums.io[0] / n);
        d.set(at::LEXICON_REMAPS_X10, 10 * self.sums.io[1] / n);
        d.set(at::DICT_READS, self.sums.io[2] / n);
        d.set(at::DICT_REMAPS_X10, 10 * self.sums.io[3] / n);
        d.set(at::LONGEST_GO_MS, self.longest_go_us.div_ceil(1000));
        d.set(at::LONGEST_LOOP_MS, u64::from(longest_loop_ms));
        d
    }
}

#[cfg(test)]
mod tests {
    use super::{Counters, Phases, Track};
    use steno_protocol::dict::{Detail, detail::solver as at};

    #[test]
    fn a_page_says_where_the_time_went() {
        let mut p = Phases::new();
        // A stroke read in one go of 12 ms, 9 of them the solver's, with 40 steps
        let from = Counters::default();
        let to = Counters {
            solving_us: 9_000,
            questions: 1,
            remembered: 0,
            steps: 40,
            io: [300, 2, 50, 1],
        };
        p.record(
            &Track {
                began: 1_000,
                goes: 1,
                going_us: 12_000,
                longest_us: 12_000,
                from,
            },
            13_000,
            &to,
        );
        // One read in three goes over 100 ms: 70 ms of goes, 60 of them the solver's
        let later = Counters {
            solving_us: 69_000,
            questions: 4,
            remembered: 1,
            steps: 240,
            io: [900, 4, 150, 2],
        };
        p.record(
            &Track {
                began: 20_000,
                goes: 3,
                going_us: 70_000,
                longest_us: 31_000,
                from: to,
            },
            120_000,
            &later,
        );
        p.out_several += 1;
        p.waited(4_000);
        let d = p.page(42);
        let page = Detail::read(&d.encode(7)).expect("a page");
        assert_eq!(page, d);
        assert_eq!(
            (d.page, d.get(at::STROKES), d.get(at::MORE_GOES)),
            (1, 2, 1)
        );
        assert_eq!(
            [d.get(at::GOES_1), d.get(at::GOES_2), d.get(at::GOES_4)],
            [1, 0, 1]
        );
        assert_eq!(d.get(at::MAX_GOES), 3);
        // Means over the two strokes, in tenths of a millisecond: 56 ms in all, 34.5 solving, 6.5 around it, 15
        // between goes
        assert_eq!(d.get(at::TOTAL), 560);
        assert_eq!(d.get(at::SOLVING), 345);
        assert_eq!(d.get(at::TRANSLATING), 65);
        assert_eq!(d.get(at::BETWEEN), 150);
        assert_eq!((d.get(at::QUESTIONS), d.get(at::REMEMBERED)), (4, 1));
        assert_eq!((d.get(at::STEPS), d.get(at::LEXICON_READS)), (120, 450));
        assert_eq!(
            (d.get(at::LEXICON_REMAPS_X10), d.get(at::DICT_REMAPS_X10)),
            (20, 10)
        );
        assert_eq!(
            (d.get(at::WAITED), d.get(at::WAIT), d.get(at::WAIT_MAX_MS)),
            (1, 40, 4)
        );
        assert_eq!(
            (d.get(at::LONGEST_GO_MS), d.get(at::LONGEST_LOOP_MS)),
            (31, 42)
        );
        assert_eq!(d.get(at::OUT_SEVERAL), 1);
    }
}
