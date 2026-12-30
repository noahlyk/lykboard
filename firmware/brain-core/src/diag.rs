//! The SPI link seen from the brain, for its UART log (`lykboard-calib brain bootlog`): counters, the link's pads
//! sampled while the brain waits for the F723, and a one-line verdict on where a link that never answers stops.
//!
//! The brain's loop calls [`LinkStats::sample`] each time it polls a pending transfer (every ~50 us), so a CS-low
//! window of the F723 (~150 us a frame at 13.5 MHz) is caught most of the time; a count of 0 over many seconds of
//! F723 transfers means the line never moved. The pads come from the GPIO input register: a pure read, the SPI2
//! routing under test is not touched.

/// The brain's GPIOs on the link (rev B, `pcb/brain-pins.md`).
pub mod pin {
    /// IRQ out to the F723 (`BRAIN_IRQ`, U400.14), low: a frame waits.
    pub const IRQ_OUT: u32 = 9;
    /// SPI2 CS in (`BRAIN_CS`, U400.15).
    pub const CS: u32 = 10;
    /// SPI2 MOSI in (`BRAIN_MOSI`, U400.16).
    pub const MOSI: u32 = 11;
    /// SPI2 SCK in (`BRAIN_SCK`, U400.17).
    pub const SCK: u32 = 12;
    /// SPI2 MISO out (`BRAIN_MISO`, U400.18).
    pub const MISO: u32 = 13;
    /// The F723's IRQ in (`HOST_IRQ`, U400.19), low while it clocks a frame.
    pub const HOST_IRQ: u32 = 14;
}

/// Heartbeat lines every second for the first [`FAST_FOR_MS`] of uptime, then every [`SLOW_MS`] (each line holds up
/// the loop a few ms on the 115200 baud UART).
pub const FAST_MS: u32 = 1_000;
pub const SLOW_MS: u32 = 10_000;
pub const FAST_FOR_MS: u32 = 120_000;
/// Arming errors logged one by one; after these only the heartbeat's count.
pub const ERRORS_LOGGED: u32 = 5;

/// The link's pad levels (true = high).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pads {
    pub cs: bool,
    pub sck: bool,
    pub mosi: bool,
    pub miso: bool,
    pub host_irq: bool,
}

impl Pads {
    /// From the ESP32-S3's `GPIO_IN_REG` (GPIO0-31, one bit each).
    pub const fn from_gpio_in(bits: u32) -> Self {
        Self {
            cs: bits & (1 << pin::CS) != 0,
            sck: bits & (1 << pin::SCK) != 0,
            mosi: bits & (1 << pin::MOSI) != 0,
            miso: bits & (1 << pin::MISO) != 0,
            host_irq: bits & (1 << pin::HOST_IRQ) != 0,
        }
    }
}

impl core::fmt::Display for Pads {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let b = |x: bool| u8::from(x);
        write!(
            f,
            "CS {} SCK {} MOSI {} MISO {} HOST_IRQ {}",
            b(self.cs),
            b(self.sck),
            b(self.mosi),
            b(self.miso),
            b(self.host_irq)
        )
    }
}

/// What the brain's side of the link has done since it started.
#[derive(Clone, Copy, Debug, Default)]
pub struct LinkStats {
    /// `spi.transfer` calls that armed the slave
    pub armed: u32,
    /// `spi.transfer` calls that failed (the loop retries after 1 ms)
    pub arm_errors: u32,
    /// Transfers the F723 clocked to the end
    pub done: u32,
    /// Of those, how many held a frame from the F723 (first byte the link's magic)
    pub framed: u32,
    /// Pad samples taken while a transfer was armed
    pub polls: u32,
    /// Samples with CS low, with HOST_IRQ low, with SCK high, and with MISO low while CS was low (the brain driving
    /// MISO: idle it floats high)
    pub cs_low: u32,
    pub host_irq_low: u32,
    pub sck_high: u32,
    pub miso_low_in_cs: u32,
    /// The SPI2 slave's bit count of the last finished transfer (`SPI_SLV_DATA_BITLEN`)
    pub last_bits: u32,
    /// How the last finished transfer from the F723 began
    pub last_head: [u8; 4],
    next_beat_ms: Option<u32>,
}

/// The link's turnaround as the glue's loop times it, for the status (`steno_protocol::dict::detail::link`): how long
/// the slave is not armed after a transfer (what the F723 clocks then gets nothing), and how long the F723 takes to
/// clock a frame the brain's line asked it to fetch.
#[derive(Clone, Copy, Debug, Default)]
pub struct LinkTimes {
    done_at: Option<u64>,
    asked_at: Option<u64>,
    rearm_us: u64,
    rearms: u32,
    rearm_max_us: u64,
    answer_us: u64,
    answers: u32,
    answer_max_us: u64,
    waited_out: u32,
}

impl LinkTimes {
    pub const fn new() -> Self {
        Self {
            done_at: None,
            asked_at: None,
            rearm_us: 0,
            rearms: 0,
            rearm_max_us: 0,
            answer_us: 0,
            answers: 0,
            answer_max_us: 0,
            waited_out: 0,
        }
    }

    /// The slave is armed at `now` (microseconds); `asking`: the brain's line asks the F723 to clock.
    pub fn armed(&mut self, now: u64, asking: bool) {
        if let Some(done) = self.done_at.take() {
            let took = now.saturating_sub(done);
            self.rearm_us += took;
            self.rearms = self.rearms.saturating_add(1);
            self.rearm_max_us = self.rearm_max_us.max(took);
        }
        self.asked_at = asking.then_some(now);
    }

    /// The brain's line asks now, for a frame armed earlier.
    pub fn asked(&mut self, now: u64) {
        self.asked_at.get_or_insert(now);
    }

    /// The F723 clocked the armed frame to its end.
    pub fn done(&mut self, now: u64) {
        if let Some(asked) = self.asked_at.take() {
            let took = now.saturating_sub(asked);
            self.answer_us += took;
            self.answers = self.answers.saturating_add(1);
            self.answer_max_us = self.answer_max_us.max(took);
        }
        self.done_at = Some(now);
    }

    /// The F723 was clocking when the slave was to be armed, and was waited out.
    pub const fn waited_out(&mut self) {
        self.waited_out = self.waited_out.saturating_add(1);
    }

    /// Transfers the F723 began while the slave was not armed (its select was low when the slave was to be armed).
    pub const fn unarmed(&self) -> u32 {
        self.waited_out
    }

    /// The link's part of the status page (the memory's values are the glue's own to add).
    pub fn page(&self, stats: &LinkStats, resent: u32) -> steno_protocol::dict::Detail {
        use steno_protocol::dict::detail::link as at;
        let mut d = steno_protocol::dict::Detail::new(at::PAGE);
        d.set(at::DONE_K, u64::from(stats.done / 1000));
        d.set(at::FRAMED_K, u64::from(stats.framed / 1000));
        d.set(at::REARM_US, self.rearm_us / u64::from(self.rearms.max(1)));
        d.set(at::REARM_MAX_US, self.rearm_max_us);
        d.set(at::ASKED, u64::from(self.answers));
        d.set(
            at::ANSWER_US,
            self.answer_us / u64::from(self.answers.max(1)),
        );
        d.set(at::ANSWER_MAX_US, self.answer_max_us);
        d.set(at::WAITED_OUT, u64::from(self.waited_out));
        d.set(at::RESENT, u64::from(resent));
        d
    }
}

impl LinkStats {
    pub const fn new() -> Self {
        Self {
            armed: 0,
            arm_errors: 0,
            done: 0,
            framed: 0,
            polls: 0,
            cs_low: 0,
            host_irq_low: 0,
            sck_high: 0,
            miso_low_in_cs: 0,
            last_bits: 0,
            last_head: [0; 4],
            next_beat_ms: None,
        }
    }

    /// One more failed arm; true: log this one (the first [`ERRORS_LOGGED`]).
    pub const fn on_arm_error(&mut self) -> bool {
        self.arm_errors = self.arm_errors.saturating_add(1);
        self.arm_errors <= ERRORS_LOGGED
    }

    /// The slave armed; true: the first time.
    pub const fn on_armed(&mut self) -> bool {
        self.armed = self.armed.saturating_add(1);
        self.armed == 1
    }

    /// The pads while a transfer is armed.
    pub const fn sample(&mut self, p: Pads) {
        self.polls = self.polls.saturating_add(1);
        if !p.cs {
            self.cs_low = self.cs_low.saturating_add(1);
            if !p.miso {
                self.miso_low_in_cs = self.miso_low_in_cs.saturating_add(1);
            }
        }
        if !p.host_irq {
            self.host_irq_low = self.host_irq_low.saturating_add(1);
        }
        if p.sck {
            self.sck_high = self.sck_high.saturating_add(1);
        }
    }

    /// A transfer finished with `rx` from the F723 and the slave's bit count; true: the first one.
    pub fn on_done(&mut self, rx: &[u8], bits: u32) -> bool {
        self.done = self.done.saturating_add(1);
        if rx.first() == Some(&steno_protocol::link::MAGIC) {
            self.framed = self.framed.saturating_add(1);
        }
        let n = rx.len().min(4);
        self.last_head = [0; 4];
        self.last_head[..n].copy_from_slice(&rx[..n]);
        self.last_bits = bits;
        self.done == 1
    }

    /// Whether a heartbeat line is due at `now_ms` (uptime); the first comes [`FAST_MS`] after the first call.
    pub const fn beat_due(&mut self, now_ms: u32) -> bool {
        let Some(at) = self.next_beat_ms else {
            self.next_beat_ms = Some(now_ms.wrapping_add(FAST_MS));
            return false;
        };
        // Not yet: `now_ms` is before `at` (a difference past half the range is negative, wrapping)
        if now_ms.wrapping_sub(at) > u32::MAX / 2 {
            return false;
        }
        let every = if now_ms < FAST_FOR_MS {
            FAST_MS
        } else {
            SLOW_MS
        };
        self.next_beat_ms = Some(now_ms.wrapping_add(every));
        true
    }

    /// Where the link stands, in one line, from the counters.
    pub const fn verdict(&self) -> &'static str {
        if self.armed == 0 {
            return if self.arm_errors > 0 {
                "the SPI slave never armed: spi.transfer fails (errors above)"
            } else {
                "the SPI slave never armed"
            };
        }
        if self.done > 0 {
            return if self.framed == 0 {
                "transfers finish but none held an F723 frame: BRAIN_MOSI, or the bits arrive shifted"
            } else if self.miso_low_in_cs == 0 && self.cs_low > 0 {
                "frames come in, but MISO never went low while CS was: the brain does not drive BRAIN_MISO"
            } else {
                "frames come in: the brain's side works (if the F723 still reads ff, look at MISO to the F723)"
            };
        }
        if self.polls == 0 {
            return "armed, not polled yet";
        }
        if self.cs_low == 0 && self.host_irq_low == 0 {
            return "no transfer seen: CS and HOST_IRQ never low (the F723 does not clock now, or both lines open)";
        }
        if self.cs_low == 0 {
            return "HOST_IRQ falls but CS never does: BRAIN_CS open (U300.77 / U400.15) or PA15 not driven";
        }
        if self.sck_high == 0 {
            return "CS low but SCK never high: BRAIN_SCK open (U300.78 / U400.17)";
        }
        "CS and SCK seen, the slave never finished a transfer: SPI2 slave or its DMA"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_links_turnaround_is_timed_from_the_loops_marks() {
        use steno_protocol::dict::detail::link as at;
        let mut t = LinkTimes::new();
        // Armed without asking, clocked 5 ms later, armed again 300 us after that and asking
        t.armed(1_000, false);
        t.done(6_000);
        t.armed(6_300, true);
        // The F723 took 250 us to clock it; then 500 us to arm, not asking, and the line pulled 2 ms into the wait
        t.done(6_550);
        t.armed(7_050, false);
        t.asked(9_050);
        t.asked(9_500);
        t.done(9_450);
        t.waited_out();
        let stats = LinkStats {
            done: 3_456,
            framed: 2_100,
            ..LinkStats::new()
        };
        let d = t.page(&stats, 12);
        assert_eq!((d.get(at::DONE_K), d.get(at::FRAMED_K)), (3, 2));
        assert_eq!((d.get(at::REARM_US), d.get(at::REARM_MAX_US)), (400, 500));
        assert_eq!(
            (
                d.get(at::ASKED),
                d.get(at::ANSWER_US),
                d.get(at::ANSWER_MAX_US)
            ),
            (2, 325, 400)
        );
        assert_eq!((d.get(at::WAITED_OUT), d.get(at::RESENT)), (1, 12));
    }

    const IDLE: Pads = Pads {
        cs: true,
        sck: false,
        mosi: false,
        miso: true,
        host_irq: true,
    };

    #[test]
    fn pads_from_the_input_register() {
        let p = Pads::from_gpio_in((1 << 10) | (1 << 13) | (1 << 14));
        assert_eq!(p, IDLE);
        assert_eq!(alloc::format!("{p}"), "CS 1 SCK 0 MOSI 0 MISO 1 HOST_IRQ 1");
        let all = Pads::from_gpio_in(u32::MAX);
        assert!(all.cs && all.sck && all.mosi && all.miso && all.host_irq);
    }

    #[test]
    fn errors_are_logged_a_few_times_then_counted() {
        let mut s = LinkStats::new();
        let logged = (0..20).filter(|_| s.on_arm_error()).count();
        assert_eq!(logged as u32, ERRORS_LOGGED);
        assert_eq!(s.arm_errors, 20);
        assert_eq!(
            s.verdict(),
            "the SPI slave never armed: spi.transfer fails (errors above)"
        );
    }

    #[test]
    fn heartbeat_every_second_then_every_ten() {
        let mut s = LinkStats::new();
        assert!(!s.beat_due(500));
        assert!(!s.beat_due(1_499));
        assert!(s.beat_due(1_500));
        assert!(!s.beat_due(2_000));
        assert!(s.beat_due(2_600));
        // Late calls do not pile up beats
        assert!(s.beat_due(9_000));
        assert!(!s.beat_due(9_500));
        // After FAST_FOR_MS: every SLOW_MS
        let mut s = LinkStats::new();
        s.beat_due(FAST_FOR_MS);
        assert!(s.beat_due(FAST_FOR_MS + FAST_MS));
        assert!(!s.beat_due(FAST_FOR_MS + FAST_MS + SLOW_MS - 1));
        assert!(s.beat_due(FAST_FOR_MS + FAST_MS + SLOW_MS));
    }

    #[test]
    fn verdicts_point_at_the_line_that_never_moves() {
        let mut s = LinkStats::new();
        assert_eq!(s.verdict(), "the SPI slave never armed");
        assert!(s.on_armed());
        assert!(!s.on_armed());
        assert_eq!(s.verdict(), "armed, not polled yet");
        s.sample(IDLE);
        assert!(s.verdict().starts_with("no transfer seen"));
        s.sample(Pads {
            host_irq: false,
            ..IDLE
        });
        assert!(s.verdict().starts_with("HOST_IRQ falls but CS never"));
        s.sample(Pads {
            cs: false,
            host_irq: false,
            ..IDLE
        });
        assert!(s.verdict().starts_with("CS low but SCK never high"));
        s.sample(Pads {
            cs: false,
            sck: true,
            host_irq: false,
            ..IDLE
        });
        assert!(s.verdict().starts_with("CS and SCK seen"));
        assert_eq!(
            (s.polls, s.cs_low, s.host_irq_low, s.sck_high),
            (4, 2, 3, 1)
        );
        // MISO stayed high while CS was low (the samples above)
        assert!(s.on_done(&[0xFF; 8], 2048));
        assert!(s.verdict().starts_with("transfers finish but none held"));
        assert!(!s.on_done(&[steno_protocol::link::MAGIC, 3, 0, 0, 9], 2048));
        assert_eq!(s.last_head, [steno_protocol::link::MAGIC, 3, 0, 0]);
        assert_eq!((s.done, s.framed, s.last_bits), (2, 1, 2048));
        assert!(s.verdict().contains("does not drive BRAIN_MISO"));
        s.sample(Pads {
            cs: false,
            miso: false,
            ..IDLE
        });
        assert_eq!(s.miso_low_in_cs, 1);
        assert!(
            s.verdict()
                .starts_with("frames come in: the brain's side works")
        );
    }

    #[test]
    fn a_short_transfer_keeps_its_head() {
        let mut s = LinkStats::new();
        s.on_done(&[1, 2], 16);
        assert_eq!(s.last_head, [1, 2, 0, 0]);
    }
}
