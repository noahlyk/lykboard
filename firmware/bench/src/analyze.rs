//! The analyses: pure functions from captured records to a summary (JSON / text) and a CSV table.

use std::collections::BTreeMap;

use steno_common::calib::MIN_SPAN;
use steno_common::debug::Sample;
use steno_common::keytable::KEY_IDS;

use crate::capture::{Capture, period_s};
use crate::json::{Analysis, J, Table, i, n, obj, s};
use crate::stats::{fit, median, online};

fn key_id(k: usize) -> &'static str {
    KEY_IDS.get(k).copied().unwrap_or("?")
}

fn of_key(samples: &[Sample], key: usize) -> Vec<Sample> {
    let mut v: Vec<Sample> = samples
        .iter()
        .filter(|x| x.key as usize == key)
        .copied()
        .collect();
    v.sort_by_key(|x| x.seq);
    v
}

/// Number of jumps in the sequence numbers larger than the usual step (records the ring dropped).
fn seq_gaps(v: &[Sample]) -> usize {
    let steps: Vec<f64> = v
        .windows(2)
        .map(|w| f64::from(w[1].seq.wrapping_sub(w[0].seq)))
        .collect();
    let usual = median(&steps);
    steps.iter().filter(|&&d| d > usual * 1.5).count()
}

/// Effective bits of a 12-bit converter whose noise has RMS `rms` counts: `log2(4096 / (rms * sqrt(12)))`. An ideal
/// 12-bit converter (RMS = 1/sqrt(12) LSB, pure quantisation) gives 12.0; the result is capped there.
pub fn effective_bits(rms: f64) -> f64 {
    let ideal = 1.0 / 12f64.sqrt();
    (4096.0 / (rms.max(ideal) * 12f64.sqrt())).log2()
}

/// Rest noise of one key: counts, never travel (the travel scale needs a calibration, given as `cal` = (rest,
/// bottom) only to express the noise as a share of the travel).
pub fn noise(
    samples: &[Sample],
    key: usize,
    period: f64,
    cal: Option<(u16, u16)>,
) -> Result<Analysis, String> {
    let v = of_key(samples, key);
    if v.len() < 100 {
        return Err(format!(
            "only {} samples of key {key}; need at least 100",
            v.len()
        ));
    }
    let down = v.iter().filter(|x| x.pressed()).count();
    if down > 0 {
        return Err(format!(
            "key {} was down in {down} samples: the noise test needs the key at rest (hands off)",
            key_id(key)
        ));
    }
    let vals: Vec<f64> = v.iter().map(|x| f64::from(x.reading())).collect();
    let o = online(vals.iter().copied());
    let p2p = o.max - o.min;
    let t0 = v[0].seq;
    let ts: Vec<f64> = v
        .iter()
        .map(|x| f64::from(x.seq.wrapping_sub(t0)) * period)
        .collect();
    let drift = fit(&ts, &vals).map_or(0.0, |l| l.slope * 60.0);
    let travel_pct = cal.map(|(r, b)| p2p / f64::from(r.abs_diff(b)).max(1.0) * 100.0);
    let mut table = Table::new(&["seq", "t_s", "reading"]);
    for (x, t) in v.iter().zip(&ts) {
        table.push(vec![
            x.seq.to_string(),
            format!("{t:.6}"),
            x.reading().to_string(),
        ]);
    }
    let mut fields = vec![
        ("key", s(key_id(key))),
        ("index", i(key as i64)),
        ("samples", i(v.len() as i64)),
        ("seq_gaps", i(seq_gaps(&v) as i64)),
        ("mean_counts", n(o.mean())),
        ("rms_counts", n(o.std())),
        ("peak_to_peak_counts", n(p2p)),
        ("min", n(o.min)),
        ("max", n(o.max)),
        ("effective_bits_rms", n(effective_bits(o.std()))),
        (
            "noise_free_bits",
            n((4096.0 / p2p.max(1.0)).log2().min(12.0)),
        ),
        ("drift_counts_per_min", n(drift)),
    ];
    if let Some(p) = travel_pct {
        fields.push(("peak_to_peak_pct_of_travel", n(p)));
    }
    Ok(Analysis {
        summary: obj([
            ("test", s("noise")),
            (
                "result",
                J::Obj(fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()),
            ),
        ]),
        table,
    })
}

/// One key's downstroke against a straight line.
fn sweep_key(key: usize, v: &[Sample], period: f64, table: &mut Table) -> Result<J, String> {
    let t0 = v[0].seq;
    let pts: Vec<(f64, f64)> = v
        .iter()
        .map(|x| {
            (
                f64::from(x.seq.wrapping_sub(t0)) * period,
                f64::from(x.reading()),
            )
        })
        .collect();
    let head = (pts.len() / 20).max(5).min(pts.len());
    let rest = median(&pts[..head].iter().map(|p| p.1).collect::<Vec<_>>());
    let (ext, dev) = pts
        .iter()
        .enumerate()
        .map(|(idx, p)| (idx, (p.1 - rest).abs()))
        .fold((0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
    if dev < f64::from(MIN_SPAN) {
        return Err(format!("moved only {dev:.0} counts"));
    }
    let frac = |idx: usize| (pts[idx].1 - rest).abs() / dev;
    let i1 = (0..=ext).find(|&k| frac(k) >= 0.95).unwrap_or(ext);
    let i0 = (0..=i1).rev().find(|&k| frac(k) <= 0.05).unwrap_or(0);
    if i1 < i0 + 10 {
        return Err(format!(
            "downstroke has only {} samples; press slower",
            i1 - i0 + 1
        ));
    }
    let seg = &pts[i0..=i1];
    let (xs, ys): (Vec<f64>, Vec<f64>) = seg.iter().copied().unzip();
    let line = fit(&xs, &ys).ok_or("downstroke too short to fit")?;
    let resid: Vec<f64> = seg.iter().map(|p| p.1 - line.at(p.0)).collect();
    let max_dev = resid.iter().fold(0.0f64, |a, r| a.max(r.abs()));
    let rms_dev = online(resid.iter().copied()).std();
    for (p, r) in seg.iter().zip(&resid) {
        table.push(vec![
            key_id(key).to_owned(),
            format!("{:.6}", p.0),
            format!("{:.0}", p.1),
            format!("{:.2}", p.1 - r),
        ]);
    }
    Ok(obj([
        ("key", s(key_id(key))),
        ("index", i(key as i64)),
        ("rest", n(rest)),
        ("bottom", n(pts[ext].1)),
        ("span_counts", n(dev)),
        (
            "direction",
            s(if pts[ext].1 > rest {
                "rising"
            } else {
                "falling"
            }),
        ),
        ("segment_samples", i(seg.len() as i64)),
        ("duration_s", n(seg[seg.len() - 1].0 - seg[0].0)),
        ("slope_counts_per_s", n(line.slope)),
        ("r2", n(line.r2)),
        ("max_deviation_counts", n(max_dev)),
        ("max_deviation_pct_of_span", n(max_dev / dev * 100.0)),
        ("rms_deviation_pct_of_span", n(rms_dev / dev * 100.0)),
    ]))
}

/// Reading against time during a slow press, one entry per key that moved: a straight-line fit of the 5 %..95 %
/// downstroke and the deviation from it. Linearity against TIME only means linearity against travel when the press
/// speed is constant (use the jig).
pub fn sweep(samples: &[Sample], only: Option<usize>, period: f64) -> Result<Analysis, String> {
    let mut by_key: BTreeMap<usize, Vec<Sample>> = BTreeMap::new();
    for x in samples {
        by_key.entry(x.key as usize).or_default().push(*x);
    }
    let mut table = Table::new(&["key", "t_s", "reading", "fit"]);
    let (mut keys, mut skipped) = (Vec::new(), Vec::new());
    for (k, mut v) in by_key {
        if only.is_some_and(|o| o != k) {
            continue;
        }
        v.sort_by_key(|x| x.seq);
        match sweep_key(k, &v, period, &mut table) {
            Ok(j) => keys.push(j),
            Err(e) if only.is_some() => return Err(format!("key {}: {e}", key_id(k))),
            Err(_) => skipped.push(s(key_id(k))),
        }
    }
    if keys.is_empty() {
        return Err("no key moved by at least 200 counts in the capture".into());
    }
    Ok(Analysis {
        summary: obj([
            ("test", s("sweep")),
            ("swept", i(keys.len() as i64)),
            ("keys", J::Arr(keys)),
            ("not_moved", J::Arr(skipped)),
        ]),
        table,
    })
}

/// Statistics of the readings at the press and release edges of one key. `cal` = (rest, bottom) from the board's
/// calibration; without it the rest level is the median of the up samples and the bottom the deepest reading.
pub fn repeat(
    samples: &[Sample],
    key: usize,
    decimate: u8,
    cal: Option<(u16, u16)>,
) -> Result<Analysis, String> {
    let v = of_key(samples, key);
    let mut edges: Vec<(u32, f64, bool)> = Vec::new(); // (seq, reading, is_press)
    let mut prev = false;
    for x in &v {
        if x.pressed() != prev {
            edges.push((x.seq, f64::from(x.reading()), x.pressed()));
            prev = x.pressed();
        }
    }
    let presses: Vec<(u32, f64)> = edges.iter().filter(|e| e.2).map(|e| (e.0, e.1)).collect();
    if presses.len() < 2 {
        return Err(format!(
            "only {} presses detected; need at least 2",
            presses.len()
        ));
    }
    let (rest, bottom, source) = match cal {
        Some((r, b)) => (f64::from(r), f64::from(b), "board calibration"),
        None => {
            let ups: Vec<f64> = v
                .iter()
                .filter(|x| !x.pressed())
                .map(|x| f64::from(x.reading()))
                .collect();
            let rest = median(&ups);
            let bottom = v.iter().map(|x| f64::from(x.reading())).fold(rest, |a, b| {
                if (b - rest).abs() > (a - rest).abs() {
                    b
                } else {
                    a
                }
            });
            (rest, bottom, "estimated from the stream")
        }
    };
    let span = (bottom - rest).abs().max(1.0);
    let travel = |r: f64| (r - rest).abs() / span * 1000.0;
    // each release belongs to the press before it
    let mut rows = Vec::new();
    let mut table = Table::new(&[
        "n",
        "press_seq",
        "press_reading",
        "press_travel",
        "release_reading",
        "release_travel",
    ]);
    for (idx, e) in edges.iter().enumerate().filter(|(_, e)| e.2) {
        let rel = edges.get(idx + 1).filter(|n| !n.2);
        rows.push((e.1, rel.map(|r| r.1)));
        table.push(vec![
            rows.len().to_string(),
            e.0.to_string(),
            format!("{:.0}", e.1),
            format!("{:.1}", travel(e.1)),
            rel.map_or(String::new(), |r| format!("{:.0}", r.1)),
            rel.map_or(String::new(), |r| format!("{:.1}", travel(r.1))),
        ]);
    }
    let stat = |xs: Vec<f64>, conv: &dyn Fn(f64) -> f64| {
        let o = online(xs.into_iter().map(conv));
        obj([
            ("n", i(o.n as i64)),
            ("mean", n(o.mean())),
            ("std", n(o.std())),
            ("min", n(o.min)),
            ("max", n(o.max)),
            ("range", n(o.max - o.min)),
        ])
    };
    let act: Vec<f64> = rows.iter().map(|r| r.0).collect();
    let rel: Vec<f64> = rows.iter().filter_map(|r| r.1).collect();
    Ok(Analysis {
        summary: obj([
            ("test", s("repeat")),
            ("key", s(key_id(key))),
            ("index", i(key as i64)),
            ("presses", i(rows.len() as i64)),
            ("rest", n(rest)),
            ("bottom", n(bottom)),
            ("calibration", s(source)),
            (
                "note",
                s(&format!(
                    "the reading is taken at the first recorded sample with the key down: up to {} scans after the edge",
                    decimate.saturating_sub(1) + 1
                )),
            ),
            ("actuation_counts", stat(act.clone(), &|x| x)),
            ("actuation_travel_permille", stat(act, &travel)),
            (
                "release_travel_permille",
                if rel.is_empty() {
                    J::Arr(vec![])
                } else {
                    stat(rel, &travel)
                },
            ),
        ]),
        table,
    })
}

/// Scan time, period and jitter, report latency and the counters, from one `Capture` with stamps and reports.
pub fn scan(c: &Capture) -> Result<Analysis, String> {
    let k = &c.counters;
    if k.scans < 2 || c.stamps.len() < 3 || k.cpu_hz == 0 {
        return Err("too few scans recorded".into());
    }
    let us = 1e6 / f64::from(k.cpu_hz);
    // unwrap the 32-bit cycle counter; consecutive stamps are far less than 2^32 cycles apart
    let mut start = Vec::with_capacity(c.stamps.len());
    let mut acc = i64::from(c.stamps[0].start);
    for (idx, st) in c.stamps.iter().enumerate() {
        if idx > 0 {
            acc += i64::from(st.start.wrapping_sub(c.stamps[idx - 1].start));
        }
        start.push(acc as f64);
    }
    let seqs: Vec<f64> = c.stamps.iter().map(|x| f64::from(x.seq)).collect();
    let line = fit(&seqs, &start).ok_or("not enough stamps to fit the scan clock")?;
    let resid: Vec<f64> = seqs
        .iter()
        .zip(&start)
        .map(|(q, st)| (st - line.at(*q)) * us)
        .collect();
    let jit = online(resid.iter().copied());
    let peak = resid.iter().fold(0.0f64, |a, r| a.max(r.abs()));
    let lens = online(
        c.stamps
            .iter()
            .map(|x| f64::from(x.end.wrapping_sub(x.start)) * us),
    );
    let mean_scan = k.scan_sum as f64 / f64::from(k.scans) * us;
    let mean_period = k.period_sum as f64 / f64::from(k.scans - 1) * us;
    let lat = online(
        c.reports
            .iter()
            .map(|r| f64::from(r.sent.wrapping_sub(r.scan_end)) * us),
    );
    let mut table = Table::new(&["seq", "start_us", "scan_us", "start_residual_us"]);
    for (idx, st) in c.stamps.iter().enumerate() {
        table.push(vec![
            st.seq.to_string(),
            format!("{:.3}", (start[idx] - start[0]) * us),
            format!("{:.3}", f64::from(st.end.wrapping_sub(st.start)) * us),
            format!("{:.3}", resid[idx]),
        ]);
    }
    Ok(Analysis {
        summary: obj([
            ("test", s("scan")),
            ("scans", i(i64::from(k.scans))),
            ("duration_s", n(period_s(k) * f64::from(k.scans))),
            (
                "scan_time_us",
                obj([
                    ("mean", n(mean_scan)),
                    ("min", n(f64::from(k.scan_min) * us)),
                    ("max", n(f64::from(k.scan_max) * us)),
                    ("std_sampled", n(lens.std())),
                ]),
            ),
            (
                "period_us",
                obj([
                    ("mean", n(mean_period)),
                    ("min", n(f64::from(k.period_min) * us)),
                    ("max", n(f64::from(k.period_max) * us)),
                ]),
            ),
            (
                "start_jitter_us",
                obj([
                    ("rms", n(jit.std())),
                    ("peak", n(peak)),
                    ("stamps", i(c.stamps.len() as i64)),
                ]),
            ),
            ("load_pct", n(mean_scan / mean_period * 100.0)),
            ("headroom_us", n(mean_period - f64::from(k.scan_max) * us)),
            ("missed_scans", i(i64::from(k.missed_scans))),
            ("reports_sent", i(i64::from(k.reports_sent))),
            ("reports_overwritten", i(i64::from(k.reports_overwritten))),
            (
                "report_latency_us",
                if lat.n == 0 {
                    J::Arr(vec![])
                } else {
                    obj([
                        ("n", i(lat.n as i64)),
                        ("mean", n(lat.mean())),
                        ("std", n(lat.std())),
                        ("max", n(lat.max)),
                    ])
                },
            ),
            ("dropped_stamps", i(i64::from(k.dropped_stamps))),
        ]),
        table,
    })
}
