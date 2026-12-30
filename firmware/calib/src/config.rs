//! `lykboard-calib config dump | apply | edit`: every setting of the board as one text file in keymux's `config.ron`
//! style, and back. The board is the only source of truth; the file is a view of it (`dump`), an edit of that view
//! (`edit`, `apply`), never a second copy to keep in step. Format and the keymux field mapping: `firmware/calib/CONFIG-FORMAT.md`.
//!
//! The text is RON as keymux writes it (one `( ... )` struct, named fields, `//` comments, trailing commas); the
//! small reader in `ronlite.rs` takes the same rules, so there is no `ron` or `serde` dependency. Key actions are
//! keymux's notation (`kc.rs`). Calibration is written for reading only: `apply` never changes it.
//!
//! `apply` and `edit` read and check the whole file first, print what changes, and write RAM only unless `--save`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use steno_common::extras::{DepthBind, MAX_BINDS, WasdMap, WasdMode, bind_flag};
use steno_common::keymap::Action;
use steno_common::keymaps::{KeyMode, LAYER_NAMES, MtSettings, NUM_LAYERS};
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::knob::{NUM_TUNES, Socd, TUNE_NAMES, Tune};
use steno_common::plover::Mode as PloverMode;
use steno_common::profile::{KeyParams, NUM_SLOTS, RtMode, SLOT_NAMES, field};
use steno_common::protocol::{KEYS_PER_STATUS, KeyStatus, Request, Response, Target, flag, flag2};
use steno_common::protocol_keymap as pk;
use steno_common::protocol_led as pl;
use steno_common::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair, pairs_consistent};
use steno_common::stick::StickSocd;
use steno_common::strokecfg::{MAX_REACH, MIN_REACH};
use steno_hands::capture::StenoMap;
use steno_leds::color::Rgb;
use steno_leds::config::{Curve, LedConfig, Mode, SLOTS as LED_SLOTS, Sync};

use crate::brain::Wire;
use crate::kc;
use crate::keymaps::{self, KeyLink};
use crate::knobs::{self, KnobLink};
use crate::leds;
use crate::profiles::{self, Link};
use crate::ronlite::{self, Node, V, err};
use crate::stroke;

pub const FORMAT_VERSION: i64 = 1;

/// Everything `config` needs from the board: the profile, keymap, LED and knob requests.
pub trait ConfigLink: Link + KeyLink + Wire + KnobLink {}
impl<T: Link + KeyLink + Wire + KnobLink> ConfigLink for T {}

pub const USAGE: &str = "\
config (every setting of the board as one text file in keymux's config.ron style; the board is the only truth,
the file is a view of it; format and keymux mapping: firmware/calib/CONFIG-FORMAT.md):
  config dump [FILE]                   read the board and print its settings (to FILE if given), so it can pipe
  config edit [--save] [--yes]         dump to a private temp file, open $VISUAL / $EDITOR (default vi), check the
                                       whole file when you save, show the diff against the board, apply on y (or
                                       --yes). Does nothing if the file is unchanged, invalid or you decline.
  config apply FILE [--dry-run] [--save]
                                       check the whole file, print what changes, write it to the board (RAM only;
                                       with --save also to flash, which also makes the active slot the boot slot);
                                       the calibration section is read only (`calibrate` writes it)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Dump {
        file: Option<String>,
    },
    Apply {
        file: String,
        dry_run: bool,
        save: bool,
    },
    Edit {
        save: bool,
        yes: bool,
    },
}

pub fn parse(args: &[String]) -> Result<Cmd, String> {
    let words: Vec<&str> = args
        .iter()
        .map(String::as_str)
        .filter(|a| !a.starts_with("--"))
        .collect();
    let has = |f: &str| args.iter().any(|a| a == f);
    let allowed: &[&str] = match words.first().copied() {
        Some("apply") => &["--dry-run", "--save"],
        Some("edit") => &["--save", "--yes"],
        _ => &[],
    };
    for a in args.iter().filter(|a| a.starts_with("--")) {
        if !allowed.contains(&a.as_str()) {
            return Err(format!("config: unknown option {a}"));
        }
    }
    match words.as_slice() {
        ["dump"] => Ok(Cmd::Dump { file: None }),
        ["dump", f] => Ok(Cmd::Dump {
            file: Some((*f).to_owned()),
        }),
        ["apply", f] => Ok(Cmd::Apply {
            file: (*f).to_owned(),
            dry_run: has("--dry-run"),
            save: has("--save"),
        }),
        ["edit"] => Ok(Cmd::Edit {
            save: has("--save"),
            yes: has("--yes"),
        }),
        _ => Err("usage: config dump [FILE] | config edit [--save] [--yes] | config apply FILE [--dry-run] [--save]".into()),
    }
}

// ---- what the file says

/// A layer above the base: (layer, priority if given, actions).
pub type LayerCfg = (u8, Option<u8>, Vec<(usize, Action)>);

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SlotCfg {
    /// Mod-tap settings given, as `keymaps::apply_opts` takes them.
    pub mt: Vec<(String, String)>,
    /// The base layer (`remaps`).
    pub base: Vec<(usize, Action)>,
    /// (layer, priority if given, actions) for the layers above the base.
    pub layers: Vec<LayerCfg>,
    pub modes: Vec<(usize, KeyMode)>,
    pub keys: Vec<(usize, KeyParams)>,
    /// Slot-wide rapid trigger mode (`rapid_trigger: auto`): every key of the slot, before the per-key `keys`.
    pub rt_mode: Option<RtMode>,
    pub pairs: Vec<(usize, SocdPair)>,
    pub wasd: Option<profiles::WasdSettings>,
    /// (index, bind); an empty bind clears the place.
    pub binds: Vec<(usize, DepthBind)>,
    pub stroke_on: Option<bool>,
    /// Plover HID mode (only the steno slot's counts).
    pub plover: Option<PloverMode>,
    pub reach: Vec<(usize, u8)>,
    /// Crack assist levels by pair.
    pub crack: Vec<(usize, u8)>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LedCfg {
    pub enabled: Option<bool>,
    pub brightness: Option<u8>,
    pub mode: Option<Mode>,
    pub idle_minutes: Option<u8>,
    pub sync: Option<Sync>,
    pub cap_ma: Option<u16>,
    pub steno_look: Option<bool>,
    pub base_curve: Option<Curve>,
    pub effect_curve: Option<Curve>,
    pub colors: Vec<(usize, Rgb)>,
}

/// One tuning as the file gives it: (number field, value) pairs, then the others.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct KnobCfg {
    /// Index into `TUNE_NAMES`.
    pub index: usize,
    /// (index into `KNOB_NUMBERS`, value).
    pub numbers: Vec<(usize, u16)>,
    pub stab: Option<bool>,
    pub socd: Option<Socd>,
}

const KNOB_SOCDS: [(&str, Socd); 3] = [
    ("Off", Socd::Off),
    ("Depth", Socd::Depth),
    ("DepthVelocity", Socd::DepthVelocity),
];

/// The number fields of a tuning, in the order `dump` writes them.
const KNOB_NUMBERS: [&str; 10] = [
    "velocity_gain",
    "velocity_decay_ms",
    "zero",
    "full",
    "rate",
    "power",
    "knee",
    "onset_ms",
    "shape_halves",
    "hold_ms",
];

fn knob_number(t: &Tune, i: usize) -> u16 {
    match i {
        0 => t.velocity_gain,
        1 => t.velocity_decay,
        2 => t.zero,
        3 => t.full,
        4 => t.rate,
        5 => t.power.into(),
        6 => t.knee.into(),
        7 => t.onset,
        8 => t.shape_halves.into(),
        _ => t.hold.into(),
    }
}

/// `v` into field `i`; a byte field too big for its byte is made too big for `Tune::validate`.
fn set_knob_number(t: &mut Tune, i: usize, v: u16) {
    let byte = u8::try_from(v).unwrap_or(u8::MAX);
    match i {
        0 => t.velocity_gain = v,
        1 => t.velocity_decay = v,
        2 => t.zero = v,
        3 => t.full = v,
        4 => t.rate = v,
        5 => t.power = byte,
        6 => t.knee = byte,
        7 => t.onset = v,
        8 => t.shape_halves = byte,
        _ => t.hold = byte,
    }
}

#[derive(Debug, Default)]
pub struct Config {
    /// Indexed by slot.
    pub slots: [SlotCfg; NUM_SLOTS],
    pub leds: Option<LedCfg>,
    /// The analog knobs' tunings the file names.
    pub knobs: Vec<KnobCfg>,
    /// The read-only calibration section: key and its value.
    pub calibration: Vec<(usize, Node)>,
    /// What was read and not used: keymux settings the board has no equivalent for.
    pub notes: Vec<String>,
}

/// keymux settings with no firmware equivalent: read, reported, ignored.
const KEYMUX_ONLY: &[&str] = &[
    "enabled_keyboards",
    "keyboard_groups",
    "hot_config_reload",
    "per_keyboard_inherits_global_layout",
    "per_keyboard_merges_layers",
    "per_keyboard_overrides",
    "default_layer",
    "overlay",
    "commands",
    "trusted_dictionaries",
    "unicode_output",
    "game_mode",
];

/// `mt_config` fields keymux has and the board does not.
const KEYMUX_MT_ONLY: &[&str] = &[
    "pause_learning_in_game_mode",
    "ema_alpha",
    "auto_save_interval_secs",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Num,
    Bool,
}

/// (names the file may use, the option `keymaps::apply_opts` knows it by, kind). The first name is the one `dump` writes.
const SLOT_MT: &[(&[&str], &str, Kind)] = &[
    (&["tapping_term_ms"], "term", Kind::Num),
    (&["double_tap_window_ms"], "dance-window", Kind::Num),
    (&["oneshot_timeout_ms"], "oneshot-timeout", Kind::Num),
    (&["tap_scans"], "tap-scans", Kind::Num),
    (&["learn"], "learn", Kind::Bool),
];
const MT_CONFIG: &[(&[&str], &str, Kind)] = &[
    (&["permissive_hold"], "permissive", Kind::Bool),
    (
        &["enable_roll_detection", "same_hand_roll_detection"],
        "roll",
        Kind::Bool,
    ),
    (
        &["enable_chord_detection", "opposite_hand_chord_detection"],
        "chord",
        Kind::Bool,
    ),
    (
        &["enable_multi_mod_detection", "multi_mod_detection"],
        "multimod",
        Kind::Bool,
    ),
    (&["multi_mod_threshold"], "multimod-threshold", Kind::Num),
    (
        &["enable_cross_hand_unwrap", "cross_hand_unwrap"],
        "unwrap",
        Kind::Bool,
    ),
    (
        &["enable_double_tap_hold", "double_tap_then_hold"],
        "double-tap-hold",
        Kind::Bool,
    ),
    (&["double_tap_window_ms"], "double-tap-window", Kind::Num),
    (
        &["enable_adaptive_timing", "adaptive_timing"],
        "adaptive",
        Kind::Bool,
    ),
    (
        &["enable_predictive_scoring", "predictive_scoring"],
        "predictive",
        Kind::Bool,
    ),
    (
        &["roll_threshold_ms", "roll_detection_window_ms"],
        "roll-window",
        Kind::Num,
    ),
    (
        &["chord_threshold_ms", "chord_detection_window_ms"],
        "chord-window",
        Kind::Num,
    ),
    (
        &["target_margin_ms", "adaptive_target_margin_ms"],
        "margin",
        Kind::Num,
    ),
    (&["hold_do_nothing_emits_tap"], "hold-taps", Kind::Bool),
];

fn pos(n: &Node) -> Result<usize, String> {
    let s = match &n.v {
        V::Ident(s) | V::Str(s) => s.as_str(),
        _ => {
            return Err(err(
                n.line,
                format!("a key position like R3C4 is needed, not {}", n.kind()),
            ));
        }
    };
    KEY_IDS.iter().position(|k| *k == s).ok_or_else(|| {
        if s.starts_with("KC_") {
            err(
                n.line,
                format!("{s}: the board's keys are named by position (R1C1 .. R5C13), not by what they send; keymux's KC_ names go on the right of the colon"),
            )
        } else {
            err(n.line, format!("unknown key position {s:?} (R1C1 .. R5C13)"))
        }
    })
}

/// A `{ R3C4: value, ... }` map of positions.
fn pos_map<T>(
    n: &Node,
    what: &str,
    mut f: impl FnMut(&Node) -> Result<T, String>,
) -> Result<Vec<(usize, T)>, String> {
    let mut out: Vec<(usize, T)> = Vec::new();
    for (k, v) in n.as_map(what)? {
        let i = pos(k)?;
        if out.iter().any(|(j, _)| *j == i) {
            return Err(err(
                k.line,
                format!("{} is written twice in {what}", KEY_IDS[i]),
            ));
        }
        out.push((i, f(v)?));
    }
    Ok(out)
}

fn named<'a>(
    f: &'a [(String, Node, usize)],
    what: &str,
    names: &[&str],
) -> Result<Vec<&'a Node>, String> {
    for (n, _, line) in f {
        if !names.contains(&n.as_str()) {
            return Err(err(*line, format!("{what}: unknown field {n:?}")));
        }
    }
    names
        .iter()
        .map(|want| {
            f.iter()
                .find(|(n, _, _)| n == want)
                .map(|(_, v, _)| v)
                .ok_or_else(|| format!("{what}: missing field {want}"))
        })
        .collect()
}

fn mt_opt(
    table: &[(&[&str], &str, Kind)],
    name: &str,
    v: &Node,
    out: &mut Vec<(String, String)>,
) -> Result<bool, String> {
    let Some((names, opt, kind)) = table.iter().find(|(n, _, _)| n.contains(&name)) else {
        return Ok(false);
    };
    let val = match kind {
        Kind::Num => v.as_int(names[0], 0, 65535)?.to_string(),
        Kind::Bool => (if v.as_bool(names[0])? { "on" } else { "off" }).to_owned(),
    };
    out.retain(|(o, _)| o != opt);
    out.push(((*opt).to_owned(), val));
    Ok(true)
}

fn ident_enum<T: Copy>(n: &Node, what: &str, all: &[(&str, T)]) -> Result<T, String> {
    let s = n.as_ident(what)?;
    all.iter()
        .find(|(name, _)| *name == s)
        .map(|(_, v)| *v)
        .ok_or_else(|| {
            err(
                n.line,
                format!(
                    "{what}: {s} is not one of {}",
                    all.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", ")
                ),
            )
        })
}

const SOCD_MODES: [(&str, SocdMode); 5] = [
    ("Off", SocdMode::Off),
    ("Neutral", SocdMode::Neutral),
    ("LastInputWins", SocdMode::LastInputWins),
    ("FirstInputWins", SocdMode::FirstInputWins),
    ("DepthWins", SocdMode::DepthWins),
];
const WASD_MODES: [(&str, WasdMode); 2] =
    [("Digital", WasdMode::Digital), ("Analog", WasdMode::Analog)];
const KEY_MODES: [(&str, KeyMode); 3] = [
    ("Normal", KeyMode::Normal),
    ("Stream", KeyMode::Stream),
    ("Raw", KeyMode::Raw),
];
const PLOVER_MODES: [(&str, PloverMode); 3] = [
    ("Off", PloverMode::Off),
    ("Mirror", PloverMode::Mirror),
    ("Machine", PloverMode::Machine),
];

const BIND_WHEN: [(&str, u8); 3] = [
    ("Down", 0),
    ("Up", bind_flag::ON_RELEASE),
    ("Held", bind_flag::HOLD),
];
const LED_MODES: [(&str, Mode); 4] = [
    ("Solid", Mode::Solid),
    ("Reactive", Mode::Reactive),
    ("Breathe", Mode::Breathe),
    ("Dark", Mode::Dark),
];
const LED_SYNCS: [(&str, Sync); 2] = [("Gapped", Sync::Gapped), ("Free", Sync::Free)];

/// `auto`, `on`, `off`; `true` and `false` (files written before auto mode) are `on` and `off`.
fn rt_mode_of(n: &Node) -> Result<RtMode, String> {
    if let Ok(b) = n.as_bool("rapid_trigger") {
        return Ok(if b { RtMode::On } else { RtMode::Off });
    }
    match n.as_ident("rapid_trigger")? {
        "auto" => Ok(RtMode::Auto),
        "on" => Ok(RtMode::On),
        "off" => Ok(RtMode::Off),
        other => Err(err(
            n.line,
            format!(
                "rapid_trigger: {other} is not one of auto, on, off (true and false mean on and off)"
            ),
        )),
    }
}

fn socd_ident(m: SocdMode) -> &'static str {
    SOCD_MODES
        .iter()
        .find(|(_, x)| *x == m)
        .map_or("Off", |(n, _)| n)
}

fn parse_slot(name: &str, n: &Node, notes: &mut Vec<String>) -> Result<SlotCfg, String> {
    let mut sc = SlotCfg::default();
    for (field_name, v, line) in n.as_struct(&format!("slot {name}"))? {
        let f = field_name.as_str();
        if mt_opt(SLOT_MT, f, v, &mut sc.mt)? {
            continue;
        }
        match f {
            "mt_config" => {
                for (mf, mv, ml) in v.as_struct("mt_config")? {
                    if KEYMUX_MT_ONLY.contains(&mf.as_str()) {
                        notes.push(format!(
                            "line {ml}: mt_config.{mf} ignored: keymux learns on the computer; the board has no such setting"
                        ));
                    } else if !mt_opt(MT_CONFIG, mf, mv, &mut sc.mt)? {
                        return Err(err(*ml, format!("mt_config: unknown field {mf:?}")));
                    }
                }
            }
            "remaps" => sc.base = pos_map(v, "remaps", kc::action_from)?,
            "layers" => {
                for (k, lv) in v.as_map("layers")? {
                    let lname = k.as_str("a layer name")?;
                    let l = kc::layer_of(k)?;
                    if l == 0 {
                        return Err(err(k.line, "the base layer is `remaps`, not a layer named \"base\""));
                    }
                    if sc.layers.iter().any(|(x, _, _)| *x == l) {
                        return Err(err(k.line, format!("layer {lname:?} is written twice")));
                    }
                    let (mut prio, mut acts) = (None, Vec::new());
                    for (lf, lfv, ll) in lv.as_struct(&format!("layer {lname}"))? {
                        match lf.as_str() {
                            "priority" => prio = Some(lfv.as_int("priority", 0, 255)? as u8),
                            "remaps" => acts = pos_map(lfv, "remaps", kc::action_from)?,
                            "kind" | "disabled_in_game_mode" => notes.push(format!(
                                "line {ll}: layer {lname}: {lf} ignored: keymux's steno layers run on the computer"
                            )),
                            _ => return Err(err(*ll, format!("layer {lname}: unknown field {lf:?}"))),
                        }
                    }
                    sc.layers.push((l, prio, acts));
                }
            }
            "rapid_trigger" => sc.rt_mode = Some(rt_mode_of(v)?),
            "key_modes" => {
                sc.modes = pos_map(v, "key_modes", |x| ident_enum(x, "a key mode", &KEY_MODES))?;
            }
            "keys" => {
                sc.keys = pos_map(v, "keys", |x| {
                    let f = x.as_struct("a key's settings")?;
                    let g = named(
                        f,
                        "a key's settings",
                        &[
                            "actuation",
                            "release_point",
                            "rapid_trigger",
                            "rt_press",
                            "rt_release",
                            "top_deadzone",
                            "bottom_deadzone",
                        ],
                    )?;
                    let p = KeyParams {
                        actuation: g[0].as_depth("actuation", 0, 1000)? as u16,
                        release_point: g[1].as_depth("release_point", 0, 1000)? as u16,
                        rapid_trigger: rt_mode_of(g[2])? != RtMode::Off,
                        rt_auto: rt_mode_of(g[2])? == RtMode::Auto,
                        tune: false, // not in the file: the board's mark stays (`field::ALL` leaves it alone)
                        rt_press: g[3].as_depth("rt_press", 0, 1000)? as u16,
                        rt_release: g[4].as_depth("rt_release", 0, 1000)? as u16,
                        top_deadzone: g[5].as_depth("top_deadzone", 0, 1000)? as u16,
                        bottom_deadzone: g[6].as_depth("bottom_deadzone", 0, 1000)? as u16,
                    };
                    p.validate().map_err(|e| err(x.line, e))?;
                    Ok(p)
                })?;
            }
            "socd" => {
                let l = v.as_list("socd")?;
                if l.len() > MAX_SOCD_PAIRS {
                    return Err(err(v.line, format!("socd holds at most {MAX_SOCD_PAIRS} pairs")));
                }
                for (i, x) in l.iter().enumerate() {
                    let g = named(x.as_struct("a SOCD pair")?, "a SOCD pair", &["a", "b", "mode", "hysteresis"])?;
                    let pair = SocdPair {
                        key_a: pos(g[0])? as u8,
                        key_b: pos(g[1])? as u8,
                        mode: ident_enum(g[2], "mode", &SOCD_MODES)?,
                        hysteresis: g[3].as_int("hysteresis", 0, 1000)? as u16,
                    };
                    sc.pairs.push((i, pair));
                }
            }
            "wasd" => {
                // `map` is optional (a config from before the map is the stick), so is `socd` (from before stick
                // SOCD: the board keeps the slot's)
                let (opt_f, rest): (Vec<_>, Vec<_>) = v
                    .as_struct("wasd")?
                    .iter()
                    .cloned()
                    .partition(|(n, _, _)| n == "map" || n == "socd");
                let map = match opt_f.iter().find(|(n, _, _)| n == "map") {
                    Some((_, m, ml)) => {
                        WasdMap::parse(m.as_str("map")?).map_err(|e| err(*ml, format!("wasd map: {e}")))?
                    }
                    None => WasdMap::STICK,
                };
                let stick = match opt_f.iter().find(|(n, _, _)| n == "socd") {
                    Some((_, m, ml)) => Some(StickSocd::from_name(m.as_str("socd")?).ok_or_else(|| {
                        err(*ml, "wasd socd: auto, last, first, neutral, depth or classic")
                    })?),
                    None => None,
                };
                let g = named(&rest, "wasd", &["mode", "w", "a", "s", "d", "tap_scans"])?;
                let mut keys = [0u8; 4];
                for (d, k) in keys.iter_mut().zip(&g[1..5]) {
                    *d = pos(k)? as u8;
                }
                let tap = g[5].as_int("tap_scans", 0, 65535)? as u16;
                steno_common::extras::Extras::validate_wasd(&keys, tap).map_err(|e| err(v.line, e))?;
                sc.wasd = Some((ident_enum(g[0], "mode", &WASD_MODES)?, keys, tap, map, stick));
            }
            "binds" => {
                let l = v.as_list("binds")?;
                if l.len() > MAX_BINDS {
                    return Err(err(v.line, format!("binds holds at most {MAX_BINDS} entries")));
                }
                for (i, x) in l.iter().enumerate() {
                    let bind = match x.as_option("a bind")? {
                        None => DepthBind::default(),
                        Some(b) => {
                            let g = named(
                                b.as_struct("a bind")?,
                                "a bind",
                                &["key", "depth", "usage", "mute", "when"],
                            )?;
                            let when = ident_enum(g[4], "when", &BIND_WHEN)?;
                            let bind = DepthBind {
                                key: pos(g[0])? as u8,
                                depth: g[1].as_depth("depth", 1, 1000)? as u16,
                                usage: kc::usage_of(g[2])?,
                                flags: bind_flag::ENABLED
                                    | if g[3].as_bool("mute")? { bind_flag::MUTE_KEY } else { 0 }
                                    | when,
                            };
                            bind.validate().map_err(|e| err(b.line, e))?;
                            bind
                        }
                    };
                    sc.binds.push((i, bind));
                }
            }
            "stroke" => {
                for (sf, sv, sl) in v.as_struct("stroke")? {
                    match sf.as_str() {
                        "enabled" => sc.stroke_on = Some(sv.as_bool("enabled")?),
                        "plover" => sc.plover = Some(ident_enum(sv, "plover", &PLOVER_MODES)?),
                        "reach" => {
                            sc.reach = pos_map(sv, "reach", |x| {
                                Ok(x.as_int("a reach", i64::from(MIN_REACH), i64::from(MAX_REACH))? as u8)
                            })?;
                        }
                        "crack" => {
                            for (pn, pv, pl) in sv.as_struct("crack")? {
                                let i = steno_common::crack::NAMES
                                    .iter()
                                    .position(|n| n == pn)
                                    .ok_or_else(|| {
                                        err(
                                            *pl,
                                            format!(
                                                "crack: {pn:?} is not one of {}",
                                                steno_common::crack::NAMES.join(", ")
                                            ),
                                        )
                                    })?;
                                let p = pv.as_int("a crack level", 0, 90)? as u8;
                                if !steno_common::crack::valid(p) {
                                    return Err(err(*pl, "crack: 0 (off) or 30 to 90 percent"));
                                }
                                sc.crack.push((i, p));
                            }
                        }
                        _ => return Err(err(*sl, format!("stroke: unknown field {sf:?}"))),
                    }
                }
            }
            _ if KEYMUX_ONLY.contains(&f) => notes.push(format!(
                "line {line}: {f} ignored: a keymux setting for the computer, the board has no equivalent"
            )),
            _ => return Err(err(*line, format!("slot {name}: unknown setting {f:?}"))),
        }
    }
    // the mod-tap settings must be valid as given (checked again against what the board has when applying)
    keymaps::apply_opts(MtSettings::DEFAULT, &sc.mt).map_err(|e| format!("slot {name}: {e}"))?;
    let given: Vec<SocdPair> = sc
        .pairs
        .iter()
        .map(|(_, p)| *p)
        .filter(|p| p.mode != SocdMode::Off)
        .collect();
    if !pairs_consistent(&given) {
        return Err(format!(
            "slot {name}: a SOCD pair is invalid, or a key is in two active pairs"
        ));
    }
    Ok(sc)
}

fn parse_leds(n: &Node) -> Result<LedCfg, String> {
    let mut c = LedCfg::default();
    for (f, v, line) in n.as_struct("leds")? {
        match f.as_str() {
            "enabled" => c.enabled = Some(v.as_bool("enabled")?),
            // a file written for older firmware may say up to 255 / 250: taken, and clamped to what the board keeps
            "brightness" => {
                let b = v.as_int("brightness", 0, 255)? as u8;
                c.brightness = Some(b.clamp(LedConfig::MIN_BRIGHTNESS, LedConfig::MAX_BRIGHTNESS));
            }
            "mode" => c.mode = Some(ident_enum(v, "mode", &LED_MODES)?),
            "idle_minutes" => c.idle_minutes = Some(v.as_int("idle_minutes", 0, 255)? as u8),
            "sync" => c.sync = Some(ident_enum(v, "sync", &LED_SYNCS)?),
            "cap_ma" => {
                let cap = v.as_int("cap_ma", 0, 250)? as u16;
                c.cap_ma = Some(cap.min(steno_leds::power::MAX_TOTAL_MA as u16));
            }
            "steno_look" => c.steno_look = Some(v.as_bool("steno_look")?),
            "base_curve" | "effect_curve" => {
                let curve = leds::parse_curve(v.as_str("a curve")?).map_err(|e| err(*line, e))?;
                if f == "base_curve" {
                    c.base_curve = Some(curve);
                } else {
                    c.effect_curve = Some(curve);
                }
            }
            "colors" => {
                for (k, cv) in v.as_map("colors")? {
                    let i = kc::slot_of(k)? as usize;
                    c.colors.push((
                        i,
                        leds::parse_color(cv.as_str("a colour")?).map_err(|e| err(cv.line, e))?,
                    ));
                }
            }
            _ => return Err(err(*line, format!("leds: unknown field {f:?}"))),
        }
    }
    Ok(c)
}

fn parse_knobs(n: &Node) -> Result<Vec<KnobCfg>, String> {
    let mut all: Vec<KnobCfg> = Vec::new();
    for (k, v) in n.as_map("knobs")? {
        let name = k.as_str("a tuning's name")?;
        let index = TUNE_NAMES.iter().position(|n| *n == name).ok_or_else(|| {
            err(
                k.line,
                format!("unknown tuning {name:?} ({})", TUNE_NAMES.join(", ")),
            )
        })?;
        if all.iter().any(|c| c.index == index) {
            return Err(err(k.line, format!("tuning {name} is written twice")));
        }
        let mut c = KnobCfg {
            index,
            ..KnobCfg::default()
        };
        for (f, v, line) in v.as_struct("a tuning")? {
            match f.as_str() {
                "socd" => c.socd = Some(ident_enum(v, "socd", &KNOB_SOCDS)?),
                "stab" => c.stab = Some(v.as_bool("stab")?),
                other => {
                    let i = KNOB_NUMBERS
                        .iter()
                        .position(|n| *n == other)
                        .ok_or_else(|| err(*line, format!("knobs: unknown field {other:?}")))?;
                    let x = v.as_int(other, 0, i64::from(u16::MAX))?;
                    c.numbers.push((i, u16::try_from(x).unwrap_or(u16::MAX)));
                }
            }
        }
        all.push(c);
    }
    Ok(all)
}

/// Reads and checks the whole file; nothing is sent anywhere.
pub fn parse_config(text: &str) -> Result<Config, String> {
    let root = ronlite::parse(text)?;
    let mut cfg = Config::default();
    let mut seen_version = false;
    let mut seen_slots = std::collections::BTreeSet::new();
    for (name, v, line) in root.as_struct("the file")? {
        match name.as_str() {
            "format_version" => {
                if v.as_int("format_version", 0, 1000)? != FORMAT_VERSION {
                    return Err(err(*line, format!("this tool reads format_version {FORMAT_VERSION} files only")));
                }
                seen_version = true;
            }
            "slots" => {
                for (k, sv) in v.as_map("slots")? {
                    let i = kc::slot_of(k)? as usize;
                    if !seen_slots.insert(i) {
                        return Err(err(k.line, format!("slot {} is written twice", SLOT_NAMES[i])));
                    }
                    cfg.slots[i] = parse_slot(SLOT_NAMES[i], sv, &mut cfg.notes)?;
                }
            }
            "leds" => cfg.leds = Some(parse_leds(v)?),
            "knobs" => cfg.knobs = parse_knobs(v)?,
            "calibration" => {
                cfg.calibration = pos_map(v, "calibration", |x| Ok(x.clone()))?;
            }
            "remaps" | "layers" | "mt_config" | "tapping_term_ms" | "double_tap_window_ms"
            | "oneshot_timeout_ms" => {
                return Err(err(
                    *line,
                    format!("{name} belongs inside a slot: slots: {{ \"typing\": ( {name}: ... ) }} (the board keeps one set per slot)"),
                ));
            }
            n if KEYMUX_ONLY.contains(&n) => cfg.notes.push(format!(
                "line {line}: {n} ignored: a keymux setting for the computer, the board has no equivalent"
            )),
            _ => return Err(err(*line, format!("unknown setting {name:?}"))),
        }
    }
    if !seen_version {
        return Err("the file must have format_version: 1".into());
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

fn priorities(link: &dyn KeyLink, slot: u8) -> Result<[u8; NUM_LAYERS], String> {
    match link.call5(pk::Request::GetLayers { slot })? {
        pk::Response::Layers { priority, .. } => Ok(priority),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

fn key_modes(link: &dyn KeyLink, slot: u8) -> Result<[KeyMode; NUM_KEYS], String> {
    match link.call5(pk::Request::GetKeyModes { slot })? {
        pk::Response::KeyModes { modes, .. } => Ok(modes),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

fn led_status(link: &dyn Wire) -> Result<pl::LedStatus, String> {
    let a = leds::call(link, pl::Request::Get)?;
    pl::LedStatus::decode(&a).ok_or_else(|| "bad LED answer".to_owned())
}

/// (name as keymux writes it, value) for every mod-tap setting.
fn mt_fields(s: &MtSettings) -> Vec<(&'static str, String)> {
    let m = &s.mt;
    let b = |v: bool| v.to_string();
    vec![
        ("tapping_term_ms", m.tapping_term_ms.to_string()),
        ("double_tap_window_ms", s.dance_window_ms.to_string()),
        ("oneshot_timeout_ms", s.oneshot_timeout_ms.to_string()),
        ("tap_scans", s.tap_scans.to_string()),
        ("learn", b(s.learn)),
        ("permissive_hold", b(m.permissive_hold)),
        ("enable_roll_detection", b(m.same_hand_roll_detection)),
        ("enable_chord_detection", b(m.opposite_hand_chord_detection)),
        ("enable_multi_mod_detection", b(m.multi_mod_detection)),
        ("multi_mod_threshold", m.multi_mod_threshold.to_string()),
        ("enable_cross_hand_unwrap", b(m.cross_hand_unwrap)),
        ("enable_double_tap_hold", b(m.double_tap_then_hold)),
        (
            "mt_config.double_tap_window_ms",
            m.double_tap_window_ms.to_string(),
        ),
        ("enable_adaptive_timing", b(m.adaptive_timing)),
        ("enable_predictive_scoring", b(m.predictive_scoring)),
        ("roll_threshold_ms", m.roll_detection_window_ms.to_string()),
        (
            "chord_threshold_ms",
            m.chord_detection_window_ms.to_string(),
        ),
        ("target_margin_ms", m.adaptive_target_margin_ms.to_string()),
        ("hold_do_nothing_emits_tap", b(m.hold_do_nothing_emits_tap)),
    ]
}

// ---- the dump

fn c(s: &mut String, ind: usize, text: &str) {
    for line in text.lines() {
        let _ = writeln!(s, "{:ind$}// {line}", "");
    }
}

fn key_line(id: &str, k: &KeyParams) -> String {
    let mm = |pm: u16| crate::profiles::mm_text(pm);
    format!(
        "{id}: (actuation: {}, release_point: {}, rapid_trigger: {}, rt_press: {}, rt_release: {}, top_deadzone: {}, bottom_deadzone: {}), // mm: {} {} {} {} {} {}{}",
        k.actuation,
        k.release_point,
        k.mode().name(),
        k.rt_press,
        k.rt_release,
        k.top_deadzone,
        k.bottom_deadzone,
        mm(k.actuation),
        mm(k.release_point),
        mm(k.rt_press),
        mm(k.rt_release),
        mm(k.top_deadzone),
        mm(k.bottom_deadzone),
        if k.tune {
            "; gametune is on for this key: it may run lower (`lykboard-calib gametune`)"
        } else {
            ""
        }
    )
}

const fn bind_when(b: DepthBind) -> &'static str {
    if b.flags & bind_flag::ON_RELEASE != 0 {
        "Up"
    } else if b.flags & bind_flag::HOLD != 0 {
        "Held"
    } else {
        "Down"
    }
}

fn bind_ron(b: DepthBind) -> String {
    if !b.enabled() {
        return "None,".into();
    }
    format!(
        "Some((key: {}, depth: {}, usage: {}, mute: {}, when: {})),",
        KEY_IDS[usize::from(b.key)],
        b.depth,
        kc::usage_text(b.usage),
        b.mutes_key(),
        bind_when(b)
    )
}

#[allow(clippy::too_many_lines)]
fn dump_slot<L: ConfigLink>(link: &L, slot: u8, s: &mut String) -> Result<(), String> {
    let name = SLOT_NAMES[usize::from(slot)];
    let mt = keymaps::read_mt(link, slot)?;
    let m = &mt.mt;
    let _ = writeln!(s, "        \"{name}\": (");
    let i = 12;
    c(
        s,
        i,
        "=== MOD-TAP TIMING (keymux names; same meaning, same values) ===",
    );
    c(
        s,
        i,
        "tapping_term_ms: how long (ms) to hold before a tap becomes a hold.\n- lower (100-130): more sensitive to holds; higher (150-200): more sensitive to taps\n- recommended: 130 for home row mods",
    );
    let _ = writeln!(s, "{:i$}tapping_term_ms: {},", "", m.tapping_term_ms);
    c(
        s,
        i,
        "double_tap_window_ms: window (ms) for a tap dance's second tap (keymux: the top-level double_tap_window_ms).\nRecommended: 250",
    );
    let _ = writeln!(s, "{:i$}double_tap_window_ms: {},", "", mt.dance_window_ms);
    c(
        s,
        i,
        "oneshot_timeout_ms: how long (ms) a one-shot modifier waits for the next key.\nRecommended: 5000",
    );
    let _ = writeln!(s, "{:i$}oneshot_timeout_ms: {},", "", mt.oneshot_timeout_ms);
    c(
        s,
        i,
        "tap_scans (keyboard only): how many scans a tap made up by the board stays down. Recommended: leave it.",
    );
    let _ = writeln!(s, "{:i$}tap_scans: {},", "", mt.tap_scans);
    c(
        s,
        i,
        "learn (keyboard only): learn tap statistics and adaptive timing in this slot.\nkeymux pauses learning in game mode: off in the gaming slot, on elsewhere.",
    );
    let _ = writeln!(s, "{:i$}learn: {},", "", mt.learn);
    s.push('\n');
    c(
        s,
        i,
        "=== MT (MOD-TAP) CONFIGURATION (keymux's mt_config) ===",
    );
    let _ = writeln!(s, "{:i$}mt_config: (", "");
    let j = i + 4;
    let bl = |s: &mut String, name: &str, v: bool, text: &str| {
        c(s, j, text);
        let _ = writeln!(s, "{:j$}{name}: {v},", "");
    };
    let nl = |s: &mut String, name: &str, v: u32, text: &str| {
        c(s, j, text);
        let _ = writeln!(s, "{:j$}{name}: {v},", "");
    };
    bl(
        s,
        "permissive_hold",
        m.permissive_hold,
        "Permissive hold: pressing another key while the MT key is pending resolves to hold.\n- true: faster typing; false: pure timing, waits for tapping_term_ms\nRecommended: true",
    );
    bl(
        s,
        "enable_roll_detection",
        m.same_hand_roll_detection,
        "Same-hand roll detection: rapid same-hand rolls favor tap.\nRecommended: true",
    );
    bl(
        s,
        "enable_chord_detection",
        m.opposite_hand_chord_detection,
        "Opposite-hand chord detection: opposite-hand chords favor hold.\nRecommended: true",
    );
    bl(
        s,
        "enable_multi_mod_detection",
        m.multi_mod_detection,
        "Multi-mod detection: several home row mods pressed together all become hold.\nRecommended: true",
    );
    nl(
        s,
        "multi_mod_threshold",
        u32::from(m.multi_mod_threshold),
        "How many MT keys must be held for multi-mod (at least 2). Recommended: 2",
    );
    bl(
        s,
        "enable_cross_hand_unwrap",
        m.cross_hand_unwrap,
        "Cross-hand unwrap: while an opposite-hand modifier is held, an MT key acts as its tap key.\nRecommended: true",
    );
    bl(
        s,
        "enable_double_tap_hold",
        m.double_tap_then_hold,
        "Double-tap-hold: tap twice, then hold to hold the tap key instead of the modifier.\nRecommended: true",
    );
    nl(
        s,
        "double_tap_window_ms",
        u32::from(m.double_tap_window_ms),
        "Window (ms) for that double tap. Recommended: 100-300",
    );
    bl(
        s,
        "enable_adaptive_timing",
        m.adaptive_timing,
        "Adaptive timing: learn your tap durations and personalize the threshold per key (needs learn: true).\nRecommended: true",
    );
    bl(
        s,
        "enable_predictive_scoring",
        m.predictive_scoring,
        "Predictive intent scoring on top of adaptive timing. Recommended: true",
    );
    nl(
        s,
        "roll_threshold_ms",
        u32::from(m.roll_detection_window_ms),
        "Roll window (ms): keys within it count as a same-hand roll. Lower = stricter. Recommended: 100-150",
    );
    nl(
        s,
        "chord_threshold_ms",
        u32::from(m.chord_detection_window_ms),
        "Chord window (ms): keys within it count as an opposite-hand chord. Recommended: 50-100",
    );
    nl(
        s,
        "target_margin_ms",
        u32::from(m.adaptive_target_margin_ms),
        "Safety margin (ms) added to the adaptive threshold (average tap + margin). Recommended: 15-30",
    );
    bl(
        s,
        "hold_do_nothing_emits_tap",
        m.hold_do_nothing_emits_tap,
        "Hold then release with nothing pressed in between sends the tap key (QMK behaviour).\nRecommended: true",
    );
    let _ = writeln!(s, "{:i$}),", "");
    s.push('\n');

    // keymap
    let layers: Vec<Vec<Action>> = (0..NUM_LAYERS as u8)
        .map(|l| keymaps::read_layer(link, slot, l))
        .collect::<Result<_, _>>()?;
    c(s, i, "=== BASE LAYER (keymux's remaps) ===");
    c(
        s,
        i,
        "What every key does when no other layer is on. The key on the left is the board's position (R3C4); the\naction on the right is keymux's notation: KC_A, MULTI([KC_LCTL, KC_C]), MT(KC_F, KC_LSFT), MO(\"nav\"),\nDT(KC_B, KC_C), OSM(KC_LSFT), SOCD(KC_W, [KC_S]), KC_NO. Board-only: Fn, Boot, Wasd, MouseLayer, GameMode,\nHostCmd(42), Profile(\"typing\"), Led(\"toggle\"), Knob(\"volup\"), Mouse(\"left\"), Consumer(0x..), HID(0x..).",
    );
    let _ = writeln!(s, "{:i$}remaps: {{", "");
    for (k, a) in layers[0].iter().enumerate() {
        let _ = writeln!(
            s,
            "{:w$}{}: {},",
            "",
            KEY_IDS[k],
            kc::action_text(*a),
            w = i + 4
        );
    }
    let _ = writeln!(s, "{:i$}}},", "");
    s.push('\n');
    c(s, i, "=== LAYERS ===");
    c(
        s,
        i,
        "The board has these layers: fn, mouse, nav, nohrm, cmd (names cannot be added). priority: higher sits above\nlower (base is 0). Only the keys that do something are listed: a key left out is not changed by `apply`;\nwrite Transparent to clear one.",
    );
    let prio = priorities(link, slot)?;
    let _ = writeln!(s, "{:i$}layers: {{", "");
    for l in 1..NUM_LAYERS {
        let _ = writeln!(s, "{:w$}\"{}\": (", "", LAYER_NAMES[l], w = i + 4);
        let _ = writeln!(s, "{:w$}priority: {},", "", prio[l], w = i + 8);
        let _ = writeln!(s, "{:w$}remaps: {{", "", w = i + 8);
        for (k, a) in layers[l]
            .iter()
            .enumerate()
            .filter(|(_, a)| **a != Action::Transparent)
        {
            let _ = writeln!(
                s,
                "{:w$}{}: {},",
                "",
                KEY_IDS[k],
                kc::action_text(*a),
                w = i + 12
            );
        }
        let _ = writeln!(s, "{:w$}}},", "", w = i + 8);
        let _ = writeln!(s, "{:w$}),", "", w = i + 4);
    }
    let _ = writeln!(s, "{:i$}}},", "");
    s.push('\n');
    c(s, i, "=== KEY MODES (keyboard only) ===");
    c(
        s,
        i,
        "Normal: a key. Stream: a key, and the depth stream reports it. Raw: the computer processes the key from the\ndepth stream and the board sends no key for it (falls back to Normal when the host stops answering).\nOnly keys that are not Normal are listed; write Normal to reset one.",
    );
    let modes = key_modes(link, slot)?;
    let _ = writeln!(s, "{:i$}key_modes: {{", "");
    for (k, m) in modes
        .iter()
        .enumerate()
        .filter(|(_, m)| **m != KeyMode::Normal)
    {
        let n = KEY_MODES
            .iter()
            .find(|(_, x)| x == m)
            .map_or("Normal", |(n, _)| n);
        let _ = writeln!(s, "{:w$}{}: {n},", "", KEY_IDS[k], w = i + 4);
    }
    let _ = writeln!(s, "{:i$}}},", "");
    s.push('\n');

    c(
        s,
        i,
        "=== KEYS: ACTUATION AND RAPID TRIGGER (keyboard only) ===",
    );
    c(
        s,
        i,
        "All depths are thousandths of the key's calibrated travel (0 = top, 1000 = bottom), or millimetres written with a decimal point (1.40 = 400; the travel is 3.50 mm, linear). The comment after each key gives its values in mm.\nactuation: depth where the key counts as pressed. release_point: depth where it counts as released (below actuation).\nrapid_trigger: press and release follow the finger instead of fixed depths (good for games). auto (the default): on for keys you tap again and again (letters, numbers, punctuation, space, arrows, F-keys), off for modifiers, mod-taps, layer, profile, LED and media keys; on / off force it for the key (true / false also work). A line `rapid_trigger: auto` in the slot (outside `keys`) sets every key of the slot at once.\nrt_press / rt_release: how far to move down / up from the turning point to press / release again.\ntop_deadzone / bottom_deadzone: travel ignored at the top / bottom.",
    );
    let _ = writeln!(s, "{:i$}keys: {{", "");
    for (k, p) in profiles::read_keys(link, slot)?.iter().enumerate() {
        let _ = writeln!(s, "{:w$}{}", "", key_line(KEY_IDS[k], p), w = i + 4);
    }
    let _ = writeln!(s, "{:i$}}},", "");
    s.push('\n');
    c(
        s,
        i,
        "=== SOCD CLEANER (keyboard only; keymux has it as SOCD(..) actions) ===",
    );
    c(
        s,
        i,
        "Up to 8 pairs of opposite keys, in order. mode: Off, Neutral (both down = neither), LastInputWins (the key\npressed last wins), FirstInputWins, DepthWins (the deeper key wins; it must lead by more than hysteresis).",
    );
    let _ = writeln!(s, "{:i$}socd: [", "");
    for p in profiles::read_pairs(link, slot)? {
        let _ = writeln!(
            s,
            "{:w$}(a: {}, b: {}, mode: {}, hysteresis: {}),",
            "",
            KEY_IDS[usize::from(p.key_a)],
            KEY_IDS[usize::from(p.key_b)],
            socd_ident(p.mode),
            p.hysteresis,
            w = i + 4
        );
    }
    let _ = writeln!(s, "{:i$}],", "");
    s.push('\n');
    let (wm, wk, wt, wmap, wstick) = profiles::read_extras(link, slot)?;
    c(s, i, "=== ANALOG WASD (keyboard only) ===");
    c(
        s,
        i,
        "mode: Digital (W A S D are keys) or Analog (they drive the gamepad by depth). Only the gaming slot's mode\nruns (Fn+G steps it from any profile); another slot's is kept and ignored: its W A S D type. w a s d: the four keys.\ntap_scans: how long a quick tap on a key still counts as a tap (scans).\nmap (analog): \"stick\" (left stick), \"racing\" (W right trigger, S left trigger, A D stick X: Rocket League)\nor \"W=RT,A=LX-,S=LT,D=LX+\" (each key: its own stick direction, RT, LT or none).\nsocd (analog, the stick's axes while both keys of one are down): \"auto\" (the slot's SOCD pair on those keys,\nelse last), \"last\", \"first\", \"neutral\", \"depth\" or \"classic\" (right minus left, no SOCD).",
    );
    let wn = WASD_MODES
        .iter()
        .find(|(_, x)| *x == wm)
        .map_or("Digital", |(n, _)| n);
    let _ = writeln!(
        s,
        "{:i$}wasd: (mode: {wn}, w: {}, a: {}, s: {}, d: {}, tap_scans: {wt}, map: \"{}\"{}),",
        "",
        KEY_IDS[usize::from(wk[0])],
        KEY_IDS[usize::from(wk[1])],
        KEY_IDS[usize::from(wk[2])],
        KEY_IDS[usize::from(wk[3])],
        wmap.preset()
            .map_or_else(|| profiles::map_list(wmap), str::to_owned),
        // a firmware from before stick SOCD has none to show
        wstick.map_or_else(String::new, |st| format!(", socd: \"{}\"", st.name())),
    );
    s.push('\n');
    c(s, i, "=== DEPTH BINDS (keyboard only) ===");
    c(
        s,
        i,
        "Up to 12, in order; None = empty. Past `depth` (1-1000) on `key`, send `usage`. mute: true silences the key's\nown press. when: Down (tap on the way down), Up (tap on the way back up), Held (hold while past the depth).",
    );
    let _ = writeln!(s, "{:i$}binds: [", "");
    for n in 0..MAX_BINDS as u8 {
        let _ = writeln!(
            s,
            "{:w$}{}",
            "",
            bind_ron(profiles::read_bind(link, slot, n)?),
            w = i + 4
        );
    }
    let _ = writeln!(s, "{:i$}],", "");
    s.push('\n');
    let cfg = stroke::read_cfg(link, slot)?;
    c(
        s,
        i,
        "=== DEPTH STROKES (keyboard only; off by default) ===",
    );
    c(
        s,
        i,
        "enabled: judge the steno keys by their arrivals and departures instead of fixed depths and \"all keys up\".\nplover: Plover HID on USB interface 7 (only the steno slot looks at it). Off: nothing is reported. Mirror: the steno keys\nare reported and the board still types steno through the brain (Plover on the PC set to this machine would type it twice).\nMachine: reported, and the board types nothing from the steno keys (the brain is bypassed): Plover does the steno.\nreach: per steno key, the depth (percent of travel, 30-100) of its shallowest deliberate press.\ncrack (when set): per pair of one finger's keys, a short key counts past this percent of its actuation while its partner is\npressed (30-90, 0 off; not used with depth strokes).",
    );
    let _ = writeln!(s, "{:i$}stroke: (", "");
    let _ = writeln!(s, "{:w$}enabled: {},", "", cfg.enabled, w = i + 4);
    let plover = PLOVER_MODES
        .iter()
        .find(|(_, m)| *m == cfg.plover)
        .map_or("Off", |(n, _)| *n);
    let _ = writeln!(s, "{:w$}plover: {plover},", "", w = i + 4);
    // only when some pair has it: a file without it leaves the board's levels alone
    if !steno_common::crack::is_off(&cfg.crack) {
        let _ = writeln!(
            s,
            "{:w$}crack: ( {} ),",
            "",
            crate::crackfit::levels_list(&cfg.crack),
            w = i + 4
        );
    }
    let _ = writeln!(s, "{:w$}reach: {{", "", w = i + 4);
    let map = StenoMap::LYK;
    for k in (0..NUM_KEYS).filter(|&k| map.is_steno(k)) {
        let _ = writeln!(s, "{:w$}{}: {},", "", KEY_IDS[k], cfg.reach[k], w = i + 8);
    }
    let _ = writeln!(s, "{:w$}}},", "", w = i + 4);
    let _ = writeln!(s, "{:i$}),", "");
    let _ = writeln!(s, "        ),");
    Ok(())
}

/// The whole board as a file.
pub fn dump<L: ConfigLink>(link: &L) -> Result<String, String> {
    let mut s = String::new();
    s.push_str(
        "// ============================================================================\n\
         // lykboard settings: the board is the source of truth, this file is a view of it.\n\
         // `lykboard-calib config edit` opens this, checks it and applies your changes;\n\
         // `lykboard-calib config apply FILE` applies a saved copy. Same style as keymux's config.ron.\n\
         // Format and the keymux field mapping: firmware/calib/CONFIG-FORMAT.md\n\
         // ============================================================================\n\n(\n    format_version: 1,\n\n",
    );
    c(
        &mut s,
        4,
        "One block per profile slot: gaming, typing, steno, raw. Each is a keymux config for that slot\n(timing, remaps, layers) plus the keyboard-only settings (keys, socd, wasd, binds, stroke).",
    );
    s.push_str("    slots: {\n");
    for slot in 0..NUM_SLOTS as u8 {
        dump_slot(link, slot, &mut s)?;
    }
    s.push_str("    },\n\n");
    match led_status(link) {
        Ok(st) => {
            let cfg = st.cfg;
            c(&mut s, 4, "=== LEDS (keyboard only) ===");
            c(
                &mut s,
                4,
                "enabled: master switch. brightness: 24-192 (outside is taken as the nearer end; off is enabled: false). mode: Solid, Reactive, Breathe, Dark. idle_minutes:\nauto-off, 0 = never. sync: Gapped (safe for the sensors) or Free (try it if the LEDs flicker). cap_ma: current cap, at\nmost 120 (more is taken as 120; lower it on a bus-powered hub). steno_look: the steno profile lights only the steno\nkeys and the stroke. base_curve, effect_curve: \"AT:LEVEL\" percent, the brightness curves of the resting look and of\nthe effects (LEVEL % of full at AT % of the brightness range). colors: one RRGGBB per slot.",
            );
            s.push_str("    leds: (\n");
            let mn = LED_MODES
                .iter()
                .find(|(_, x)| *x == cfg.mode)
                .map_or("Reactive", |(n, _)| n);
            let sn = LED_SYNCS
                .iter()
                .find(|(_, x)| *x == cfg.sync)
                .map_or("Gapped", |(n, _)| n);
            let _ = writeln!(
                s,
                "        enabled: {},\n        brightness: {},\n        mode: {mn},\n        idle_minutes: {},\n        sync: {sn},\n        cap_ma: {},\n        steno_look: {},",
                cfg.enabled, cfg.brightness, cfg.idle_minutes, cfg.cap_ma, cfg.steno_look
            );
            let _ = writeln!(
                s,
                "        base_curve: \"{}\",\n        effect_curve: \"{}\",",
                leds::curve(cfg.base_curve),
                leds::curve(cfg.effect_curve)
            );
            s.push_str("        colors: {\n");
            for (n, col) in SLOT_NAMES.iter().zip(cfg.colors) {
                let _ = writeln!(s, "            \"{n}\": \"{}\",", leds::hex(col));
            }
            s.push_str("        },\n    ),\n\n");
        }
        Err(e) => {
            c(&mut s, 4, &format!("leds: not available ({e})"));
            s.push('\n');
        }
    }
    dump_knobs(link, &mut s);
    c(
        &mut s,
        4,
        "=== CALIBRATION (read only) ===\n`lykboard-calib calibrate` writes this; apply and edit never change it.",
    );
    s.push_str("    calibration: {\n");
    for (i, k) in statuses(link)?.iter().enumerate() {
        let id = KEY_IDS[i];
        if k.flags2 & flag2::NO_SWITCH != 0 {
            let _ = writeln!(
                s,
                "        {id}: NoSwitch(rest: {}, bottom: {}),",
                k.rest, k.bottom
            );
        } else if k.flags & flag::DISABLED != 0 {
            let _ = writeln!(s, "        {id}: Disabled,");
        } else if k.flags & flag::CALIBRATED == 0 {
            let _ = writeln!(s, "        {id}: Uncalibrated,");
        } else {
            let _ = writeln!(
                s,
                "        {id}: (rest: {}, bottom: {}, noise: {}, noise_bottom: {}),",
                k.rest, k.bottom, k.noise, k.noise_bottom
            );
        }
    }
    s.push_str("    },\n)\n");
    Ok(s)
}

fn dump_knobs<L: ConfigLink>(link: &L, s: &mut String) {
    let tunes: Result<Vec<Tune>, String> =
        (0..NUM_TUNES as u8).map(|i| knobs::get(link, i)).collect();
    let tunes = match tunes {
        Ok(t) => t,
        Err(e) => {
            c(s, 4, &format!("knobs: not available ({e})"));
            s.push('\n');
            return;
        }
    };
    c(
        s,
        4,
        "=== ANALOG KNOBS (keyboard only) ===\nsocd: the two keys of a pair held together: Off, Depth (up's rate minus down's) or DepthVelocity (and a key going down\nfast counts velocity_gain percent more, fading over velocity_decay_ms). The rest is `lykboard-calib knob set`'s; shape in halves.",
    );
    s.push_str("    knobs: {\n");
    for (name, t) in TUNE_NAMES.iter().zip(tunes) {
        let socd = KNOB_SOCDS
            .iter()
            .find(|(_, x)| *x == t.socd)
            .map_or("DepthVelocity", |(n, _)| n);
        let _ = write!(s, "        \"{name}\": (socd: {socd}, ");
        for (i, field) in KNOB_NUMBERS.iter().enumerate() {
            let _ = write!(s, "{field}: {}, ", knob_number(&t, i));
        }
        let _ = writeln!(s, "stab: {}),", t.stab);
    }
    s.push_str("    },\n\n");
}

// ---- applying

enum Op {
    Prof(Request),
    Key(pk::Request),
    Reach(u8, [u8; NUM_KEYS]),
    Led(pl::Request),
    Knob(u8, Tune),
}

#[derive(Default)]
struct Plan {
    lines: Vec<String>,
    ops: Vec<Op>,
    slots: Vec<u8>,
    leds: bool,
    knobs: bool,
}

fn changes(k: &KeyParams, n: &KeyParams) -> String {
    let mut out = Vec::new();
    let mut f = |name: &str, a: String, b: String| {
        if a != b {
            out.push(format!("{name} {a} -> {b}"));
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
        k.mode().name().to_owned(),
        n.mode().name().to_owned(),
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
    out.join(", ")
}

fn wasd_text((mode, k, tap, map, stick): profiles::WasdSettings) -> String {
    let names: Vec<&str> = k.iter().map(|&i| KEY_IDS[usize::from(i)]).collect();
    format!(
        "{} on {}, map {}, taps {tap}{}",
        mode.name(),
        names.join(" "),
        profiles::map_text(map),
        stick.map_or_else(String::new, |s| format!(", stick SOCD {}", s.name()))
    )
}

#[allow(clippy::too_many_lines)]
fn plan_slot<L: ConfigLink>(
    link: &L,
    slot: usize,
    sc: &SlotCfg,
    p: &mut Plan,
) -> Result<(), String> {
    let name = SLOT_NAMES[slot];
    let s = slot as u8;
    let start = p.ops.len();
    if !sc.mt.is_empty() {
        let have = keymaps::read_mt(link, s)?;
        let want = keymaps::apply_opts(have, &sc.mt).map_err(|e| format!("slot {name}: {e}"))?;
        if want != have {
            for ((n, a), (_, b)) in mt_fields(&have).into_iter().zip(mt_fields(&want)) {
                if a != b {
                    p.lines.push(format!("timing {name} {n}: {a} -> {b}"));
                }
            }
            p.ops.push(Op::Key(pk::Request::SetModTap {
                slot: s,
                settings: want,
            }));
        }
    }
    let mut maps: Vec<(u8, &[(usize, Action)])> = vec![(0, &sc.base)];
    maps.extend(sc.layers.iter().map(|(l, _, a)| (*l, a.as_slice())));
    for (l, list) in maps {
        if list.is_empty() {
            continue;
        }
        let have = keymaps::read_layer(link, s, l)?;
        for (k, a) in list {
            if have[*k] != *a {
                p.lines.push(format!(
                    "remaps {name} {} {}: {} -> {}",
                    LAYER_NAMES[usize::from(l)],
                    KEY_IDS[*k],
                    kc::action_text(have[*k]),
                    kc::action_text(*a)
                ));
                let mut actions = [Action::Transparent; pk::ACTIONS_PER_REPORT];
                actions[0] = *a;
                p.ops.push(Op::Key(pk::Request::SetKeymap {
                    slot: s,
                    layer: l,
                    first: *k as u8,
                    count: 1,
                    actions,
                }));
            }
        }
    }
    if sc.layers.iter().any(|(_, pr, _)| pr.is_some()) {
        let have = priorities(link, s)?;
        for (l, pr, _) in &sc.layers {
            if let Some(pr) = pr.filter(|pr| *pr != have[usize::from(*l)]) {
                p.lines.push(format!(
                    "layers {name} {} priority: {} -> {pr}",
                    LAYER_NAMES[usize::from(*l)],
                    have[usize::from(*l)]
                ));
                p.ops.push(Op::Key(pk::Request::SetLayer {
                    slot: s,
                    layer: *l,
                    priority: pr,
                }));
            }
        }
    }
    if !sc.modes.is_empty() {
        let have = key_modes(link, s)?;
        for (k, m) in &sc.modes {
            if have[*k] != *m {
                p.lines.push(format!(
                    "key_modes {name} {}: {} -> {}",
                    KEY_IDS[*k],
                    have[*k].name(),
                    m.name()
                ));
                p.ops.push(Op::Key(pk::Request::SetKeyModes {
                    slot: s,
                    mode: *m,
                    target: Target::keys(&[*k]),
                }));
            }
        }
    }
    if sc.rt_mode.is_some() || !sc.keys.is_empty() {
        let mut have = profiles::read_keys(link, s)?;
        if let Some(m) = sc.rt_mode {
            let new = KeyParams::typing().with_mode(m);
            let differ = have.iter().filter(|k| k.mode() != m).count();
            if differ > 0 {
                p.lines.push(format!(
                    "keys {name} (all): rapid_trigger -> {} ({differ} keys differ)",
                    m.name()
                ));
                p.ops.push(Op::Prof(Request::SetKeyParams {
                    slot: s,
                    mask: field::RAPID_TRIGGER,
                    target: Target::all(),
                    params: new,
                }));
            }
            for k in &mut have {
                *k = k.with_mode(m);
            }
        }
        for (i, k) in &sc.keys {
            let same = KeyParams {
                tune: k.tune,
                ..have[*i]
            } == *k;
            if !same {
                p.lines.push(format!(
                    "keys {name} {}: {}",
                    KEY_IDS[*i],
                    changes(&have[*i], k)
                ));
                p.ops.push(Op::Prof(Request::SetKeyParams {
                    slot: s,
                    mask: field::ALL,
                    target: Target::keys(&[*i]),
                    params: *k,
                }));
            }
        }
    }
    if !sc.pairs.is_empty() {
        let have = profiles::read_pairs(link, s)?;
        let mut all = have.clone();
        for (i, pair) in &sc.pairs {
            all[*i] = *pair;
        }
        let active: Vec<SocdPair> = all
            .iter()
            .copied()
            .filter(|x| x.mode != SocdMode::Off)
            .collect();
        if !pairs_consistent(&active) {
            return Err(format!(
                "slot {name}: with the pairs the file does not mention, a key is in two active pairs"
            ));
        }
        for (i, pair) in &sc.pairs {
            if have[*i] != *pair {
                p.lines.push(format!(
                    "socd {name} {}: {} -> {}",
                    i,
                    profiles::pair_text(*i, have[*i]),
                    profiles::pair_text(*i, *pair)
                ));
                p.ops.push(Op::Prof(Request::SetSocd {
                    slot: s,
                    pair: *i as u8,
                    cfg: *pair,
                }));
            }
        }
    }
    if let Some(mut w) = sc.wasd {
        let have = profiles::read_extras(link, s)?;
        // a config without `socd` keeps the board's
        if w.4.is_none() {
            w.4 = have.4;
        }
        if have != w {
            p.lines.push(format!(
                "wasd {name}: {} -> {}",
                wasd_text(have),
                wasd_text(w)
            ));
            p.ops.push(Op::Prof(Request::SetExtras {
                slot: s,
                mode: w.0,
                wasd: w.1,
                tap_hold: w.2,
                map: w.3,
                stick: w.4,
            }));
        }
    }
    for (i, b) in &sc.binds {
        let have = profiles::read_bind(link, s, *i as u8)?;
        if have != *b && (have.enabled() || b.enabled()) {
            p.lines.push(format!(
                "binds {name}: {} -> {}",
                profiles::bind_text(*i, have),
                profiles::bind_text(*i, *b)
            ));
            p.ops.push(Op::Prof(Request::SetBind {
                slot: s,
                index: *i as u8,
                bind: *b,
            }));
        }
    }
    if sc.stroke_on.is_some() || sc.plover.is_some() || !sc.reach.is_empty() || !sc.crack.is_empty()
    {
        let have = stroke::read_cfg(link, s)?;
        let mut want = have;
        if let Some(on) = sc.stroke_on {
            want.enabled = on;
        }
        if let Some(m) = sc.plover {
            want.plover = m;
        }
        for (k, r) in &sc.reach {
            want.reach[*k] = *r;
        }
        for (i, l) in &sc.crack {
            want.crack[*i] = *l;
            if have.crack[*i] != *l {
                p.lines.push(format!(
                    "stroke {name} crack {}: {} -> {l}",
                    steno_common::crack::NAMES[*i],
                    have.crack[*i]
                ));
            }
        }
        if want.plover != have.plover {
            p.lines.push(format!(
                "stroke {name} plover: {} -> {}",
                have.plover.name(),
                want.plover.name()
            ));
        }
        if want.enabled != have.enabled {
            p.lines.push(format!(
                "stroke {name} enabled: {} -> {}",
                have.enabled, want.enabled
            ));
        }
        if want.enabled != have.enabled || want.plover != have.plover || want.crack != have.crack {
            p.ops.push(Op::Prof(Request::SetStroke {
                slot: s,
                cfg: want,
                reset: false,
            }));
        }
        let mut reach_changed = false;
        for (k, r) in &sc.reach {
            if have.reach[*k] != *r {
                p.lines.push(format!(
                    "stroke {name} reach {}: {} -> {r}",
                    KEY_IDS[*k], have.reach[*k]
                ));
                reach_changed = true;
            }
        }
        if reach_changed {
            p.ops.push(Op::Reach(s, want.reach));
        }
    }
    if p.ops.len() != start {
        p.slots.push(s);
    }
    Ok(())
}

fn plan_leds<L: ConfigLink>(link: &L, lc: &LedCfg, p: &mut Plan) -> Result<(), String> {
    let have = led_status(link)?.cfg;
    let mut want: LedConfig = have;
    let mut mask = 0u8;
    let mut colors = 0u8;
    let mut lines: Vec<String> = Vec::new();
    let mut note =
        |name: &str, a: String, b: String| lines.push(format!("leds {name}: {a} -> {b}"));
    if let Some(v) = lc.enabled.filter(|v| *v != have.enabled) {
        want.enabled = v;
        mask |= pl::field::ENABLED;
        note("enabled", have.enabled.to_string(), v.to_string());
    }
    if let Some(v) = lc.brightness.filter(|v| *v != have.brightness) {
        want.brightness = v;
        mask |= pl::field::BRIGHTNESS;
        note("brightness", have.brightness.to_string(), v.to_string());
    }
    if let Some(v) = lc.mode.filter(|v| *v != have.mode) {
        want.mode = v;
        mask |= pl::field::MODE;
        note("mode", have.mode.name().into(), v.name().into());
    }
    if let Some(v) = lc.idle_minutes.filter(|v| *v != have.idle_minutes) {
        want.idle_minutes = v;
        mask |= pl::field::IDLE;
        note("idle_minutes", have.idle_minutes.to_string(), v.to_string());
    }
    if let Some(v) = lc.sync.filter(|v| *v != have.sync) {
        want.sync = v;
        mask |= pl::field::SYNC;
        note("sync", have.sync.name().into(), v.name().into());
    }
    if let Some(v) = lc.cap_ma.filter(|v| *v != have.cap_ma) {
        want.cap_ma = v;
        mask |= pl::field::CAP;
        note("cap_ma", have.cap_ma.to_string(), v.to_string());
    }
    if let Some(v) = lc.steno_look.filter(|v| *v != have.steno_look) {
        want.steno_look = v;
        mask |= pl::field::STENO_LOOK;
        note("steno_look", have.steno_look.to_string(), v.to_string());
    }
    let mut curves = false;
    for (name, new, old) in [
        ("base_curve", lc.base_curve, &mut want.base_curve),
        ("effect_curve", lc.effect_curve, &mut want.effect_curve),
    ] {
        if let Some(v) = new.filter(|v| v != old) {
            note(name, leds::curve(*old), leds::curve(v));
            *old = v;
            curves = true;
        }
    }
    for (i, col) in &lc.colors {
        if *i < LED_SLOTS && have.colors[*i] != *col {
            want.colors[*i] = *col;
            colors |= 1 << i;
            mask |= pl::field::COLORS;
            note(
                &format!("colors {}", SLOT_NAMES[*i]),
                leds::hex(have.colors[*i]),
                leds::hex(*col),
            );
        }
    }
    p.lines.extend(lines);
    if mask != 0 || curves {
        p.ops.push(Op::Led(pl::Request::Set {
            mask,
            cfg: want,
            colors,
        }));
        p.leds = true;
    }
    Ok(())
}

fn plan_knobs<L: ConfigLink>(link: &L, cfg: &[KnobCfg], p: &mut Plan) -> Result<(), String> {
    for kc in cfg {
        let name = TUNE_NAMES[kc.index];
        let index = kc.index as u8;
        let have = knobs::get(link, index)?;
        let mut want = have;
        for &(i, v) in &kc.numbers {
            set_knob_number(&mut want, i, v);
            if knob_number(&want, i) != knob_number(&have, i) {
                p.lines.push(format!(
                    "knobs {name} {}: {} -> {v}",
                    KNOB_NUMBERS[i],
                    knob_number(&have, i)
                ));
            }
        }
        if let Some(v) = kc.stab.filter(|v| *v != have.stab) {
            want.stab = v;
            p.lines
                .push(format!("knobs {name} stab: {} -> {v}", have.stab));
        }
        if let Some(v) = kc.socd.filter(|v| *v != have.socd) {
            want.socd = v;
            p.lines
                .push(format!("knobs {name} socd: {:?} -> {v:?}", have.socd));
        }
        want.validate().map_err(|e| format!("knobs {name}: {e}"))?;
        if want != have {
            p.ops.push(Op::Knob(index, want));
            p.knobs = true;
        }
    }
    Ok(())
}

/// Checks `text`, reads what the board has, prints the differences, and (unless `dry_run`) writes them.
pub fn apply<L: ConfigLink>(
    link: &L,
    text: &str,
    dry_run: bool,
    save: bool,
) -> Result<String, String> {
    let cfg = parse_config(text)?;
    let mut p = Plan::default();
    for (slot, sc) in cfg.slots.iter().enumerate() {
        plan_slot(link, slot, sc, &mut p)?;
    }
    if let Some(lc) = &cfg.leds {
        plan_leds(link, lc, &mut p)?;
    }
    plan_knobs(link, &cfg.knobs, &mut p)?;
    let mut out = String::new();
    for n in &cfg.notes {
        let _ = writeln!(out, "note: {n}");
    }
    for l in &p.lines {
        let _ = writeln!(out, "{l}");
    }
    if !cfg.calibration.is_empty() {
        let have = statuses(link)?;
        let differ = cfg
            .calibration
            .iter()
            .filter(|(i, n)| {
                let b = &have[*i];
                // `(rest: .., ..)` or `NoSwitch(rest: .., bottom: ..)`
                let (fields, no_switch) = match &n.v {
                    V::Struct(fs) => (Some(fs), false),
                    V::Call(name, args) if name == "NoSwitch" => match args.first().map(|a| &a.v) {
                        Some(V::Struct(fs)) => (Some(fs), true),
                        _ => (None, true),
                    },
                    _ => (None, false),
                };
                let num = |f: &str| {
                    fields.and_then(|fs| {
                        fs.iter()
                            .find(|(x, _, _)| x == f)
                            .and_then(|(_, v, _)| match v.v {
                                V::Int(i) => Some(i),
                                _ => None,
                            })
                    })
                };
                let board_no_switch = b.flags2 & flag2::NO_SWITCH != 0;
                match (num("rest"), num("bottom")) {
                    (Some(r), Some(bt)) => {
                        !(i64::from(b.rest) == r
                            && i64::from(b.bottom) == bt
                            && no_switch == board_no_switch)
                    }
                    _ => b.flags & flag::CALIBRATED != 0 && b.flags & flag::DISABLED == 0,
                }
            })
            .count();
        if differ > 0 {
            let _ = writeln!(
                out,
                "calibration: {differ} keys differ from the board; not applied (only `calibrate` writes it)"
            );
        }
    }
    if p.ops.is_empty() {
        out.push_str("nothing to change on the board\n");
        return Ok(out);
    }
    if dry_run {
        let _ = writeln!(out, "dry run: {} changes, nothing written", p.ops.len());
        return Ok(out);
    }
    for op in &p.ops {
        match op {
            Op::Prof(r) => {
                profiles::ack(link, *r)?;
            }
            Op::Key(r) => {
                keymaps::ack(link, *r)?;
            }
            Op::Reach(slot, reach) => stroke::write_reach(link, *slot, reach)?,
            Op::Led(r) => {
                leds::call(link, *r)?;
            }
            Op::Knob(index, t) => knobs::set(link, *index, *t)?,
        }
    }
    let _ = writeln!(
        out,
        "{} changes written (RAM only{})",
        p.ops.len(),
        if save {
            ""
        } else {
            "; add --save to keep them"
        }
    );
    if save {
        for slot in &p.slots {
            profiles::ack(link, Request::SaveProfile { slot: *slot })?;
            let _ = writeln!(
                out,
                "slot {slot} ({}) saved to flash",
                SLOT_NAMES[usize::from(*slot)]
            );
        }
        if p.leds {
            leds::call(link, pl::Request::Save)?;
            out.push_str("leds saved to flash\n");
        }
        if p.knobs {
            knobs::expect_ok(link.knob(steno_common::protocol_knob::Request::Save)?)?;
            out.push_str("knobs saved to flash\n");
        }
    }
    Ok(out)
}

// ---- config edit

/// Where the edit file lives: `$XDG_RUNTIME_DIR` (private, in memory), else the cache folder.
fn scratch_dir() -> PathBuf {
    let var = |n: &str| {
        std::env::var_os(n)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    var("XDG_RUNTIME_DIR")
        .or_else(|| var("XDG_CACHE_HOME"))
        .or_else(|| var("HOME").map(|h| h.join(".cache")))
        .unwrap_or_else(std::env::temp_dir)
        .join("lykboard")
}

fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("create {}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("write {}: {e}", path.display()))
}

/// `config edit`: dump to a private file in `dir`, run `editor` on it (a shell command line, like `git config -e`),
/// check what comes back, and hand the diff to `ask`; apply when it says yes. The board is touched only then.
pub fn edit<L: ConfigLink>(
    link: &L,
    editor: &str,
    dir: &Path,
    save: bool,
    ask: &mut dyn FnMut(&str) -> bool,
) -> Result<String, String> {
    let original = dump(link)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let path = dir.join(format!("lykboard-config-{}.ron", std::process::id()));
    write_private(&path, &original)?;
    let gone = |p: &Path| {
        let _ = std::fs::remove_file(p);
    };
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(&path)
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(s) => {
            gone(&path);
            return Err(format!("the editor exited with {s}: nothing applied"));
        }
        Err(e) => {
            gone(&path);
            return Err(format!("cannot run the editor {editor:?}: {e}"));
        }
    }
    let edited =
        std::fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if edited == original {
        gone(&path);
        return Ok("unchanged: nothing to do\n".into());
    }
    let diff = match apply(link, &edited, true, false) {
        Ok(d) => d,
        Err(e) => {
            return Err(format!(
                "{e}\nnothing applied; your edited file is kept at {} (fix it, then `lykboard-calib config apply {}`)",
                path.display(),
                path.display()
            ));
        }
    };
    if diff.contains("nothing to change on the board") {
        gone(&path);
        return Ok(diff);
    }
    let diff = diff
        .lines()
        .filter(|l| !l.starts_with("dry run"))
        .collect::<Vec<_>>()
        .join("\n");
    if !ask(&diff) {
        gone(&path);
        return Ok("nothing applied\n".into());
    }
    let out = apply(link, &edited, false, save);
    gone(&path);
    out
}

pub fn run<L: ConfigLink>(link: &L, cmd: &Cmd) -> Result<String, String> {
    match cmd {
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
        } => {
            let text = std::fs::read_to_string(file).map_err(|e| format!("read {file}: {e}"))?;
            apply(link, &text, *dry_run, *save)
        }
        Cmd::Edit { save, yes } => {
            let var = |n: &str| std::env::var(n).ok().filter(|v| !v.trim().is_empty());
            let editor = var("VISUAL")
                .or_else(|| var("EDITOR"))
                .unwrap_or_else(|| "vi".into());
            edit(link, &editor, &scratch_dir(), *save, &mut |diff| {
                println!("{diff}");
                *yes || crate::confirm("Apply this to the board?")
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::os::unix::fs::PermissionsExt as _;
    use std::time::Duration;

    use steno_common::keymap::Keyboard;
    use steno_common::knob::{KnobSettings, tune};
    use steno_common::ledsvc::{LedService, Reply};
    use steno_common::profile::ProfileSet;
    use steno_common::protocol::{REPORT_LEN, Status};
    use steno_common::protocol_knob as knobp;
    use steno_common::service::{Handled, ProfileService};

    use super::*;

    /// The real device logic behind all three links (profile, keymap, LED), plus fixed key statuses.
    struct Fake {
        svc: RefCell<ProfileService>,
        kb: Keyboard,
        led: RefCell<LedService>,
        knobs: RefCell<KnobSettings>,
    }

    impl KnobLink for Fake {
        fn knob(&self, req: knobp::Request) -> Result<knobp::Response, String> {
            let got = knobp::Request::decode(&req.encode()).map_err(|e| format!("{e:?}"))?;
            let (answer, _) = knobp::handle(got, &mut self.knobs.borrow_mut(), |_| 0);
            knobp::Response::decode(&req, &answer.encode()).ok_or_else(|| "bad answer".into())
        }
    }

    impl Fake {
        fn new() -> Self {
            Self {
                svc: RefCell::new(ProfileService::from_set(ProfileSet::defaults(), 2)),
                kb: Keyboard::new(),
                led: RefCell::new(LedService::new(LedConfig::DEFAULT)),
                knobs: RefCell::new(KnobSettings::DEFAULT),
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
                    // key 6 has no switch fitted (a fixed calibration)
                    if first as usize + n == 6 {
                        *k = KeyStatus {
                            rest: 1888,
                            bottom: 503,
                            noise: 8,
                            flags: flag::CALIBRATED,
                            flags2: flag2::NO_SWITCH,
                            ..KeyStatus::default()
                        };
                    }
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

    impl KeyLink for Fake {
        fn call5(&self, req: pk::Request) -> Result<pk::Response, String> {
            let raw = req.encode();
            let r = match pk::Request::decode_checked(&raw) {
                Ok(req) => self.svc.borrow_mut().handle_keymap(&req, &self.kb, 0),
                Err((status, detail)) => pk::Response::Ack {
                    cmd: raw[0],
                    status,
                    detail,
                },
            };
            pk::Response::decode(raw[0], &r.encode()).ok_or_else(|| "bad response".into())
        }
    }

    impl Wire for Fake {
        fn exchange(
            &self,
            body: &[u8; REPORT_LEN],
            _t: Duration,
        ) -> Result<[u8; REPORT_LEN], String> {
            let cmd = body[0];
            let ack = |status, detail| {
                Response::Ack {
                    cmd,
                    status,
                    detail,
                }
                .encode()
            };
            let req = match pl::Request::decode(body) {
                Err((st, d)) => return Ok(ack(st, d)),
                Ok(req) => req,
            };
            let reply = self.led.borrow_mut().handle(req, 0);
            Ok(match reply {
                Reply::Status(s) => s.encode(cmd),
                Reply::Ack(st, d) => ack(st, d),
                Reply::Save(cfg) => {
                    self.led.borrow_mut().saved(cfg);
                    ack(Status::Ok, 0)
                }
            })
        }
    }

    /// A unique scratch folder under the cache, removed on drop.
    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let d = std::env::temp_dir()
                .join(format!("lykboard-config-test-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn knob_settings_round_trip_and_old_files_leave_them() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        assert!(
            text.contains(
                "\"volume\": (socd: DepthVelocity, velocity_gain: 100, velocity_decay_ms: 150,"
            ),
            "{text}"
        );
        let edited = text.replacen(
            "\"volume\": (socd: DepthVelocity, velocity_gain: 100,",
            "\"volume\": (socd: Depth, velocity_gain: 40,",
            1,
        );
        let out = apply(&f, &edited, false, true).unwrap();
        assert!(
            out.contains("knobs volume socd: DepthVelocity -> Depth"),
            "{out}"
        );
        assert!(out.contains("knobs saved to flash"), "{out}");
        let t = f.knobs.borrow().tunes[tune::VOLUME];
        assert_eq!((t.socd, t.velocity_gain), (Socd::Depth, 40));
        assert_eq!(dump(&f).unwrap(), edited);
        // a file from before the section, or naming only a field, keeps the rest
        let old = "(format_version: 1)";
        assert!(
            apply(&f, old, false, false)
                .unwrap()
                .contains("nothing to change")
        );
        let one = "(format_version: 1, knobs: { \"arrows\": (socd: Off) })";
        apply(&f, one, false, false).unwrap();
        let t = f.knobs.borrow().tunes[tune::ARROWS];
        assert_eq!((t.socd, t.rate), (Socd::Off, 120));
        let bad = "(format_version: 1, knobs: { \"arrows\": (rate: 300) })";
        assert!(apply(&f, bad, false, false).is_err());
    }

    #[test]
    fn dump_parses_and_applies_to_nothing() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        let cfg = parse_config(&text).unwrap();
        assert_eq!(cfg.slots[0].keys.len(), NUM_KEYS);
        assert_eq!(cfg.slots[0].base.len(), NUM_KEYS);
        assert_eq!(cfg.slots[3].pairs.len(), MAX_SOCD_PAIRS);
        assert_eq!(cfg.slots[1].binds.len(), MAX_BINDS);
        assert_eq!(cfg.slots[2].layers.len(), NUM_LAYERS - 1);
        assert!(cfg.leds.is_some() && cfg.calibration.len() == NUM_KEYS && cfg.notes.is_empty());
        assert!(
            text.contains(&format!(
                "{}: NoSwitch(rest: 1888, bottom: 503),",
                KEY_IDS[6]
            )),
            "a key with no switch is dumped as such"
        );
        let out = apply(&f, &text, false, false).unwrap();
        assert!(out.contains("nothing to change"), "{out}");
        assert_eq!(dump(&f).unwrap(), text, "dump, apply, dump is stable");
        // the file explains itself
        assert!(
            text.contains("Recommended: true") && text.contains("// tapping_term_ms: how long")
        );
    }

    /// The Plover HID mode is a field of every slot's `stroke` block: dumped, parsed, applied and read back.
    #[test]
    fn the_plover_mode_round_trips_through_the_config() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        assert_eq!(text.matches("plover: Off,").count(), 4, "one per slot");
        assert!(text.contains("Plover HID on USB interface 7"));
        let steno = text.find("\"steno\": (").unwrap();
        let at = text[steno..].find("plover: Off,").unwrap() + steno;
        for (word, mode) in [
            ("Mirror", PloverMode::Mirror),
            ("Machine", PloverMode::Machine),
        ] {
            let t = format!(
                "{}plover: {word},{}",
                &text[..at],
                &text[at + "plover: Off,".len()..]
            );
            assert_eq!(parse_config(&t).unwrap().slots[2].plover, Some(mode));
            let out = apply(&f, &t, false, false).unwrap();
            assert!(
                out.contains(&format!("stroke steno plover: off -> {}", mode.name())),
                "{out}"
            );
            assert_eq!(stroke::read_cfg(&f, 2).unwrap().plover, mode);
            assert_eq!(stroke::read_cfg(&f, 1).unwrap().plover, PloverMode::Off);
            assert!(dump(&f).unwrap().contains(&format!("plover: {word},")));
            assert!(
                apply(&f, &t, false, false)
                    .unwrap()
                    .contains("nothing to change")
            );
            // back to off
            let back = apply(&f, &text, false, false).unwrap();
            assert!(back.contains("plover:"), "{back}");
        }
        // a mode that does not exist is refused with the field named
        let bad = format!(
            "{}plover: Both,{}",
            &text[..at],
            &text[at + "plover: Off,".len()..]
        );
        let e = apply(&f, &bad, false, false).unwrap_err();
        assert!(
            e.contains("plover") && e.contains("Off, Mirror, Machine"),
            "{e}"
        );
    }

    /// Rapid trigger modes: the dump writes auto (off in steno), old `true` / `false` files read as on / off, a slot-wide
    /// `rapid_trigger: auto` converts a whole slot, and everything round trips.
    #[test]
    fn rapid_trigger_modes_round_trip_and_old_files_still_apply() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        assert_eq!(text.matches("rapid_trigger: auto,").count(), 3 * NUM_KEYS);
        assert_eq!(text.matches("rapid_trigger: off,").count(), NUM_KEYS);
        // the files the owner has today: true on every key
        let old = text.replace("rapid_trigger: auto,", "rapid_trigger: true,");
        let cfg = parse_config(&old).unwrap();
        assert!(
            cfg.slots[1]
                .keys
                .iter()
                .all(|(_, k)| k.mode() == RtMode::On)
        );
        let out = apply(&f, &old, false, false).unwrap();
        assert!(out.contains("rapid_trigger auto -> on"), "{out}");
        let now = dump(&f).unwrap();
        assert_eq!(now.matches("rapid_trigger: on,").count(), 3 * NUM_KEYS);
        assert!(
            apply(&f, &old, false, false)
                .unwrap()
                .contains("nothing to change")
        );
        // converting back: per-key auto
        apply(&f, &text, false, false).unwrap();
        assert_eq!(dump(&f).unwrap(), text);
        // a slot-wide line, per-key lines left alone: typing back to on, one key forced off, gaming left as it is
        let one = text.replacen("\"typing\": (", "\"typing\": (\n rapid_trigger: on,", 1);
        let cfg = parse_config(&one).unwrap();
        assert_eq!(cfg.slots[1].rt_mode, Some(RtMode::On));
        // slot-wide on, but the per-key lines (auto) of the same file win for the keys they list
        apply(&f, &one, false, false).unwrap();
        assert_eq!(dump(&f).unwrap(), text);
        // the slot-wide line alone, no per-key lines: sets every key of the slot
        let bare = "(format_version: 1, slots: { \"typing\": ( rapid_trigger: on ) })";
        let out = apply(&f, bare, false, false).unwrap();
        assert!(
            out.contains("keys typing (all): rapid_trigger -> on"),
            "{out}"
        );
        assert_eq!(
            dump(&f).unwrap().matches("rapid_trigger: on,").count(),
            NUM_KEYS
        );
        let bare = "(format_version: 1, slots: { \"typing\": ( rapid_trigger: auto ) })";
        apply(&f, bare, false, false).unwrap();
        assert_eq!(dump(&f).unwrap(), text);
        // junk is refused with the choices named
        let e = apply(
            &f,
            &text.replacen("rapid_trigger: auto,", "rapid_trigger: sometimes,", 1),
            false,
            false,
        )
        .unwrap_err();
        assert!(e.contains("auto, on, off"), "{e}");
    }

    /// A file from older firmware asks for more than the board keeps (brightness 255, a 250 mA cap): it still applies,
    /// with both clamped, and a second apply has nothing to change.
    #[test]
    fn led_values_over_the_limits_are_clamped_not_refused() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        let cap = format!("cap_ma: {},", steno_leds::power::MAX_TOTAL_MA);
        assert!(
            text.contains("brightness: 160,") && text.contains(&cap),
            "{text}"
        );
        let old = text
            .replace("brightness: 160,", "brightness: 255,")
            .replace(&cap, "cap_ma: 250,");
        let leds = parse_config(&old).unwrap().leds.unwrap();
        assert_eq!(leds.brightness, Some(LedConfig::MAX_BRIGHTNESS));
        assert_eq!(leds.cap_ma, Some(steno_leds::power::MAX_TOTAL_MA as u16));
        let out = apply(&f, &old, false, false).unwrap();
        assert!(out.contains("leds brightness: 160 -> 192"), "{out}");
        assert!(
            apply(&f, &old, false, false)
                .unwrap()
                .contains("nothing to change")
        );
    }

    /// Edit one thing in each section of the dump, apply, and read it back through a second dump.
    #[test]
    fn every_section_round_trips() {
        let f = Fake::new();
        let text = dump(&f).unwrap();
        let slot = |name: &str| text.find(&format!("\"{name}\": (")).unwrap();
        let typing = slot("typing");
        let edit_in_typing = |t: &str, from: &str, to: &str| {
            let at = t[typing..]
                .find(from)
                .unwrap_or_else(|| panic!("no {from:?}"))
                + typing;
            format!("{}{}{}", &t[..at], to, &t[at + from.len()..])
        };
        let mut t = text.clone();
        t = edit_in_typing(
            &t,
            "\n            tapping_term_ms: ",
            "\n            tapping_term_ms: 1",
        );
        t = edit_in_typing(&t, "permissive_hold: true", "permissive_hold: false");
        t = edit_in_typing(
            &t,
            "\n                R4C1: ",
            "\n                R4C1: MT(KC_ESC, KC_LCTL), // was ",
        );
        t = edit_in_typing(
            &t,
            "\"nav\": (\n                    priority: 1,",
            "\"nav\": (\n                    priority: 3,",
        );
        t = edit_in_typing(
            &t,
            "key_modes: {\n",
            "key_modes: {\n                R1C2: Raw,\n",
        );
        t = edit_in_typing(&t, "R1C3: (actuation: ", "R1C3: (actuation: 5");
        let bad = t.clone();
        assert!(
            apply(&f, &bad, false, false).is_err(),
            "actuation 5xxx is out of range"
        );
        t = edit_in_typing(&t, "R1C3: (actuation: 5", "R1C3: (actuation: ");
        t = edit_in_typing(&t, "rt_press: ", "rt_press: 7"); // first key of typing: 7xx
        t = edit_in_typing(
            &t,
            "socd: [\n",
            "socd: [\n                (a: R3C2, b: R3C4, mode: DepthWins, hysteresis: 50),\n                //",
        );
        t = edit_in_typing(&t, "wasd: (mode: Digital", "wasd: (mode: Analog");
        t = edit_in_typing(
            &t,
            "map: \"stick\", socd: \"auto\")",
            "map: \"racing\", socd: \"depth\")",
        );
        t = edit_in_typing(
            &t,
            "binds: [\n",
            "binds: [\n                Some((key: R3C3, depth: 500, usage: KC_A, mute: true, when: Held)),\n                //",
        );
        t = edit_in_typing(&t, "enabled: false,", "enabled: true,");
        t = edit_in_typing(&t, "reach: {\n", "reach: {\n                R1C1: 55,\n");
        t = t
            .replace("brightness: 160", "brightness: 99")
            .replace("mode: Reactive", "mode: Dark");
        t = t.replace("\"steno\": \"00ff46\"", "\"steno\": \"123456\"");
        let out = apply(&f, &t, false, false).unwrap();
        for want in [
            "timing typing tapping_term_ms:",
            "timing typing permissive_hold: true -> false",
            "remaps typing base R4C1: KC_ESC -> MT(KC_ESC, KC_LCTL)",
            "layers typing nav priority: 1 -> 3",
            "key_modes typing R1C2: normal -> raw",
            "keys typing R1C1:",
            "socd typing 0:",
            "wasd typing:",
            "binds typing:",
            "stroke typing enabled: false -> true",
            "stroke typing reach R1C1:",
            "leds brightness: 160 -> 99",
            "leds mode: reactive -> dark",
        ] {
            assert!(out.contains(want), "{want:?} missing from:\n{out}");
        }
        let back = dump(&f).unwrap();
        assert_ne!(back, text);
        let (a, b) = (parse_config(&t).unwrap(), parse_config(&back).unwrap());
        let ty = |c: &Config| c.slots[1].clone();
        let (a, b) = (ty(&a), ty(&b));
        assert!(a.mt.len() >= 3);
        let esc = steno_common::keytable::key_index("R4C1").unwrap();
        assert_eq!(b.base[esc].1, Action::ModTap(0x29, 0xE0));
        assert_eq!(b.pairs[0].1.mode, SocdMode::DepthWins);
        assert_eq!(b.wasd.unwrap().0, WasdMode::Analog);
        assert_eq!(b.wasd.unwrap().3, WasdMap::RACING);
        assert!(back.contains("map: \"racing\""), "the dump shows the map");
        assert_eq!(b.wasd.unwrap().4, Some(StickSocd::Depth));
        assert!(
            back.contains("socd: \"depth\""),
            "the dump shows the stick SOCD"
        );
        // a config from before stick SOCD keeps the board's (none in the plan); a bad one is refused
        let no_socd = t.replace(", socd: \"depth\"", "");
        assert_eq!(ty(&parse_config(&no_socd).unwrap()).wasd.unwrap().4, None);
        assert!(parse_config(&t.replace("socd: \"depth\"", "socd: \"sum\"")).is_err());
        // a config from before the map: the stick; a bad map is refused
        let old = t.replace(", map: \"racing\"", "");
        assert_eq!(
            ty(&parse_config(&old).unwrap()).wasd.unwrap().3,
            WasdMap::STICK
        );
        assert!(parse_config(&t.replace("map: \"racing\"", "map: \"W=LX+\"")).is_err());
        assert!(b.binds[0].1.enabled() && b.binds[0].1.mutes_key());
        assert_eq!(b.stroke_on, Some(true));
        assert!(back.contains("R1C2: Raw,") && back.contains("brightness: 99"));
        // a second apply of the same file changes nothing, and the dump is stable
        let again = apply(&f, &t, false, false).unwrap();
        assert!(again.contains("nothing to change"), "{again}");
        assert_eq!(dump(&f).unwrap(), back);
        // saving writes the changed slot and the LEDs
        let more = back.replace("brightness: 99", "brightness: 98");
        let out = apply(&f, &more, false, true).unwrap();
        assert!(out.contains("leds saved"), "{out}");
    }

    #[test]
    fn keymux_blocks_are_read_and_unknown_parts_are_reported() {
        let f = Fake::new();
        let t = "(format_version: 1, hot_config_reload: false, enabled_keyboards: [\"*\"], slots: { \"typing\": (\n\
                 tapping_term_ms: 150, game_mode: (remaps: {}),\n\
                 mt_config: ( permissive_hold: false, enable_roll_detection: true, roll_threshold_ms: 120, ema_alpha: 0.02, pause_learning_in_game_mode: true ),\n\
                 remaps: { R3C3: Key(KC_A), R3C4: MT(KC_S, KC_LALT), R3C5: SOCD(KC_W, [KC_S]) },\n\
        ) })";
        let cfg = parse_config(t).unwrap();
        assert_eq!(cfg.notes.len(), 5, "{:?}", cfg.notes);
        let out = apply(&f, t, false, false).unwrap();
        assert!(
            out.contains("note:") && out.contains("tapping_term_ms: 130 -> 150"),
            "{out}"
        );
        // keymux's own key names are not positions: refused, with the reason
        let e =
            parse_config("(format_version: 1, slots: { \"typing\": (remaps: { KC_A: KC_B }) })")
                .unwrap_err();
        assert!(e.contains("by position"), "{e}");
        // a whole keymux config at the top is not a slot
        let e = parse_config("(format_version: 1, remaps: {})").unwrap_err();
        assert!(e.contains("belongs inside a slot"), "{e}");
        for bad in [
            "(slots: {})",
            "(format_version: 2)",
            "(format_version: 1, bogus: 1)",
            "(format_version: 1, slots: { \"nope\": () })",
            "(format_version: 1, slots: { \"typing\": (), \"typing\": () })",
            "(format_version: 1, slots: { \"typing\": (remaps: { R1C1: CMD(\"x\") }) })",
            "(format_version: 1, slots: { \"typing\": (remaps: { R1C1: MM(KC_A, KC_B, []) }) })",
            "(format_version: 1, slots: { \"typing\": (layers: { \"base\": () }) })",
            "(format_version: 1, slots: { \"typing\": (layers: { \"sym\": () }) })",
            "(format_version: 1, slots: { \"typing\": (mt_config: (bogus: 1)) })",
            "(format_version: 1, slots: { \"typing\": (tapping_term_ms: 0) })",
        ] {
            assert!(parse_config(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn actions_round_trip_in_keymux_notation() {
        let f = Fake::new();
        let t = |a: &str| {
            let n = ronlite::parse(a).unwrap();
            kc::action_from(&n)
        };
        // every action the default keymaps use survives text and back
        for slot in 0..NUM_SLOTS as u8 {
            for l in 0..NUM_LAYERS as u8 {
                for a in keymaps::read_layer(&f, slot, l).unwrap() {
                    let text = kc::action_text(a);
                    assert_eq!(t(&text).unwrap(), a, "{text}");
                }
            }
        }
        for a in [
            Action::KeyMods(0x06, 0x01 | 0x20),
            Action::Consumer(0x1234),
            Action::Key(0x9A),
            Action::ModTap(0x2B, steno_common::keymap::layer_hold(3)),
            Action::TapDance(
                steno_common::keymap::Sub::OneShot(0xE1),
                steno_common::keymap::Sub::Mo(2),
            ),
            Action::OneShot(0xE1),
            Action::Socd(0x1A, 0x16),
            Action::Cmd(42),
            Action::Profile(2, 3),
            Action::Profile(1, 0),
            Action::GameMode,
            Action::Led(2),
            Action::Knob(steno_common::knob::by_name("volup").unwrap()),
            Action::Mo(3),
            Action::Tg(4),
            Action::To(0),
            Action::NoOp,
            Action::Transparent,
        ] {
            let text = kc::action_text(a);
            assert_eq!(t(&text).unwrap(), a, "{text}");
        }
        assert_eq!(t("Key(KC_A)").unwrap(), Action::Key(0x04));
        assert_eq!(
            t("MT(KC_TAB, TO(\"nav\"))").unwrap(),
            Action::ModTap(0x2B, steno_common::keymap::layer_hold(3))
        );
    }

    /// A shell script standing in for $EDITOR: `body` runs with the file as `$1`.
    fn fake_editor(dir: &Path, body: &str) -> String {
        let p = dir.join("editor.sh");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p.display().to_string()
    }

    #[test]
    fn edit_changed_unchanged_invalid_and_declined() {
        let f = Fake::new();
        let t = Tmp::new("edit");
        let scratch = t.0.join("run");
        let before = dump(&f).unwrap();
        let mut asked = Vec::new();

        // unchanged: the board is not asked about anything
        let ed = fake_editor(&t.0, "true");
        let out = edit(&f, &ed, &scratch, false, &mut |d| {
            asked.push(d.to_owned());
            true
        })
        .unwrap();
        assert!(out.contains("unchanged"), "{out}");
        assert_eq!(asked.len(), 0);
        assert_eq!(dump(&f).unwrap(), before);

        // changed, then declined: device untouched, temp file gone
        let ed = fake_editor(
            &t.0,
            "sed -i 's/tapping_term_ms: 130,/tapping_term_ms: 140,/' \"$1\"",
        );
        let out = edit(&f, &ed, &scratch, false, &mut |d| {
            asked.push(d.to_owned());
            false
        })
        .unwrap();
        assert!(out.contains("nothing applied"), "{out}");
        assert!(
            asked[0].contains("tapping_term_ms: 130 -> 140"),
            "{asked:?}"
        );
        assert_eq!(dump(&f).unwrap(), before);
        assert_eq!(
            std::fs::read_dir(&scratch).unwrap().count(),
            0,
            "temp file removed"
        );

        // invalid: refused, device untouched, the edited file is kept for fixing
        let ed = fake_editor(
            &t.0,
            "sed -i 's/tapping_term_ms: 130,/tapping_term_ms: banana,/' \"$1\"",
        );
        let e = edit(&f, &ed, &scratch, false, &mut |_| panic!("must not ask")).unwrap_err();
        assert!(e.contains("line ") && e.contains("kept at"), "{e}");
        assert_eq!(dump(&f).unwrap(), before);
        for e in std::fs::read_dir(&scratch).unwrap().flatten() {
            assert_eq!(
                e.metadata().unwrap().permissions().mode() & 0o077,
                0,
                "private file"
            );
            std::fs::remove_file(e.path()).unwrap();
        }

        // the editor fails: nothing happens
        let ed = fake_editor(&t.0, "exit 3");
        assert!(edit(&f, &ed, &scratch, false, &mut |_| panic!()).is_err());
        assert_eq!(dump(&f).unwrap(), before);

        // an edit that changes nothing on the board (a comment): no question
        let ed = fake_editor(&t.0, "echo '// hello' >> \"$1\"");
        let out = edit(&f, &ed, &scratch, false, &mut |_| panic!("must not ask")).unwrap();
        assert!(out.contains("nothing to change"), "{out}");

        // changed and accepted
        let ed = fake_editor(
            &t.0,
            "sed -i 's/tapping_term_ms: 130,/tapping_term_ms: 140,/' \"$1\"",
        );
        let out = edit(&f, &ed, &scratch, false, &mut |_| true).unwrap();
        assert!(out.contains("changes written"), "{out}");
        assert!(dump(&f).unwrap().contains("tapping_term_ms: 140,"));
        assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    }

    #[test]
    fn dump_to_a_file_and_apply_it_back() {
        let f = Fake::new();
        let t = Tmp::new("file");
        let file = t.0.join("c.ron");
        let out = run(
            &f,
            &Cmd::Dump {
                file: Some(file.display().to_string()),
            },
        )
        .unwrap();
        assert!(out.starts_with("wrote "));
        let out = run(
            &f,
            &Cmd::Apply {
                file: file.display().to_string(),
                dry_run: false,
                save: false,
            },
        )
        .unwrap();
        assert!(out.contains("nothing to change"), "{out}");
        assert!(
            run(&f, &Cmd::Dump { file: None })
                .unwrap()
                .starts_with("// ====")
        );
    }

    #[test]
    fn parses_args() {
        let a = |s: &str| s.split_whitespace().map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(parse(&a("dump")).unwrap(), Cmd::Dump { file: None });
        assert_eq!(
            parse(&a("dump x.ron")).unwrap(),
            Cmd::Dump {
                file: Some("x.ron".into())
            }
        );
        assert_eq!(
            parse(&a("apply f.ron --dry-run --save")).unwrap(),
            Cmd::Apply {
                file: "f.ron".into(),
                dry_run: true,
                save: true
            }
        );
        assert_eq!(
            parse(&a("edit --yes --save")).unwrap(),
            Cmd::Edit {
                save: true,
                yes: true
            }
        );
        for bad in [
            "apply",
            "dump a b",
            "apply f --bogus",
            "edit --dry-run",
            "pull",
            "pull --dir x",
            "edit x",
        ] {
            assert!(parse(&a(bad)).is_err(), "{bad}");
        }
    }
}
