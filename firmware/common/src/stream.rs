//! Depth stream: every key's calibrated depth, sent to the host as it is scanned, for a host program (Linux) that
//! does the clever part itself (analog axes through uinput, fancy binds, logging, plots).
//!
//! It has its own HID interface (input only, usage page 0xFF01), so it never competes with the 64-byte command
//! channel. One frame is one report, `STREAM_REPORT_LEN` bytes, little endian:
//!
//! | offset | size | field                                                                         |
//! |--------|------|-------------------------------------------------------------------------------|
//! | 0      | 4    | frame number (counts scans: a gap is a dropped frame, not a lost key)           |
//! | 4      | 1    | key count (`NUM_KEYS`)                                                         |
//! | 5      | 1    | flags: bit 0 = analog WASD is on, bit 1 = the mouse layer is on                |
//! | 6      | 1    | active profile slot                                                            |
//! | 7      | 1    | 0                                                                              |
//! | 8      | 2 x n | calibrated depth of every key, 0 = rest, 1000 = bottom                         |
//! | 8 + 2n | n / 8 | bitmap of the keys down after rapid trigger and SOCD (raw-mode keys included)   |
//! | 18 + 2n | 4    | board time of the scan, microseconds (wraps every 71 minutes)                   |
//! | 22 + 2n | 1    | why this frame: bit 0 = activity (or the filter is off), bit 1 = heartbeat       |
//! | 23 + 2n | 3    | 0                                                                              |
//!
//! **Activity filter** (`Filter`, off at power-up): with a deadband, a paced scan becomes a frame only if a
//! watched key moved by more than the deadband since the last frame or changed its pressed state, or if
//! `heartbeat` passed without a frame (100 ms by default), so the host can tell "idle" from "gone". Watched keys are
//! those in `stream` or `raw` mode (`keymaps::KeyMode`), or every key if none is.
//!
//! Rate: the host picks a divider (`every` scans, 1 = every scan = 8 kHz). A full-rate frame is 178 bytes, so
//! 1.4 MB/s of the 60 MB/s a high-speed bus carries, 8000 reports a second on an interrupt endpoint polled every
//! microframe. The stream is off at power-up and stops when the host sends `Stream { every: 0 }`; it never delays a
//! keyboard report (the scan task only publishes the latest frame; a slow reader skips frames).

use crate::keytable::NUM_KEYS;

pub const HEADER_LEN: usize = 8;
pub const BITMAP_LEN: usize = NUM_KEYS.div_ceil(8);
pub const TRAILER_LEN: usize = 8;
pub const STREAM_REPORT_LEN: usize = HEADER_LEN + NUM_KEYS * 2 + BITMAP_LEN + TRAILER_LEN;
/// Default heartbeat of the activity filter.
pub const DEFAULT_HEARTBEAT_MS: u16 = 100;

pub mod flag {
    pub const ANALOG_WASD: u8 = 1 << 0;
    pub const MOUSE_LAYER: u8 = 1 << 1;
}

/// Why a frame was sent (`Frame::why`).
pub mod why {
    pub const ACTIVITY: u8 = 1 << 0;
    pub const HEARTBEAT: u8 = 1 << 1;
}

/// Input-only vendor interface, usage page 0xFF01.
#[rustfmt::skip]
pub const STREAM_REPORT_DESCRIPTOR: &[u8] = &[
    0x06, 0x01, 0xFF, // Usage Page (Vendor Defined 0xFF01)
    0x09, 0x01,       // Usage (1)
    0xA1, 0x01,       // Collection (Application)
    0x09, 0x02,       //   Usage (2)
    0x15, 0x00,       //   Logical Minimum (0)
    0x26, 0xFF, 0x00, //   Logical Maximum (255)
    0x75, 0x08,       //   Report Size (8)
    0x95, STREAM_REPORT_LEN as u8, // Report Count
    0x81, 0x02,       //   Input (Data, Variable, Absolute)
    0xC0,             // End Collection
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub seq: u32,
    pub flags: u8,
    pub slot: u8,
    pub depths: [u16; NUM_KEYS],
    pub down: [bool; NUM_KEYS],
    /// Board time of the scan, microseconds.
    pub time_us: u32,
    pub why: u8,
}

impl Frame {
    pub fn encode(&self) -> [u8; STREAM_REPORT_LEN] {
        let mut b = [0u8; STREAM_REPORT_LEN];
        b[0..4].copy_from_slice(&self.seq.to_le_bytes());
        b[4] = NUM_KEYS as u8;
        b[5] = self.flags;
        b[6] = self.slot;
        for (i, d) in self.depths.iter().enumerate() {
            b[HEADER_LEN + 2 * i..HEADER_LEN + 2 * i + 2].copy_from_slice(&d.to_le_bytes());
        }
        let bm = HEADER_LEN + NUM_KEYS * 2;
        for (i, &down) in self.down.iter().enumerate() {
            b[bm + i / 8] |= u8::from(down) << (i % 8);
        }
        let t = bm + BITMAP_LEN;
        b[t..t + 4].copy_from_slice(&self.time_us.to_le_bytes());
        b[t + 4] = self.why;
        b
    }

    pub fn decode(b: &[u8]) -> Option<Self> {
        let b = b.get(..STREAM_REPORT_LEN)?;
        let bm = HEADER_LEN + NUM_KEYS * 2;
        let t = bm + BITMAP_LEN;
        if b[4] as usize != NUM_KEYS || b[7] != 0 || b[t + 5..t + 8].iter().any(|&x| x != 0) {
            return None;
        }
        let mut f = Self {
            seq: u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            flags: b[5],
            slot: b[6],
            depths: [0; NUM_KEYS],
            down: [false; NUM_KEYS],
            time_us: u32::from_le_bytes([b[t], b[t + 1], b[t + 2], b[t + 3]]),
            why: b[t + 4],
        };
        for i in 0..NUM_KEYS {
            f.depths[i] = u16::from_le_bytes([b[HEADER_LEN + 2 * i], b[HEADER_LEN + 2 * i + 1]]);
            f.down[i] = b[bm + i / 8] >> (i % 8) & 1 != 0;
        }
        Some(f)
    }
}

/// Which scans become frames: every `every`-th one, 0 = none.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pacer {
    every: u16,
    count: u16,
}

impl Pacer {
    pub const fn new() -> Self {
        Self { every: 0, count: 0 }
    }

    pub const fn set(&mut self, every: u16) {
        self.every = every;
        self.count = 0;
    }

    pub const fn every(&self) -> u16 {
        self.every
    }

    /// Call once per scan; true when this scan should be streamed.
    pub const fn tick(&mut self) -> bool {
        if self.every == 0 {
            return false;
        }
        self.count += 1;
        if self.count >= self.every {
            self.count = 0;
            true
        } else {
            false
        }
    }
}

/// The activity filter (see the module comment). `deadband` 0 = off: every paced scan is a frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    deadband: u16,
    heartbeat_us: u32,
    last_depths: [u16; NUM_KEYS],
    last_down: [bool; NUM_KEYS],
    last_time: Option<u32>,
}

impl Default for Filter {
    fn default() -> Self {
        Self::new()
    }
}

impl Filter {
    pub const fn new() -> Self {
        Self {
            deadband: 0,
            heartbeat_us: DEFAULT_HEARTBEAT_MS as u32 * 1000,
            last_depths: [0; NUM_KEYS],
            last_down: [false; NUM_KEYS],
            last_time: None,
        }
    }

    /// `deadband` in travel units (0 = filter off), `heartbeat_ms` 0 = no heartbeat.
    pub const fn set(&mut self, deadband: u16, heartbeat_ms: u16) {
        self.deadband = deadband;
        self.heartbeat_us = heartbeat_ms as u32 * 1000;
        self.last_time = None;
    }

    pub const fn deadband(&self) -> u16 {
        self.deadband
    }

    pub const fn heartbeat_ms(&self) -> u16 {
        (self.heartbeat_us / 1000) as u16
    }

    /// For a paced scan at `now_us`: `Some(why)` if it becomes a frame. `watch` = keys whose activity counts
    /// (`None`: every key).
    pub fn check(
        &mut self,
        now_us: u32,
        depths: &[u16; NUM_KEYS],
        down: &[bool; NUM_KEYS],
        watch: Option<&[bool; NUM_KEYS]>,
    ) -> Option<u8> {
        if self.deadband == 0 {
            return Some(why::ACTIVITY);
        }
        let mut activity = false;
        for i in 0..NUM_KEYS {
            if watch.is_some_and(|w| !w[i]) {
                continue;
            }
            if depths[i].abs_diff(self.last_depths[i]) > self.deadband
                || down[i] != self.last_down[i]
            {
                activity = true;
                break;
            }
        }
        let heartbeat = self.heartbeat_us > 0
            && self
                .last_time
                .is_none_or(|t| now_us.wrapping_sub(t) >= self.heartbeat_us);
        if !activity && !heartbeat {
            return None;
        }
        self.last_depths = *depths;
        self.last_down = *down;
        self.last_time = Some(now_us);
        let mut w = 0;
        if activity {
            w |= why::ACTIVITY;
        }
        if heartbeat {
            w |= why::HEARTBEAT;
        }
        Some(w)
    }
}

const _: () = assert!(
    STREAM_REPORT_LEN <= 255,
    "the descriptor's report count is one byte"
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_is_what_the_doc_says() {
        assert_eq!(NUM_KEYS, 76);
        assert_eq!(STREAM_REPORT_LEN, 8 + 152 + 10 + 8);
    }

    #[test]
    fn frame_round_trips() {
        let mut f = Frame {
            seq: 0xDEAD_BEEF,
            flags: flag::ANALOG_WASD,
            slot: 2,
            depths: [0; NUM_KEYS],
            down: [false; NUM_KEYS],
            time_us: 123_456_789,
            why: why::HEARTBEAT,
        };
        for i in 0..NUM_KEYS {
            f.depths[i] = (i * 13 % 1001) as u16;
            f.down[i] = i % 3 == 0;
        }
        assert_eq!(Frame::decode(&f.encode()), Some(f));
        assert_eq!(Frame::decode(&f.encode()[..100]), None);
    }

    #[test]
    fn pacer_divides() {
        let mut p = Pacer::new();
        assert!(!p.tick(), "off at power-up");
        p.set(1);
        assert!((0..5).all(|_| p.tick()));
        p.set(4);
        let hits: Vec<bool> = (0..8).map(|_| p.tick()).collect();
        assert_eq!(hits, [false, false, false, true, false, false, false, true]);
        p.set(0);
        assert!(!p.tick());
    }
}
