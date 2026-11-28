//! Host-side report timing: when do the board's keyboard reports (or the input events the kernel makes of them) arrive
//! on the PC, and how evenly. Constant memory, so a run of hours works: only the running statistics, the histogram
//! and (if asked) a per-gap file are kept.
//!
//! The board sends a keyboard report only when a key changes (the usual NKRO design), so the gaps measured are
//! the gaps between key changes as the host sees them. To measure the polling interval itself drive the keys at a
//! steady, fast rate (the jig in docs/benchmarking.md) or watch the bus with usbmon.

use std::io::{BufWriter, Read, Write};
use std::time::{Duration, Instant};

use crate::json::{Analysis, Table, i, n, obj, s};
use crate::stats::{Hist, Online};

/// Upper bucket edges of the gap histogram, microseconds.
pub const GAP_EDGES_US: [f64; 12] = [
    50.0, 100.0, 120.0, 130.0, 150.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 20_000.0, 100_000.0,
];

/// A stream of event timestamps, nanoseconds on a monotonic or wall clock (only differences are used).
pub trait Events {
    /// The next event, or `None` if none arrived before `deadline`.
    fn next(&mut self, deadline: Instant) -> Result<Option<u64>, String>;
}

/// Keyboard reports from the hidraw node, timestamped when this program reads them.
pub struct HidEvents {
    dev: hidapi::HidDevice,
    _api: hidapi::HidApi,
    start: Instant,
}

impl HidEvents {
    pub fn open() -> Result<Self, String> {
        let (api, dev) = crate::link::open_interface(|d| {
            d.usage_page() == 0x01 && d.usage() == 0x06 || d.interface_number() == 0
        })?;
        Ok(Self {
            dev,
            _api: api,
            start: Instant::now(),
        })
    }
}

impl Events for HidEvents {
    fn next(&mut self, deadline: Instant) -> Result<Option<u64>, String> {
        let mut buf = [0u8; 64];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let ms = left.as_millis().clamp(1, 100) as i32;
            let n = self
                .dev
                .read_timeout(&mut buf, ms)
                .map_err(|e| format!("read: {e}"))?;
            if n > 0 {
                return Ok(Some(self.start.elapsed().as_nanos() as u64));
            }
        }
    }
}

/// Key events from `/dev/input/eventN`, with the kernel's own timestamps (taken in the USB interrupt path, so
/// they leave out this program's scheduling). 64-bit Linux `struct input_event`: 24 bytes.
pub struct EvdevEvents {
    file: std::fs::File,
}

impl EvdevEvents {
    pub fn open(path: &str) -> Result<Self, String> {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NONBLOCK: i32 = 0o4000;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK)
            .open(path)
            .map_err(|e| format!("open {path}: {e} (needs read access to the input node)"))?;
        Ok(Self { file })
    }
}

impl Events for EvdevEvents {
    fn next(&mut self, deadline: Instant) -> Result<Option<u64>, String> {
        const EV_KEY: u16 = 1;
        let mut ev = [0u8; 24];
        loop {
            match self.file.read(&mut ev) {
                Ok(24) => {
                    let sec = i64::from_le_bytes(ev[0..8].try_into().unwrap_or_default());
                    let usec = i64::from_le_bytes(ev[8..16].try_into().unwrap_or_default());
                    let kind = u16::from_le_bytes([ev[16], ev[17]]);
                    let value = i32::from_le_bytes(ev[20..24].try_into().unwrap_or_default());
                    // key down or up; not the autorepeat (value 2), which the kernel generates itself
                    if kind == EV_KEY && value != 2 {
                        return Ok(Some((sec as u64) * 1_000_000_000 + (usec as u64) * 1000));
                    }
                }
                Ok(_) => return Err("short read from the input node".into()),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_micros(200));
                }
                Err(e) => return Err(format!("read: {e}")),
            }
        }
    }
}

/// Gap statistics over a run.
pub struct GapStats {
    pub gaps_us: Online,
    pub hist: Hist,
    pub events: u64,
    prev: Option<u64>,
    first: Option<u64>,
    last: u64,
}

impl Default for GapStats {
    fn default() -> Self {
        Self::new()
    }
}

impl GapStats {
    pub fn new() -> Self {
        Self {
            gaps_us: Online::default(),
            hist: Hist::new(&GAP_EDGES_US),
            events: 0,
            prev: None,
            first: None,
            last: 0,
        }
    }

    /// Adds an event; returns the gap to the previous one in microseconds.
    pub fn push(&mut self, t_ns: u64) -> Option<f64> {
        self.events += 1;
        self.first.get_or_insert(t_ns);
        self.last = t_ns;
        let gap = self.prev.map(|p| t_ns.saturating_sub(p) as f64 / 1000.0);
        if let Some(g) = gap {
            self.gaps_us.push(g);
            self.hist.push(g);
        }
        self.prev = Some(t_ns);
        gap
    }

    pub fn analysis(&self, source: &str) -> Result<Analysis, String> {
        if self.gaps_us.n < 2 {
            return Err(format!(
                "only {} events seen; is anything typing on the board?",
                self.events
            ));
        }
        let g = &self.gaps_us;
        let span_s = self.last.saturating_sub(self.first.unwrap_or(0)) as f64 / 1e9;
        let mut table = Table::new(&["gap_us_bucket", "count", "share_pct"]);
        let mut buckets = Vec::new();
        for (idx, c) in self.hist.counts.iter().enumerate() {
            let share = *c as f64 / g.n as f64 * 100.0;
            table.push(vec![
                self.hist.label(idx),
                c.to_string(),
                format!("{share:.3}"),
            ]);
            buckets.push(obj([
                ("us", s(&self.hist.label(idx))),
                ("count", i(*c as i64)),
                ("pct", n(share)),
            ]));
        }
        Ok(Analysis {
            summary: obj([
                ("test", s("rate")),
                ("source", s(source)),
                ("events", i(self.events as i64)),
                ("duration_s", n(span_s)),
                ("mean_gap_us", n(g.mean())),
                ("std_gap_us", n(g.std())),
                ("min_gap_us", n(g.min)),
                ("worst_gap_us", n(g.max)),
                ("mean_rate_hz", n(1e6 / g.mean())),
                ("histogram", crate::json::J::Arr(buckets)),
            ]),
            table,
        })
    }
}

/// Reads events for `seconds` and returns the statistics; `gaps` receives one `index,t_ms,gap_us` line per gap.
pub fn run(
    src: &mut dyn Events,
    seconds: f64,
    mut gaps: Option<&mut BufWriter<std::fs::File>>,
) -> Result<GapStats, String> {
    let end = Instant::now() + Duration::from_secs_f64(seconds);
    let mut st = GapStats::new();
    let mut t0 = None;
    if let Some(w) = gaps.as_deref_mut() {
        writeln!(w, "index,t_ms,gap_us").map_err(|e| e.to_string())?;
    }
    while let Some(t) = src.next(end)? {
        let base = *t0.get_or_insert(t);
        if let (Some(g), Some(w)) = (st.push(t), gaps.as_deref_mut()) {
            writeln!(w, "{},{:.3},{g:.1}", st.events, (t - base) as f64 / 1e6)
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(st)
}
