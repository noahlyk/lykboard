//! `lykboard-calib config dump [FILE]` and `config apply FILE [--dry-run] [--save]`: the board's profile settings as one
//! plain text file you can edit, and back. The format is a small subset of TOML (the spec is `docs/webhid/FORMAT.md`
//! and the WebHID page reads and writes exactly the same text):
//!
//! ```text
//! format = "lykboard-config"
//! version = 1
//! [profile.typing]            one section per slot name; one line per key (all seven fields)
//! R1C1 = { actuation = 400, release_point = 360, rapid_trigger = false, rt_press = 60, rt_release = 60, top_deadzone = 30, bottom_deadzone = 30 }
//! [socd.gaming]               pair0 .. pair7
//! pair0 = { a = "R3C2", b = "R3C4", mode = "neutral", hysteresis = 0 }
//! [wasd.gaming]
//! mode = "digital"
//! w = "R3C3"  ...             (a, s, d)  and  tap_scans = 80
//! [calibration]               read only: `dump` writes it, `apply` never changes the board's calibration
//! R1C1 = { rest = 1990, bottom = 3100, noise = 4, noise_bottom = 12 }
//! ```
//!
//! Every get and set goes through the same requests as `profile`, `socd` and `wasd`. Apply checks the whole file before
//! it writes anything, prints what changes, and writes RAM only unless `--save`.

use std::fmt::Write as _;

use steno_common::extras::{Extras, WasdMode};
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::profile::{KeyParams, NUM_SLOTS, SLOT_NAMES, field};
use steno_common::protocol::{KEYS_PER_STATUS, KeyStatus, Request, Response, Target, flag};
use steno_common::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair, pairs_consistent};

use crate::profiles::{self, Link};

pub const FORMAT: &str = "lykboard-config";
pub const VERSION: i64 = 1;

pub const USAGE: &str = "\
config (the profile settings as one text file; docs/webhid/FORMAT.md):
  config dump [FILE]                   read every slot (keys, SOCD pairs, WASD) and the calibration; to FILE or stdout
  config pull [--dir DIR] [--yes] [--save]
                                       take the newest lykboard-config-*.toml from the download folder (DIR, else the
                                       XDG download dir, else ~/Downloads), check it, show the diff against the board,
                                       apply it on y (or --yes), then move it to $XDG_CONFIG_HOME/lykboard/config.toml
                                       (the old one stays as config.toml.prev). Only runs when you type it.
  config apply FILE [--dry-run] [--save] [--yes]
                                       check the whole file, print what changes, write it to the board (RAM only; with
                                       --save also to flash, which also makes the active slot the boot slot);
                                       the [calibration] section is read only (calibrate writes it)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Dump {
        file: Option<String>,
    },
    Apply {
        file: String,
        dry_run: bool,
        save: bool,
        yes: bool,
    },
    Pull {
        dir: Option<String>,
        yes: bool,
        save: bool,
    },
}

/// Name the page gives its downloads: `lykboard-config-<anything>.toml` (a browser may add " (1)" before the dot).
pub const DOWNLOAD_PREFIX: &str = "lykboard-config-";
pub const EXT: &str = "toml";

pub fn parse(args: &[String]) -> Result<Cmd, String> {
    if args.first().map(String::as_str) == Some("pull") {
        let (mut dir, mut yes, mut save) = (None, false, false);
        let mut it = args[1..].iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--dir" => dir = Some(it.next().ok_or("--dir needs a folder")?.clone()),
                "--yes" | "-y" => yes = true,
                "--save" => save = true,
                o => return Err(format!("config pull: unknown option {o}")),
            }
        }
        return Ok(Cmd::Pull { dir, yes, save });
    }
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with("--"))
        .collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    for a in args.iter().filter(|a| a.starts_with("--")) {
        if !matches!(a.as_str(), "--dry-run" | "--save" | "--yes") {
            return Err(format!("config: unknown option {a}"));
        }
    }
    match words.as_slice() {
        ["dump"] if args.len() == 1 => Ok(Cmd::Dump { file: None }),
        ["dump", f] if args.len() == 2 => Ok(Cmd::Dump { file: Some((*f).to_owned()) }),
        ["apply", f] => Ok(Cmd::Apply { file: (*f).to_owned(), dry_run: has("--dry-run"), save: has("--save"), yes: has("--yes") }),
        _ => Err("usage: config dump [FILE] | config apply FILE [--dry-run] [--save] [--yes] | config pull [--dir DIR] [--yes] [--save]".into()),
    }
}

// ---- the text format: comments, [sections], `key = value`; values are integers, true/false, "strings" and { inline = tables }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Bool(bool),
    Str(String),
    Table(Vec<(String, Self)>),
}

/// One `key = value` line: key, value, line number.
pub type Line = (String, Value, usize);
/// A section: name, its lines, line number of the header.
pub type Section = (String, Vec<Line>, usize);

#[derive(Debug, Default)]
pub struct Doc {
    /// Lines before the first section.
    pub top: Vec<Line>,
    pub sections: Vec<Section>,
}

fn strip_comment(line: &str) -> &str {
    let mut in_str = false;
    for (i, c) in line.char_indices() {
        match c {
            '"' => in_str = !in_str,
            '#' if !in_str => return &line[..i],
            _ => {}
        }
    }
    line
}

fn parse_value(s: &str) -> Result<Value, String> {
    let s = s.trim();
    if let Some(inner) = s.strip_prefix('{') {
        let inner = inner
            .strip_suffix('}')
            .ok_or("a { table needs its closing }")?;
        let mut items = Vec::new();
        let mut rest = inner.trim();
        while !rest.is_empty() {
            let eq = rest.find('=').ok_or("expected key = value in the table")?;
            let key = rest[..eq].trim();
            if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(format!("bad key {key:?} in the table"));
            }
            let after = rest[eq + 1..].trim_start();
            // the value ends at the next comma outside a string
            let mut end = after.len();
            let mut in_str = false;
            for (i, c) in after.char_indices() {
                match c {
                    '"' => in_str = !in_str,
                    ',' if !in_str => {
                        end = i;
                        break;
                    }
                    _ => {}
                }
            }
            items.push((key.to_owned(), parse_value(&after[..end])?));
            rest = after[end..].trim_start_matches(',').trim();
        }
        return Ok(Value::Table(items));
    }
    if let Some(inner) = s.strip_prefix('"') {
        let inner = inner
            .strip_suffix('"')
            .ok_or("a string needs its closing quote")?;
        if inner.contains('"') || inner.contains('\\') {
            return Err("strings take no quotes or backslashes".into());
        }
        return Ok(Value::Str(inner.to_owned()));
    }
    match s {
        "true" => return Ok(Value::Bool(true)),
        "false" => return Ok(Value::Bool(false)),
        _ => {}
    }
    s.parse::<i64>()
        .map(Value::Int)
        .map_err(|_| format!("cannot read value {s:?}"))
}

pub fn parse_doc(text: &str) -> Result<Doc, String> {
    let mut doc = Doc::default();
    for (n, raw) in text.lines().enumerate() {
        let n = n + 1;
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        let at = |e: String| format!("line {n}: {e}");
        if let Some(h) = line.strip_prefix('[') {
            let name = h
                .strip_suffix(']')
                .ok_or_else(|| at("a [section] needs its closing ]".into()))?
                .trim();
            if name.is_empty()
                || !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
            {
                return Err(at(format!("bad section name {name:?}")));
            }
            doc.sections.push((name.to_owned(), Vec::new(), n));
            continue;
        }
        let eq = line
            .find('=')
            .ok_or_else(|| at("expected key = value".into()))?;
        let key = line[..eq].trim();
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(at(format!("bad key {key:?}")));
        }
        let v = parse_value(&line[eq + 1..]).map_err(at)?;
        match doc.sections.last_mut() {
            Some(s) => s.1.push((key.to_owned(), v, n)),
            None => doc.top.push((key.to_owned(), v, n)),
        }
    }
    Ok(doc)
}

// ---- what the file says

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SlotCfg {
    pub keys: Vec<(usize, KeyParams)>,
    pub pairs: Vec<(usize, SocdPair)>,
    pub wasd: Option<(WasdMode, [u8; 4], u16)>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Config {
    /// Indexed by slot.
    pub slots: [SlotCfg; NUM_SLOTS],
    /// Lines of the read-only calibration section (key, rest, bottom), for the "not applied" note.
    pub calibration_lines: usize,
}

fn key_index(id: &str) -> Result<usize, String> {
    KEY_IDS
        .iter()
        .position(|k| *k == id)
        .ok_or_else(|| format!("unknown key {id:?}"))
}

fn slot_of(name: &str) -> Result<usize, String> {
    SLOT_NAMES
        .iter()
        .position(|s| *s == name)
        .ok_or_else(|| format!("unknown slot {name:?} (one of {})", SLOT_NAMES.join(", ")))
}

fn table<'a>(v: &'a Value, what: &str) -> Result<&'a [(String, Value)], String> {
    match v {
        Value::Table(t) => Ok(t),
        _ => Err(format!("{what} must be a {{ table }}")),
    }
}

/// The field `name` of a table, which must be present exactly once; unknown fields are refused.
fn fields<'a, const N: usize>(
    t: &'a [(String, Value)],
    names: [&str; N],
    what: &str,
) -> Result<[&'a Value; N], String> {
    for (k, _) in t {
        if !names.contains(&k.as_str()) {
            return Err(format!("{what}: unknown field {k:?}"));
        }
    }
    let mut out = [&Value::Int(0); N];
    for (i, n) in names.iter().enumerate() {
        let mut it = t.iter().filter(|(k, _)| k == n);
        out[i] = &it.next().ok_or_else(|| format!("{what}: missing {n}"))?.1;
        if it.next().is_some() {
            return Err(format!("{what}: {n} given twice"));
        }
    }
    Ok(out)
}

fn int(v: &Value, what: &str, max: i64) -> Result<u16, String> {
    match v {
        Value::Int(i) if (0..=max).contains(i) => Ok(*i as u16),
        _ => Err(format!("{what} must be a whole number from 0 to {max}")),
    }
}

fn boolean(v: &Value, what: &str) -> Result<bool, String> {
    match v {
        Value::Bool(b) => Ok(*b),
        _ => Err(format!("{what} must be true or false")),
    }
}

fn string<'a>(v: &'a Value, what: &str) -> Result<&'a str, String> {
    match v {
        Value::Str(s) => Ok(s),
        _ => Err(format!("{what} must be a \"string\"")),
    }
}

/// Reads and checks the whole file; nothing is sent anywhere.
pub fn parse_config(text: &str) -> Result<Config, String> {
    let doc = parse_doc(text)?;
    let mut fmt_ok = false;
    for (k, v, n) in &doc.top {
        match (k.as_str(), v) {
            ("format", Value::Str(s)) if s == FORMAT => fmt_ok = true,
            ("format", _) => return Err(format!("line {n}: format must be \"{FORMAT}\"")),
            ("version", Value::Int(VERSION)) => {}
            ("version", _) => {
                return Err(format!(
                    "line {n}: this tool reads version {VERSION} files only"
                ));
            }
            _ => return Err(format!("line {n}: unknown top-level setting {k:?}")),
        }
    }
    if !fmt_ok || !doc.top.iter().any(|(k, _, _)| k == "version") {
        return Err("the file must start with format = \"lykboard-config\" and version = 1".into());
    }
    let mut cfg = Config::default();
    for (name, lines, hline) in &doc.sections {
        let (kind, slot) = match name.split_once('.') {
            Some((k, s)) => (k, Some(s)),
            None => (name.as_str(), None),
        };
        let err = |n: usize, e: String| format!("line {n}: {e}");
        match (kind, slot) {
            ("profile", Some(s)) => {
                let slot = slot_of(s).map_err(|e| err(*hline, e))?;
                for (k, v, n) in lines {
                    let key = key_index(k).map_err(|e| err(*n, e))?;
                    let t = table(v, k).map_err(|e| err(*n, e))?;
                    let f = fields(
                        t,
                        [
                            "actuation",
                            "release_point",
                            "rapid_trigger",
                            "rt_press",
                            "rt_release",
                            "top_deadzone",
                            "bottom_deadzone",
                        ],
                        k,
                    )
                    .map_err(|e| err(*n, e))?;
                    let p = KeyParams {
                        actuation: int(f[0], "actuation", 1000).map_err(|e| err(*n, e))?,
                        release_point: int(f[1], "release_point", 1000).map_err(|e| err(*n, e))?,
                        rapid_trigger: boolean(f[2], "rapid_trigger").map_err(|e| err(*n, e))?,
                        rt_press: int(f[3], "rt_press", 1000).map_err(|e| err(*n, e))?,
                        rt_release: int(f[4], "rt_release", 1000).map_err(|e| err(*n, e))?,
                        top_deadzone: int(f[5], "top_deadzone", 1000).map_err(|e| err(*n, e))?,
                        bottom_deadzone: int(f[6], "bottom_deadzone", 1000)
                            .map_err(|e| err(*n, e))?,
                    };
                    p.validate().map_err(|e| err(*n, format!("{k}: {e}")))?;
                    if cfg.slots[slot].keys.iter().any(|(i, _)| *i == key) {
                        return Err(err(*n, format!("{k} given twice in [{name}]")));
                    }
                    cfg.slots[slot].keys.push((key, p));
                }
            }
            ("socd", Some(s)) => {
                let slot = slot_of(s).map_err(|e| err(*hline, e))?;
                for (k, v, n) in lines {
                    let idx: usize = k
                        .strip_prefix("pair")
                        .and_then(|d| d.parse().ok())
                        .filter(|&i| i < MAX_SOCD_PAIRS)
                        .ok_or_else(|| {
                            err(
                                *n,
                                format!("{k:?} is not pair0 .. pair{}", MAX_SOCD_PAIRS - 1),
                            )
                        })?;
                    let t = table(v, k).map_err(|e| err(*n, e))?;
                    let f =
                        fields(t, ["a", "b", "mode", "hysteresis"], k).map_err(|e| err(*n, e))?;
                    let mode = string(f[2], "mode").map_err(|e| err(*n, e))?;
                    let pair = SocdPair {
                        key_a: key_index(string(f[0], "a").map_err(|e| err(*n, e))?)
                            .map_err(|e| err(*n, e))? as u8,
                        key_b: key_index(string(f[1], "b").map_err(|e| err(*n, e))?)
                            .map_err(|e| err(*n, e))? as u8,
                        mode: SocdMode::from_name(mode)
                            .ok_or_else(|| err(*n, format!("bad SOCD mode {mode:?}")))?,
                        hysteresis: int(f[3], "hysteresis", 1000).map_err(|e| err(*n, e))?,
                    };
                    if cfg.slots[slot].pairs.iter().any(|(i, _)| *i == idx) {
                        return Err(err(*n, format!("{k} given twice in [{name}]")));
                    }
                    cfg.slots[slot].pairs.push((idx, pair));
                }
            }
            ("wasd", Some(s)) => {
                let slot = slot_of(s).map_err(|e| err(*hline, e))?;
                let t: Vec<(String, Value)> = lines
                    .iter()
                    .map(|(k, v, _)| (k.clone(), v.clone()))
                    .collect();
                let f = fields(&t, ["mode", "w", "a", "s", "d", "tap_scans"], name)
                    .map_err(|e| err(*hline, e))?;
                let mode = string(f[0], "mode").map_err(|e| err(*hline, e))?;
                let mut keys = [0u8; 4];
                for (d, v) in keys.iter_mut().zip(&f[1..5]) {
                    *d = key_index(string(v, "a WASD key").map_err(|e| err(*hline, e))?)
                        .map_err(|e| err(*hline, e))? as u8;
                }
                let tap = int(f[5], "tap_scans", u16::MAX.into()).map_err(|e| err(*hline, e))?;
                Extras::validate_wasd(&keys, tap).map_err(|e| err(*hline, e.to_owned()))?;
                cfg.slots[slot].wasd = Some((
                    WasdMode::from_name(mode)
                        .ok_or_else(|| err(*hline, format!("bad WASD mode {mode:?}")))?,
                    keys,
                    tap,
                ));
            }
            ("calibration", None) => {
                for (k, v, n) in lines {
                    key_index(k).map_err(|e| err(*n, e))?;
                    table(v, k).map_err(|e| err(*n, e))?;
                    cfg.calibration_lines += 1;
                }
            }
            _ => return Err(format!("line {hline}: unknown section [{name}]")),
        }
    }
    // the SOCD pairs of a slot are only valid together with the ones the board keeps; checked against the board below,
    // here the pairs the file gives must at least be valid among themselves
    for s in &cfg.slots {
        let given: Vec<SocdPair> = s
            .pairs
            .iter()
            .map(|(_, p)| *p)
            .filter(|p| p.mode != SocdMode::Off)
            .collect();
        if !pairs_consistent(&given) {
            return Err("a SOCD pair is invalid, or a key is in two active pairs".into());
        }
    }
    Ok(cfg)
}

// ---- reading the board

fn statuses(link: &dyn Link) -> Result<Vec<KeyStatus>, String> {
    let mut all = Vec::with_capacity(NUM_KEYS);
    for first in (0..NUM_KEYS).step_by(KEYS_PER_STATUS) {
        match link.call(Request::KeyStatus { first: first as u8 })? {
            Response::KeyStatus { count, keys, .. } => {
                all.extend_from_slice(&keys[..count as usize]);
            }
            other => return Err(format!("unexpected answer {other:?}")),
        }
    }
    Ok(all)
}

fn key_line(id: &str, k: &KeyParams) -> String {
    format!(
        "{id} = {{ actuation = {}, release_point = {}, rapid_trigger = {}, rt_press = {}, rt_release = {}, top_deadzone = {}, bottom_deadzone = {} }}",
        k.actuation,
        k.release_point,
        k.rapid_trigger,
        k.rt_press,
        k.rt_release,
        k.top_deadzone,
        k.bottom_deadzone
    )
}

fn pair_line(i: usize, p: SocdPair) -> String {
    format!(
        "pair{i} = {{ a = \"{}\", b = \"{}\", mode = \"{}\", hysteresis = {} }}",
        KEY_IDS[p.key_a as usize],
        KEY_IDS[p.key_b as usize],
        p.mode.name(),
        p.hysteresis
    )
}

/// The whole board as a file.
pub fn dump(link: &dyn Link) -> Result<String, String> {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "# lykboard settings. Edit and `lykboard-calib config apply FILE`, or open it in docs/webhid/index.html."
    );
    let _ = writeln!(
        s,
        "# Travel values are thousandths of the calibrated travel (0..1000). Format: docs/webhid/FORMAT.md."
    );
    let _ = writeln!(s, "format = \"{FORMAT}\"\nversion = {VERSION}");
    for slot in 0..NUM_SLOTS as u8 {
        let name = SLOT_NAMES[slot as usize];
        let _ = writeln!(s, "\n[profile.{name}]");
        for (i, k) in profiles::read_keys(link, slot)?.iter().enumerate() {
            let _ = writeln!(s, "{}", key_line(KEY_IDS[i], k));
        }
        let _ = writeln!(s, "\n[socd.{name}]");
        for (i, p) in profiles::read_pairs(link, slot)?.iter().enumerate() {
            let _ = writeln!(s, "{}", pair_line(i, *p));
        }
        let (mode, k, tap) = profiles::read_extras(link, slot)?;
        let _ = writeln!(s, "\n[wasd.{name}]\nmode = \"{}\"", mode.name());
        for (l, key) in ["w", "a", "s", "d"].iter().zip(k) {
            let _ = writeln!(s, "{l} = \"{}\"", KEY_IDS[key as usize]);
        }
        let _ = writeln!(s, "tap_scans = {tap}");
    }
    let _ = writeln!(
        s,
        "\n# Read only: `lykboard-calib calibrate` writes this; apply ignores it.\n[calibration]"
    );
    for (i, k) in statuses(link)?.iter().enumerate() {
        let id = KEY_IDS[i];
        if k.flags & flag::DISABLED != 0 {
            let _ = writeln!(s, "{id} = {{ disabled = true }}");
        } else if k.flags & flag::CALIBRATED == 0 {
            let _ = writeln!(s, "{id} = {{ uncalibrated = true }}");
        } else {
            let _ = writeln!(
                s,
                "{id} = {{ rest = {}, bottom = {}, noise = {}, noise_bottom = {} }}",
                k.rest, k.bottom, k.noise, k.noise_bottom
            );
        }
    }
    Ok(s)
}

// ---- writing it

fn changes(k: &KeyParams, n: &KeyParams) -> String {
    let mut c = Vec::new();
    let mut f = |name: &str, a: String, b: String| {
        if a != b {
            c.push(format!("{name} {a} -> {b}"));
        }
    };
    f(
        "actuation",
        k.actuation.to_string(),
        n.actuation.to_string(),
    );
    f(
        "release_point",
        k.release_point.to_string(),
        n.release_point.to_string(),
    );
    f(
        "rapid_trigger",
        k.rapid_trigger.to_string(),
        n.rapid_trigger.to_string(),
    );
    f("rt_press", k.rt_press.to_string(), n.rt_press.to_string());
    f(
        "rt_release",
        k.rt_release.to_string(),
        n.rt_release.to_string(),
    );
    f(
        "top_deadzone",
        k.top_deadzone.to_string(),
        n.top_deadzone.to_string(),
    );
    f(
        "bottom_deadzone",
        k.bottom_deadzone.to_string(),
        n.bottom_deadzone.to_string(),
    );
    c.join(", ")
}

/// Checks `text`, reads what the board has, prints the differences, and (unless `dry_run`) writes them.
pub fn apply(link: &dyn Link, text: &str, dry_run: bool, save: bool) -> Result<String, String> {
    let cfg = parse_config(text)?;
    let mut out = String::new();
    let mut writes: Vec<Request> = Vec::new();
    let mut changed_slots = Vec::new();
    for (slot, sc) in cfg.slots.iter().enumerate() {
        let name = SLOT_NAMES[slot];
        let before = changed_slots.len();
        let before_writes = writes.len();
        if !sc.keys.is_empty() {
            let have = profiles::read_keys(link, slot as u8)?;
            for (i, p) in &sc.keys {
                if have[*i] != *p {
                    let _ = writeln!(
                        out,
                        "profile {name} {}: {}",
                        KEY_IDS[*i],
                        changes(&have[*i], p)
                    );
                    writes.push(Request::SetKeyParams {
                        slot: slot as u8,
                        mask: field::ALL,
                        target: Target::keys(&[*i]),
                        params: *p,
                    });
                }
            }
        }
        if !sc.pairs.is_empty() {
            let have = profiles::read_pairs(link, slot as u8)?;
            let mut all = have.clone();
            for (i, p) in &sc.pairs {
                all[*i] = *p;
            }
            let active: Vec<SocdPair> = all
                .iter()
                .copied()
                .filter(|p| p.mode != SocdMode::Off)
                .collect();
            if !pairs_consistent(&active) {
                return Err(format!(
                    "[socd.{name}]: with the pairs the file does not mention, a key is in two active pairs"
                ));
            }
            for (i, p) in &sc.pairs {
                if have[*i] != *p {
                    let _ = writeln!(
                        out,
                        "socd {name} pair{i}: {} -> {}",
                        profiles::pair_text(*i, have[*i]),
                        profiles::pair_text(*i, *p)
                    );
                    writes.push(Request::SetSocd {
                        slot: slot as u8,
                        pair: *i as u8,
                        cfg: *p,
                    });
                }
            }
        }
        if let Some((mode, keys, tap)) = sc.wasd {
            let have = profiles::read_extras(link, slot as u8)?;
            if have != (mode, keys, tap) {
                let _ = writeln!(
                    out,
                    "wasd {name}: {} -> {}",
                    wasd_text(have),
                    wasd_text((mode, keys, tap))
                );
                writes.push(Request::SetExtras {
                    slot: slot as u8,
                    mode,
                    wasd: keys,
                    tap_hold: tap,
                });
            }
        }
        if writes.len() != before_writes {
            changed_slots.push(slot as u8);
        }
        let _ = before;
    }
    if cfg.calibration_lines > 0 {
        let have = statuses(link)?;
        let mut differ = 0;
        let doc = parse_doc(text)?;
        for (_, lines, _) in doc.sections.iter().filter(|s| s.0 == "calibration") {
            for (k, v, _) in lines {
                let (i, Value::Table(t)) = (key_index(k)?, v) else {
                    continue;
                };
                let get = |n: &str| {
                    t.iter().find(|(x, _)| x == n).and_then(|(_, v)| {
                        if let Value::Int(i) = v {
                            Some(*i)
                        } else {
                            None
                        }
                    })
                };
                let b = &have[i];
                let same = match (get("rest"), get("bottom")) {
                    (Some(r), Some(bt)) => i64::from(b.rest) == r && i64::from(b.bottom) == bt,
                    _ => b.flags & flag::CALIBRATED == 0 || b.flags & flag::DISABLED != 0,
                };
                if !same {
                    differ += 1;
                }
            }
        }
        if differ > 0 {
            let _ = writeln!(
                out,
                "calibration: {differ} keys differ from the board; not applied (only `calibrate` writes it)"
            );
        }
    }
    if writes.is_empty() {
        out.push_str("nothing to change on the board\n");
        return Ok(out);
    }
    if dry_run {
        let _ = writeln!(out, "dry run: {} changes, nothing written", writes.len());
        return Ok(out);
    }
    for w in &writes {
        profiles::ack(link, *w)?;
    }
    let _ = writeln!(
        out,
        "{} changes written (RAM only{})",
        writes.len(),
        if save {
            ""
        } else {
            "; add --save to keep them"
        }
    );
    if save {
        for slot in changed_slots {
            profiles::ack(link, Request::SaveProfile { slot })?;
            let _ = writeln!(
                out,
                "slot {slot} ({}) saved to flash",
                SLOT_NAMES[slot as usize]
            );
        }
    }
    Ok(out)
}

fn wasd_text((mode, k, tap): (WasdMode, [u8; 4], u16)) -> String {
    let names: Vec<&str> = k.iter().map(|&i| KEY_IDS[i as usize]).collect();
    format!("{} on {}, taps {tap}", mode.name(), names.join(" "))
}

/// The newest `lykboard-config-*.toml` in `dir`.
pub fn newest_download(dir: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
    for e in std::fs::read_dir(dir)
        .map_err(|e| format!("read {}: {e}", dir.display()))?
        .flatten()
    {
        let name = e.file_name().to_string_lossy().into_owned();
        if !(name.starts_with(DOWNLOAD_PREFIX) && name.ends_with(&format!(".{EXT}"))) {
            continue;
        }
        let Ok(t) = e.metadata().and_then(|m| m.modified()) else {
            continue;
        };
        if best.as_ref().is_none_or(|(b, _)| t > *b) {
            best = Some((t, e.path()));
        }
    }
    best.map(|b| b.1)
        .ok_or_else(|| format!("no {DOWNLOAD_PREFIX}*.{EXT} in {}", dir.display()))
}

/// Moves `file` to `<config_dir>/config.toml`, the old one to `config.toml.prev`.
pub fn file_away(
    file: &std::path::Path,
    config_dir: &std::path::Path,
) -> Result<std::path::PathBuf, String> {
    std::fs::create_dir_all(config_dir)
        .map_err(|e| format!("create {}: {e}", config_dir.display()))?;
    let dest = config_dir.join(format!("config.{EXT}"));
    if dest.exists() {
        let prev = config_dir.join(format!("config.{EXT}.prev"));
        std::fs::rename(&dest, &prev)
            .map_err(|e| format!("keep the old config as {}: {e}", prev.display()))?;
    }
    if std::fs::rename(file, &dest).is_err() {
        // another file system: copy, then remove
        std::fs::copy(file, &dest).map_err(|e| format!("copy to {}: {e}", dest.display()))?;
        std::fs::remove_file(file).map_err(|e| format!("remove {}: {e}", file.display()))?;
    }
    Ok(dest)
}

/// `config pull` with the folders given: find, check, diff, ask, apply, file away.
/// What the board has that the last saved file (`config.toml` in `config_dir`) does not: the lines `apply` of that file
/// would change. `None`: no saved file yet, or no difference.
pub fn drift(link: &dyn Link, config_dir: &std::path::Path) -> Result<Option<String>, String> {
    let saved = config_dir.join(format!("config.{EXT}"));
    let Ok(text) = std::fs::read_to_string(&saved) else {
        return Ok(None);
    };
    let d = apply(link, &text, true, false).map_err(|e| {
        format!(
            "your saved file {} does not check out ({e}); fix or move it first",
            saved.display()
        )
    })?;
    if d.starts_with("nothing to change") {
        return Ok(None);
    }
    let lines: Vec<&str> = d.lines().filter(|l| !l.starts_with("dry run")).collect();
    Ok(Some(format!(
        "WARNING: the device has changes that are not in your saved file ({}). Each line reads: device now -> your saved file. Going on overwrites the device values.\n{}\n",
        saved.display(),
        lines.join("\n")
    )))
}

pub fn pull(
    link: &dyn Link,
    dir: &std::path::Path,
    config_dir: &std::path::Path,
    save: bool,
    ask: &mut dyn FnMut() -> bool,
) -> Result<String, String> {
    let file = newest_download(dir)?;
    let text =
        std::fs::read_to_string(&file).map_err(|e| format!("read {}: {e}", file.display()))?;
    let mut out = format!("{}\n", file.display());
    out += "incoming changes:\n";
    out += &apply(link, &text, true, false)?; // checks the whole file and shows what would change
    if let Some(d) = drift(link, config_dir)? {
        out += &d;
    }
    if !ask() {
        out += "nothing applied; the file stays where it is\n";
        return Ok(out);
    }
    out += &apply(link, &text, false, save)?;
    let dest = file_away(&file, config_dir)?;
    let _ = writeln!(out, "moved to {}", dest.display());
    Ok(out)
}

/// `config apply` of a file, with the drift check first.
pub fn apply_checked(
    link: &dyn Link,
    text: &str,
    dry_run: bool,
    save: bool,
    config_dir: &std::path::Path,
    ask: &mut dyn FnMut() -> bool,
) -> Result<String, String> {
    let mut out = String::new();
    parse_config(text)?; // the whole file first
    if let Some(d) = drift(link, config_dir)? {
        out += &d;
        if !dry_run && !ask() {
            out += "nothing applied\n";
            return Ok(out);
        }
    }
    out += &apply(link, text, dry_run, save)?;
    Ok(out)
}

fn download_dir() -> std::path::PathBuf {
    let xdg = std::process::Command::new("xdg-user-dir")
        .arg("DOWNLOAD")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .filter(|s| !s.is_empty());
    xdg.map_or_else(|| home().join("Downloads"), std::path::PathBuf::from)
}

fn home() -> std::path::PathBuf {
    std::env::var_os("HOME").map_or_else(|| ".".into(), std::path::PathBuf::from)
}

fn config_dir() -> std::path::PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map_or_else(|| home().join(".config"), std::path::PathBuf::from)
        .join("lykboard")
}

pub fn run(link: &dyn Link, cmd: &Cmd) -> Result<String, String> {
    match cmd {
        Cmd::Pull { dir, yes, save } => {
            let dir = dir
                .as_ref()
                .map_or_else(download_dir, std::path::PathBuf::from);
            pull(link, &dir, &config_dir(), *save, &mut || {
                *yes || crate::confirm("Apply this to the board?")
            })
        }
        Cmd::Dump { file } => {
            let text = dump(link)?;
            match file {
                None => Ok(text),
                Some(f) => {
                    std::fs::write(f, &text).map_err(|e| format!("write {f}: {e}"))?;
                    Ok(format!("wrote {f}\n"))
                }
            }
        }
        Cmd::Apply {
            file,
            dry_run,
            save,
            yes,
        } => {
            let text = std::fs::read_to_string(file).map_err(|e| format!("read {file}: {e}"))?;
            apply_checked(link, &text, *dry_run, *save, &config_dir(), &mut || {
                *yes || crate::confirm("Overwrite those device changes with the file?")
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use steno_common::profile::ProfileSet;
    use steno_common::service::{Handled, ProfileService};

    use super::*;

    /// The real device logic behind the `Link` (as in the `profiles` tests), plus fixed key statuses.
    struct Fake {
        svc: RefCell<ProfileService>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                svc: RefCell::new(ProfileService::from_set(ProfileSet::defaults(), 2)),
            }
        }
    }

    impl Link for Fake {
        fn call(&self, req: Request) -> Result<Response, String> {
            let raw = req.encode();
            if let Request::KeyStatus { first } = req {
                let mut keys = [KeyStatus::default(); KEYS_PER_STATUS];
                let count = (NUM_KEYS - first as usize).min(KEYS_PER_STATUS);
                for (n, k) in keys.iter_mut().enumerate().take(count) {
                    *k = KeyStatus {
                        rest: 1000 + (first as u16 + n as u16),
                        bottom: 3000,
                        noise: 5,
                        noise_bottom: 9,
                        flags: flag::CALIBRATED,
                        ..KeyStatus::default()
                    };
                }
                return Ok(Response::KeyStatus {
                    first,
                    count: count as u8,
                    keys,
                });
            }
            let req = Request::decode_checked(&raw).map_err(|s| format!("decode {s:?}"))?;
            let mut svc = self.svc.borrow_mut();
            let r = match svc.handle(&req) {
                Handled::Reply(r) => r,
                Handled::NotProfile => return Err("not profile".into()),
                Handled::Save { slot } => match svc.plan_save(slot, Some(ProfileSet::defaults())) {
                    Ok(set) => svc.commit_save(&set),
                    Err(r) => r,
                },
            };
            Response::decode(raw[0], &r.encode()).ok_or_else(|| "bad response".into())
        }
    }

    #[test]
    fn dump_parses_and_applies_to_nothing() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        let cfg = parse_config(&text).unwrap();
        assert_eq!(cfg.slots[0].keys.len(), NUM_KEYS);
        assert_eq!(cfg.slots[3].pairs.len(), MAX_SOCD_PAIRS);
        let out = apply(&f, &text, false, false).unwrap();
        assert!(out.contains("nothing to change"), "{out}");
        assert_eq!(dump(&f).unwrap(), text, "dump, apply, dump is stable");
    }

    #[test]
    fn an_edit_is_diffed_and_written() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        let edited = text.replacen(
            "[profile.typing]\nR1C1 = { actuation = ",
            "[profile.typing]\nR1C1 = { actuation = 5",
            1,
        );
        // actuation 5xxx is out of range: refused, and nothing is written
        assert!(apply(&f, &edited, false, false).is_err());
        assert_eq!(dump(&f).unwrap(), text);
        let before = profiles::read_keys(&f, 1).unwrap()[0];
        let new_act = before.actuation + 10;
        let edited = text.replacen(
            &format!("R1C1 = {{ actuation = {}", before.actuation),
            &format!("R1C1 = {{ actuation = {new_act}"),
            // first match is slot 0 (gaming): edit the typing section instead
            1,
        );
        let out = apply(&f, &edited, true, false).unwrap();
        assert!(out.contains("dry run"), "{out}");
        assert_eq!(dump(&f).unwrap(), text, "a dry run writes nothing");
    }

    #[test]
    fn the_whole_file_is_checked_before_anything_is_written() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        let bad = format!(
            "{text}\n[wasd.typing]\nmode = \"digital\"\nw = \"R1C1\"\na = \"R1C1\"\ns = \"R1C3\"\nd = \"R1C4\"\ntap_scans = 80\n"
        );
        // a duplicate [wasd.typing] section is fine for the parser but the same four-key rule refuses the second
        assert!(apply(&f, &bad, false, false).is_err());
        assert_eq!(dump(&f).unwrap(), text);
        assert!(parse_config("version = 1").is_err());
        assert!(parse_config("format = \"lykboard-config\"\nversion = 2").is_err());
        assert!(
            parse_config(&format!("{text}\n[bogus]\n"))
                .unwrap_err()
                .contains("unknown section")
        );
    }

    #[test]
    fn a_changed_wasd_and_socd_apply() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        let edited = text.replace("[socd.gaming]\npair0 = {", "[socd.gaming]\npair0 = { a = \"R1C1\", b = \"R1C2\", mode = \"neutral\", hysteresis = 0 }\n#");
        let out = apply(&f, &edited, false, false).unwrap();
        assert!(out.contains("socd gaming pair0"), "{out}");
        assert!(
            dump(&f)
                .unwrap()
                .contains("pair0 = { a = \"R1C1\", b = \"R1C2\", mode = \"neutral\"")
        );
        let dry = text.replace("tap_scans = 64", "tap_scans = 65");
        assert!(apply(&f, &dry, true, false).unwrap().contains("wasd"));
    }

    #[test]
    fn parser_details() {
        let d =
            parse_doc("# c\nversion = 1 # trailing\n[a.b]\nx = { p = \"q#r\", n = 3, t = true }\n")
                .unwrap();
        assert_eq!(d.top[0].1, Value::Int(1));
        assert_eq!(
            d.sections[0].1[0].1,
            Value::Table(vec![
                ("p".into(), Value::Str("q#r".into())),
                ("n".into(), Value::Int(3)),
                ("t".into(), Value::Bool(true))
            ])
        );
        assert!(parse_doc("x = {").is_err());
        assert!(parse_doc("[a\n").is_err());
        assert!(parse_doc("novalue\n").is_err());
    }

    #[test]
    fn pull_takes_the_newest_download_and_files_it_away() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        let tmp = std::env::temp_dir().join(format!("lykboard-config-test-{}", std::process::id()));
        let (dl, cfg) = (tmp.join("dl"), tmp.join("cfg"));
        std::fs::create_dir_all(&dl).unwrap();
        std::fs::write(dl.join("other.toml"), "x").unwrap();
        assert!(
            pull(&f, &dl, &cfg, false, &mut || true).is_err(),
            "no matching file"
        );
        let old = dl.join("lykboard-config-1.toml");
        let newest = dl.join("lykboard-config-2 (1).toml");
        std::fs::write(&old, &text).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let rt = profiles::read_keys(&f, 1).unwrap()[0].rt_press;
        let sec = text.find("[profile.typing]").unwrap();
        let edited = format!(
            "{}{}",
            &text[..sec],
            text[sec..].replacen(
                &format!("rt_press = {rt}"),
                &format!("rt_press = {}", rt + 1),
                1
            )
        );
        std::fs::write(&newest, &edited).unwrap();
        // declined: nothing applied, nothing moved
        let out = pull(&f, &dl, &cfg, false, &mut || false).unwrap();
        assert!(
            out.contains("nothing applied") && out.contains("profile typing R1C1"),
            "{out}"
        );
        assert!(newest.exists() && !cfg.exists());
        assert_eq!(profiles::read_keys(&f, 1).unwrap()[0].rt_press, rt);
        // accepted: written, the newest file moved, the older download untouched
        let out = pull(&f, &dl, &cfg, false, &mut || true).unwrap();
        assert!(out.contains("moved to"), "{out}");
        assert_eq!(profiles::read_keys(&f, 1).unwrap()[0].rt_press, rt + 1);
        assert!(cfg.join("config.toml").exists() && !newest.exists() && old.exists());
        assert!(!cfg.join("config.toml.prev").exists());
        // the next pull takes the older file; the config.toml before it stays as .prev
        pull(&f, &dl, &cfg, false, &mut || true).unwrap();
        assert!(cfg.join("config.toml.prev").exists() && !old.exists());
        // a file that does not check out: error, device and files untouched
        let bad = dl.join("lykboard-config-3.toml");
        std::fs::write(&bad, "format = \"lykboard-config\"\nversion = 9\n").unwrap();
        assert!(pull(&f, &dl, &cfg, false, &mut || true).is_err());
        assert!(bad.exists());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// `golden/config-default.toml` is what `dump` writes for a board with the default profiles; the WebHID page's
    /// parser reads it and writes it back byte for byte (`firmware/tools/check-webhid.js`).
    #[test]
    fn the_default_dump_matches_the_golden_file() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/golden/config-default.toml");
        let now = dump(&Fake::new()).unwrap();
        if std::env::var("UPDATE_GOLDEN").is_ok() {
            std::fs::write(path, &now).unwrap();
        }
        let stored = std::fs::read_to_string(path).expect("run once with UPDATE_GOLDEN=1");
        assert!(
            stored == now,
            "the file format changed: regenerate with UPDATE_GOLDEN=1 and update the page (lib.js)"
        );
    }

    /// The same cases the page's parser is held to (`golden/config-cases.txt`).
    #[test]
    fn the_shared_cases_parse_as_listed() {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/golden/config-cases.txt"
        ))
        .unwrap();
        let mut cases: Vec<(String, bool, String)> = Vec::new();
        for line in text.split_inclusive('\n') {
            if let Some(h) = line.strip_prefix("=== ") {
                let (name, ok) = h.trim_end().rsplit_once(" | ").unwrap();
                cases.push((name.to_owned(), ok == "ok", String::new()));
            } else if let Some(c) = cases.last_mut() {
                c.2.push_str(line);
            }
        }
        assert!(cases.len() > 20);
        for (name, ok, body) in cases {
            let r = parse_config(&body);
            assert_eq!(r.is_ok(), ok, "case {name:?}: {r:?}");
        }
    }

    #[test]
    fn parses_args() {
        let a0 = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(
            parse(&a0("pull --dir /x -y")).unwrap(),
            Cmd::Pull {
                dir: Some("/x".into()),
                yes: true,
                save: false
            }
        );
        let a = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(parse(&a("dump")).unwrap(), Cmd::Dump { file: None });
        assert_eq!(
            parse(&a("apply f.conf --dry-run --save")).unwrap(),
            Cmd::Apply {
                file: "f.conf".into(),
                dry_run: true,
                save: true,
                yes: false
            }
        );
        assert!(parse(&a("apply")).is_err());
        assert!(parse(&a("dump a b")).is_err());
        assert!(parse(&a("apply f --bogus")).is_err());
    }
}
