//! `lykboard-calib profile ...` and `lykboard-calib socd ...`: the live profile and SOCD commands, over any `Link` (the
//! real board, or a fake in the tests). Output is plain text, or one JSON object per command with `--json`
//! (`{"ok":true,...}`, or `{"ok":false,"error":"..."}` on failure), so other programs can drive and check it.
//!
//! All travel values are thousandths of the calibrated travel (0..=1000), as in the firmware.

use std::fmt::Write as _;

use steno_common::extras::{
    DepthBind, MAX_BINDS, WASD_LETTERS, WasdMap, WasdMode, WasdState, bind_flag, show_name,
};
use steno_common::hid::key as hk;
use steno_common::keymap::Action;
use steno_common::keymap::BASE;
use steno_common::keymap::legend;
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::profile::{self, KeyParams, NUM_SLOTS, RtMode, SLOT_NAMES, STENO_SLOT, field};
use steno_common::protocol::{
    KEYS_PER_PROFILE_READ, ProfileInfo, Request, Response, Status, Target,
};
use steno_common::rtauto;
use steno_common::settings::{TRAVEL_FULL, TRAVEL_MM100, travel_mm100};
use steno_common::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair};
use steno_common::stick::{AxisRule, StickSocd};

/// A connection that answers one request with one response.
pub trait Link {
    fn call(&self, req: Request) -> Result<Response, String>;

    /// The measured spring-return speed of every key (the knob page), when this link can read it.
    fn spring_speeds(&self) -> Option<[u8; steno_common::keytable::NUM_KEYS]> {
        None
    }

    /// Every layer of the slot's keymap (base first), when this link can read it: `profile get` explains the auto
    /// rapid trigger mode with it.
    fn keymap_layers(&self, _slot: u8) -> Option<Vec<Vec<Action>>> {
        None
    }
}

/// Whether rapid trigger runs on a key, and why: (active, mode name, reason).
pub fn rt_status(
    slot: u8,
    key: usize,
    k: &KeyParams,
    layers: Option<&[Vec<Action>]>,
) -> (bool, &'static str, String) {
    match k.mode() {
        RtMode::Off => (false, "off", "set to off".to_owned()),
        RtMode::On => (true, "on", "set to on".to_owned()),
        RtMode::Auto if slot as usize == STENO_SLOT => {
            (false, "auto", "steno slot: always off".to_owned())
        }
        RtMode::Auto => {
            let Some(layers) = layers.filter(|l| !l.is_empty()) else {
                return (true, "auto", "binding unknown".to_owned());
            };
            let base = rtauto::classify(layers[0][key]);
            let mut why = format!("base: {}", base.why);
            for (n, l) in layers.iter().enumerate().skip(1) {
                let a = l[key];
                if a == Action::Transparent {
                    continue;
                }
                let v = rtauto::classify(a);
                if v.on != base.on {
                    let name = steno_common::keymaps::LAYER_NAMES
                        .get(n)
                        .copied()
                        .unwrap_or("layer");
                    let _ = write!(
                        why,
                        "; {name} layer: {} ({})",
                        if v.on { "on" } else { "off" },
                        v.why
                    );
                }
            }
            (base.on, "auto", why)
        }
    }
}

fn status_text((on, mode, why): &(bool, &'static str, String)) -> String {
    if *mode == "auto" {
        format!("auto -> {} ({why})", if *on { "on" } else { "off" })
    } else {
        (*mode).to_owned()
    }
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
    pub rapid_trigger: Option<RtMode>,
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
            p = p.with_mode(v);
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
pub enum WasdCmd {
    Get {
        slot: u8,
    },
    /// Mode, and the W A S D keys / their map / tap length when given.
    Set {
        slot: u8,
        mode: WasdMode,
        keys: Option<[u8; 4]>,
        map: Option<WasdMap>,
        tap_scans: Option<u16>,
        /// The stick SOCD (`--socd`); `None` keeps the slot's.
        socd: Option<StickSocd>,
    },
    /// Flip the mode of the active slot.
    Toggle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindCmd {
    List {
        slot: u8,
    },
    Set {
        slot: u8,
        index: u8,
        bind: DepthBind,
    },
    Clear {
        slot: u8,
        index: u8,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Stroke(crate::stroke::StrokeCmd),
    Tune(crate::gametune::TuneCmd),
    Profile(ProfileCmd),
    Socd(SocdCmd),
    Wasd(WasdCmd),
    Bind(BindCmd),
}

pub const USAGE: &str = "\
profile / socd commands (travel values are thousandths of the calibrated travel, 0..1000; add --json for JSON):
  profile list                      slots, active and boot slot
  profile get <slot>                every key's parameters and the SOCD pairs of a slot
  profile set <slot> [--keys all|R3C4,R3C5,12,...] [--actuation N] [--release-point N] [--rapid-trigger auto|on|off]
      (every depth: thousandths of the travel, or millimetres with the unit: --actuation 1.40mm; travel 3.50 mm)
                     [--rt-press N] [--rt-release N] [--top-deadzone N] [--bottom-deadzone N]
                                    live, RAM only; keys default to all
  profile activate <slot>           make a slot active now (RAM only)
  profile save [<slot>]             write a slot to flash (default: the active one) and boot into the active slot
  profile defaults <slot>           reset a slot to its named default (RAM only)
  socd get <slot>                   the SOCD pairs of a slot
  socd set <slot> <pair> <keyA> <keyB> <off|neutral|last|first|depth> [--hysteresis N]
  wasd get <slot>                   analog WASD mode (digital, analog or rocket), the four keys, where they go (map)
                                    and the tap length of a slot; only the gaming slot's mode runs (another slot's
                                    is stored and ignored: its W A S D type, and `get` says so)
  wasd set <slot> <digital|analog|rocket> [--keys W,A,S,D as four key ids] [--map M] [--tap-scans N]
                                    [--socd auto|last|first|neutral|depth|classic]
                                    the mode runs only in the gaming slot (while gaming is active: the game mode key,
                                    keymux's game mode); Fn+G steps gaming's; set on another slot it is stored and
                                    ignored
                                    M: stick (W A S D on the left stick), racing (W right trigger, S left trigger,
                                    A D the stick's X: driving games), rocket (A D the stick's X, W S type: Rocket
                                    League mode, what `rocket` sets and the third Fn+G step) or a list
                                    W=RT,S=LT,A=LX-,D=LX+ (each key: its own stick direction, RT, LT or none = not on
                                    the pad, it types; unlisted keys: stick)
                                    --socd: the stick's axes while both keys of one are down (A D, W S): which way
                                    by the rule, how far by the deeper key, so a switch is instant. last (the key
                                    pressed last; a rapid-trigger re-press or a key rising past the other takes it
                                    back), first, neutral (centred while both are down), depth (the deeper key),
                                    classic (no SOCD: right minus left), auto (default: the slot's SOCD pair on
                                    those keys, else last)
  wasd toggle                       the gaming slot to the next WASD mode from any profile, as one Fn+G press:
                                    digital -> analog (the slot's map) -> rocket -> digital ...
  bind list <slot>                  the depth binds of a slot
  bind set <slot> <0-11> <key> <depth 1-1000> <usage> [--mute on|off] [--when down|up|held]
                                    when <key> goes past <depth>, tap <usage> (a-z, 0-9, space, enter, esc, tab,
                                    shift, ctrl, alt, super); --mute on silences the key's own press;
                                    --when up taps on the way back up instead, --when held holds <usage> down
                                    for as long as the key is past <depth> (no tap)
  bind clear <slot> <0-11>
slots: 0-3 or gaming, typing, steno, raw; pairs: 0-7; keys: ids such as R3C4 or indices
(profile edits are RAM only until `profile save`; wasd and bind edits are part of the slot and saved with it)";

pub fn parse_slot(s: &str) -> Result<u8, String> {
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

pub fn parse_key(s: &str) -> Result<usize, String> {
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

/// A depth on the command line: thousandths of the travel (`400`), or millimetres with a unit (`1.40mm`; the travel
/// is 3.50 mm, linear), rounded to the nearest thousandth.
fn parse_travel(flag: &str, s: &str) -> Result<u16, String> {
    let pm = s.strip_suffix("mm").map_or_else(
        || s.parse::<u16>().ok().map(f64::from),
        |mm| {
            mm.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|v| (v * f64::from(TRAVEL_FULL) / (f64::from(TRAVEL_MM100) / 100.0)).round())
        },
    );
    match pm {
        Some(v) if v <= 1000.0 => Ok(v as u16),
        _ => Err(format!(
            "{flag}: {s:?} is not a depth: a number from 0 to 1000 (thousandths), or 0.00mm to 3.50mm"
        )),
    }
}

pub fn parse_rt_mode(flag: &str, s: &str) -> Result<RtMode, String> {
    match s {
        "auto" => Ok(RtMode::Auto),
        "on" | "true" | "1" => Ok(RtMode::On),
        "off" | "false" | "0" => Ok(RtMode::Off),
        _ => Err(format!("{flag}: expected auto, on or off, got {s:?}")),
    }
}

/// Thousandths of the travel in millimetres, `1.40`.
pub fn mm_text(pm: u16) -> String {
    let v = travel_mm100(pm);
    format!("{}.{:02}", v / 100, v % 100)
}

pub fn parse_bool(flag: &str, s: &str) -> Result<bool, String> {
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

/// [`split`] for the stroke tests.
#[cfg(test)]
pub fn split_pub(args: &[String]) -> Result<Split<'_>, String> {
    split(args)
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
        ("stroke", w) => crate::stroke::parse(w, &flags).map(Cmd::Stroke),
        ("gametune", w) => crate::gametune::parse(w, &flags).map(Cmd::Tune),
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
                    "--rapid-trigger" => e.rapid_trigger = Some(parse_rt_mode(f, v)?),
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
        ("wasd", ["get", s]) => no_flags("wasd get").and_then(|()| {
            Ok(Cmd::Wasd(WasdCmd::Get {
                slot: parse_slot(s)?,
            }))
        }),
        ("wasd", ["toggle"]) => no_flags("wasd toggle").map(|()| Cmd::Wasd(WasdCmd::Toggle)),
        ("wasd", ["set", s, mode]) => {
            let (mut keys, mut map, mut tap_scans, mut socd) = (None, None, None, None);
            for (f, v) in flags {
                match f {
                    "--keys" => {
                        let l: Vec<&str> = v.split(',').collect();
                        if l.len() != 4 {
                            return Err("--keys: give four keys, W,A,S,D order".into());
                        }
                        let mut k = [0u8; 4];
                        for (d, s) in k.iter_mut().zip(l) {
                            *d = parse_key(s)? as u8;
                        }
                        keys = Some(k);
                    }
                    "--map" => map = Some(WasdMap::parse(v).map_err(|e| format!("--map: {e}"))?),
                    "--socd" => {
                        socd = Some(StickSocd::from_name(v).ok_or_else(|| {
                            format!(
                                "--socd: {v:?} is none of auto, last, first, neutral, depth, classic"
                            )
                        })?);
                    }
                    "--tap-scans" => {
                        tap_scans =
                            Some(v.parse::<u16>().map_err(|_| format!("{f}: not a number"))?);
                    }
                    _ => return Err(format!("wasd set: unknown option {f}")),
                }
            }
            // `rocket` is analog with the rocket map (Rocket League mode)
            let mode = if *mode == "rocket" {
                if map.is_some_and(|m| m != WasdMap::ROCKET) {
                    return Err("wasd set rocket: rocket is its own map (no --map)".into());
                }
                map = Some(WasdMap::ROCKET);
                WasdMode::Analog
            } else {
                WasdMode::from_name(mode)
                    .ok_or_else(|| format!("bad mode {mode:?} (digital, analog or rocket)"))?
            };
            Ok(Cmd::Wasd(WasdCmd::Set {
                slot: parse_slot(s)?,
                mode,
                keys,
                map,
                tap_scans,
                socd,
            }))
        }
        ("bind", ["list", s]) => no_flags("bind list").and_then(|()| {
            Ok(Cmd::Bind(BindCmd::List {
                slot: parse_slot(s)?,
            }))
        }),
        ("bind", ["clear", s, i]) => no_flags("bind clear").and_then(|()| {
            Ok(Cmd::Bind(BindCmd::Clear {
                slot: parse_slot(s)?,
                index: parse_bind_index(i)?,
            }))
        }),
        ("bind", ["set", s, i, key, depth, usage]) => {
            let mut mute = false;
            let mut when = 0;
            for (f, v) in flags {
                match f {
                    "--mute" => mute = parse_bool(f, v)?,
                    "--when" => {
                        when = match v {
                            "down" => 0,
                            "up" => bind_flag::ON_RELEASE,
                            "held" => bind_flag::HOLD,
                            _ => return Err(format!("bad --when {v:?} (down, up or held)")),
                        }
                    }
                    _ => return Err(format!("bind set: unknown option {f}")),
                }
            }
            let depth = depth
                .parse::<u16>()
                .ok()
                .filter(|d| (1..=1000).contains(d))
                .ok_or_else(|| format!("bad depth {depth:?} (1-1000)"))?;
            Ok(Cmd::Bind(BindCmd::Set {
                slot: parse_slot(s)?,
                index: parse_bind_index(i)?,
                bind: DepthBind {
                    key: parse_key(key)? as u8,
                    depth,
                    usage: parse_usage(usage)?,
                    flags: bind_flag::ENABLED | when | if mute { bind_flag::MUTE_KEY } else { 0 },
                },
            }))
        }
        _ => Err(format!("unknown {group} command: {}", words.join(" "))),
    }
}

fn parse_bind_index(s: &str) -> Result<u8, String> {
    s.parse::<u8>()
        .ok()
        .filter(|i| (*i as usize) < MAX_BINDS)
        .ok_or_else(|| format!("bad bind index {s:?} (0-{})", MAX_BINDS - 1))
}

/// A keyboard usage by name: a letter, a digit, or one of a few named keys.
fn parse_usage(s: &str) -> Result<u8, String> {
    let l = s.to_ascii_lowercase();
    let b = l.as_bytes();
    Ok(match l.as_str() {
        _ if b.len() == 1 && b[0].is_ascii_lowercase() => hk::A + (b[0] - b'a'),
        _ if b.len() == 1 && (b'1'..=b'9').contains(&b[0]) => hk::N1 + (b[0] - b'1'),
        "0" => hk::N0,
        "space" => hk::SPACE,
        "enter" => hk::ENTER,
        "esc" => hk::ESC,
        "tab" => hk::TAB,
        "shift" => hk::LSHIFT,
        "ctrl" => hk::LCTRL,
        "alt" => hk::LALT,
        "super" => hk::LGUI,
        _ => {
            return Err(format!(
                "unknown usage {s:?} (a-z, 0-9, space, enter, esc, tab, shift, ctrl, alt, super)"
            ));
        }
    })
}

// ---- running -------------------------------------------------------------------------------------------------

pub fn ack(link: &dyn Link, req: Request) -> Result<u16, String> {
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

pub fn info(link: &dyn Link) -> Result<ProfileInfo, String> {
    match link.call(Request::ProfileInfo)? {
        Response::ProfileInfo(i) => Ok(i),
        Response::Ack { status, .. } => Err(format!(
            "board refused: {status:?} (is the firmware older than protocol 2 (profiles)?)"
        )),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// All keys of a slot.
pub fn read_keys(link: &dyn Link, slot: u8) -> Result<Vec<KeyParams>, String> {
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

pub fn read_pairs(link: &dyn Link, slot: u8) -> Result<Vec<SocdPair>, String> {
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

pub fn json_str(s: &str) -> String {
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

pub fn key_label(i: usize) -> String {
    format!("{} ({})", KEY_IDS[i], legend(BASE[i]))
}

fn key_json(i: usize, k: &KeyParams, st: &(bool, &'static str, String)) -> String {
    format!(
        "{{\"index\":{i},\"id\":{},\"actuation\":{},\"release_point\":{},\"rapid_trigger\":{},\
         \"rapid_trigger_mode\":{},\"rapid_trigger_active\":{},\"rapid_trigger_why\":{},\"rt_press\":{},\
         \"rt_release\":{},\"top_deadzone\":{},\"bottom_deadzone\":{}}}",
        json_str(KEY_IDS[i]),
        k.actuation,
        k.release_point,
        k.rapid_trigger,
        json_str(st.1),
        st.0,
        json_str(&st.2),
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

fn key_text(k: &KeyParams, st: &(bool, &'static str, String)) -> String {
    format!(
        "actuation {} release {} rapid trigger {} (press {} / release {}) dead zones {} / {}; in mm: {} / {}, rt {} / {}, dead zones {} / {}",
        k.actuation,
        k.release_point,
        status_text(st),
        k.rt_press,
        k.rt_release,
        k.top_deadzone,
        k.bottom_deadzone,
        mm_text(k.actuation),
        mm_text(k.release_point),
        mm_text(k.rt_press),
        mm_text(k.rt_release),
        mm_text(k.top_deadzone),
        mm_text(k.bottom_deadzone)
    )
}

pub fn pair_text(p: usize, c: SocdPair) -> String {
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

pub const fn slot_name(slot: u8) -> &'static str {
    SLOT_NAMES[slot as usize % NUM_SLOTS]
}

fn get_text(
    slot: u8,
    keys: &[KeyParams],
    pairs: &[SocdPair],
    st: &[(bool, &'static str, String)],
) -> String {
    let mut s = format!("slot {slot} ({})\n", slot_name(slot));
    // runs of equal keys on one line
    let mut start = 0;
    while start < keys.len() {
        let mut end = start + 1;
        while end < keys.len() && keys[end] == keys[start] && st[end] == st[start] {
            end += 1;
        }
        let who = if end - start == keys.len() {
            "all keys".to_owned()
        } else if end - start == 1 {
            key_label(start)
        } else {
            format!("{} .. {}", key_label(start), key_label(end - 1))
        };
        let _ = writeln!(s, "  {who}: {}", key_text(&keys[start], &st[start]));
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
            let layers = link.keymap_layers(*slot);
            let st: Vec<_> = keys
                .iter()
                .enumerate()
                .map(|(i, k)| rt_status(*slot, i, k, layers.as_deref()))
                .collect();
            if json {
                let k: Vec<String> = keys
                    .iter()
                    .enumerate()
                    .map(|(i, k)| key_json(i, k, &st[i]))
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
                Ok(get_text(*slot, &keys, &pairs, &st))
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
            ack(
                link,
                Request::ActivateProfile {
                    slot: *slot,
                    focus: false,
                },
            )?;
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
            // Gaming named by the owner is the one way to boot into it
            let req = match slot {
                Some(s) if usize::from(*s) == steno_common::service::GAMING => {
                    Request::SaveGamingBoot
                }
                Some(s) => Request::SaveProfile { slot: *s },
                None => Request::SaveProfile {
                    slot: info(link)?.active,
                },
            };
            let slot = match req {
                Request::SaveProfile { slot } => slot,
                _ => steno_common::service::GAMING as u8,
            };
            ack(link, req)?;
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
        Cmd::Wasd(_) | Cmd::Bind(_) => run_extras(link, cmd, json),
        Cmd::Stroke(c) => crate::stroke::run(link, c, json),
        Cmd::Tune(c) => crate::gametune::run(link, c, json),
    }
}

/// Mode, keys, tap length, map and stick SOCD of a slot's analog WASD (`None`: a firmware from before stick SOCD, whose
/// stick is `classic`).
pub type WasdSettings = (WasdMode, [u8; 4], u16, WasdMap, Option<StickSocd>);

pub fn read_extras(link: &dyn Link, slot: u8) -> Result<WasdSettings, String> {
    match link.call(Request::GetExtras { slot })? {
        Response::Extras {
            mode,
            wasd,
            tap_hold,
            map,
            stick,
            ..
        } => Ok((mode, wasd, tap_hold, map, stick)),
        Response::Ack { status, .. } => Err(format!("board refused: {status:?}")),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

/// The stick SOCD as `wasd get` says it: `last`, `auto (X last, Y depth)` with what auto gives on each axis, or
/// `classic` for a firmware from before it. `pairs`: the slot's SOCD pairs, `keys` its W A S D.
pub fn stick_text(stick: Option<StickSocd>, keys: [u8; 4], pairs: &[SocdPair]) -> String {
    use steno_common::extras::{A, D, S, W};
    match stick {
        None => "classic (firmware before stick SOCD)".into(),
        Some(StickSocd::Auto) => {
            let x = AxisRule::resolve(StickSocd::Auto, keys[A], keys[D], pairs);
            let y = AxisRule::resolve(StickSocd::Auto, keys[W], keys[S], pairs);
            format!("auto (X {}, Y {})", x.mode.name(), y.mode.name())
        }
        Some(s) => s.name().into(),
    }
}

/// `W=RT,A=LX-,S=LT,D=LX+`: what `--map` takes.
pub fn map_list(map: WasdMap) -> String {
    WASD_LETTERS
        .iter()
        .zip(map.targets())
        .enumerate()
        .map(|(n, (l, t))| format!("{l}={}", t.name(n)))
        .collect::<Vec<_>>()
        .join(",")
}

/// `racing (W=RT A=LX- S=LT D=LX+)`, `custom (...)` when the map is no preset.
pub fn map_text(map: WasdMap) -> String {
    format!(
        "{} ({})",
        map.preset().unwrap_or("custom"),
        map_list(map).replace(',', " ")
    )
}

pub fn read_bind(link: &dyn Link, slot: u8, index: u8) -> Result<DepthBind, String> {
    match link.call(Request::GetBind { slot, index })? {
        Response::Bind { bind, .. } => Ok(bind),
        Response::Ack { status, .. } => Err(format!("board refused: {status:?}")),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

fn usage_name(u: u8) -> String {
    steno_common::keymap::legend(steno_common::keymap::Action::Key(u)).to_owned()
}

const fn bind_when(b: DepthBind) -> &'static str {
    if b.flags & bind_flag::ON_RELEASE != 0 {
        "up"
    } else if b.flags & bind_flag::HOLD != 0 {
        "held"
    } else {
        "down"
    }
}

pub fn bind_text(i: usize, b: DepthBind) -> String {
    if !b.enabled() {
        return format!("bind {i}: empty");
    }
    let (how, does) = match bind_when(b) {
        "up" => ("back above", "taps"),
        "held" => ("past", "holds"),
        _ => ("past", "taps"),
    };
    format!(
        "bind {i}: {} {how} {} {does} {}{}",
        key_label(b.key as usize),
        b.depth,
        usage_name(b.usage),
        if b.mutes_key() {
            " (key itself muted)"
        } else {
            ""
        }
    )
}

/// Whether slot `slot`'s WASD mode runs on the board: only the gaming slot's does.
const fn runs(slot: u8) -> bool {
    slot as usize == steno_common::profile::GAMING_SLOT
}

/// What `wasd get` / `set` add for an analog mode the board stores but never runs (a slot that is not gaming).
fn ignored_note(slot: u8, mode: WasdMode) -> String {
    if runs(slot) || mode == WasdMode::Digital {
        String::new()
    } else {
        format!(
            "warning: only the gaming profile's WASD mode runs; {} stores this one and its W A S D type (Fn+G and `wasd toggle` change gaming's)\n",
            slot_name(slot)
        )
    }
}

fn run_extras(link: &dyn Link, cmd: &Cmd, json: bool) -> Result<String, String> {
    match cmd {
        Cmd::Wasd(WasdCmd::Get { slot }) => {
            let (mode, k, tap, map, stick) = read_extras(link, *slot)?;
            let pairs = read_pairs(link, *slot)?;
            let socd = stick_text(stick, k, &pairs);
            let names: Vec<String> = k.iter().map(|&i| KEY_IDS[i as usize].to_owned()).collect();
            Ok(if json {
                let targets: Vec<String> = WASD_LETTERS
                    .iter()
                    .zip(map.targets())
                    .enumerate()
                    .map(|(n, (l, t))| format!("\"{l}\":{}", json_str(t.name(n))))
                    .collect();
                format!(
                    "{{\"ok\":true,\"slot\":{slot},\"mode\":\"{}\",\"runs\":{},\"keys\":[{}],\"tap_scans\":{tap},\"map\":{},\"targets\":{{{}}},\"stick_socd\":{},\"stick_socd_text\":{}}}\n",
                    show_name(mode, map),
                    runs(*slot),
                    names
                        .iter()
                        .map(|n| json_str(n))
                        .collect::<Vec<_>>()
                        .join(","),
                    json_str(map.preset().unwrap_or("custom")),
                    targets.join(","),
                    json_str(stick.map_or("classic", |s| s.name())),
                    json_str(&socd)
                )
            } else {
                format!(
                    "slot {slot} ({}): WASD {}{} on {}, map {}, stick SOCD {socd}, taps last {tap} scans\n{}",
                    slot_name(*slot),
                    show_name(mode, map),
                    if show_name(mode, map) == "rocket" {
                        " (Rocket League: A D steer on the stick, W S type)"
                    } else {
                        ""
                    },
                    names.join(" "),
                    map_text(map),
                    ignored_note(*slot, mode)
                )
            })
        }
        Cmd::Wasd(WasdCmd::Set {
            slot,
            mode,
            keys,
            map,
            tap_scans,
            socd,
        }) => {
            let (_, k, tap, m, had) = read_extras(link, *slot)?;
            if socd.is_some() && had.is_none() {
                return Err("--socd: this firmware has no stick SOCD (its stick is classic); flash a newer one".into());
            }
            let map = map.unwrap_or(m);
            ack(
                link,
                Request::SetExtras {
                    slot: *slot,
                    mode: *mode,
                    wasd: keys.unwrap_or(k),
                    tap_hold: tap_scans.unwrap_or(tap),
                    map,
                    stick: *socd,
                },
            )?;
            let stick = socd.or(had);
            Ok(if json {
                format!(
                    "{{\"ok\":true,\"slot\":{slot},\"mode\":\"{}\",\"map\":{},\"stick_socd\":{}}}\n",
                    show_name(*mode, map),
                    json_str(&map_list(map)),
                    json_str(stick.map_or("classic", |s| s.name()))
                )
            } else {
                format!(
                    "slot {slot} WASD {}, map {}, stick SOCD {} (RAM only; `profile save` keeps it)\n{}",
                    show_name(*mode, map),
                    map_text(map),
                    stick.map_or("classic", |s| s.name()),
                    ignored_note(*slot, *mode)
                )
            })
        }
        Cmd::Wasd(WasdCmd::Toggle) => {
            // the board's new state: 0 digital, 1 analog, 2 rocket
            let d = ack(link, Request::ToggleWasd)?;
            let name = WasdState::from_u8(d as u8).map_or("digital", WasdState::name);
            Ok(if json {
                format!("{{\"ok\":true,\"mode\":\"{name}\"}}\n")
            } else {
                format!("gaming WASD is now {name}\n")
            })
        }
        Cmd::Bind(BindCmd::List { slot }) => {
            let binds: Vec<DepthBind> = (0..MAX_BINDS as u8)
                .map(|i| read_bind(link, *slot, i))
                .collect::<Result<_, _>>()?;
            Ok(if json {
                let l: Vec<String> = binds
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| b.enabled())
                    .map(|(i, b)| {
                        format!(
                            "{{\"index\":{i},\"key\":{},\"depth\":{},\"usage\":{},\"mute\":{},\"when\":\"{}\"}}",
                            json_str(KEY_IDS[b.key as usize]),
                            b.depth,
                            b.usage,
                            b.mutes_key(),
                            bind_when(*b)
                        )
                    })
                    .collect();
                format!(
                    "{{\"ok\":true,\"slot\":{slot},\"binds\":[{}]}}\n",
                    l.join(",")
                )
            } else {
                let mut s = String::new();
                for (i, b) in binds.iter().enumerate() {
                    let _ = writeln!(s, "{}", bind_text(i, *b));
                }
                s
            })
        }
        Cmd::Bind(BindCmd::Set { slot, index, bind }) => {
            ack(
                link,
                Request::SetBind {
                    slot: *slot,
                    index: *index,
                    bind: *bind,
                },
            )?;
            Ok(if json {
                format!("{{\"ok\":true,\"slot\":{slot},\"index\":{index}}}\n")
            } else {
                format!(
                    "slot {slot} {} (RAM only)\n",
                    bind_text(*index as usize, *bind)
                )
            })
        }
        Cmd::Bind(BindCmd::Clear { slot, index }) => {
            ack(
                link,
                Request::SetBind {
                    slot: *slot,
                    index: *index,
                    bind: DepthBind::default(),
                },
            )?;
            Ok(if json {
                format!("{{\"ok\":true,\"slot\":{slot},\"index\":{index}}}\n")
            } else {
                format!("slot {slot} bind {index} cleared (RAM only)\n")
            })
        }
        Cmd::Profile(_) | Cmd::Socd(_) | Cmd::Stroke(_) | Cmd::Tune(_) => {
            unreachable!("run_extras gets only wasd and bind commands")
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

        /// The map slot `n` holds on the "board".
        fn engine_slot_map(&self, n: usize) -> WasdMap {
            self.svc.borrow().engine.slot(n).unwrap().extras.map
        }
    }

    impl Link for Fake {
        fn keymap_layers(&self, slot: u8) -> Option<Vec<Vec<Action>>> {
            let m = steno_common::keymaps::Keymap::default_for_slot(slot as usize);
            Some(m.layers.iter().map(|l| l.to_vec()).collect())
        }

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
    fn profile_get_shows_whether_rapid_trigger_is_on_and_why() {
        let f = Fake::new();
        let t = go(&f, "profile", "get typing", false).unwrap();
        assert!(t.contains("auto -> on (base: tap key)"), "{t}");
        assert!(
            t.contains("auto -> off (base: layer key")
                || t.contains("auto -> off (base: Fn layer key)"),
            "{t}"
        );
        assert!(t.contains("modifier"), "Fn layer makes A a modifier: {t}");
        let s = go(&f, "profile", "get steno", false).unwrap();
        assert!(
            s.contains("rapid trigger off") && !s.contains("auto"),
            "{s}"
        );
        // forcing a mode shows as forced
        go(
            &f,
            "profile",
            "set steno --keys R1C2 --rapid-trigger on",
            false,
        )
        .unwrap();
        let s = go(&f, "profile", "get steno", false).unwrap();
        assert!(s.contains("rapid trigger on"), "{s}");
        go(&f, "profile", "set steno --rapid-trigger auto", false).unwrap();
        let s = go(&f, "profile", "get steno", false).unwrap();
        assert!(s.contains("auto -> off (steno slot: always off)"), "{s}");
        let j = go(&f, "profile", "get typing", true).unwrap();
        assert!(
            j.contains("\"rapid_trigger_mode\":\"auto\"")
                && j.contains("\"rapid_trigger_active\":true")
                && j.contains("\"rapid_trigger_active\":false")
                && j.contains("\"rapid_trigger_why\":\"base: tap key"),
            "{j}"
        );
        assert!(parse("profile", &args("set 1 --rapid-trigger maybe")).is_err());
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
        assert_eq!(edit.rapid_trigger, Some(RtMode::Off));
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
        assert!(j.starts_with("{\"ok\":true,\"protocol\":10,\"active\":1,"));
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
    fn wasd_and_binds_session() {
        let f = Fake::new();
        assert!(
            go(&f, "wasd", "get gaming", false)
                .unwrap()
                .contains("WASD digital on R3C3 R4C2 R4C3 R4C4")
        );
        assert!(
            go(&f, "wasd", "get gaming", false)
                .unwrap()
                .contains("map stick (W=LY- A=LX- S=LY+ D=LX+)")
        );
        go(&f, "wasd", "set gaming analog --tap-scans 80", false).unwrap();
        let j = go(&f, "wasd", "get gaming", true).unwrap();
        assert!(
            j.contains("\"mode\":\"analog\"")
                && j.contains("\"tap_scans\":80")
                && j.contains("\"map\":\"stick\""),
            "{j}"
        );
        // presets and a free map; a set without --map keeps the map
        let out = go(&f, "wasd", "set gaming analog --map racing", false).unwrap();
        assert!(out.contains("map racing (W=RT A=LX- S=LT D=LX+)"), "{out}");
        assert_eq!(f.engine_slot_map(0), WasdMap::RACING);
        go(&f, "wasd", "set gaming analog --tap-scans 90", false).unwrap();
        assert_eq!(f.engine_slot_map(0), WasdMap::RACING);
        let j = go(&f, "wasd", "get gaming", true).unwrap();
        assert!(
            j.contains("\"map\":\"racing\"")
                && j.contains(
                    "\"targets\":{\"W\":\"RT\",\"A\":\"LX-\",\"S\":\"LT\",\"D\":\"LX+\"}"
                ),
            "{j}"
        );
        go(
            &f,
            "wasd",
            "set gaming analog --map W=LT,S=RT,A=none",
            false,
        )
        .unwrap();
        assert!(
            go(&f, "wasd", "get gaming", false)
                .unwrap()
                .contains("map custom (W=LT A=none S=RT D=LX+)")
        );
        // Rocket League mode: `rocket` is analog with the rocket map; get and set name it
        let out = go(&f, "wasd", "set gaming rocket", false).unwrap();
        assert!(
            out.contains("WASD rocket, map rocket (W=none A=LX- S=none D=LX+)"),
            "{out}"
        );
        assert_eq!(f.engine_slot_map(0), WasdMap::ROCKET);
        let g = go(&f, "wasd", "get gaming", false).unwrap();
        assert!(
            g.contains("WASD rocket (Rocket League: A D steer on the stick, W S type) on R3C3"),
            "{g}"
        );
        let j = go(&f, "wasd", "get gaming", true).unwrap();
        assert!(
            j.contains("\"mode\":\"rocket\"") && j.contains("\"map\":\"rocket\""),
            "{j}"
        );
        assert!(go(&f, "wasd", "set gaming rocket --map stick", false).is_err());
        go(&f, "wasd", "set gaming analog --map stick", false).unwrap();
        assert_eq!(f.engine_slot_map(0), WasdMap::STICK);
        // stick SOCD: auto by default (what it gives on each axis), --socd sets it, a set without it keeps it
        let g = go(&f, "wasd", "get gaming", false).unwrap();
        assert!(g.contains("stick SOCD auto (X last, Y last)"), "{g}");
        go(
            &f,
            "socd",
            "set gaming 0 R4C2 R4C4 depth --hysteresis 60",
            false,
        )
        .unwrap();
        let g = go(&f, "wasd", "get gaming", false).unwrap();
        assert!(
            g.contains("stick SOCD auto (X depth, Y last)"),
            "the A/D pair: {g}"
        );
        let out = go(&f, "wasd", "set gaming analog --socd neutral", false).unwrap();
        assert!(out.contains("stick SOCD neutral"), "{out}");
        go(&f, "wasd", "set gaming analog --tap-scans 64", false).unwrap();
        let j = go(&f, "wasd", "get gaming", true).unwrap();
        assert!(
            j.contains("\"stick_socd\":\"neutral\"")
                && j.contains("\"stick_socd_text\":\"neutral\""),
            "{j}"
        );
        assert_eq!(
            f.svc.borrow().engine.slot(0).unwrap().extras.stick,
            steno_common::stick::StickSocd::Neutral
        );
        assert!(go(&f, "wasd", "set gaming analog --socd sum", false).is_err());
        go(&f, "wasd", "set gaming analog --socd auto", false).unwrap();
        go(&f, "socd", "set gaming 0 R4C2 R4C4 off", false).unwrap();
        // the active slot is typing: toggle is one Fn+G step of the gaming slot's (analog here), analog -> rocket ->
        // digital -> analog; typing's own stays digital
        assert_eq!(
            go(&f, "wasd", "toggle", false).unwrap(),
            "gaming WASD is now rocket\n"
        );
        assert_eq!(
            go(&f, "wasd", "toggle", true).unwrap(),
            "{\"ok\":true,\"mode\":\"digital\"}\n"
        );
        assert_eq!(
            go(&f, "wasd", "toggle", false).unwrap(),
            "gaming WASD is now analog\n"
        );
        assert_eq!(f.svc.borrow().engine.active_slot(), 1);
        assert_eq!(
            f.svc.borrow().engine.slot(1).unwrap().extras.mode,
            WasdMode::Digital
        );
        // a mode on another slot: stored, and both `set` and `get` say it does not run
        let s = go(&f, "wasd", "set typing analog", false).unwrap();
        assert!(
            s.contains("warning: only the gaming profile's WASD mode runs; typing stores this one"),
            "{s}"
        );
        let g = go(&f, "wasd", "get typing", false).unwrap();
        assert!(
            g.contains("WASD analog") && g.contains("warning: only the gaming profile's"),
            "{g}"
        );
        assert!(
            go(&f, "wasd", "get typing", true)
                .unwrap()
                .contains("\"runs\":false")
        );
        assert!(
            go(&f, "wasd", "get gaming", true)
                .unwrap()
                .contains("\"runs\":true")
        );
        assert!(
            !go(&f, "wasd", "get gaming", false)
                .unwrap()
                .contains("warning")
        );
        go(&f, "wasd", "set typing digital", false).unwrap();
        assert!(
            !go(&f, "wasd", "get typing", false)
                .unwrap()
                .contains("warning")
        );
        go(&f, "bind", "set gaming 0 R3C4 400 e --mute on", false).unwrap();
        go(&f, "bind", "set gaming 5 R3C3 900 shift --when held", false).unwrap();
        go(&f, "bind", "set gaming 6 R3C3 300 space --when up", false).unwrap();
        let l = go(&f, "bind", "list gaming", false).unwrap();
        assert!(l.contains("bind 5: R3C3 (W) past 900 holds Shift"), "{l}");
        assert!(
            l.contains("bind 6: R3C3 (W) back above 300 taps Space"),
            "{l}"
        );
        assert!(
            go(&f, "bind", "list gaming", true)
                .unwrap()
                .contains("\"when\":\"held\"")
        );
        assert!(go(&f, "bind", "set gaming 7 R3C3 300 e --when sideways", false).is_err());
        go(&f, "bind", "clear gaming 5", false).unwrap();
        go(&f, "bind", "clear gaming 6", false).unwrap();
        go(&f, "bind", "set gaming 1 R3C4 800 e", false).unwrap();
        let l = go(&f, "bind", "list gaming", false).unwrap();
        assert!(
            l.contains("bind 0: R3C4 (E) past 400 taps E (key itself muted)"),
            "{l}"
        );
        assert!(l.contains("bind 1: R3C4 (E) past 800 taps E\n"), "{l}");
        assert!(l.contains("bind 2: empty"));
        go(&f, "bind", "clear gaming 0", false).unwrap();
        assert!(
            go(&f, "bind", "list gaming", true)
                .unwrap()
                .contains("\"index\":1")
        );
        // saved with the slot
        go(&f, "profile", "save gaming", false).unwrap();
        assert_eq!(f.flash.borrow().slots[0].extras.binds[1].depth, 800);
        for (g, l) in [
            ("wasd", "set gaming sideways"),
            ("wasd", "set gaming analog --keys R3C3,R4C2,R4C3"),
            ("wasd", "set gaming analog --map sideways"),
            ("wasd", "set gaming analog --map W=LX+"),
            ("bind", "set gaming 12 R3C4 400 e"),
            ("bind", "set gaming 0 R3C4 0 e"),
            ("bind", "set gaming 0 R3C4 400 f13"),
        ] {
            assert!(parse(g, &args(l)).is_err(), "{g} {l}");
        }
        let e = go(
            &f,
            "wasd",
            "set gaming analog --keys R3C3,R3C3,R4C3,R4C4",
            false,
        )
        .unwrap_err();
        assert!(e.contains("BadExtras"), "{e}");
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

    #[test]
    fn depths_in_millimetres() {
        assert_eq!(parse_travel("--actuation", "1.40mm"), Ok(400));
        assert_eq!(parse_travel("--actuation", "3.5mm"), Ok(1000));
        assert_eq!(parse_travel("--actuation", "0.21mm"), Ok(60));
        assert_eq!(parse_travel("--actuation", "400"), Ok(400));
        assert!(parse_travel("--actuation", "3.6mm").is_err());
        assert!(parse_travel("--actuation", "-1mm").is_err());
        assert_eq!(mm_text(400), "1.40");
        assert_eq!(mm_text(900), "3.15");
        assert_eq!(mm_text(1000), "3.50");
    }
}
