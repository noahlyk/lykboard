//! `calib stroke ...`: the depth-aware stroke settings of a slot, per-key reach, the reach calibration from a capture the
//! owner made on purpose, and an offline replay of such a capture through the real engine with other settings.
//!
//! Nothing here records by itself: `stroke reach-from FILE` and `stroke replay FILE` read a file made with
//! `calib stream --csv > FILE` (the owner starts and stops that), and the board's live files are never touched. The
//! settings live in the slot like the rest (`profile save` keeps them).

#![allow(clippy::format_push_string)]

use crate::profiles::{Link, ack, json_str, parse_bool, parse_key, parse_slot, slot_name};
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::protocol::{REACH_CHUNK, Request, Response};
use steno_common::strokecfg::{
    Ambiguous, DIAL_BALANCED, DIAL_CUSTOM, DIAL_FAST, DIAL_STRICT, DepthStrokeCfg, MAX_REACH,
    MIN_REACH,
};
use steno_hands::capture::{Capture, StenoMap};
use steno_hands::depthstroke::{DepthStroke, why};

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
    /// Reach from a capture of normal strokes; with `apply` set it in the slot (RAM only).
    ReachFrom {
        file: String,
        apply: Option<u8>,
    },
    /// Replay a capture through the engine with the settings in `edit` applied to the defaults (or `from`'s slot).
    Replay {
        file: String,
        edit: Box<Edit>,
        from: Option<u8>,
    },
}

/// The changes `stroke set` / `stroke replay` make to a cfg.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub enabled: Option<bool>,
    pub adapt: Option<bool>,
    pub dial: Option<u8>,
    pub grace_ms: Option<u8>,
    pub brush: Option<u16>,
    pub commit_velocity: Option<u8>,
    pub fall_margin: Option<u8>,
    pub line: Option<u16>,
    pub line_slope: Option<u8>,
    pub line_floor: Option<u16>,
    pub speed_gain: Option<u8>,
    pub policy: Option<Ambiguous>,
    pub reset_learned: bool,
}

impl Edit {
    /// The dial first (it sets the whole curve), then the single overrides (the dial then reads custom).
    pub const fn apply(&self, c: &mut DepthStrokeCfg) {
        if let Some(d) = self.dial {
            c.set_dial(d);
        }
        let mut custom = false;
        macro_rules! set {
            ($f:ident, $v:expr) => {
                if let Some(v) = $v {
                    c.$f = v;
                    custom = true;
                }
            };
        }
        set!(grace_ms, self.grace_ms);
        set!(brush_depth, self.brush);
        set!(commit_velocity, self.commit_velocity);
        set!(fall_margin, self.fall_margin);
        set!(line_base, self.line);
        set!(line_slope, self.line_slope);
        set!(line_floor, self.line_floor);
        set!(v_gain, self.speed_gain);
        if custom {
            c.dial = DIAL_CUSTOM;
        }
        if let Some(v) = self.enabled {
            c.enabled = v;
        }
        if let Some(v) = self.adapt {
            c.adapt = v;
        }
        if let Some(v) = self.policy {
            c.ambiguous = v;
        }
    }
}

pub const USAGE: &str = "\
stroke commands (depth-aware steno strokes, off by default; RAM only until `profile save <slot>`):
  stroke get <slot>                        the settings of a slot
  stroke set <slot> [--enable on|off] [--preset fast|balanced|strict | --dial 0..100] [--adapt on|off]
                    [--grace-ms N] [--brush N] [--commit-velocity N] [--fall-margin N] [--line N]
                    [--line-slope N] [--line-floor N] [--speed-gain N] [--policy window|old|new] [--reset-learned on]
  stroke reach <slot>                      each steno key's reach (percent of travel)
  stroke reach-set <slot> KEY=PCT[,KEY=PCT...]
  stroke reach-from FILE [--apply <slot>]  measure reach from a capture of normal strokes (`calib stream --csv > FILE`)
  stroke replay FILE [--from <slot>] [set options]   run a capture through the engine, per stroke which keys were in and why";

fn parse_edit(flags: &[(&str, &str)]) -> Result<Edit, String> {
    let mut e = Edit::default();
    for (f, v) in flags {
        let n = |what: &str| {
            v.parse::<u32>()
                .map_err(|_| format!("{f}: {what} must be a number"))
        };
        match *f {
            "--enable" => e.enabled = Some(parse_bool(f, v)?),
            "--adapt" => e.adapt = Some(parse_bool(f, v)?),
            "--reset-learned" => e.reset_learned = parse_bool(f, v)?,
            "--preset" => {
                e.dial = Some(match *v {
                    "fast" => DIAL_FAST,
                    "balanced" => DIAL_BALANCED,
                    "strict" => DIAL_STRICT,
                    _ => return Err("--preset: fast, balanced or strict".into()),
                });
            }
            "--dial" => {
                let d = n("dial")?;
                if d > 100 {
                    return Err("--dial: 0 (fast) to 100 (strict)".into());
                }
                e.dial = Some(d as u8);
            }
            "--grace-ms" => {
                e.grace_ms = Some(u8::try_from(n("ms")?).map_err(|_| "--grace-ms: 2..60")?);
            }
            "--brush" => {
                e.brush = Some(u16::try_from(n("depth")?).map_err(|_| "--brush: 50..600")?);
            }
            "--commit-velocity" => {
                e.commit_velocity =
                    Some(u8::try_from(n("speed")?).map_err(|_| "--commit-velocity: 1..255")?);
            }
            "--fall-margin" => {
                e.fall_margin =
                    Some(u8::try_from(n("depth")?).map_err(|_| "--fall-margin: 1..255")?);
            }
            "--line" => {
                e.line = Some(u16::try_from(n("evidence")?).map_err(|_| "--line: 200..1000")?);
            }
            "--line-slope" => {
                e.line_slope =
                    Some(u8::try_from(n("evidence")?).map_err(|_| "--line-slope: 0..255")?);
            }
            "--line-floor" => {
                e.line_floor =
                    Some(u16::try_from(n("evidence")?).map_err(|_| "--line-floor: 200..1000")?);
            }
            "--speed-gain" => {
                e.speed_gain = Some(u8::try_from(n("gain")?).map_err(|_| "--speed-gain: 0..20")?);
            }
            "--policy" => {
                e.policy = Some(Ambiguous::from_name(v).ok_or("--policy: window, old or new")?);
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
            let mut rest = Vec::new();
            for (f, v) in flags {
                if *f == "--from" {
                    from = Some(parse_slot(v)?);
                } else {
                    rest.push((*f, *v));
                }
            }
            Ok(StrokeCmd::Replay {
                file: (*file).to_owned(),
                edit: Box::new(parse_edit(&rest)?),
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

fn cfg_text(slot: u8, c: &DepthStrokeCfg) -> String {
    let dial = if c.dial == DIAL_CUSTOM {
        "custom".to_owned()
    } else {
        format!("dial {} ({})", c.dial, preset_name(c.dial))
    };
    format!(
        "slot {slot} ({}): depth strokes {}, {dial}, adapt {}\n  acceptance line {} (-{} per extra key, down to {}), speed gain {}, brush {}\n  grouping window {} ms, commit speed {}, fall margin {}, policy {}\n",
        slot_name(slot),
        if c.enabled { "ON" } else { "off" },
        if c.adapt { "on" } else { "off" },
        c.line_base,
        c.line_slope,
        c.line_floor,
        c.v_gain,
        c.brush_depth,
        c.grace_ms,
        c.commit_velocity,
        c.fall_margin,
        c.ambiguous.name()
    )
}

const fn preset_name(dial: u8) -> &'static str {
    match dial {
        DIAL_FAST => "fast",
        DIAL_BALANCED => "balanced",
        DIAL_STRICT => "strict",
        _ => "between presets",
    }
}

fn cfg_json(slot: u8, c: &DepthStrokeCfg) -> String {
    format!(
        "{{\"ok\":true,\"slot\":{slot},\"enabled\":{},\"adapt\":{},\"dial\":{},\"line\":{},\"line_slope\":{},\"line_floor\":{},\"speed_gain\":{},\"brush\":{},\"grace_ms\":{},\"commit_velocity\":{},\"fall_margin\":{},\"policy\":{}}}\n",
        c.enabled,
        c.adapt,
        c.dial,
        c.line_base,
        c.line_slope,
        c.line_floor,
        c.v_gain,
        c.brush_depth,
        c.grace_ms,
        c.commit_velocity,
        c.fall_margin,
        json_str(c.ambiguous.name())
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
                cfg_text(*slot, &c)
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
                    reset: edit.reset_learned,
                },
            )?;
            Ok(if json {
                cfg_json(*slot, &c)
            } else {
                format!(
                    "{}(RAM only; `profile save {}` keeps it)\n",
                    cfg_text(*slot, &c),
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
            let found = reach_from_frames(&frames);
            let mut out = String::from("key   presses  typical peak -> reach\n");
            for (k, r) in found.iter().enumerate() {
                if let Some((n, peak, reach)) = r {
                    out.push_str(&format!(
                        "{:<5} {n:>7}  {:>11.0} -> {reach}\n",
                        KEY_IDS[k], peak
                    ));
                }
            }
            if let Some(slot) = apply {
                let mut c = read_cfg(link, *slot)?;
                let mut changed = 0;
                for (k, r) in found.iter().enumerate() {
                    if let Some((_, _, reach)) = r {
                        c.reach[k] = *reach;
                        changed += 1;
                    }
                }
                write_reach(link, *slot, &c.reach)?;
                out.push_str(&format!(
                    "{changed} keys set in slot {slot} (RAM only; `profile save` keeps it)\n"
                ));
            } else {
                out.push_str("(not applied: add --apply <slot>)\n");
            }
            Ok(out)
        }
        StrokeCmd::Replay { file, edit, from } => {
            let mut c = match from {
                Some(slot) => read_cfg(link, *slot)?,
                None => DepthStrokeCfg::OFF,
            };
            edit.apply(&mut c);
            c.enabled = true;
            c.validate().map_err(str::to_owned)?;
            Ok(replay_text(&read_capture(file)?, &c))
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

/// Per steno key: presses seen, their typical peak (the 25th percentile of the peaks) and the reach it makes. Only keys
/// with at least [`MIN_PRESSES`] presses.
pub fn reach_from_frames(frames: &[CapFrame]) -> Vec<Option<(usize, f64, u8)>> {
    let map = StenoMap::LYK;
    let mut res = vec![None; NUM_KEYS];
    for k in (0..NUM_KEYS).filter(|&k| map.is_steno(k)) {
        let mut peaks = Vec::new();
        let (mut in_press, mut peak) = (false, 0u16);
        for f in frames {
            let d = f.depth[k];
            if in_press {
                peak = peak.max(d);
                if d < 150 {
                    peaks.push(f64::from(peak));
                    in_press = false;
                }
            } else if d >= 400 {
                in_press = true;
                peak = d;
            }
        }
        if peaks.len() >= MIN_PRESSES {
            peaks.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let typical = peaks[(peaks.len() - 1) / 4];
            let reach = (typical / 10.0)
                .round()
                .clamp(f64::from(MIN_REACH), f64::from(MAX_REACH)) as u8;
            res[k] = Some((peaks.len(), typical, reach));
        }
    }
    res
}

pub const MIN_PRESSES: usize = 8;

/// A stroke of the replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replayed {
    pub t_us: u32,
    pub bits: u32,
    pub lines: Vec<String>,
}

/// The capture through the engine with `cfg`, and through the fixed 90 / 85 % rule for comparison.
pub fn replay(frames: &[CapFrame], cfg: &DepthStrokeCfg) -> (Vec<Replayed>, Vec<(u32, u32)>) {
    let map = StenoMap::LYK;
    let (mut ds, mut cap) = (DepthStroke::new(), Capture::new(map));
    let mut down = [false; NUM_KEYS];
    let mut new = Vec::new();
    for f in frames {
        let virt = *ds.step(cfg, &map, &f.depth, f.time_us);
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
                        for e in &tr.keys[..tr.n as usize] {
                            let verdict = if e.why & why::IN != 0 {
                                if e.why & why::RISING != 0 {
                                    "in, rising"
                                } else {
                                    "in"
                                }
                            } else if e.why & why::NEXT != 0 {
                                "next stroke (landed too late or while the stroke was rising)"
                            } else {
                                "out: evidence under the line"
                            };
                            lines.push(format!(
                                "    {:<5} {verdict}: evidence {} (depth {}, speed {}/ms) against {} at {} ms, window {} ms",
                                KEY_IDS[e.key as usize],
                                e.evidence,
                                e.depth,
                                e.speed,
                                e.line,
                                e.at_ms,
                                tr.window_us / 1000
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

pub fn replay_text(frames: &[CapFrame], cfg: &DepthStrokeCfg) -> String {
    let (new, old) = replay(frames, cfg);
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
    fn get_set_presets_and_overrides_session() {
        let f = fake();
        assert!(
            go(&f, "get steno")
                .unwrap()
                .contains("off, dial 50 (balanced)")
        );
        let out = go(&f, "set steno --enable on --preset strict").unwrap();
        assert!(out.contains("ON, dial 80 (strict)"), "{out}");
        assert!(
            go(&f, "set steno --grace-ms 17 --policy old")
                .unwrap()
                .contains("custom")
        );
        let out = go(&f, "get steno").unwrap();
        assert!(
            out.contains("grouping window 17 ms") && out.contains("policy old"),
            "{out}"
        );
        // the dial sets the whole curve again
        assert!(go(&f, "set steno --dial 0").unwrap().contains("dial 0"));
        assert!(go(&f, "set steno --dial 101").is_err());
        assert!(
            go(&f, "set steno --line 100").is_err(),
            "below the floor of 200"
        );
        assert!(go(&f, "set steno --preset loud").is_err());
        // reach
        go(&f, "reach-set steno R4C2=77,T1=64").unwrap();
        let r = go(&f, "reach steno").unwrap();
        assert!(r.contains("R4C2 77") && r.contains("T1 64"), "{r}");
        assert!(go(&f, "reach-set steno R4C2=20").is_err());
        // parameters never touch the reach
        go(&f, "set steno --dial 90").unwrap();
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
        let r = reach_from_frames(&frames);
        let s = steno_common::keytable::key_index("R4C2").unwrap();
        assert_eq!(r[s].map(|x| (x.0, x.2)), Some((12, 80)));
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
        assert!(go(&f, "reach steno").unwrap().contains("R4C2 80"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn replay_shows_the_strokes_and_why() {
        let strokes: Vec<(&[&str], f64)> = vec![(&["R4C2", "R3C3"][..], 0.0), (&["T2"][..], 0.0)];
        let frames = parse_capture(&synth(&strokes, 990.0)).unwrap();
        let mut c = DepthStrokeCfg::OFF;
        c.enabled = true;
        let out = replay_text(&frames, &c);
        assert!(
            out.contains("2 strokes, fixed 90/85 rule 2 strokes"),
            "{out}"
        );
        assert!(out.contains("R4C2") && out.contains("evidence"), "{out}");
        assert!(out.contains("fixed rule: the same stroke"), "{out}");
        // the same capture with other settings gives a (possibly) different answer, but always the same answer twice
        let again = replay_text(&frames, &c);
        assert_eq!(out, again);
    }

    #[test]
    fn parse_errors() {
        for bad in [
            "set steno --nope 1",
            "get",
            "reach-set steno R4C2",
            "bogus x",
            "set steno --policy sideways",
        ] {
            let a: Vec<String> = bad.split_whitespace().map(str::to_owned).collect();
            let r = crate::profiles::split_pub(&a).and_then(|(w, f)| parse(&w, &f));
            assert!(r.is_err(), "{bad}");
        }
    }
}
