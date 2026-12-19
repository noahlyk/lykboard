//! `calib stroke ...`: the depth-aware stroke settings of a slot, per-key reach, the measurements from a capture the
//! owner made on purpose, and an offline replay of such a capture through the real engine.
//!
//! There is no strictness, preset or timing setting: the engine reads the owner's hands only through measurement
//! (`stroke reach-from`) and the board's calibration (`calib calibrate`: rest and held-down noise, spring speed).
//! Nothing here records by itself: `stroke reach-from FILE` and `stroke replay FILE` read a file made with
//! `calib stream --csv > FILE` (the owner starts and stops that), and the board's live files are never touched. The
//! settings live in the slot like the rest (`profile save` keeps them).

#![allow(clippy::format_push_string)]

use crate::profiles::{Link, ack, json_str, parse_bool, parse_key, parse_slot, slot_name};
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::protocol::{KEYS_PER_STATUS, REACH_CHUNK, Request, Response};
use steno_common::refs::{DEFAULT_REFS, KeyRefs, Refs, problems};
use steno_common::strokecfg::{DepthStrokeCfg, MAX_REACH, MIN_REACH};
use steno_hands::capture::{Capture, StenoMap};
use steno_hands::depthstroke::{DepthStroke, Levels, how};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrokeCmd {
    Get {
        slot: u8,
    },
    /// Each field only when given.
    Set {
        slot: u8,
        edit: Box<Edit>,
    },
    Reach {
        slot: u8,
    },
    ReachSet {
        slot: u8,
        keys: Vec<(usize, u8)>,
    },
    /// Measure from a capture of normal strokes; with `apply` set it in the slot (RAM only).
    ReachFrom {
        file: String,
        apply: Option<u8>,
    },
    /// Replay a capture through the engine with the settings of `from`'s slot (or the defaults).
    Replay {
        file: String,
        from: Option<u8>,
    },
}

/// The changes `stroke set` makes to a cfg: on or off, and the two measured numbers as a correction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub enabled: Option<bool>,
    pub stop: Option<u8>,
    pub settle: Option<u16>,
    pub reset: bool,
}

impl Edit {
    pub const fn apply(&self, c: &mut DepthStrokeCfg) {
        if let Some(v) = self.enabled {
            c.enabled = v;
        }
        if let Some(v) = self.stop {
            c.stop = v;
        }
        if let Some(v) = self.settle {
            c.settle = v;
        }
    }
}

pub const USAGE: &str = "\
stroke commands (depth-aware steno strokes, off by default; RAM only until `profile save <slot>`):
  stroke get <slot>                        on or off, the measured numbers, and every key's reference frame with its problems
  stroke set <slot> [--enable on|off] [--reset on]
                    [--stop TENTHS_MS] [--settle PM]   (corrections of the two measured numbers; prefer `reach-from --apply`)
  stroke reach <slot>                      each steno key's reach (percent of travel)
  stroke reach-set <slot> KEY=PCT[,KEY=PCT...]   (a correction of a wrong measurement)
  stroke reach-from FILE [--apply <slot>]  measure reach, slow press and settle from a capture of normal strokes (`calib stream --csv > FILE`)
  stroke replay FILE [--from <slot>]       run a capture through the engine, per stroke which keys were in and why";

fn parse_edit(flags: &[(&str, &str)]) -> Result<Edit, String> {
    let mut e = Edit::default();
    for (f, v) in flags {
        let n = |what: &str| {
            v.parse::<u32>()
                .map_err(|_| format!("{f}: {what} must be a number"))
        };
        match *f {
            "--enable" => e.enabled = Some(parse_bool(f, v)?),
            "--reset" => e.reset = parse_bool(f, v)?,
            "--stop" => {
                e.stop = Some(
                    u8::try_from(n("tenths of a millisecond")?)
                        .ok()
                        .filter(|p| (1..=100).contains(p))
                        .ok_or("--stop: 1..100")?,
                );
            }
            "--settle" => {
                e.settle = Some(
                    u16::try_from(n("thousandths")?)
                        .ok()
                        .filter(|p| *p <= 400)
                        .ok_or("--settle: 0..400")?,
                );
            }
            _ => return Err(format!("unknown option {f}")),
        }
    }
    Ok(e)
}

pub fn parse(words: &[&str], flags: &[(&str, &str)]) -> Result<StrokeCmd, String> {
    match words {
        ["get", s] if flags.is_empty() => Ok(StrokeCmd::Get {
            slot: parse_slot(s)?,
        }),
        ["set", s] => Ok(StrokeCmd::Set {
            slot: parse_slot(s)?,
            edit: Box::new(parse_edit(flags)?),
        }),
        ["reach", s] if flags.is_empty() => Ok(StrokeCmd::Reach {
            slot: parse_slot(s)?,
        }),
        ["reach-set", s, list] if flags.is_empty() => {
            let mut keys = Vec::new();
            for item in list.split(',') {
                let (k, p) = item.split_once('=').ok_or("reach-set: KEY=PERCENT")?;
                let p: u8 = p.parse().map_err(|_| "reach-set: percent is a number")?;
                if !(MIN_REACH..=MAX_REACH).contains(&p) {
                    return Err(format!("reach-set: {MIN_REACH}..={MAX_REACH} percent"));
                }
                keys.push((parse_key(k)?, p));
            }
            Ok(StrokeCmd::ReachSet {
                slot: parse_slot(s)?,
                keys,
            })
        }
        ["reach-from", file] => {
            let mut apply = None;
            for (f, v) in flags {
                match *f {
                    "--apply" => apply = Some(parse_slot(v)?),
                    _ => return Err(format!("reach-from: unknown option {f}")),
                }
            }
            Ok(StrokeCmd::ReachFrom {
                file: (*file).to_owned(),
                apply,
            })
        }
        ["replay", file] => {
            let mut from = None;
            for (f, v) in flags {
                match *f {
                    "--from" => from = Some(parse_slot(v)?),
                    _ => return Err(format!("replay: unknown option {f}")),
                }
            }
            Ok(StrokeCmd::Replay {
                file: (*file).to_owned(),
                from,
            })
        }
        _ => Err(
            "stroke: get | set | reach | reach-set | reach-from | replay (see `calib help`)".into(),
        ),
    }
}

fn read_cfg(link: &dyn Link, slot: u8) -> Result<DepthStrokeCfg, String> {
    let mut cfg = match link.call(Request::GetStroke { slot })? {
        Response::Stroke { cfg, .. } => cfg,
        Response::Ack { status, .. } => return Err(format!("board refused: {status:?}")),
        other => return Err(format!("unexpected answer {other:?}")),
    };
    let mut first = 0usize;
    while first < NUM_KEYS {
        match link.call(Request::GetReach {
            slot,
            first: first as u8,
        })? {
            Response::Reach { count, values, .. } if count > 0 => {
                cfg.reach[first..first + count as usize].copy_from_slice(&values[..count as usize]);
                first += count as usize;
            }
            other => return Err(format!("unexpected answer {other:?}")),
        }
    }
    Ok(cfg)
}

/// Every key's reference frame as the board has it: calibration (rest, bottom, both noises) and spring speeds.
/// Uncalibrated or unreadable keys are the defaults, flagged.
pub fn read_refs(link: &dyn Link) -> Result<Refs, String> {
    let mut refs = DEFAULT_REFS;
    let speeds = link.spring_speeds();
    for first in (0..NUM_KEYS).step_by(KEYS_PER_STATUS) {
        match link.call(Request::KeyStatus { first: first as u8 })? {
            Response::KeyStatus { count, keys, .. } => {
                for (n, k) in keys[..count as usize].iter().enumerate() {
                    let i = first + n;
                    let spring = speeds.map_or(0, |s| s[i]);
                    if k.flags & steno_common::protocol::flag::CALIBRATED != 0 {
                        refs[i] =
                            KeyRefs::from_parts(k.rest, k.bottom, k.noise, k.noise_bottom, spring);
                    } else {
                        refs[i].spring = spring;
                    }
                }
            }
            other => return Err(format!("unexpected answer {other:?}")),
        }
    }
    Ok(refs)
}

fn cfg_text(slot: u8, c: &DepthStrokeCfg, refs: Option<&Refs>) -> String {
    let mut out = format!(
        "slot {slot} ({}): depth strokes {}\n  a deliberate press takes {} tenths of a millisecond to stop, a held key settles {} thousandths of its reach (defaults until `reach-from --apply` measured them)\n",
        slot_name(slot),
        if c.enabled { "ON" } else { "off" },
        c.stop,
        c.settle,
    );
    let Some(refs) = refs else {
        return out;
    };
    let map = StenoMap::LYK;
    out.push_str(
        "  key    reach  touch  regular  settles  rest-noise held-noise spring  problems\n",
    );
    let mut flagged = 0;
    for k in (0..NUM_KEYS).filter(|&k| map.is_steno(k)) {
        let r = &refs[k];
        let lv = Levels::of(c, r, k);
        let probs: Vec<&str> = problems(r).into_iter().flatten().collect();
        if !probs.is_empty() {
            flagged += 1;
        }
        out.push_str(&format!(
            "  {:<6} {:>4} {:>6} {:>8} {:>8} {:>10} {:>10} {:>6}  {}\n",
            KEY_IDS[k],
            lv.reach,
            lv.lo,
            lv.regular,
            lv.margin,
            r.noise,
            r.held_in_use(),
            r.spring_speed(),
            probs.join("; ")
        ));
    }
    out.push_str(&format!(
        "  depths and noise in thousandths of the key's travel, spring in thousandths per ms; {flagged} steno keys have problems (the engine uses the stated defaults for them)\n"
    ));
    out
}

fn cfg_json(slot: u8, c: &DepthStrokeCfg) -> String {
    format!(
        "{{\"ok\":true,\"slot\":{slot},\"enabled\":{},\"stop\":{},\"settle\":{},\"note\":{}}}\n",
        c.enabled,
        c.stop,
        c.settle,
        json_str("no dial, window or policy: the engine reads measurements only")
    )
}

fn write_reach(link: &dyn Link, slot: u8, reach: &[u8; NUM_KEYS]) -> Result<(), String> {
    let mut first = 0usize;
    while first < NUM_KEYS {
        let count = (NUM_KEYS - first).min(REACH_CHUNK);
        let mut values = [MAX_REACH; REACH_CHUNK];
        values[..count].copy_from_slice(&reach[first..first + count]);
        ack(
            link,
            Request::SetReach {
                slot,
                first: first as u8,
                count: count as u8,
                values,
            },
        )?;
        first += count;
    }
    Ok(())
}

pub fn run(link: &dyn Link, cmd: &StrokeCmd, json: bool) -> Result<String, String> {
    match cmd {
        StrokeCmd::Get { slot } => {
            let c = read_cfg(link, *slot)?;
            Ok(if json {
                cfg_json(*slot, &c)
            } else {
                cfg_text(*slot, &c, read_refs(link).ok().as_ref())
            })
        }
        StrokeCmd::Set { slot, edit } => {
            let mut c = read_cfg(link, *slot)?;
            edit.apply(&mut c);
            c.validate().map_err(str::to_owned)?;
            ack(
                link,
                Request::SetStroke {
                    slot: *slot,
                    cfg: c,
                    reset: edit.reset,
                },
            )?;
            Ok(if json {
                cfg_json(*slot, &c)
            } else {
                format!(
                    "{}(RAM only; `profile save {}` keeps it)\n",
                    cfg_text(*slot, &c, None),
                    slot_name(*slot)
                )
            })
        }
        StrokeCmd::Reach { slot } => {
            let c = read_cfg(link, *slot)?;
            let map = StenoMap::LYK;
            let mut out = String::new();
            for k in (0..NUM_KEYS).filter(|&k| map.is_steno(k)) {
                out.push_str(&format!("{} {}\n", KEY_IDS[k], c.reach[k]));
            }
            Ok(out)
        }
        StrokeCmd::ReachSet { slot, keys } => {
            let mut c = read_cfg(link, *slot)?;
            for &(k, p) in keys {
                c.reach[k] = p;
            }
            write_reach(link, *slot, &c.reach)?;
            Ok(format!(
                "slot {slot}: {} keys set (RAM only; `profile save` keeps it)\n",
                keys.len()
            ))
        }
        StrokeCmd::ReachFrom { file, apply } => {
            let frames = read_capture(file)?;
            let slot_cfg = match apply {
                Some(slot) => Some(read_cfg(link, *slot)?),
                None => None,
            };
            let m = measure(&frames);
            let mut out = String::from("key   presses  shallowest deliberate peak -> reach\n");
            for (k, r) in m.keys.iter().enumerate() {
                if let Some((n, peak, reach)) = r {
                    out.push_str(&format!(
                        "{:<5} {n:>7}  {:>25.0} -> {reach}\n",
                        KEY_IDS[k], peak
                    ));
                }
            }
            out.push_str(&format!(
                "stopping time of a deliberate press: {} tenths of a millisecond (from {} presses); settling: {} thousandths of the reach\n",
                m.stop,
                m.presses,
                m.settle
            ));
            if let (Some(slot), Some(mut c)) = (apply, slot_cfg) {
                let mut changed = 0;
                for (k, r) in m.keys.iter().enumerate() {
                    if let Some((_, _, reach)) = r {
                        c.reach[k] = *reach;
                        changed += 1;
                    }
                }
                if m.presses >= MIN_PRESSES {
                    c.stop = m.stop;
                    c.settle = m.settle;
                }
                c.validate().map_err(str::to_owned)?;
                write_reach(link, *slot, &c.reach)?;
                ack(
                    link,
                    Request::SetStroke {
                        slot: *slot,
                        cfg: c,
                        reset: false,
                    },
                )?;
                out.push_str(&format!(
                    "{changed} keys set in slot {slot} (RAM only; `profile save` keeps it)\n"
                ));
            } else {
                out.push_str("(not applied: add --apply <slot>)\n");
            }
            Ok(out)
        }
        StrokeCmd::Replay { file, from } => {
            let (mut c, refs) = match from {
                Some(slot) => (read_cfg(link, *slot)?, read_refs(link)?),
                None => (DepthStrokeCfg::OFF, DEFAULT_REFS),
            };
            c.enabled = true;
            c.validate().map_err(str::to_owned)?;
            Ok(replay_text(&read_capture(file)?, &c, &refs))
        }
    }
}

/// One frame of a capture: time and the depth of every key.
pub struct CapFrame {
    pub time_us: u32,
    pub depth: [u16; NUM_KEYS],
}

/// `calib stream --csv` lines: `seq,time_us,slot,flags,depth0..`
pub fn parse_capture(text: &str) -> Result<Vec<CapFrame>, String> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let f: Vec<&str> = line.trim().split(',').collect();
        if f.len() != 4 + NUM_KEYS || f[0].parse::<u32>().is_err() {
            continue; // headers, summaries
        }
        let mut depth = [0u16; NUM_KEYS];
        for (d, s) in depth.iter_mut().zip(&f[4..]) {
            *d = s
                .parse()
                .map_err(|_| format!("line {}: bad depth {s:?}", n + 1))?;
        }
        out.push(CapFrame {
            time_us: f[1]
                .parse()
                .map_err(|_| format!("line {}: bad time", n + 1))?,
            depth,
        });
    }
    if out.len() < 100 {
        return Err("capture has fewer than 100 frames (make it with `calib stream --csv`)".into());
    }
    Ok(out)
}

fn read_capture(file: &str) -> Result<Vec<CapFrame>, String> {
    parse_capture(&std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?)
}

/// Presses a key needs in a capture before it says anything about it.
pub const MIN_PRESSES: usize = 8;
/// A rise past this (thousandths of travel) starts a press in the capture, and a fall below half of it ends one.
const PRESS_START: u16 = 300;
/// A press whose peak is under this is a touch, not a deliberate press.
const DELIBERATE: f64 = 450.0;

/// What a capture says about the owner's presses.
pub struct Measured {
    /// Per steno key: presses, shallowest deliberate peak (10th percentile), the reach it makes.
    pub keys: Vec<Option<(usize, f64, u8)>>,
    /// How long a deliberate press takes to stop, tenths of a millisecond (median over presses): the distance it still
    /// covers after its fastest moment divided by that speed.
    pub stop: u8,
    /// How far a key relaxes from its peak onto its plateau: 90th percentile, thousandths of the key's reach.
    pub settle: u16,
    pub presses: usize,
}

fn percentile(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[(((v.len() - 1) as f64) * p).round() as usize]
}

/// Measures the owner's presses from a capture: reach per key, the slowest deliberate descent and the settling. Only
/// keys with at least [`MIN_PRESSES`] presses give a reach; the two global numbers pool every key.
pub fn measure(frames: &[CapFrame]) -> Measured {
    let map = StenoMap::LYK;
    let prior = steno_common::strokecfg::default_reach();
    let mut keys = vec![None; NUM_KEYS];
    let (mut stops, mut settles, mut presses) = (Vec::new(), Vec::new(), 0usize);
    for k in (0..NUM_KEYS).filter(|&k| map.is_steno(k)) {
        // episodes: (frame range, peak)
        let mut eps: Vec<(usize, usize, u16)> = Vec::new();
        let mut cur: Option<(usize, u16)> = None;
        for (i, f) in frames.iter().enumerate() {
            let d = f.depth[k];
            match &mut cur {
                Some((_, peak)) => {
                    *peak = (*peak).max(d);
                    if d < PRESS_START / 2 {
                        let (s, p) = cur.take().unwrap();
                        eps.push((s, i, p));
                    }
                }
                None if d >= PRESS_START => cur = Some((i, d)),
                None => {}
            }
        }
        let mut peaks: Vec<f64> = eps
            .iter()
            .filter(|e| f64::from(e.2) >= DELIBERATE)
            .map(|e| f64::from(e.2))
            .collect();
        let reach_pm = if peaks.len() >= MIN_PRESSES {
            let shallow = percentile(&mut peaks, 0.1);
            let reach = (shallow / 10.0)
                .round()
                .clamp(f64::from(MIN_REACH), f64::from(MAX_REACH)) as u8;
            keys[k] = Some((peaks.len(), shallow, reach));
            f64::from(reach) * 10.0
        } else {
            f64::from(prior[k]) * 10.0
        };
        for &(s, e, peak) in &eps {
            if f64::from(peak) < DELIBERATE {
                continue;
            }
            presses += 1;
            // stopping time: from the frame of the fastest rise, the distance still to go to the peak over that speed
            let mut best = (0.0f64, s);
            for i in s + 1..=e {
                let dt = f64::from(frames[i].time_us.wrapping_sub(frames[i - 1].time_us)) / 1000.0;
                if dt > 0.0 {
                    let v =
                        (f64::from(frames[i].depth[k]) - f64::from(frames[i - 1].depth[k])) / dt;
                    if v > best.0 {
                        best = (v, i);
                    }
                }
            }
            if best.0 > 0.0 {
                let left = f64::from(peak) - f64::from(frames[best.1].depth[k]);
                stops.push((left / best.0).max(0.0));
            }
            // plateau: the median from the peak until the key has fallen to 80 % of it
            let ip = (s..=e).find(|&i| frames[i].depth[k] == peak).unwrap_or(s);
            let plateau: Vec<f64> = (ip..=e)
                .take_while(|&i| f64::from(frames[i].depth[k]) >= 0.8 * f64::from(peak))
                .map(|i| f64::from(frames[i].depth[k]))
                .collect();
            if plateau.len() >= 5 {
                let mut p = plateau;
                let med = percentile(&mut p, 0.5);
                settles.push((f64::from(peak) - med) / reach_pm * 1000.0);
            }
        }
    }
    let stop = if stops.len() >= MIN_PRESSES {
        (percentile(&mut stops, 0.5) * 10.0)
            .round()
            .clamp(1.0, 100.0) as u8
    } else {
        steno_common::strokecfg::DEFAULT_STOP
    };
    let settle = if settles.len() >= MIN_PRESSES {
        percentile(&mut settles, 0.9).round().clamp(0.0, 400.0) as u16
    } else {
        steno_common::strokecfg::DEFAULT_SETTLE
    };
    Measured {
        keys,
        stop,
        settle,
        presses,
    }
}

/// A stroke of the replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replayed {
    pub t_us: u32,
    pub bits: u32,
    pub lines: Vec<String>,
}

fn how_text(h: u8) -> &'static str {
    match h {
        how::DEPTH => "arrived: reached the depth asked of it",
        how::PROJECTED => {
            "arrived: slowing down, and its stopping distance reaches the depth asked of it"
        }
        how::GROUP => "arrived: held still with others, together one regular press",
        how::SHALLOW => "left: never got the depth asked of it",
        _ => "?",
    }
}

/// The capture through the engine with `cfg` and `refs`, and through the fixed 90 / 85 % rule for comparison.
pub fn replay(
    frames: &[CapFrame],
    cfg: &DepthStrokeCfg,
    refs: &Refs,
) -> (Vec<Replayed>, Vec<(u32, u32)>) {
    let map = StenoMap::LYK;
    let (mut ds, mut cap) = (DepthStroke::new(), Capture::new(map));
    let mut down = [false; NUM_KEYS];
    let mut new = Vec::new();
    for f in frames {
        let virt = *ds.step(cfg, refs, &map, &f.depth, f.time_us);
        let ms = f.time_us / 1000;
        for pass in [false, true] {
            for i in 0..NUM_KEYS {
                if !map.is_steno(i) || virt[i] == down[i] || virt[i] != pass {
                    continue;
                }
                down[i] = virt[i];
                if virt[i] {
                    cap.press_at(i, ms);
                } else if let Some(bits) = cap.release_at(i, ms) {
                    let mut lines = Vec::new();
                    if let Some(tr) = ds.take_trace() {
                        lines.push(format!(
                            "    sealed when {} / 1000 of the hand's weight had let go (at 500)",
                            tr.z
                        ));
                        for (i, e) in tr.keys[..(tr.n + tr.left) as usize].iter().enumerate() {
                            lines.push(format!(
                                "    {:<5} {} (deepest {} of 1000 of its reach, asked {}{})",
                                KEY_IDS[e.key as usize],
                                how_text(e.how),
                                e.peak,
                                e.ask,
                                if i < tr.n as usize {
                                    format!(", {} let go", e.release)
                                } else {
                                    String::new()
                                },
                            ));
                        }
                    }
                    new.push(Replayed {
                        t_us: f.time_us,
                        bits,
                        lines,
                    });
                }
            }
        }
    }
    // The fixed rule: down at 90 %, up at 85 %, a stroke when every key is up
    let (mut cap, mut old_down) = (Capture::new(map), [false; NUM_KEYS]);
    let mut old = Vec::new();
    for f in frames {
        for i in (0..NUM_KEYS).filter(|&i| map.is_steno(i)) {
            let d = f.depth[i];
            let now = if old_down[i] { d >= 850 } else { d >= 900 };
            if now == old_down[i] {
                continue;
            }
            old_down[i] = now;
            if now {
                cap.press_at(i, f.time_us / 1000);
            } else if let Some(b) = cap.release_at(i, f.time_us / 1000) {
                old.push((f.time_us, b));
            }
        }
    }
    (new, old)
}

fn bits_text(bits: u32) -> String {
    let map = StenoMap::LYK;
    let mut keys: Vec<&str> = (0..NUM_KEYS)
        .filter(|&k| map.bits(k) != 0 && map.bits(k) & bits == map.bits(k))
        .map(|k| KEY_IDS[k])
        .collect();
    keys.dedup();
    format!("{bits:#08x} [{}]", keys.join(" "))
}

pub fn replay_text(frames: &[CapFrame], cfg: &DepthStrokeCfg, refs: &Refs) -> String {
    let (new, old) = replay(frames, cfg, refs);
    let mut out = format!(
        "replay: {} frames, {:.1} s; depth strokes {} strokes, fixed 90/85 rule {} strokes\n",
        frames.len(),
        f64::from(
            frames
                .last()
                .unwrap()
                .time_us
                .wrapping_sub(frames[0].time_us)
        ) / 1e6,
        new.len(),
        old.len()
    );
    for (i, s) in new.iter().enumerate() {
        out.push_str(&format!(
            "{:>4}  t={:.3}s  {}\n",
            i + 1,
            f64::from(s.t_us) / 1e6,
            bits_text(s.bits)
        ));
        for l in &s.lines {
            out.push_str(l);
            out.push('\n');
        }
        let twin = old.iter().find(|(t, _)| t.abs_diff(s.t_us) < 80_000);
        match twin {
            Some((t, b)) if *b == s.bits => {
                out.push_str(&format!(
                    "      fixed rule: the same stroke, {:+.1} ms\n",
                    f64::from(*t) / 1000.0 - f64::from(s.t_us) / 1000.0
                ));
            }
            Some((t, b)) => out.push_str(&format!(
                "      fixed rule: {} at {:.3}s\n",
                bits_text(*b),
                f64::from(*t) / 1e6
            )),
            None => out.push_str("      fixed rule: none\n"),
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::suboptimal_flops, clippy::cast_precision_loss)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use steno_common::service::{Handled, ProfileService};

    /// The real service behind the link.
    struct Fake(RefCell<ProfileService>);
    impl Link for Fake {
        fn call(&self, req: Request) -> Result<Response, String> {
            match self.0.borrow_mut().handle(&req) {
                Handled::Reply(r) => Ok(r),
                other => Err(format!("{other:?}")),
            }
        }
    }
    fn fake() -> Fake {
        Fake(RefCell::new(ProfileService::from_page(
            &[0xFF; steno_common::profile::PAGE_BYTES],
        )))
    }
    fn go(f: &Fake, args: &str) -> Result<String, String> {
        let a: Vec<String> = args.split_whitespace().map(str::to_owned).collect();
        let (words, flags) = crate::profiles::split_pub(&a)?;
        run(f, &parse(&words, &flags)?, false)
    }

    #[test]
    fn get_set_and_reach_session() {
        let f = fake();
        let out = go(&f, "get steno").unwrap();
        assert!(out.contains("depth strokes off"), "{out}");
        let out = go(&f, "set steno --enable on --stop 22 --settle 90").unwrap();
        assert!(
            out.contains("ON") && out.contains("22 tenths") && out.contains("90 thousandths"),
            "{out}"
        );
        assert!(go(&f, "set steno --stop 0").is_err());
        assert!(go(&f, "set steno --settle 401").is_err());
        // no dial, preset, window or policy exists any more
        for gone in [
            "--dial 5",
            "--preset fast",
            "--grace-ms 9",
            "--policy old",
            "--line 800",
        ] {
            assert!(go(&f, &format!("set steno {gone}")).is_err(), "{gone}");
        }
        go(&f, "reach-set steno R4C2=77,T1=64").unwrap();
        let r = go(&f, "reach steno").unwrap();
        assert!(r.contains("R4C2 77") && r.contains("T1 64"), "{r}");
        assert!(go(&f, "reach-set steno R4C2=20").is_err());
        // parameters never touch the reach
        go(&f, "set steno --settle 70").unwrap();
        assert!(go(&f, "reach steno").unwrap().contains("R4C2 77"));
    }

    fn synth(strokes: &[(&[&str], f64)], peak: f64) -> String {
        // 1 kHz capture, each stroke: keys rise in 8 ms, held 40 ms, fall in 8 ms
        let ids: Vec<usize> = Vec::new();
        let _ = ids;
        let mut csv = String::from("seq,time_us,slot,flags,...\n");
        let total_ms = 100 + strokes.len() * 120;
        for ms in 0..total_ms {
            let mut d = [0u16; NUM_KEYS];
            for (n, (keys, _)) in strokes.iter().enumerate() {
                let t0 = 50.0 + n as f64 * 120.0;
                let t = ms as f64 - t0;
                let v = if t < 0.0 {
                    0.0
                } else if t < 8.0 {
                    t / 8.0
                } else if t < 48.0 {
                    1.0
                } else if t < 56.0 {
                    1.0 - (t - 48.0) / 8.0
                } else {
                    0.0
                };
                for k in *keys {
                    let i = steno_common::keytable::key_index(k).unwrap();
                    d[i] = d[i].max((v * peak) as u16);
                }
            }
            let cols: Vec<String> = d.iter().map(u16::to_string).collect();
            csv.push_str(&format!(
                "{ms},{},2,0,{}\n",
                ms * 1000 + 1_000_000,
                cols.join(",")
            ));
        }
        csv
    }

    #[test]
    fn reach_is_measured_from_a_capture_the_owner_made() {
        let strokes: Vec<(&[&str], f64)> = (0..12).map(|_| (&["R4C2", "T1"][..], 0.0)).collect();
        let frames = parse_capture(&synth(&strokes, 800.0)).unwrap();
        let m = measure(&frames);
        let r = &m.keys;
        let s = steno_common::keytable::key_index("R4C2").unwrap();
        assert_eq!(r[s].map(|x| (x.0, x.2)), Some((12, 80)));
        assert!(m.presses >= 24);
        let other = steno_common::keytable::key_index("R3C3").unwrap();
        assert!(r[other].is_none(), "too few presses to say");
        // applying it
        let f = fake();
        let a = vec!["reach-from".to_owned(), "x".to_owned()];
        let _ = a;
        let dir = std::env::temp_dir().join(format!("ds-reach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cap.csv");
        std::fs::write(&file, synth(&strokes, 800.0)).unwrap();
        let out = go(&f, &format!("reach-from {} --apply steno", file.display())).unwrap();
        assert!(out.contains("2 keys set in slot 2"), "{out}");
        assert!(out.contains("stopping time of a deliberate press"), "{out}");
        assert!(go(&f, "reach steno").unwrap().contains("R4C2 80"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replay_shows_the_strokes_and_why() {
        let strokes: Vec<(&[&str], f64)> = vec![(&["R4C2", "R3C3"][..], 0.0), (&["T2"][..], 0.0)];
        let frames = parse_capture(&synth(&strokes, 990.0)).unwrap();
        let mut c = DepthStrokeCfg::OFF;
        c.enabled = true;
        let out = replay_text(&frames, &c, &DEFAULT_REFS);
        assert!(
            out.contains("2 strokes, fixed 90/85 rule 2 strokes"),
            "{out}"
        );
        assert!(out.contains("R4C2") && out.contains("arrived"), "{out}");
        assert!(out.contains("fixed rule: the same stroke"), "{out}");
        // the same capture with other settings gives a (possibly) different answer, but always the same answer twice
        let again = replay_text(&frames, &c, &DEFAULT_REFS);
        assert_eq!(out, again);
    }

    #[test]
    fn parse_errors() {
        for bad in [
            "set steno --nope 1",
            "get",
            "reach-set steno R4C2",
            "bogus x",
            "set steno --dial 50",
        ] {
            let a: Vec<String> = bad.split_whitespace().map(str::to_owned).collect();
            let r = crate::profiles::split_pub(&a).and_then(|(w, f)| parse(&w, &f));
            assert!(r.is_err(), "{bad}");
        }
    }
}
