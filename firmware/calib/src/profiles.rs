//! `steno-calib profile ...` and `steno-calib socd ...`: the live profile and SOCD commands, over any `Link` (the
//! real board, or a fake in the tests). Output is plain text, or one JSON object per command with `--json`
//! (`{"ok":true,...}`, or `{"ok":false,"error":"..."}` on failure), so other programs can drive and check it.
//!
//! All travel values are thousandths of the calibrated travel (0..=1000), as in the firmware.

use std::fmt::Write as _;

use steno_common::keymap::BASE;
use steno_common::keymap::legend;
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::profile::{self, KeyParams, NUM_SLOTS, SLOT_NAMES, field};
use steno_common::protocol::{
    KEYS_PER_PROFILE_READ, ProfileInfo, Request, Response, Status, Target,
};
use steno_common::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair};

/// A connection that answers one request with one response.
pub trait Link {
    fn call(&self, req: Request) -> Result<Response, String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeySel {
    All,
    List(Vec<usize>),
}

/// The fields of a `profile set` that were given.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Edit {
    pub actuation: Option<u16>,
    pub release_point: Option<u16>,
    pub rapid_trigger: Option<bool>,
    pub rt_press: Option<u16>,
    pub rt_release: Option<u16>,
    pub top_deadzone: Option<u16>,
    pub bottom_deadzone: Option<u16>,
}

impl Edit {
    /// (field mask, values for those fields; the rest of the struct is filler the firmware ignores).
    pub const fn mask_and_params(&self) -> (u8, KeyParams) {
        let mut p = KeyParams::typing();
        let mut mask = 0;
        if let Some(v) = self.actuation {
            p.actuation = v;
            mask |= field::ACTUATION;
        }
        if let Some(v) = self.release_point {
            p.release_point = v;
            mask |= field::RELEASE_POINT;
        }
        if let Some(v) = self.rapid_trigger {
            p.rapid_trigger = v;
            mask |= field::RAPID_TRIGGER;
        }
        if let Some(v) = self.rt_press {
            p.rt_press = v;
            mask |= field::RT_PRESS;
        }
        if let Some(v) = self.rt_release {
            p.rt_release = v;
            mask |= field::RT_RELEASE;
        }
        if let Some(v) = self.top_deadzone {
            p.top_deadzone = v;
            mask |= field::TOP_DEADZONE;
        }
        if let Some(v) = self.bottom_deadzone {
            p.bottom_deadzone = v;
            mask |= field::BOTTOM_DEADZONE;
        }
        (mask, p)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileCmd {
    List,
    Get {
        slot: u8,
    },
    Set {
        slot: u8,
        keys: KeySel,
        edit: Edit,
    },
    Activate {
        slot: u8,
    },
    /// `None` = the slot that is active now.
    Save {
        slot: Option<u8>,
    },
    Defaults {
        slot: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocdCmd {
    Get { slot: u8 },
    Set { slot: u8, pair: u8, cfg: SocdPair },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Profile(ProfileCmd),
    Socd(SocdCmd),
}

pub const USAGE: &str = "\
profile / socd commands (travel values are thousandths of the calibrated travel, 0..1000; add --json for JSON):
  profile list                      slots, active and boot slot
  profile get <slot>                every key's parameters and the SOCD pairs of a slot
  profile set <slot> [--keys all|R3C4,R3C5,12,...] [--actuation N] [--release-point N] [--rapid-trigger on|off]
                     [--rt-press N] [--rt-release N] [--top-deadzone N] [--bottom-deadzone N]
                                    live, RAM only; keys default to all
  profile activate <slot>           make a slot active now (RAM only)
  profile save [<slot>]             write a slot to flash (default: the active one) and boot into the active slot
  profile defaults <slot>           reset a slot to its named default (RAM only)
  socd get <slot>                   the SOCD pairs of a slot
  socd set <slot> <pair> <keyA> <keyB> <off|neutral|last|first|depth> [--hysteresis N]
slots: 0-3 or gaming, typing, steno, spare; pairs: 0-7; keys: ids such as R3C4 or indices";

fn parse_slot(s: &str) -> Result<u8, String> {
    if let Some(i) = SLOT_NAMES.iter().position(|n| *n == s) {
        return Ok(i as u8);
    }
    match s.parse::<usize>() {
        Ok(i) if i < NUM_SLOTS => Ok(i as u8),
        _ => Err(format!(
            "bad slot {s:?} (0-{} or {})",
            NUM_SLOTS - 1,
            SLOT_NAMES.join(", ")
        )),
    }
}

fn parse_key(s: &str) -> Result<usize, String> {
    if let Some(i) = KEY_IDS.iter().position(|k| k.eq_ignore_ascii_case(s)) {
        return Ok(i);
    }
    match s.parse::<usize>() {
        Ok(i) if i < NUM_KEYS => Ok(i),
        _ => Err(format!(
            "unknown key {s:?} (an id such as R3C4, or 0-{})",
            NUM_KEYS - 1
        )),
    }
}

fn parse_travel(flag: &str, s: &str) -> Result<u16, String> {
    match s.parse::<u16>() {
        Ok(v) if v <= 1000 => Ok(v),
        _ => Err(format!("{flag}: {s:?} is not a number from 0 to 1000")),
    }
}

fn parse_bool(flag: &str, s: &str) -> Result<bool, String> {
    match s {
        "on" | "true" | "1" => Ok(true),
        "off" | "false" | "0" => Ok(false),
        _ => Err(format!("{flag}: expected on or off, got {s:?}")),
    }
}

/// Splits `args` into positional words and `--flag value` pairs (`--json` has no value; it is dropped here).
type Split<'a> = (Vec<&'a str>, Vec<(&'a str, &'a str)>);

fn split(args: &[String]) -> Result<Split<'_>, String> {
    let (mut words, mut flags) = (Vec::new(), Vec::new());
    let mut it = args.iter().map(String::as_str);
    while let Some(a) = it.next() {
        if a == "--json" {
            continue;
        }
        if a.starts_with("--") {
            let v = it.next().ok_or_else(|| format!("{a} needs a value"))?;
            flags.push((a, v));
        } else {
            words.push(a);
        }
    }
    Ok((words, flags))
}

/// Parses everything after `profile` or `socd` (`group`).
pub fn parse(group: &str, args: &[String]) -> Result<Cmd, String> {
    let (words, flags) = split(args)?;
    let no_flags = |name: &str| {
        flags
            .first()
            .map_or(Ok(()), |(f, _)| Err(format!("{name}: unexpected {f}")))
    };
    match (group, words.as_slice()) {
        ("profile", ["list"]) => no_flags("profile list").map(|()| Cmd::Profile(ProfileCmd::List)),
        ("profile", ["get", s]) => no_flags("profile get").and_then(|()| {
            Ok(Cmd::Profile(ProfileCmd::Get {
                slot: parse_slot(s)?,
            }))
        }),
        ("profile", ["activate", s]) => no_flags("profile activate").and_then(|()| {
            Ok(Cmd::Profile(ProfileCmd::Activate {
                slot: parse_slot(s)?,
            }))
        }),
        ("profile", ["defaults", s]) => no_flags("profile defaults").and_then(|()| {
            Ok(Cmd::Profile(ProfileCmd::Defaults {
                slot: parse_slot(s)?,
            }))
        }),
        ("profile", ["save"]) => {
            no_flags("profile save").map(|()| Cmd::Profile(ProfileCmd::Save { slot: None }))
        }
        ("profile", ["save", s]) => no_flags("profile save").and_then(|()| {
            Ok(Cmd::Profile(ProfileCmd::Save {
                slot: Some(parse_slot(s)?),
            }))
        }),
        ("profile", ["set", s]) => {
            let slot = parse_slot(s)?;
            let (mut keys, mut e) = (KeySel::All, Edit::default());
            for (f, v) in flags {
                match f {
                    "--keys" if v == "all" => keys = KeySel::All,
                    "--keys" => {
                        keys = KeySel::List(
                            v.split(',').map(parse_key).collect::<Result<Vec<_>, _>>()?,
                        );
                    }
                    "--actuation" => e.actuation = Some(parse_travel(f, v)?),
                    "--release-point" => e.release_point = Some(parse_travel(f, v)?),
                    "--rapid-trigger" => e.rapid_trigger = Some(parse_bool(f, v)?),
                    "--rt-press" => e.rt_press = Some(parse_travel(f, v)?),
                    "--rt-release" => e.rt_release = Some(parse_travel(f, v)?),
                    "--top-deadzone" => e.top_deadzone = Some(parse_travel(f, v)?),
                    "--bottom-deadzone" => e.bottom_deadzone = Some(parse_travel(f, v)?),
                    _ => return Err(format!("profile set: unknown option {f}")),
                }
            }
            if e == Edit::default() {
                return Err(
                    "profile set: nothing to change (give at least one value option)".into(),
                );
            }
            Ok(Cmd::Profile(ProfileCmd::Set {
                slot,
                keys,
                edit: e,
            }))
        }
        ("socd", ["get", s]) => no_flags("socd get").and_then(|()| {
            Ok(Cmd::Socd(SocdCmd::Get {
                slot: parse_slot(s)?,
            }))
        }),
        ("socd", ["set", s, pair, a, b, mode]) => {
            let mut hysteresis = 0;
            for (f, v) in flags {
                match f {
                    "--hysteresis" => hysteresis = parse_travel(f, v)?,
                    _ => return Err(format!("socd set: unknown option {f}")),
                }
            }
            let pair = pair
                .parse::<u8>()
                .ok()
                .filter(|p| (*p as usize) < MAX_SOCD_PAIRS)
                .ok_or_else(|| format!("bad pair {pair:?} (0-{})", MAX_SOCD_PAIRS - 1))?;
            let mode = SocdMode::from_name(mode)
                .ok_or_else(|| format!("bad mode {mode:?} (off, neutral, last, first, depth)"))?;
            Ok(Cmd::Socd(SocdCmd::Set {
                slot: parse_slot(s)?,
                pair,
                cfg: SocdPair {
                    key_a: parse_key(a)? as u8,
                    key_b: parse_key(b)? as u8,
                    mode,
                    hysteresis,
                },
            }))
        }
        _ => Err(format!("unknown {group} command: {}", words.join(" "))),
    }
}

// ---- running -------------------------------------------------------------------------------------------------

fn ack(link: &dyn Link, req: Request) -> Result<u16, String> {
    match link.call(req)? {
        Response::Ack {
            status: Status::Ok,
            detail,
            ..
        } => Ok(detail),
        Response::Ack { status, detail, .. } => {
            Err(format!("board refused: {status:?} (detail {detail})"))
        }
        other => Err(format!("unexpected answer {other:?}")),
    }
}

fn info(link: &dyn Link) -> Result<ProfileInfo, String> {
    match link.call(Request::ProfileInfo)? {
        Response::ProfileInfo(i) => Ok(i),
        Response::Ack { status, .. } => Err(format!(
            "board refused: {status:?} (is the firmware older than protocol 2 (profiles)?)"
        )),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// All keys of a slot.
fn read_keys(link: &dyn Link, slot: u8) -> Result<Vec<KeyParams>, String> {
    let mut all = Vec::with_capacity(NUM_KEYS);
    while all.len() < NUM_KEYS {
        match link.call(Request::GetProfile {
            slot,
            first: all.len() as u8,
        })? {
            Response::ProfileKeys { count, keys, .. } if count > 0 => {
                all.extend_from_slice(&keys[..count as usize]);
            }
            Response::Ack { status, detail, .. } => {
                return Err(format!("board refused: {status:?} (detail {detail})"));
            }
            other => return Err(format!("unexpected answer {other:?}")),
        }
    }
    Ok(all)
}

fn read_pairs(link: &dyn Link, slot: u8) -> Result<Vec<SocdPair>, String> {
    (0..MAX_SOCD_PAIRS as u8)
        .map(|pair| match link.call(Request::GetSocd { slot, pair })? {
            Response::Socd { cfg, .. } => Ok(cfg),
            Response::Ack { status, detail, .. } => {
                Err(format!("board refused: {status:?} (detail {detail})"))
            }
            other => Err(format!("unexpected answer {other:?}")),
        })
        .collect()
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn key_label(i: usize) -> String {
    format!("{} ({})", KEY_IDS[i], legend(BASE[i]))
}

fn key_json(i: usize, k: &KeyParams) -> String {
    format!(
        "{{\"index\":{i},\"id\":{},\"actuation\":{},\"release_point\":{},\"rapid_trigger\":{},\"rt_press\":{},\
         \"rt_release\":{},\"top_deadzone\":{},\"bottom_deadzone\":{}}}",
        json_str(KEY_IDS[i]),
        k.actuation,
        k.release_point,
        k.rapid_trigger,
        k.rt_press,
        k.rt_release,
        k.top_deadzone,
        k.bottom_deadzone
    )
}

fn pair_json(p: usize, c: SocdPair) -> String {
    format!(
        "{{\"pair\":{p},\"key_a\":{},\"key_b\":{},\"mode\":{},\"hysteresis\":{}}}",
        c.key_a,
        c.key_b,
        json_str(c.mode.name()),
        c.hysteresis
    )
}

fn key_text(k: &KeyParams) -> String {
    format!(
        "actuation {} release {} rapid trigger {} (press {} / release {}) dead zones {} / {}",
        k.actuation,
        k.release_point,
        if k.rapid_trigger { "on" } else { "off" },
        k.rt_press,
        k.rt_release,
        k.top_deadzone,
        k.bottom_deadzone
    )
}

fn pair_text(p: usize, c: SocdPair) -> String {
    if c.mode == SocdMode::Off {
        format!("pair {p}: off")
    } else {
        format!(
            "pair {p}: {} <-> {}, {}{}",
            key_label(c.key_a as usize),
            key_label(c.key_b as usize),
            c.mode.name(),
            if c.mode == SocdMode::DepthWins {
                format!(", hysteresis {}", c.hysteresis)
            } else {
                String::new()
            }
        )
    }
}

const fn slot_name(slot: u8) -> &'static str {
    SLOT_NAMES[slot as usize % NUM_SLOTS]
}

fn get_text(slot: u8, keys: &[KeyParams], pairs: &[SocdPair]) -> String {
    let mut s = format!("slot {slot} ({})\n", slot_name(slot));
    // runs of equal keys on one line
    let mut start = 0;
    while start < keys.len() {
        let mut end = start + 1;
        while end < keys.len() && keys[end] == keys[start] {
            end += 1;
        }
        let who = if end - start == keys.len() {
            "all keys".to_owned()
        } else if end - start == 1 {
            key_label(start)
        } else {
            format!("{} .. {}", key_label(start), key_label(end - 1))
        };
        let _ = writeln!(s, "  {who}: {}", key_text(&keys[start]));
        start = end;
    }
    for (p, c) in pairs.iter().enumerate() {
        let _ = writeln!(s, "  {}", pair_text(p, *c));
    }
    s
}

/// Runs a command; returns what to print on success.
pub fn run(link: &dyn Link, cmd: &Cmd, json: bool) -> Result<String, String> {
    match cmd {
        Cmd::Profile(ProfileCmd::List) => {
            let i = info(link)?;
            if json {
                let slots: Vec<String> = (0..i.slots)
                    .map(|n| {
                        format!(
                            "{{\"slot\":{n},\"name\":{},\"active\":{},\"boot\":{}}}",
                            json_str(slot_name(n)),
                            n == i.active,
                            n == i.boot
                        )
                    })
                    .collect();
                Ok(format!(
                    "{{\"ok\":true,\"protocol\":{},\"active\":{},\"boot\":{},\"num_keys\":{},\"max_pairs\":{},\
                     \"page\":{},\"slots\":[{}]}}\n",
                    i.protocol,
                    i.active,
                    i.boot,
                    i.num_keys,
                    i.max_pairs,
                    json_str(profile::page_error_text(i.page_error)),
                    slots.join(",")
                ))
            } else {
                let mut s = format!(
                    "protocol {}, {} keys, {}\n",
                    i.protocol,
                    i.num_keys,
                    profile::page_error_text(i.page_error)
                );
                for n in 0..i.slots {
                    let _ = writeln!(
                        s,
                        "  {n} {:<7}{}{}",
                        slot_name(n),
                        if n == i.active { " active" } else { "" },
                        if n == i.boot { " boot" } else { "" }
                    );
                }
                Ok(s)
            }
        }
        Cmd::Profile(ProfileCmd::Get { slot }) => {
            let (keys, pairs) = (read_keys(link, *slot)?, read_pairs(link, *slot)?);
            if json {
                let k: Vec<String> = keys
                    .iter()
                    .enumerate()
                    .map(|(i, k)| key_json(i, k))
                    .collect();
                let p: Vec<String> = pairs
                    .iter()
                    .enumerate()
                    .map(|(i, c)| pair_json(i, *c))
                    .collect();
                Ok(format!(
                    "{{\"ok\":true,\"slot\":{slot},\"name\":{},\"keys\":[{}],\"socd\":[{}]}}\n",
                    json_str(slot_name(*slot)),
                    k.join(","),
                    p.join(",")
                ))
            } else {
                Ok(get_text(*slot, &keys, &pairs))
            }
        }
        Cmd::Profile(ProfileCmd::Set { slot, keys, edit }) => {
            let (mask, params) = edit.mask_and_params();
            let target = match keys {
                KeySel::All => Target::all(),
                KeySel::List(l) => Target::keys(l),
            };
            let n = ack(
                link,
                Request::SetKeyParams {
                    slot: *slot,
                    mask,
                    target,
                    params,
                },
            )?;
            Ok(if json {
                format!("{{\"ok\":true,\"slot\":{slot},\"keys_changed\":{n}}}\n")
            } else {
                format!(
                    "slot {slot} ({}): {n} keys updated (RAM only; `profile save` keeps it)\n",
                    slot_name(*slot)
                )
            })
        }
        Cmd::Profile(ProfileCmd::Activate { slot }) => {
            ack(link, Request::ActivateProfile { slot: *slot })?;
            Ok(if json {
                format!("{{\"ok\":true,\"active\":{slot}}}\n")
            } else {
                format!(
                    "slot {slot} ({}) is active (until power-off, unless saved)\n",
                    slot_name(*slot)
                )
            })
        }
        Cmd::Profile(ProfileCmd::Save { slot }) => {
            let slot = match slot {
                Some(s) => *s,
                None => info(link)?.active,
            };
            ack(link, Request::SaveProfile { slot })?;
            let i = info(link)?;
            Ok(if json {
                format!("{{\"ok\":true,\"saved\":{slot},\"boot\":{}}}\n", i.boot)
            } else {
                format!(
                    "slot {slot} ({}) saved to flash; the board boots into slot {} ({})\n",
                    slot_name(slot),
                    i.boot,
                    slot_name(i.boot)
                )
            })
        }
        Cmd::Profile(ProfileCmd::Defaults { slot }) => {
            ack(link, Request::LoadDefaults { slot: *slot })?;
            Ok(if json {
                format!("{{\"ok\":true,\"slot\":{slot}}}\n")
            } else {
                format!(
                    "slot {slot} ({}) reset to its defaults (RAM only)\n",
                    slot_name(*slot)
                )
            })
        }
        Cmd::Socd(SocdCmd::Get { slot }) => {
            let pairs = read_pairs(link, *slot)?;
            Ok(if json {
                let p: Vec<String> = pairs
                    .iter()
                    .enumerate()
                    .map(|(i, c)| pair_json(i, *c))
                    .collect();
                format!(
                    "{{\"ok\":true,\"slot\":{slot},\"socd\":[{}]}}\n",
                    p.join(",")
                )
            } else {
                let mut s = String::new();
                for (p, c) in pairs.iter().enumerate() {
                    let _ = writeln!(s, "{}", pair_text(p, *c));
                }
                s
            })
        }
        Cmd::Socd(SocdCmd::Set { slot, pair, cfg }) => {
            ack(
                link,
                Request::SetSocd {
                    slot: *slot,
                    pair: *pair,
                    cfg: *cfg,
                },
            )?;
            Ok(if json {
                format!("{{\"ok\":true,\"slot\":{slot},\"pair\":{pair}}}\n")
            } else {
                format!(
                    "slot {slot} {} (RAM only)\n",
                    pair_text(*pair as usize, *cfg)
                )
            })
        }
    }
}

/// The failure line for `--json`.
pub fn error_json(msg: &str) -> String {
    format!("{{\"ok\":false,\"error\":{}}}\n", json_str(msg))
}

const _: () = assert!(KEYS_PER_PROFILE_READ > 0);

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use steno_common::profile::ProfileSet;
    use steno_common::service::{Handled, ProfileService};

    use super::*;

    /// The real device logic behind the `Link`, with the real wire encoding both ways.
    struct Fake {
        svc: RefCell<ProfileService>,
        flash: RefCell<ProfileSet>,
        writes: RefCell<usize>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                svc: RefCell::new(ProfileService::from_set(ProfileSet::defaults(), 2)),
                flash: RefCell::new(ProfileSet::defaults()),
                writes: RefCell::new(0),
            }
        }
    }

    impl Link for Fake {
        fn call(&self, req: Request) -> Result<Response, String> {
            let raw = req.encode();
            let req = Request::decode_checked(&raw).map_err(|s| format!("decode {s:?}"))?;
            let mut svc = self.svc.borrow_mut();
            let r = match svc.handle(&req) {
                Handled::Reply(r) => r,
                Handled::NotProfile => return Err("not profile".into()),
                Handled::Save { slot } => {
                    let base = self.flash.borrow().clone();
                    match svc.plan_save(slot, Some(base)) {
                        Ok(set) => {
                            *self.writes.borrow_mut() += 1;
                            *self.flash.borrow_mut() = set.clone();
                            svc.commit_save(&set)
                        }
                        Err(r) => r,
                    }
                }
            };
            Response::decode(raw[0], &r.encode()).ok_or_else(|| "bad response".into())
        }
    }

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    fn go(f: &Fake, group: &str, line: &str, json: bool) -> Result<String, String> {
        let cmd = parse(group, &args(line))?;
        run(f, &cmd, json)
    }

    #[test]
    fn parses() {
        assert_eq!(
            parse("profile", &args("get steno")),
            Ok(Cmd::Profile(ProfileCmd::Get { slot: 2 }))
        );
        assert_eq!(
            parse("profile", &args("save")),
            Ok(Cmd::Profile(ProfileCmd::Save { slot: None }))
        );
        assert_eq!(
            parse("profile", &args("activate 3 --json")),
            Ok(Cmd::Profile(ProfileCmd::Activate { slot: 3 }))
        );
        let c = parse(
            "profile",
            &args("set gaming --keys R1C1,5 --actuation 200 --rapid-trigger off"),
        )
        .unwrap();
        let Cmd::Profile(ProfileCmd::Set { slot, keys, edit }) = c else {
            panic!()
        };
        assert_eq!((slot, keys), (0, KeySel::List(vec![0, 5])));
        assert_eq!(edit.actuation, Some(200));
        assert_eq!(edit.rapid_trigger, Some(false));
        assert_eq!(
            edit.mask_and_params().0,
            field::ACTUATION | field::RAPID_TRIGGER
        );
        let c = parse(
            "socd",
            &args("set typing 2 R3C4 R3C5 depth --hysteresis 30"),
        )
        .unwrap();
        assert!(matches!(
            c,
            Cmd::Socd(SocdCmd::Set {
                slot: 1,
                pair: 2,
                cfg: SocdPair {
                    mode: SocdMode::DepthWins,
                    hysteresis: 30,
                    ..
                }
            })
        ));
    }

    #[test]
    fn rejects_bad_input() {
        for (g, l) in [
            ("profile", "get 9"),
            ("profile", "get nothing"),
            ("profile", "set 0"),
            ("profile", "set 0 --actuation 2000"),
            ("profile", "set 0 --actuation"),
            ("profile", "set 0 --keys R99C99 --actuation 5"),
            ("profile", "set 0 --rapid-trigger maybe"),
            ("profile", "set 0 --frobnicate 1"),
            ("profile", "list now"),
            ("profile", "list --keys all"),
            ("profile", "explode"),
            ("socd", "set 0 8 1 2 neutral"),
            ("socd", "set 0 0 1 2 snap"),
            ("socd", "set 0 0 1 neutral"),
            ("socd", "set 0 0 1 2 neutral --hysteresis 5000"),
            ("socd", "get"),
        ] {
            assert!(parse(g, &args(l)).is_err(), "{g} {l}");
        }
    }

    #[test]
    fn session_text_and_json() {
        let f = Fake::new();
        let list = go(&f, "profile", "list", false).unwrap();
        assert!(list.contains("1 typing  active boot"), "{list}");
        let j = go(&f, "profile", "list", true).unwrap();
        assert!(j.starts_with("{\"ok\":true,\"protocol\":3,\"active\":1,"));
        assert!(j.contains("\"name\":\"steno\",\"active\":false,\"boot\":false"));

        assert!(
            go(&f, "profile", "activate steno", false)
                .unwrap()
                .contains("slot 2 (steno) is active")
        );
        assert!(
            go(&f, "profile", "list", true)
                .unwrap()
                .contains("\"active\":2")
        );

        let out = go(
            &f,
            "profile",
            "set 2 --keys R3C4,R3C5 --actuation 700 --release-point 650",
            false,
        )
        .unwrap();
        assert!(out.contains("2 keys updated"), "{out}");
        let get = go(&f, "profile", "get steno", false).unwrap();
        assert!(get.contains("actuation 700 release 650"), "{get}");
        assert!(get.contains("actuation 900 release 850"), "{get}");
        assert!(get.contains("pair 0: off"));

        go(&f, "socd", "set steno 0 R3C4 R3C5 last", false).unwrap();
        let s = go(&f, "socd", "get steno", false).unwrap();
        assert!(s.contains("pair 0: R3C4"), "{s}");
        assert!(s.contains("last"));
        assert!(s.contains("pair 7: off"));
        let sj = go(&f, "socd", "get steno", true).unwrap();
        assert!(sj.contains("\"mode\":\"last\""), "{sj}");
        assert_eq!(sj.matches("\"pair\":").count(), MAX_SOCD_PAIRS);

        let gj = go(&f, "profile", "get 2", true).unwrap();
        assert_eq!(gj.matches("\"index\":").count(), NUM_KEYS);
        assert!(gj.contains("\"actuation\":700"));
        assert!(gj.ends_with("}\n"));

        assert_eq!(*f.writes.borrow(), 0, "nothing above wrote flash");
        let saved = go(&f, "profile", "save", false).unwrap();
        assert!(saved.contains("slot 2 (steno) saved"), "{saved}");
        assert!(saved.contains("boots into slot 2"));
        assert_eq!(*f.writes.borrow(), 1);
        assert_eq!(
            f.flash.borrow().slots[2].keys[parse_key("R3C4").unwrap()].actuation,
            700
        );
        assert!(
            go(&f, "profile", "save", true)
                .unwrap()
                .contains("\"saved\":2,\"boot\":2")
        );

        go(&f, "profile", "defaults steno", false).unwrap();
        assert!(
            go(&f, "profile", "get steno", false)
                .unwrap()
                .contains("all keys: actuation 900")
        );
    }

    #[test]
    fn board_errors_surface() {
        let f = Fake::new();
        let e = go(&f, "profile", "set 1 --actuation 5", false).unwrap_err();
        assert!(e.contains("BadParams"), "{e}");
        let e = go(&f, "socd", "set 1 0 3 3 neutral", false).unwrap_err();
        assert!(e.contains("BadSocd"), "{e}");
        let j = error_json("board refused: \"x\"\nline");
        assert_eq!(
            j,
            "{\"ok\":false,\"error\":\"board refused: \\\"x\\\"\\nline\"}\n"
        );
    }
}
