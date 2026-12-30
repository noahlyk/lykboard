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

/// What one go at a stroke was made of, on the stopwatch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Go {
    pub took_us: u64,
    /// Of that: the solver's readings, the key groups of a reading, copies of the history
    pub solving_us: u64,
    pub grouping_us: u64,
    pub copying_us: u64,
    /// `steno_protocol::dict::detail::engine::KIND_FIRST` ...
    pub kind: u16,
}

impl Go {
    /// What was none of the three: the dictionary, the translator, the formatter.
    pub const fn rest_us(&self) -> u64 {
        self.took_us
            .saturating_sub(self.solving_us)
            .saturating_sub(self.grouping_us)
            .saturating_sub(self.copying_us)
    }
}

/// Every go at every stroke, the solver's or not, and what the engine does around the solver: the third page of the
/// status (`steno_protocol::dict::detail::engine`). The solver's page counts only the strokes it was asked about;
/// a command that asks how a reading split its keys, a stroke in a mode, a search of the dictionary are not those.
#[derive(Clone, Copy, Debug, Default)]
pub struct EngineTimes {
    goes: u64,
    going_us: u64,
    longest: Go,
    rest_max_us: u64,
    /// Copies of the history made, put back or dropped: how many, how long in all and at most
    pub copies: u64,
    pub copying_us: u64,
    pub copy_max_us: u64,
    pub mode_strokes: u64,
    pub ahead_max_us: u64,
    pub searches: u64,
    pub search_goes: u64,
    pub search_max_us: u64,
    pub resumed: u64,
    /// The overlay's longest single flash write or erase
    pub overlay_flash_max_us: u64,
}

/// The key-group questions the solver was asked ([`crate::steno::Solver::grouping`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Grouping {
    pub asked: u64,
    pub cut: u64,
    pub us: u64,
    pub max_us: u64,
}

/// The longest the glue's loop was held up, by what held it (`detail::engine::CAUSES`), in ms: `Session`'s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Holds {
    /// By the engine page's five causes; the fifth ("anything else") is the longest of the finer ones too
    pub longest_ms: [u32; 5],
    /// By the finer causes of that fifth ([`Self::HELLO`] to [`Self::ARM`], `detail::turn`)
    pub fine_ms: [u32; 7],
    /// Hold-ups of `detail::engine::HOLD_LIMIT_MS` and more
    pub over: u32,
    /// Which was the longest of all: of the five, of all twelve (`detail::turn::CAUSES`), and the uptime then, s
    pub cause: u8,
    pub fine_cause: u8,
    pub at_s: u16,
}

impl Holds {
    pub const STROKE: u8 = 0;
    pub const WORK: u8 = 1;
    pub const OVERLAY: u8 = 2;
    pub const UPDATE: u8 = 3;
    pub const OTHER: u8 = 4;
    /// The finer causes of "anything else": the F723's hello (the session starts again), keys typed by hand, a new
    /// context or keymux's settings (reset, host caps, options), a frame with nothing in it, a line of the UART log,
    /// the status page and the heap's look, arming the slave (the F723 waited out)
    pub const HELLO: u8 = 5;
    pub const KEYS: u8 = 6;
    pub const SETUP: u8 = 7;
    pub const IDLE: u8 = 8;
    pub const LOG: u8 = 9;
    pub const PAGE: u8 = 10;
    pub const ARM: u8 = 11;

    /// The loop was held up for `ms` by `cause`, `now_ms` after the brain started.
    pub fn record(&mut self, cause: u8, ms: u32, now_ms: u32) {
        let fine = cause.min(Self::ARM);
        let at = usize::from(fine.min(Self::OTHER));
        if ms > self.longest_ms.iter().copied().max().unwrap_or(0) {
            self.cause = at as u8;
            self.fine_cause = fine;
            self.at_s = u16::try_from(now_ms / 1000).unwrap_or(u16::MAX);
        }
        self.longest_ms[at] = self.longest_ms[at].max(ms);
        if let Some(held) = self
            .fine_ms
            .get_mut(usize::from(fine.wrapping_sub(Self::HELLO)))
        {
            *held = (*held).max(ms);
        }
        if ms >= steno_protocol::dict::detail::engine::HOLD_LIMIT_MS {
            self.over += 1;
        }
    }
}

impl EngineTimes {
    pub const fn new() -> Self {
        Self {
            goes: 0,
            going_us: 0,
            longest: Go {
                took_us: 0,
                solving_us: 0,
                grouping_us: 0,
                copying_us: 0,
                kind: 0,
            },
            rest_max_us: 0,
            copies: 0,
            copying_us: 0,
            copy_max_us: 0,
            mode_strokes: 0,
            ahead_max_us: 0,
            searches: 0,
            search_goes: 0,
            search_max_us: 0,
            resumed: 0,
            overlay_flash_max_us: 0,
        }
    }

    /// A go at a stroke is over.
    pub fn go(&mut self, go: Go) {
        self.goes += 1;
        self.going_us += go.took_us;
        if go.took_us > self.longest.took_us {
            self.longest = go;
        }
        self.rest_max_us = self.rest_max_us.max(go.rest_us());
    }

    /// A copy of the history was made, put back or dropped in `us`.
    pub fn copied(&mut self, us: u64) {
        self.copies += 1;
        self.copying_us += us;
        self.copy_max_us = self.copy_max_us.max(us);
    }

    /// The longest go so far, in microseconds.
    pub const fn longest_go_us(&self) -> u64 {
        self.longest.took_us
    }

    /// The most one go spent outside the solver and the copies, in microseconds.
    pub const fn rest_max_us(&self) -> u64 {
        self.rest_max_us
    }

    /// The page for the status.
    pub fn page(&self, grouping: &Grouping, holds: &Holds) -> Detail {
        use steno_protocol::dict::detail::engine as at;
        let mut d = Detail::new(at::PAGE);
        let ms = |us: u64| us.div_ceil(1000);
        d.set(at::GOES_10, self.goes.div_ceil(10));
        d.set(at::GO, self.going_us / self.goes.max(1) / 100);
        d.set(at::LONGEST, ms(self.longest.took_us));
        d.set(at::LONGEST_SOLVING, self.longest.solving_us / 1000);
        d.set(at::LONGEST_GROUPING, self.longest.grouping_us / 1000);
        d.set(at::LONGEST_COPYING, self.longest.copying_us / 1000);
        d.set(at::LONGEST_KIND, u64::from(self.longest.kind));
        d.set(at::REST_MAX, ms(self.rest_max_us));
        d.set(at::GROUPS, grouping.asked);
        d.set(at::GROUPS_CUT, grouping.cut);
        d.set(at::GROUPING, ms(grouping.us));
        d.set(at::GROUPING_MAX, ms(grouping.max_us));
        d.set(at::COPIES, self.copies);
        d.set(at::COPYING, ms(self.copying_us));
        d.set(at::COPY_MAX, ms(self.copy_max_us));
        d.set(at::MODE_STROKES, self.mode_strokes);
        d.set(at::AHEAD_MAX, ms(self.ahead_max_us));
        d.set(at::SEARCHES, self.searches);
        d.set(at::SEARCH_GOES, self.search_goes);
        d.set(at::SEARCH_MAX, ms(self.search_max_us));
        d.set(at::RESUMED, self.resumed);
        for (i, &held) in holds.longest_ms.iter().enumerate() {
            d.set(at::HOLD_STROKE + i, u64::from(held));
        }
        d.set(at::HOLDS_OVER, u64::from(holds.over));
        d.set(at::HOLD_CAUSE, u64::from(holds.cause));
        d.set(at::OVERLAY_FLASH_MAX, ms(self.overlay_flash_max_us));
        d
    }
}

#[cfg(test)]
mod tests {
    use super::{EngineTimes, Go, Grouping, Holds};

    #[test]
    fn the_engine_page_says_what_the_longest_go_was_made_of_and_what_held_the_loop() {
        use steno_protocol::dict::detail::engine as at;
        let mut e = EngineTimes::new();
        // A first go of 31 ms, 30 of them the solver's; then a slice of 80 ms: 25 the solver's, 40 key groups, 9 a
        // copy of the history, so 6 ms of everything else
        e.go(Go {
            took_us: 31_000,
            solving_us: 30_000,
            grouping_us: 0,
            copying_us: 0,
            kind: at::KIND_FIRST,
        });
        e.copied(9_000);
        e.go(Go {
            took_us: 80_000,
            solving_us: 25_000,
            grouping_us: 40_000,
            copying_us: 9_000,
            kind: at::KIND_SLICE,
        });
        let grouping = Grouping {
            asked: 3,
            cut: 1,
            us: 52_400,
            max_us: 40_000,
        };
        let mut holds = Holds::default();
        holds.record(Holds::STROKE, 31, 0);
        holds.record(Holds::WORK, 81, 0);
        holds.record(Holds::OVERLAY, 49, 0);
        let d = e.page(&grouping, &holds);
        assert_eq!(steno_protocol::dict::Detail::read(&d.encode(3)), Some(d));
        assert_eq!((d.get(at::GOES_10), d.get(at::GO)), (1, 555));
        assert_eq!(
            [
                d.get(at::LONGEST),
                d.get(at::LONGEST_SOLVING),
                d.get(at::LONGEST_GROUPING),
                d.get(at::LONGEST_COPYING),
                d.get(at::LONGEST_KIND)
            ],
            [80, 25, 40, 9, at::KIND_SLICE]
        );
        assert_eq!(d.get(at::REST_MAX), 6);
        assert_eq!(
            [
                d.get(at::GROUPS),
                d.get(at::GROUPS_CUT),
                d.get(at::GROUPING),
                d.get(at::GROUPING_MAX)
            ],
            [3, 1, 53, 40]
        );
        assert_eq!(
            [d.get(at::COPIES), d.get(at::COPYING), d.get(at::COPY_MAX)],
            [1, 9, 9]
        );
        assert_eq!(
            [
                d.get(at::HOLD_STROKE),
                d.get(at::HOLD_WORK),
                d.get(at::HOLD_OVERLAY)
            ],
            [31, 81, 49]
        );
        assert_eq!(
            (d.get(at::HOLDS_OVER), d.get(at::HOLD_CAUSE)),
            (1, u16::from(Holds::WORK))
        );
        let mut text = alloc::string::String::new();
        steno_protocol::dict::detail::write_engine(&d, &mut text).expect("written");
        assert!(
            text.contains("the longest 80 ms (a slice of a stroke read on) = 25 ms"),
            "{text}"
        );
        assert!(
            text.contains("the longest was work between transfers"),
            "{text}"
        );
    }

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
