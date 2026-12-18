//! What a run says: latency, loss, stuck keys, duty cycle and energy.

use radio_link::report::Report;

use crate::sim::{Currents, RX_MA, Stats, World};

#[derive(Clone, Copy, Debug, Default)]
pub struct Latency {
    pub n: usize,
    pub p50: f64,
    pub p99: f64,
    pub p999: f64,
    pub max: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Outcome {
    pub seconds: f64,
    pub stats: Stats,
    pub latency: Latency,
    /// Keyboard states the F723 handed over that never reached the host (within `MATCH_WINDOW_US`).
    pub undelivered: usize,
    pub sent: usize,
    pub loss: f64,
    /// The host's last keyboard state equals the F723's.
    pub final_consistent: bool,
    /// The longest a key was down at the host that the F723 did not hold.
    pub max_stuck_ms: f64,
    pub duty: f64,
    pub avg_ma: f64,
    pub retransmit_pct: f64,
    pub connected_pct: f64,
    pub usb_dropped: u64,
}

/// A state not seen at the host this long after the F723 made it is counted lost.
pub const MATCH_WINDOW_US: u64 = 1_000_000;

fn keyboard_only(v: &[(u64, Report)]) -> Vec<(u64, Vec<u8>)> {
    v.iter()
        .filter_map(|(t, r)| match r {
            Report::Keyboard(k) => Some((*t, k.usages().collect())),
            _ => None,
        })
        .collect()
}

pub fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((p * sorted.len() as f64).ceil() as usize).clamp(1, sorted.len()) - 1;
    sorted[i]
}

/// Latencies (ms) of the keyboard states, in order, and the number never seen.
///
/// The F723's states and the host's are aligned as a longest common subsequence (a state matches an equal one that
/// arrived up to `MATCH_WINDOW_US` later), so one state that never arrived cannot drag the matching of the ones after
/// it. Above 40 million cells a greedy forward match is used instead.
pub fn latencies(f723: &[(u64, Report)], host: &[(u64, Report)]) -> (Vec<f64>, usize) {
    let f = keyboard_only(f723);
    let h = keyboard_only(host);
    let (n, m) = (f.len(), h.len());
    let ok = |i: usize, j: usize| {
        h[j].0 >= f[i].0 && h[j].0 - f[i].0 <= MATCH_WINDOW_US && h[j].1 == f[i].1
    };
    let mut out = Vec::new();
    if n * m > 40_000_000 {
        let mut cursor = 0;
        for (i, fi) in f.iter().enumerate() {
            if let Some(j) = (cursor..m).find(|&j| ok(i, j)) {
                out.push((h[j].0 - fi.0) as f64 / 1000.0);
                cursor = j + 1;
            }
        }
        return (out.clone(), n - out.len());
    }
    // dp[i][j]: the longest alignment of f[i..] with h[j..]
    let w = m + 1;
    let mut dp = vec![0u16; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            let best = dp[(i + 1) * w + j].max(dp[i * w + j + 1]);
            dp[i * w + j] = if ok(i, j) {
                best.max(dp[(i + 1) * w + j + 1] + 1)
            } else {
                best
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if ok(i, j) && dp[i * w + j] == dp[(i + 1) * w + j + 1] + 1 {
            out.push((h[j].0 - f[i].0) as f64 / 1000.0);
            i += 1;
            j += 1;
        } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    (out.clone(), n - out.len())
}

/// The longest stretch with a key down at the host that the F723 does not hold.
pub fn max_stuck_ms(f723: &[(u64, Report)], host: &[(u64, Report)]) -> f64 {
    let f = keyboard_only(f723);
    let h = keyboard_only(host);
    let mut times: Vec<u64> = f.iter().map(|e| e.0).chain(h.iter().map(|e| e.0)).collect();
    times.sort_unstable();
    times.dedup();
    let (mut fi, mut hi) = (0, 0);
    let (mut fs, mut hs): (&[u8], &[u8]) = (&[], &[]);
    let mut since: Option<u64> = None;
    let mut worst = 0u64;
    for t in times {
        while fi < f.len() && f[fi].0 <= t {
            fs = &f[fi].1;
            fi += 1;
        }
        while hi < h.len() && h[hi].0 <= t {
            hs = &h[hi].1;
            hi += 1;
        }
        let stuck = hs.iter().any(|u| !fs.contains(u));
        match (stuck, since) {
            (true, None) => since = Some(t),
            (false, Some(s)) => {
                worst = worst.max(t - s);
                since = None;
            }
            _ => {}
        }
    }
    if let (Some(s), Some(&(last, _))) = (since, f.last().max(h.last())) {
        worst = worst.max(last.saturating_sub(s));
    }
    worst as f64 / 1000.0
}

pub fn analyze(w: &World) -> Outcome {
    let seconds = w.t as f64 / 1e6;
    let (mut l, lost) = latencies(&w.f723_log, &w.usb.stream);
    l.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
    let latency = Latency {
        n: l.len(),
        p50: percentile(&l, 0.5),
        p99: percentile(&l, 0.99),
        p999: percentile(&l, 0.999),
        max: l.last().copied().unwrap_or(0.0),
    };
    let sent = l.len() + lost;
    let f = keyboard_only(&w.f723_log);
    let h = keyboard_only(&w.usb.stream);
    let final_consistent = match (f.last(), h.last()) {
        (Some(a), Some(b)) => a.1 == b.1,
        (None, _) => true,
        (Some(a), None) => a.1.is_empty(),
    };
    let s = w.stats;
    let tx_ma = Currents::tx_ma(w.cfg.tx_power);
    let charge_mas = (s.kb_tx_us as f64 * tx_ma + s.kb_rx_us as f64 * RX_MA) / 1e6;
    Outcome {
        seconds,
        stats: s,
        latency,
        undelivered: lost,
        sent,
        loss: if sent == 0 {
            0.0
        } else {
            lost as f64 / sent as f64
        },
        final_consistent,
        max_stuck_ms: max_stuck_ms(&w.f723_log, &w.usb.stream),
        duty: (s.kb_tx_us + s.kb_rx_us) as f64 / w.t.max(1) as f64,
        avg_ma: charge_mas / seconds.max(1e-9),
        retransmit_pct: if s.air_tx == 0 {
            0.0
        } else {
            100.0 * s.air_unanswered as f64 / s.air_tx as f64
        },
        connected_pct: 100.0 * s.connected_us as f64 / w.t.max(1) as f64,
        usb_dropped: w.usb.dropped,
    }
}
