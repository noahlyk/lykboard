//! The USB side of the dongle and the host that polls it.
//!
//! The dongle keeps a queue per report kind (`radio-fw/receiver/src/main.rs`: keyboard 16, consumer 8, mouse 8, gamepad 1,
//! a full queue loses its oldest). The host reads one report per kind per poll. A suspended host does not poll; a
//! report then asks for a remote wakeup, which takes `resume_us`.

use std::collections::VecDeque;

use radio_link::report::Report;

#[derive(Clone, Debug)]
pub struct UsbConfig {
    /// The endpoint's poll interval (full speed: 1000 us at best).
    pub poll_us: u64,
    /// From the start of the poll to the report being in the host's hands.
    pub transfer_us: u64,
    /// Remote wakeup to the first poll.
    pub resume_us: u64,
    pub remote_wakeup: bool,
}

impl Default for UsbConfig {
    fn default() -> Self {
        Self {
            poll_us: 1000,
            transfer_us: 100,
            resume_us: 20_000,
            remote_wakeup: true,
        }
    }
}

pub const CAP: [usize; 4] = [16, 8, 8, 1];

#[derive(Debug)]
pub struct Usb {
    pub cfg: UsbConfig,
    q: [VecDeque<(u64, Report)>; 4],
    pub suspended: bool,
    /// When a remote wakeup completes.
    pub resume_at: Option<u64>,
    pub next_poll: u64,
    pub dropped: u64,
    pub pushed: u64,
    /// Remote wakeups asked for while the host was suspended.
    pub wakeups: u64,
    pub max_depth: usize,
    /// What the host received: (time, report).
    pub stream: Vec<(u64, Report)>,
}

fn slot(r: &Report) -> usize {
    match r {
        Report::Keyboard(_) => 0,
        Report::Consumer(_) => 1,
        Report::Mouse(_) => 2,
        Report::Gamepad(_) => 3,
    }
}

impl Usb {
    pub fn new(cfg: UsbConfig) -> Self {
        Self {
            cfg,
            q: Default::default(),
            suspended: false,
            resume_at: None,
            next_poll: 0,
            dropped: 0,
            pushed: 0,
            wakeups: 0,
            max_depth: 0,
            stream: Vec::new(),
        }
    }

    pub fn push(&mut self, r: Report, now: u64) {
        self.pushed += 1;
        let s = slot(&r);
        while self.q[s].len() >= CAP[s] {
            self.q[s].pop_front();
            self.dropped += 1;
        }
        self.q[s].push_back((now, r));
        self.max_depth = self.max_depth.max(self.q[s].len());
        if self.suspended && self.resume_at.is_none() && self.cfg.remote_wakeup {
            self.resume_at = Some(now + self.cfg.resume_us);
            self.wakeups += 1;
        }
    }

    /// The next time something happens here.
    pub fn next_time(&self) -> u64 {
        match (self.suspended, self.resume_at) {
            (true, Some(t)) => t,
            (true, None) => u64::MAX,
            _ => self.next_poll,
        }
    }

    pub fn step(&mut self, now: u64) {
        if self.suspended {
            if self.resume_at.is_some_and(|t| now >= t) {
                self.suspended = false;
                self.resume_at = None;
                self.next_poll = now;
            }
            return;
        }
        for s in 0..4 {
            if self.q[s].front().is_some_and(|e| e.0 <= now) {
                let (_, r) = self.q[s].pop_front().expect("checked");
                self.stream.push((now + self.cfg.transfer_us, r));
            }
        }
        self.next_poll = now + self.cfg.poll_us;
    }

    pub fn clear(&mut self) {
        for q in &mut self.q {
            q.clear();
        }
    }
}

impl Usb {
    /// Reports waiting in the dongle's queues.
    pub fn pending(&self) -> usize {
        self.pushed as usize
    }
}
