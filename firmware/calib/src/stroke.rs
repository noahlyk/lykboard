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
use steno_common::crack::{self, KEYS, MAX_PERCENT, MIN_PERCENT, NAMES, PAIRS};
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::plover::Mode as PloverMode;
use steno_common::protocol::{KEYS_PER_STATUS, REACH_CHUNK, Request, Response};
use steno_common::refs::{DEFAULT_REFS, KeyRefs, Refs, problems};
use steno_common::strokecfg::{DepthStrokeCfg, MAX_REACH, MIN_REACH};
use steno_hands::capture::{Capture, StenoMap};
use steno_hands::depthstroke::{DepthStroke, Levels, Tuning, how};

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
    /// Crack assist levels of a slot.
    Crack {
        slot: u8,
    },
    /// Set the level of these pairs (percent of the actuation, 0 off).
    CrackSet {
        slot: u8,
        pairs: Vec<usize>,
        percent: u8,
    },
    /// Plover HID mode of the steno slot.
    PloverGet,
    PloverSet {
        mode: PloverMode,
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
    /// Score a capture against the strokes the owner meant (one line per stroke), for the engine and for the plain rule.
    Score {
        file: String,
        targets: String,
        from: Option<u8>,
    },
    /// Fit the two measured numbers (settling, stopping time) to a labelled capture: only applied when clearly better.
    Fit {
        file: String,
        targets: String,
        from: Option<u8>,
    },
}

/// The changes `stroke set` makes to a cfg: on or off. Nothing else is a setting.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edit {
    pub enabled: Option<bool>,
    pub reset: bool,
}

impl Edit {
    pub const fn apply(&self, c: &mut DepthStrokeCfg) {
        if let Some(v) = self.enabled {
            c.enabled = v;
        }
    }
}

pub const USAGE: &str = "\
stroke commands (depth-aware steno strokes, off by default; RAM only until `profile save <slot>`):
  stroke get <slot>                        on or off, and every key's reference frame (from `calib calibrate`) with its problems
  stroke set <slot> [--enable on|off] [--reset on]     (there is nothing else to set: no dial, window, preset or policy)
  stroke plover get                        Plover HID of the steno slot: off, mirror or machine
  stroke plover set off|mirror|machine     off: nothing sent (today). mirror: the keys are also reported, the board still types
                                           steno through the brain (Plover on a PC types it twice: use it for diagrams).
                                           machine: the board types nothing from the steno keys and the brain is bypassed;
                                           Plover on the PC does the steno (USB interface 7). RAM only; `profile save steno` keeps it
  stroke reach <slot>                      each steno key's reach (percent of travel; the layout's prior until measured)
  stroke reach-set <slot> KEY=PCT[,KEY=PCT...]   (a correction of a wrong reach)
  stroke reach-from FILE [--apply <slot>]  OPTIONAL: refine the reach from a capture of normal strokes (`calib stream --csv > FILE`)
  stroke replay FILE [--from <slot>]       run a capture through the engine, per stroke which keys were in and why
  stroke score FILE TARGETS [--from <slot>]   OPTIONAL: compare the strokes with the ones you meant (TARGETS: one stroke a line, key ids), for the engine and the plain all-keys-up rule
  stroke crack [get [<slot>]]              crack assist per pair of one finger's keys (TK PW HR FR PB LG TS DZ AO EU num)
  stroke crack set all|PAIR[,PAIR] PERCENT|off   in the steno slot (RAM): a short key counts past PERCENT of its actuation
                                           while its partner is pressed; 30..=90; not used with depth strokes
  stroke practice [--crack] [--rounds N] [--dict DIR]   the tuning session (--crack: only the rounds of one finger on two keys): your own outlines of common words, each six times, then
                                           in turn and in runs; the board is dry meanwhile; every key's thresholds are fitted
                                           to how it moved and applied in RAM between rounds; saving asks first. Recording in
                                           ~/.cache/lykboard/practice (owner only, no text)
  stroke practice-report DIR               a recording again: errors, per key, kinematics, what a fit would change (writes nothing)
  stroke fit FILE TARGETS [--from <slot>]     DEVELOPMENT TOOL, never needed and never applied: how the universal constants would score on a labelled capture";

fn parse_edit(flags: &[(&str, &str)]) -> Result<Edit, String> {
    let mut e = Edit::default();
    for (f, v) in flags {
        match *f {
            "--enable" => e.enabled = Some(parse_bool(f, v)?),
            "--reset" => e.reset = parse_bool(f, v)?,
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
        ["crack"] | ["crack", "get"] if flags.is_empty() => {
            Ok(StrokeCmd::Crack { slot: STENO_SLOT })
        }
        ["crack", "get", s] if flags.is_empty() => Ok(StrokeCmd::Crack {
            slot: parse_slot(s)?,
        }),
        ["crack", "set", names, percent] if flags.is_empty() => {
            let pairs = if *names == "all" {
                (0..PAIRS).collect()
            } else {
                names
                    .split(',')
                    .map(|n| {
                        NAMES
                            .iter()
                            .position(|x| x.eq_ignore_ascii_case(n))
                            .ok_or_else(|| {
                                format!("crack: {n:?} is not all or one of {}", NAMES.join(", "))
                            })
                    })
                    .collect::<Result<_, _>>()?
            };
            let percent = if *percent == "off" {
                0
            } else {
                percent
                    .parse()
                    .ok()
                    .filter(|&p| crack::valid(p))
                    .ok_or_else(|| {
                        format!("crack: off, or {MIN_PERCENT}..={MAX_PERCENT} percent")
                    })?
            };
            Ok(StrokeCmd::CrackSet {
                slot: STENO_SLOT,
                pairs,
                percent,
            })
        }
        ["crack", ..] => Err("stroke crack: get [SLOT] | set all|PAIR[,PAIR] PERCENT|off".into()),
        ["plover", "get"] if flags.is_empty() => Ok(StrokeCmd::PloverGet),
        ["plover", "set", m] if flags.is_empty() => Ok(StrokeCmd::PloverSet {
            mode: PloverMode::parse(m)
                .ok_or_else(|| format!("plover: {m:?} is not off, mirror or machine"))?,
        }),
        ["plover", ..] => Err("stroke plover: get | set off|mirror|machine".into()),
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
        ["score", file, targets] => {
            let mut from = None;
            for (f, v) in flags {
                match *f {
                    "--from" => from = Some(parse_slot(v)?),
                    _ => return Err(format!("score: unknown option {f}")),
                }
            }
            Ok(StrokeCmd::Score {
                file: (*file).to_owned(),
                targets: (*targets).to_owned(),
                from,
            })
        }
        ["fit", file, targets] => {
            let mut from = None;
            for (f, v) in flags {
                match *f {
                    "--from" => from = Some(parse_slot(v)?),
                    _ => return Err(format!("fit: unknown option {f}")),
                }
            }
            Ok(StrokeCmd::Fit {
                file: (*file).to_owned(),
                targets: (*targets).to_owned(),
                from,
            })
        }
        _ => Err(
            "stroke: get | set | plover | reach | reach-set | reach-from | replay | score | fit (see `calib help`)"
                .into(),
        ),
    }
}

pub fn read_cfg(link: &dyn Link, slot: u8) -> Result<DepthStrokeCfg, String> {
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
        "slot {slot} ({}): depth strokes {}\n  nothing to set: the engine reads the calibration below and the universal constants {:?}\n",
        slot_name(slot),
        if c.enabled { "ON" } else { "off" },
        Tuning::FROZEN,
    );
    if slot == STENO_SLOT {
        out.push_str(&format!(
            "  Plover HID {} (`stroke plover set off|mirror|machine`)\n",
            c.plover.name()
        ));
    }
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

/// The steno slot (`profile::SLOT_NAMES`): the only slot that looks at the Plover HID mode.
pub const STENO_SLOT: u8 = 2;

/// What the Plover HID mode means, for `stroke plover get|set`.
pub fn plover_text(c: &DepthStrokeCfg, json: bool) -> String {
    if json {
        return format!(
            "{{\"ok\":true,\"slot\":{STENO_SLOT},\"plover\":{}}}\n",
            json_str(c.plover.name())
        );
    }
    let what = match c.plover {
        PloverMode::Off => {
            "off: nothing is reported (the board types steno through the brain as ever)"
        }
        PloverMode::Mirror => {
            "mirror: the steno keys are reported on USB interface 7 and the board still types steno through the brain. A Plover on the PC set to this machine types every stroke a second time: use it for tools that only watch (keymux's diagram)"
        }
        PloverMode::Machine => {
            "machine: the steno keys are reported on USB interface 7 and the board types nothing from them; the brain is bypassed. Plover on the PC does the steno (machine \"Plover HID\")"
        }
    };
    format!(
        "slot {STENO_SLOT} ({}): Plover HID {what}\n",
        slot_name(STENO_SLOT)
    )
}

/// `stroke crack`: every pair of one finger's keys and its level.
pub fn crack_cfg_text(slot: u8, c: &DepthStrokeCfg, json: bool) -> String {
    if json {
        let pairs: Vec<String> = NAMES
            .iter()
            .zip(c.crack)
            .map(|(n, l)| format!("{}:{l}", json_str(n)))
            .collect();
        return format!(
            "{{\"ok\":true,\"slot\":{slot},\"crack\":{{{}}}}}\n",
            pairs.join(",")
        );
    }
    let mut out = format!(
        "slot {slot} ({}): crack assist (a key pressed short beside its partner counts past this share of its actuation){}\n",
        slot_name(slot),
        if c.enabled {
            "; not used while depth strokes are on"
        } else {
            ""
        }
    );
    for (i, n) in NAMES.iter().enumerate() {
        let keys = KEYS
            .iter()
            .find(|k| k.0 == i)
            .map_or_else(String::new, |k| {
                if *n == "num" {
                    "number bar + top row".to_owned()
                } else {
                    format!("{} + {}", k.1, k.2)
                }
            });
        let level = match c.crack[i] {
            0 => "off".to_owned(),
            p => format!("{p} %"),
        };
        out.push_str(&format!("  {n:<4} {level:<5}  {keys}\n"));
    }
    out
}

fn cfg_json(slot: u8, c: &DepthStrokeCfg) -> String {
    format!(
        "{{\"ok\":true,\"slot\":{slot},\"enabled\":{},\"plover\":{},\"note\":{}}}\n",
        c.enabled,
        json_str(c.plover.name()),
        json_str("no dial, window or policy: the engine reads measurements only")
    )
}

pub fn write_reach(link: &dyn Link, slot: u8, reach: &[u8; NUM_KEYS]) -> Result<(), String> {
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
        StrokeCmd::Crack { slot } => {
            let c = read_cfg(link, *slot)?;
            Ok(crack_cfg_text(*slot, &c, json))
        }
        StrokeCmd::CrackSet {
            slot,
            pairs,
            percent,
        } => {
            let mut c = read_cfg(link, *slot)?;
            for &p in pairs {
                c.crack[p] = *percent;
            }
            c.validate().map_err(str::to_owned)?;
            ack(
                link,
                Request::SetStroke {
                    slot: *slot,
                    cfg: c,
                    reset: false,
                },
            )?;
            let mut out = crack_cfg_text(*slot, &c, json);
            if !json {
                out.push_str("(RAM only; `profile save` keeps it)\n");
            }
            Ok(out)
        }
        StrokeCmd::PloverGet => {
            let c = read_cfg(link, STENO_SLOT)?;
            Ok(plover_text(&c, json))
        }
        StrokeCmd::PloverSet { mode } => {
            let mut c = read_cfg(link, STENO_SLOT)?;
            c.plover = *mode;
            c.validate().map_err(str::to_owned)?;
            ack(
                link,
                Request::SetStroke {
                    slot: STENO_SLOT,
                    cfg: c,
                    reset: false,
                },
            )?;
            let mut out = plover_text(&c, json);
            if !json {
                out.push_str("(RAM only; `profile save steno` keeps it)\n");
            }
            Ok(out)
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
            out.push_str(&format!("{} deliberate presses seen\n", m.presses));
            if let (Some(slot), Some(mut c)) = (apply, slot_cfg) {
                let mut changed = 0;
                for (k, r) in m.keys.iter().enumerate() {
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
        StrokeCmd::Replay { file, from } => {
            let (mut c, refs) = match from {
                Some(slot) => (read_cfg(link, *slot)?, read_refs(link)?),
                None => (DepthStrokeCfg::OFF, DEFAULT_REFS),
            };
            c.enabled = true;
            c.validate().map_err(str::to_owned)?;
            Ok(replay_text(&read_capture(file)?, &c, &refs))
        }
        StrokeCmd::Score {
            file,
            targets,
            from,
        } => {
            let (mut c, refs) = cfg_and_refs(link, *from)?;
            c.enabled = true;
            let frames = read_capture(file)?;
            let t = read_targets(targets)?;
            Ok(score_text(&frames, &c, &refs, &t))
        }
        StrokeCmd::Fit {
            file,
            targets,
            from,
        } => {
            let (mut c, refs) = cfg_and_refs(link, *from)?;
            c.enabled = true;
            let frames = read_capture(file)?;
            let t = read_targets(targets)?;
            Ok(fit_text(&frames, &c, &refs, &t))
        }
    }
}

fn cfg_and_refs(link: &dyn Link, from: Option<u8>) -> Result<(DepthStrokeCfg, Refs), String> {
    match from {
        Some(slot) => Ok((read_cfg(link, slot)?, read_refs(link)?)),
        None => Ok((DepthStrokeCfg::OFF, DEFAULT_REFS)),
    }
}

/// `TARGETS`: one intended stroke a line, its keys by id (`R4C2 R3C3`), `#` starts a comment.
pub fn parse_targets(text: &str) -> Result<Vec<u32>, String> {
    let map = StenoMap::LYK;
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut bits = 0u32;
        for id in line.split([' ', ',', '\t']).filter(|s| !s.is_empty()) {
            let k = KEY_IDS
                .iter()
                .position(|x| x.eq_ignore_ascii_case(id))
                .ok_or_else(|| format!("targets line {}: no key {id:?}", n + 1))?;
            if map.bits(k) == 0 {
                return Err(format!("targets line {}: {id} is not a steno key", n + 1));
            }
            bits |= map.bits(k);
        }
        out.push(bits);
    }
    if out.is_empty() {
        return Err("no strokes in the targets file".into());
    }
    Ok(out)
}

fn read_targets(file: &str) -> Result<Vec<u32>, String> {
    parse_targets(&std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?)
}

/// What the strokes sent differ from the strokes meant by.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    pub meant: usize,
    pub sent: usize,
    pub exact: usize,
    /// One meant stroke came out as several.
    pub splits: usize,
    /// Several meant strokes came out as one.
    pub merges: usize,
    /// Keys meant and not sent / keys sent and not meant, in strokes that were not exact.
    pub dropped_keys: usize,
    pub extra_keys: usize,
    /// Strokes sent with nothing meant to match / meant with nothing sent.
    pub extra_strokes: usize,
    pub missing_strokes: usize,
}

impl Counts {
    /// Every kind of error costs one: the meant strokes that were not sent exactly and the strokes sent that were not
    /// meant.
    pub const fn errors(&self) -> usize {
        (self.meant - self.exact) + (self.sent - self.exact)
    }
}

/// Aligns the strokes sent with the strokes meant (longest common subsequence on equal key sets), then reads the gaps.
pub fn align(sent: &[u32], meant: &[u32]) -> (Counts, Vec<(usize, usize)>) {
    let (n, m) = (sent.len(), meant.len());
    let mut l = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            l[i][j] = if sent[i] == meant[j] {
                l[i + 1][j + 1] + 1
            } else {
                l[i + 1][j].max(l[i][j + 1])
            };
        }
    }
    let mut pairs = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if sent[i] == meant[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if l[i + 1][j] >= l[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    let mut c = Counts {
        meant: m,
        sent: n,
        exact: pairs.len(),
        ..Counts::default()
    };
    let mut gaps = pairs.clone();
    gaps.push((n, m));
    let (mut pi, mut pj) = (0usize, 0usize);
    for &(ei, ej) in &gaps {
        let (e, t) = (&sent[pi..ei], &meant[pj..ej]);
        let (eu, tu) = (
            e.iter().fold(0, |a, b| a | b),
            t.iter().fold(0, |a, b| a | b),
        );
        match e.len().cmp(&t.len()) {
            std::cmp::Ordering::Greater => c.splits += e.len() - t.len(),
            std::cmp::Ordering::Less => c.merges += t.len() - e.len(),
            std::cmp::Ordering::Equal => {}
        }
        if e.is_empty() {
            c.missing_strokes += t.len();
        } else if t.is_empty() {
            c.extra_strokes += e.len();
        } else {
            c.dropped_keys += (tu & !eu).count_ones() as usize;
            c.extra_keys += (eu & !tu).count_ones() as usize;
        }
        pi = ei + 1;
        pj = ej + 1;
    }
    (c, pairs)
}

/// Milliseconds from the first key of a stroke leaving rest (in the activity that led to it) to the stroke being sent.
fn latency_ms(frames: &[CapFrame], t_us: u32, bits: u32) -> f64 {
    let map = StenoMap::LYK;
    let keys: Vec<usize> = (0..NUM_KEYS)
        .filter(|&k| map.bits(k) != 0 && map.bits(k) & bits == map.bits(k))
        .collect();
    let end = frames
        .iter()
        .position(|f| f.time_us >= t_us)
        .unwrap_or(frames.len() - 1);
    let mut start = end;
    while start > 0 && keys.iter().any(|&k| frames[start - 1].depth[k] >= 200) {
        start -= 1;
    }
    f64::from(frames[end].time_us.wrapping_sub(frames[start].time_us)) / 1000.0
}

fn median(v: &mut [f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// The two rules on one capture.
pub struct Scored {
    pub new: Counts,
    pub old: Counts,
    pub new_ms: f64,
    pub old_ms: f64,
}

pub fn score(frames: &[CapFrame], cfg: &DepthStrokeCfg, refs: &Refs, meant: &[u32]) -> Scored {
    score_tuned(Tuning::FROZEN, frames, cfg, refs, meant)
}

pub fn score_tuned(
    tun: Tuning,
    frames: &[CapFrame],
    cfg: &DepthStrokeCfg,
    refs: &Refs,
    meant: &[u32],
) -> Scored {
    let (new, old) = replay_tuned(tun, frames, cfg, refs);
    let new_bits: Vec<u32> = new.iter().map(|r| r.bits).collect();
    let old_bits: Vec<u32> = old.iter().map(|r| r.1).collect();
    let (cn, pn) = align(&new_bits, meant);
    let (co, po) = align(&old_bits, meant);
    let mut ln: Vec<f64> = pn
        .iter()
        .map(|&(i, _)| latency_ms(frames, new[i].t_us, new[i].bits))
        .collect();
    let mut lo: Vec<f64> = po
        .iter()
        .map(|&(i, _)| latency_ms(frames, old[i].0, old[i].1))
        .collect();
    Scored {
        new: cn,
        old: co,
        new_ms: median(&mut ln),
        old_ms: median(&mut lo),
    }
}

fn counts_line(name: &str, c: &Counts, ms: f64) -> String {
    format!(
        "  {name:<22} {} of {} exact; splits {}, merges {}, keys dropped {}, extra keys {}, strokes missing {}, extra {}; errors {}; median first-touch-to-sent {:.1} ms\n",
        c.exact,
        c.meant,
        c.splits,
        c.merges,
        c.dropped_keys,
        c.extra_keys,
        c.missing_strokes,
        c.extra_strokes,
        c.errors(),
        ms
    )
}

pub fn score_text(frames: &[CapFrame], cfg: &DepthStrokeCfg, refs: &Refs, meant: &[u32]) -> String {
    let s = score(frames, cfg, refs, meant);
    let mut out = format!(
        "scored {} frames against {} meant strokes (every kind of error costs one)\n",
        frames.len(),
        meant.len()
    );
    out.push_str(&counts_line("depth strokes", &s.new, s.new_ms));
    out.push_str(&counts_line("all keys up (90/85)", &s.old, s.old_ms));
    out
}

/// Settling (thousandths of the reach) and stopping time (thousandths of the spring's traverse time) tried by `fit`.
const SETTLE_GRID: [u16; 8] = [20, 40, 60, 80, 100, 150, 200, 300];
const STOP_GRID: [u16; 6] = [50, 100, 200, 300, 500, 800];

/// Splits a capture and its targets in two at an idle gap near the middle (the plain rule's stroke count says how many
/// meant strokes lie before it).
fn halves(frames: &[CapFrame], meant: &[u32]) -> Option<(usize, usize)> {
    let map = StenoMap::LYK;
    let steno: Vec<usize> = (0..NUM_KEYS).filter(|&k| map.is_steno(k)).collect();
    let idle = |f: &CapFrame| steno.iter().all(|&k| f.depth[k] < 100);
    let mid = frames.len() / 2;
    let cut = (mid..frames.len()).find(|&i| {
        let end = frames[i..]
            .iter()
            .position(|f| !idle(f))
            .map_or(frames.len(), |p| i + p);
        end > i && frames[end - 1].time_us.wrapping_sub(frames[i].time_us) >= 50_000
    })?;
    let (_, old) = replay(&frames[..cut], &DepthStrokeCfg::OFF, &DEFAULT_REFS);
    let before = old.len();
    // the plain rule's count must be close to the targets' for the split to mean anything
    let (_, all_old) = replay(frames, &DepthStrokeCfg::OFF, &DEFAULT_REFS);
    if all_old.len().abs_diff(meant.len()) * 10 > meant.len()
        || before < 4
        || meant.len() - before.min(meant.len()) < 4
    {
        return None;
    }
    Some((cut, before))
}

/// The grid point that scores best on `frames` / `meant` (fewest errors, then the nearest to the frozen constants,
/// then the shortest latency), with its errors and how many grid points tie for that many.
fn best_on(
    frames: &[CapFrame],
    cfg: &DepthStrokeCfg,
    refs: &Refs,
    meant: &[u32],
) -> (Tuning, usize, usize) {
    let mut all = Vec::new();
    for &stop_pm in &STOP_GRID {
        for &settle_pm in &SETTLE_GRID {
            let tun = Tuning { settle_pm, stop_pm };
            let s = score_tuned(tun, frames, cfg, refs, meant);
            let dist = u32::from(stop_pm.abs_diff(Tuning::FROZEN.stop_pm))
                + u32::from(settle_pm.abs_diff(Tuning::FROZEN.settle_pm)) * 5;
            all.push((
                s.new.errors(),
                dist,
                (s.new_ms * 100.0) as i64,
                stop_pm,
                settle_pm,
            ));
        }
    }
    all.sort_unstable();
    let best = all[0];
    let ties = all.iter().filter(|a| a.0 == best.0).count();
    (
        Tuning {
            settle_pm: best.4,
            stop_pm: best.3,
        },
        best.0,
        ties,
    )
}

/// DEVELOPMENT TOOL. How the universal constants score on a labelled capture, and where a grid of others would score
/// better: the whole grid, cross-validated on two halves of the capture, nearest to the frozen values on ties, and a
/// verdict on whether the data would justify moving them. Never applied to a board; the user never needs it. The
/// constants are frozen in `depthstroke::Tuning::FROZEN` from many such captures, not from one.
pub fn fit_text(frames: &[CapFrame], cfg: &DepthStrokeCfg, refs: &Refs, meant: &[u32]) -> String {
    let mut out = format!(
        "fit (development tool, nothing is applied): {} stopping times x {} settlings, two folds, nearest to the frozen values on ties\n",
        STOP_GRID.len(),
        SETTLE_GRID.len()
    );
    let before = score(frames, cfg, refs, meant);
    out.push_str(&counts_line(
        &format!("frozen {:?}", Tuning::FROZEN),
        &before.new,
        before.new_ms,
    ));
    let Some((cut, n1)) = halves(frames, meant) else {
        out.push_str("  no verdict: the capture cannot be split into two parts with an idle gap, or the strokes in it do not line up with the targets\n");
        return out;
    };
    let (fa, fb) = (&frames[..cut], &frames[cut..]);
    let (ma, mb) = (&meant[..n1], &meant[n1..]);
    let (ta, _, _) = best_on(fa, cfg, refs, ma);
    let (tb, _, _) = best_on(fb, cfg, refs, mb);
    // held out: the constants fitted on one part, scored on the other, against the frozen ones on the same part
    let held_fit = score_tuned(ta, fb, cfg, refs, mb).new.errors()
        + score_tuned(tb, fa, cfg, refs, ma).new.errors();
    let held_frozen = score(fb, cfg, refs, mb).new.errors() + score(fa, cfg, refs, ma).new.errors();
    let (full, errs, ties) = best_on(frames, cfg, refs, meant);
    let after = score_tuned(full, frames, cfg, refs, meant);
    out.push_str(&counts_line(
        &format!("best {full:?}"),
        &after.new,
        after.new_ms,
    ));
    out.push_str(&format!(
        "  {ties} of {} grid points tie for the best {errs} errors; held-out errors: fitted {held_fit}, frozen {held_frozen}\n",
        STOP_GRID.len() * SETTLE_GRID.len()
    ));
    let sharp = ties <= 2;
    if held_fit < held_frozen && errs < before.new.errors() {
        out.push_str(if sharp {
            "  verdict: better on held-out strokes, and the optimum is SHARP: a sharp optimum means the rule is wrong, not that the constant should move\n"
        } else {
            "  verdict: better on held-out strokes and the optimum is flat: this capture suggests the constants could move; one capture decides nothing\n"
        });
    } else {
        out.push_str("  verdict: the frozen constants are as good as any on the held-out strokes (or better)\n");
    }
    out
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

/// What a capture says about the owner's presses: the reach of each key with enough presses.
pub struct Measured {
    /// Per steno key: presses, shallowest deliberate peak (10th percentile), the reach it makes.
    pub keys: Vec<Option<(usize, f64, u8)>>,
    pub presses: usize,
}

fn percentile(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[(((v.len() - 1) as f64) * p).round() as usize]
}

/// The reach of every key with at least [`MIN_PRESSES`] deliberate presses in a capture: the depth of the shallowest
/// deliberate press (10th percentile of the peaks). The rest of the engine's numbers are universal or come from
/// `calib calibrate`; this is the one thing a bottom-out calibration cannot see, where this hand normally stops.
pub fn measure(frames: &[CapFrame]) -> Measured {
    let map = StenoMap::LYK;
    let mut keys = vec![None; NUM_KEYS];
    let mut presses = 0usize;
    for k in (0..NUM_KEYS).filter(|&k| map.is_steno(k)) {
        let mut peaks: Vec<f64> = Vec::new();
        let mut cur: Option<u16> = None;
        for f in frames {
            let d = f.depth[k];
            match &mut cur {
                Some(peak) => {
                    *peak = (*peak).max(d);
                    if d < PRESS_START / 2 {
                        if f64::from(*peak) >= DELIBERATE {
                            peaks.push(f64::from(*peak));
                        }
                        cur = None;
                    }
                }
                None if d >= PRESS_START => cur = Some(d),
                None => {}
            }
        }
        presses += peaks.len();
        if peaks.len() >= MIN_PRESSES {
            let shallow = percentile(&mut peaks, 0.1);
            let reach = (shallow / 10.0)
                .round()
                .clamp(f64::from(MIN_REACH), f64::from(MAX_REACH)) as u8;
            keys[k] = Some((peaks.len(), shallow, reach));
        }
    }
    Measured { keys, presses }
}

/// A stroke of the replay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replayed {
    pub t_us: u32,
    pub bits: u32,
    pub lines: Vec<String>,
}

const fn how_text(h: u8) -> &'static str {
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
    replay_tuned(Tuning::FROZEN, frames, cfg, refs)
}

pub fn replay_tuned(
    tun: Tuning,
    frames: &[CapFrame],
    cfg: &DepthStrokeCfg,
    refs: &Refs,
) -> (Vec<Replayed>, Vec<(u32, u32)>) {
    let map = StenoMap::LYK;
    let (mut ds, mut cap) = (DepthStroke::new(), Capture::new(map));
    let mut down = [false; NUM_KEYS];
    let mut new = Vec::new();
    for f in frames {
        let virt = *ds.step_tuned(&tun, cfg, refs, &map, &f.depth, f.time_us);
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
        let out = go(&f, "set steno --enable on").unwrap();
        assert!(out.contains("ON"), "{out}");
        // no dial, preset, window, policy or any measured-number setting exists
        for gone in [
            "--dial 5",
            "--preset fast",
            "--grace-ms 9",
            "--policy old",
            "--line 800",
            "--stop 20",
            "--settle 60",
            "--adapt on",
        ] {
            assert!(go(&f, &format!("set steno {gone}")).is_err(), "{gone}");
        }
        go(&f, "reach-set steno R4C2=77,T1=64").unwrap();
        let r = go(&f, "reach steno").unwrap();
        assert!(r.contains("R4C2 77") && r.contains("T1 64"), "{r}");
        assert!(go(&f, "reach-set steno R4C2=20").is_err());
        go(&f, "set steno --enable off").unwrap();
        assert!(go(&f, "reach steno").unwrap().contains("R4C2 77"));
    }

    #[test]
    fn plover_get_set_session() {
        let f = fake();
        let out = go(&f, "plover get").unwrap();
        assert!(out.contains("Plover HID off"), "{out}");
        for (m, word) in [
            ("mirror", "types every stroke a second time"),
            ("machine", "bypassed"),
        ] {
            let out = go(&f, &format!("plover set {m}")).unwrap();
            assert!(out.contains(word) && out.contains("RAM only"), "{out}");
            assert!(
                go(&f, "plover get")
                    .unwrap()
                    .contains(&format!("Plover HID {m}"))
            );
            // it is in the slot's stroke settings, and `stroke set` leaves it alone
            assert_eq!(read_cfg(&f, 2).unwrap().plover.name(), m);
            go(&f, "set steno --enable on").unwrap();
            assert_eq!(read_cfg(&f, 2).unwrap().plover.name(), m, "set keeps it");
            go(&f, "set steno --enable off").unwrap();
            assert!(
                go(&f, "get steno")
                    .unwrap()
                    .contains(&format!("Plover HID {m}"))
            );
        }
        go(&f, "plover set off").unwrap();
        assert_eq!(read_cfg(&f, 2).unwrap().plover.name(), "off");
        // the other slots are untouched, and bad words are refused
        assert_eq!(read_cfg(&f, 1).unwrap().plover.name(), "off");
        for bad in [
            "plover set on",
            "plover set",
            "plover",
            "plover get 2",
            "plover set mirror --x 1",
        ] {
            assert!(go(&f, bad).is_err(), "{bad}");
        }
        let a: Vec<String> = "plover set machine"
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let (w, fl) = crate::profiles::split_pub(&a).unwrap();
        let j = run(&f, &parse(&w, &fl).unwrap(), true).unwrap();
        assert_eq!(j, "{\"ok\":true,\"slot\":2,\"plover\":\"machine\"}\n");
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

    #[test]
    fn targets_and_alignment_count_what_went_wrong() {
        let map = StenoMap::LYK;
        let b = |ids: &[&str]| {
            ids.iter()
                .map(|i| map.bits(steno_common::keytable::key_index(i).unwrap()))
                .fold(0, |a, x| a | x)
        };
        let t = parse_targets("# a comment\nR4C2 R3C3\n\nT2, R4C3 # more\n").unwrap();
        assert_eq!(t, vec![b(&["R4C2", "R3C3"]), b(&["T2", "R4C3"])]);
        assert!(parse_targets("R9C9").is_err() && parse_targets("# nothing").is_err());
        let (s, t, k, p) = (b(&["R4C2"]), b(&["R3C3"]), b(&["R4C3"]), b(&["R3C4"]));
        let (c, _) = align(&[s | t, k], &[s | t, k]);
        assert_eq!((c.exact, c.errors()), (2, 0));
        let (c, _) = align(&[s, t, k], &[s | t, k]);
        assert_eq!((c.splits, c.exact, c.errors()), (1, 1, 3));
        let (c, _) = align(&[s | t], &[s, t]);
        assert_eq!((c.merges, c.exact), (1, 0));
        let (c, _) = align(&[s | p, k], &[s | t, k]);
        assert_eq!((c.dropped_keys, c.extra_keys, c.exact), (1, 1, 1));
        let (c, _) = align(&[s, k], &[s]);
        assert_eq!((c.extra_strokes, c.exact), (1, 1));
        let (c, _) = align(&[s], &[s, k]);
        assert_eq!((c.missing_strokes, c.exact), (1, 1));
    }

    #[test]
    fn score_compares_the_engine_and_the_plain_rule_on_the_owners_own_strokes() {
        let strokes: Vec<(&[&str], f64)> = (0..12)
            .map(|i| {
                if i % 2 == 0 {
                    (&["R4C2", "R3C3"][..], 0.0)
                } else {
                    (&["T2"][..], 0.0)
                }
            })
            .collect();
        let frames = parse_capture(&synth(&strokes, 990.0)).unwrap();
        let meant = parse_targets(&"R4C2 R3C3\nT2\n".repeat(6)).unwrap();
        let mut c = DepthStrokeCfg::OFF;
        c.enabled = true;
        let s = score(&frames, &c, &DEFAULT_REFS, &meant);
        assert_eq!((s.new.exact, s.new.errors()), (12, 0), "{:?}", s.new);
        assert_eq!((s.old.exact, s.old.errors()), (12, 0), "{:?}", s.old);
        let text = score_text(&frames, &c, &DEFAULT_REFS, &meant);
        assert!(
            text.contains("depth strokes") && text.contains("all keys up"),
            "{text}"
        );
        // wrong targets show up as errors, for both
        let wrong = parse_targets(&"R4C2\nT2\n".repeat(6)).unwrap();
        assert!(score(&frames, &c, &DEFAULT_REFS, &wrong).new.errors() > 0);
    }

    #[test]
    fn fit_is_a_development_tool_that_applies_nothing() {
        let strokes: Vec<(&[&str], f64)> = (0..16)
            .map(|i| {
                if i % 2 == 0 {
                    (&["R4C2", "R3C3"][..], 0.0)
                } else {
                    (&["T2"][..], 0.0)
                }
            })
            .collect();
        let frames = parse_capture(&synth(&strokes, 990.0)).unwrap();
        let meant = parse_targets(&"R4C2 R3C3\nT2\n".repeat(8)).unwrap();
        let mut c = DepthStrokeCfg::OFF;
        c.enabled = true;
        let text = fit_text(&frames, &c, &DEFAULT_REFS, &meant);
        assert!(
            text.contains("nothing is applied") && text.contains("frozen"),
            "{text}"
        );
        assert!(
            text.contains("verdict: the frozen constants are as good as any"),
            "{text}"
        );
        // the same fit twice gives the same report
        assert_eq!(fit_text(&frames, &c, &DEFAULT_REFS, &meant), text);
    }
}
