//! What the F723 hands the radio: keyboard report changes at known times.

use radio_link::report::Report;
use steno_common::hid::NkroReport;

use crate::rng::Rng;

/// A letter usage 0 to 25.
pub const fn letter(i: u8) -> u8 {
    0x04 + (i % 26)
}

pub fn kb(usages: &[u8]) -> Report {
    let mut r = NkroReport::default();
    for &u in usages {
        r.set(u);
    }
    Report::Keyboard(r)
}

#[derive(Clone, Debug)]
pub enum Workload {
    /// Nothing is typed.
    Idle,
    /// Steno: `rate` chords per second, each 3 to 7 keys going down within `stagger_ms`, held `hold_ms`, then up
    /// within `release_ms`.
    Chords {
        rate_hz: f64,
        stagger_ms: u64,
        hold_ms: (u64, u64),
        release_ms: u64,
    },
    /// QWERTY rolls: keys at `rate_hz`, each held `hold_ms` so that neighbours overlap (n-key rollover).
    Roll { rate_hz: f64, hold_ms: (u64, u64) },
    /// One key held from `at_ms` for `hold_ms`.
    Held { at_ms: u64, hold_ms: u64 },
    /// Gaming: a few keys held for seconds with taps in between.
    Gaming { tap_hz: f64 },
}

impl Workload {
    /// (time in us, report), sorted, covering `[0, duration_ms)`. Always ends with everything up.
    pub fn generate(&self, duration_ms: u64, rng: &mut Rng) -> Vec<(u64, Report)> {
        let mut out: Vec<(u64, Report)> = Vec::new();
        let end = duration_ms * 1000;
        match *self {
            Self::Idle => {}
            Self::Chords {
                rate_hz,
                stagger_ms,
                hold_ms,
                release_ms,
            } => {
                let mut t = 20_000u64;
                while t + 300_000 < end {
                    let n = rng.range(3, 7) as usize;
                    let mut keys: Vec<u8> = Vec::new();
                    while keys.len() < n {
                        let k = letter(rng.range(0, 25) as u8);
                        if !keys.contains(&k) {
                            keys.push(k);
                        }
                    }
                    let mut down: Vec<u8> = Vec::new();
                    let mut at: Vec<(u64, u8)> = keys
                        .iter()
                        .map(|&k| (t + rng.range(0, stagger_ms * 1000), k))
                        .collect();
                    at.sort_unstable();
                    for (tt, k) in &at {
                        down.push(*k);
                        out.push((*tt, kb(&down)));
                    }
                    let last_down = at.last().map_or(t, |a| a.0);
                    let hold = rng.range(hold_ms.0, hold_ms.1) * 1000;
                    let mut ups: Vec<(u64, u8)> = keys
                        .iter()
                        .map(|&k| (last_down + hold + rng.range(0, release_ms * 1000), k))
                        .collect();
                    ups.sort_unstable();
                    for (tt, k) in &ups {
                        down.retain(|d| d != k);
                        out.push((*tt, kb(&down)));
                    }
                    let gap = (1_000_000.0 / rate_hz) as u64;
                    t = ups.last().map_or(t, |u| u.0) + rng.range(gap / 2, gap * 3 / 2);
                }
            }
            Self::Roll { rate_hz, hold_ms } => {
                let mut t = 20_000u64;
                let mut events: Vec<(u64, u8, bool)> = Vec::new();
                while t + 300_000 < end {
                    let k = letter(rng.range(0, 25) as u8);
                    let up = t + rng.range(hold_ms.0, hold_ms.1) * 1000;
                    events.push((t, k, true));
                    events.push((up, k, false));
                    let gap = (1_000_000.0 / rate_hz) as u64;
                    t += rng.range(gap / 2, gap * 3 / 2);
                }
                events.sort_unstable();
                let mut down: Vec<u8> = Vec::new();
                for (tt, k, press) in events {
                    if press {
                        if !down.contains(&k) {
                            down.push(k);
                        }
                    } else {
                        down.retain(|d| *d != k);
                    }
                    out.push((tt, kb(&down)));
                }
            }
            Self::Held { at_ms, hold_ms } => {
                out.push((at_ms * 1000, kb(&[letter(0)])));
                out.push(((at_ms + hold_ms) * 1000, kb(&[])));
            }
            Self::Gaming { tap_hz } => {
                // W and shift held, A and D tapped
                let mut t = 20_000u64;
                out.push((t, kb(&[letter(22), 0xE1])));
                let mut down = vec![letter(22), 0xE1];
                while t + 500_000 < end {
                    t += (1_000_000.0 / tap_hz) as u64 + rng.range(0, 30_000);
                    let k = if rng.chance(0.5) {
                        letter(0)
                    } else {
                        letter(3)
                    };
                    down.push(k);
                    out.push((t, kb(&down)));
                    t += rng.range(40_000, 90_000);
                    down.retain(|d| *d != k);
                    out.push((t, kb(&down)));
                }
                out.push((t + 100_000, kb(&[])));
            }
        }
        out.sort_by_key(|e| e.0);
        // drop what changes nothing, end with everything up
        let mut last: Option<Report> = None;
        out.retain(|(_, r)| {
            let keep = last != Some(*r);
            last = Some(*r);
            keep
        });
        if out.last().is_some_and(|(_, r)| *r != kb(&[])) {
            let t = out.last().map_or(0, |e| e.0) + 50_000;
            out.push((t, kb(&[])));
        }
        out
    }
}
