//! `lykboard-calib keymap | layer | modtap | mode | taps | heartbeat`: the run-time keymap editor (protocol 5), over
//! any `KeyLink` (the real board, or the device logic itself in the tests). Text, or one JSON object with `--json`.
//!
//! Edits are RAM only until `lykboard-calib profile save <slot>`, which stores the slot's keymap with its profile.
//!
//! Action syntax (`keymap set`, and how `keymap get` prints them):
//!
//! | text | action |
//! |---|---|
//! | `a`, `f13`, `enter`, `lshift`, `0x2c` | a key (keyboard usage) |
//! | `ctrl+shift+t` | a key with modifiers (`ctrl shift alt super`, `r`-prefixed for the right ones) |
//! | `trans`, `none` | fall through to the layer below; nothing |
//! | `mo:3`, `tg:3`, `to:0` | layer on while held; toggle; switch to (others off) |
//! | `mt:f/lshift` | mod-tap: tap key / hold key |
//! | `dt:b/c`, `dt:esc/mo:3` | tap-dance: tap (or hold) / double tap; parts are a key, `mo:` `tg:` `to:` or `osm:` |
//! | `osm:lshift` | one-shot modifier |
//! | `cmd:42` | send command id 42 to the host |
//! | `profile:2`, `profile:1/4` | on-board profile toggle (and the layer it turns on) |
//! | `socd:a/d` | of the two, the key pressed last is the only one down |
//! | `game` | game mode on or off |
//! | `knob:volup`, `knob:scrollup`, `knob:left`, ... (`knob::KNOBS`) | analog knob: a step, faster the deeper |
//! | `consumer:0xe2`, `mouse:left`, `mouse:btn1`, `fn`, `mouselayer`, `boot`, `wasd` | board keys |

use std::fmt::Write as _;

use steno_common::extras::{WasdMap, WasdMode, show_name};
use steno_common::hid::key as hk;
use steno_common::keymap::{Action, Sub, legend};
use steno_common::keymaps::{
    KeyMode, LAYER_NAMES, MtSettings, NUM_LAYERS, mouse_code, mouse_from_code,
};
use steno_common::keytable::{KEY_IDS, NUM_KEYS};
use steno_common::profile::{NUM_SLOTS, SLOT_NAMES};
use steno_common::protocol::{Status, Target};
use steno_common::protocol_keymap::{
    ACTIONS_PER_REPORT, HostWasdOp, Request, Response, SwitchState, TAP_STATS_PER_REPORT,
};
use steno_common::stick::StickSocd;

/// A slot's analog WASD as the heartbeat shows it: mode, map and stick SOCD (`None`: a firmware from before it, or
/// keymux's WASD, which leaves the slot's own stick SOCD in force).
pub type WasdNow = (WasdMode, WasdMap, Option<StickSocd>);

/// A connection that answers one protocol 5 request with one response.
pub trait KeyLink {
    fn call5(&self, req: Request) -> Result<Response, String>;

    /// Analog WASD in `slot` (protocol 4 `GetExtras`: mode, map and stick SOCD), when this link can read it:
    /// `heartbeat` shows it.
    fn wasd(&self, _slot: u8) -> Option<WasdNow> {
        None
    }
}

pub const USAGE: &str = "\
keymap commands (protocol 5; edits are RAM only until `profile save <slot>`, which stores the keymap too):
  keymap get <slot> [--layer <0-5|name>]   every key's action, per layer
  keymap set <slot> <layer> <key> <action> one key on one layer
  keymap reset <slot>                       the slot's keymap back to the defaults
  layer get <slot>                          layer priorities and which layers are on now
  layer set <slot> <layer 1-5> <priority>   higher priority sits above (base is 0; Fn 2, others 1 by default)
  modtap get <slot>                         mod-tap, tap-dance and one-shot settings
  modtap set <slot> [--term MS] [--roll-window MS] [--chord-window MS] [--double-tap-window MS] [--margin MS]
                    [--dance-window MS] [--oneshot-timeout MS] [--multimod-threshold N] [--tap-scans N]
                    [--permissive on|off] [--roll on|off] [--chord on|off] [--multimod on|off]
                    [--adaptive on|off] [--predictive on|off] [--double-tap-hold on|off] [--unwrap on|off]
                    [--hold-taps on|off] [--learn on|off]
  mode get <slot>                           per-key mode (normal, stream, raw)
  mode set <slot> <normal|stream|raw> --keys all|R3C4,R3C5,...
  taps                                      tap statistics of every key (average tap, samples, thresholds)
  heartbeat                                 host heartbeat; prints the active slot, the gaming profile's analog WASD (it
                                            runs only while gaming is active; elsewhere W A S D type), override and raw-key
                                            state
actions: a | ctrl+shift+t | trans | none | mo:N | tg:N | to:N | mt:tap/hold | lt:tap/layer | dt:tap/double | osm:mod | cmd:N |
         profile:N[/layer] | socd:key/opposing | game | led:toggle|up|down|mode|depth | knob:volup|voldown|briup|bridown|scrollup|scrolldown|scrollleft|scrollright|up|down|left|right|ledup|leddown | consumer:0xNN | mouse:left|right|up|down|wheelup|wheeldown|panleft|panright|btn1-5 | fn |
         mouselayer | boot | wasd
layers: 0-5 or base, fn, mouse, nav, nohrm, cmd";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Get {
        slot: u8,
        layer: Option<u8>,
    },
    Set {
        slot: u8,
        layer: u8,
        key: usize,
        action: Action,
    },
    Reset {
        slot: u8,
    },
    LayerGet {
        slot: u8,
    },
    LayerSet {
        slot: u8,
        layer: u8,
        priority: u8,
    },
    ModTapGet {
        slot: u8,
    },
    ModTapSet {
        slot: u8,
        opts: Vec<(String, String)>,
    },
    ModeGet {
        slot: u8,
    },
    ModeSet {
        slot: u8,
        mode: KeyMode,
        keys: Vec<usize>,
    },
    Taps,
    Heartbeat,
}

fn parse_slot(s: &str) -> Result<u8, String> {
    if let Some(i) = SLOT_NAMES.iter().position(|n| *n == s) {
        return Ok(i as u8);
    }
    s.parse::<usize>()
        .ok()
        .filter(|&i| i < NUM_SLOTS)
        .map(|i| i as u8)
        .ok_or_else(|| {
            format!(
                "bad slot {s:?} (0-{} or {})",
                NUM_SLOTS - 1,
                SLOT_NAMES.join(", ")
            )
        })
}

fn parse_layer(s: &str) -> Result<u8, String> {
    if let Some(i) = LAYER_NAMES.iter().position(|n| *n == s) {
        return Ok(i as u8);
    }
    s.parse::<usize>()
        .ok()
        .filter(|&i| i < NUM_LAYERS)
        .map(|i| i as u8)
        .ok_or_else(|| {
            format!(
                "bad layer {s:?} (0-{} or {})",
                NUM_LAYERS - 1,
                LAYER_NAMES.join(", ")
            )
        })
}

fn parse_key(s: &str) -> Result<usize, String> {
    if let Some(i) = KEY_IDS.iter().position(|k| k.eq_ignore_ascii_case(s)) {
        return Ok(i);
    }
    s.parse::<usize>()
        .ok()
        .filter(|&i| i < NUM_KEYS)
        .ok_or_else(|| format!("bad key {s:?} (an id such as R3C4, or 0-{})", NUM_KEYS - 1))
}

fn parse_keys(s: &str) -> Result<Vec<usize>, String> {
    if s == "all" {
        return Ok((0..NUM_KEYS).collect());
    }
    s.split(',').map(parse_key).collect()
}

/// Names a usage is printed with and parsed from (lower case).
fn usage_name(u: u8) -> String {
    let named = match u {
        hk::LCTRL => "lctrl",
        hk::LSHIFT => "lshift",
        hk::LALT => "lalt",
        hk::LGUI => "lsuper",
        hk::RCTRL => "rctrl",
        hk::RSHIFT => "rshift",
        hk::RALT => "ralt",
        hk::RGUI => "rsuper",
        hk::LEFT => "left",
        hk::RIGHT => "right",
        hk::UP => "up",
        hk::DOWN => "down",
        _ => "",
    };
    if !named.is_empty() {
        return named.into();
    }
    match legend(Action::Key(u)) {
        "?" => format!("0x{u:02x}"),
        l => l.to_ascii_lowercase(),
    }
}

fn parse_usage(s: &str) -> Result<u8, String> {
    let l = s.to_ascii_lowercase();
    if let Some(h) = l.strip_prefix("0x") {
        return u8::from_str_radix(h, 16).map_err(|_| format!("bad usage {s:?}"));
    }
    let alias = match l.as_str() {
        "ctrl" => Some(hk::LCTRL),
        "shift" => Some(hk::LSHIFT),
        "alt" => Some(hk::LALT),
        "super" | "gui" => Some(hk::LGUI),
        "space" => Some(hk::SPACE),
        "backspace" => Some(hk::BACKSPACE),
        "delete" => Some(hk::DELETE),
        _ => None,
    };
    if let Some(u) = alias {
        return Ok(u);
    }
    (0..=255u8).find(|&u| usage_name(u) == l).ok_or_else(|| {
        format!("unknown key {s:?} (a-z, 0-9, f1-f24, enter, esc, tab, lshift, left, 0x2c, ...)")
    })
}

fn mod_bit(s: &str) -> Option<u8> {
    Some(match s {
        "ctrl" | "lctrl" => 0x01,
        "shift" | "lshift" => 0x02,
        "alt" | "lalt" => 0x04,
        "super" | "lsuper" | "gui" => 0x08,
        "rctrl" => 0x10,
        "rshift" => 0x20,
        "ralt" => 0x40,
        "rsuper" | "rgui" => 0x80,
        _ => return None,
    })
}

fn parse_sub(s: &str) -> Result<Sub, String> {
    let n = |v: &str| v.parse::<u8>().map_err(|_| format!("bad number {v:?}"));
    Ok(match s.split_once(':') {
        Some(("mo", v)) => Sub::Mo(n(v)?),
        Some(("tg", v)) => Sub::Tg(n(v)?),
        Some(("to", v)) => Sub::To(n(v)?),
        Some(("osm", v)) => Sub::OneShot(parse_usage(v)?),
        _ => Sub::Key(parse_usage(s)?),
    })
}

fn sub_text(s: Sub) -> String {
    match s {
        Sub::Key(u) => usage_name(u),
        Sub::KeyMods(u, m) => mods_text(u, m),
        Sub::Mo(l) => format!("mo:{l}"),
        Sub::Tg(l) => format!("tg:{l}"),
        Sub::To(l) => format!("to:{l}"),
        Sub::OneShot(u) => format!("osm:{}", usage_name(u)),
    }
}

fn mods_text(u: u8, m: u8) -> String {
    let names = [
        "ctrl", "shift", "alt", "super", "rctrl", "rshift", "ralt", "rsuper",
    ];
    let mut s = String::new();
    for (b, n) in names.iter().enumerate() {
        if m & (1 << b) != 0 {
            s.push_str(n);
            s.push('+');
        }
    }
    s + &usage_name(u)
}

/// An action from its text (module comment).
pub fn parse_action(s: &str) -> Result<Action, String> {
    let l = s.to_ascii_lowercase();
    let n8 = |v: &str| v.parse::<u8>().map_err(|_| format!("bad number {v:?}"));
    let a = match l.split_once(':') {
        Some(("mo", v)) => Action::Mo(n8(v)?),
        Some(("tg", v)) => Action::Tg(n8(v)?),
        Some(("to", v)) => Action::To(n8(v)?),
        Some(("osm", v)) => Action::OneShot(parse_usage(v)?),
        Some(("cmd", v)) => Action::Cmd(v.parse().map_err(|_| format!("bad command id {v:?}"))?),
        Some(("profile", v)) => {
            let (s, l) = v.split_once('/').unwrap_or((v, "0"));
            Action::Profile(parse_slot(s)?, parse_layer(l)?)
        }
        Some(("socd", v)) => {
            let (k, o) = v
                .split_once('/')
                .ok_or("socd needs key/opposing, e.g. socd:a/d")?;
            Action::Socd(parse_usage(k)?, parse_usage(o)?)
        }
        Some(("knob", v)) => Action::Knob(
            steno_common::knob::by_name(v).ok_or("unknown knob (volup, scrollup, left, ...)")?,
        ),
        Some(("consumer", v)) => Action::Consumer(
            u16::from_str_radix(v.trim_start_matches("0x"), 16)
                .map_err(|_| format!("bad consumer usage {v:?}"))?,
        ),
        Some(("mouse", v)) => {
            let code = match v {
                "left" => 0,
                "right" => 1,
                "up" => 2,
                "down" => 3,
                "wheelup" => 4,
                "wheeldown" => 5,
                "panleft" => 6,
                "panright" => 7,
                b if b.starts_with("btn") => 0x10 + n8(&b[3..])?,
                _ => 0xFF,
            };
            Action::Mouse(mouse_from_code(code).ok_or_else(|| format!("bad mouse action {v:?}"))?)
        }
        Some(("mt", v)) => {
            let (t, h) = v
                .split_once('/')
                .ok_or("mt needs tap/hold, e.g. mt:f/lshift")?;
            Action::ModTap(parse_usage(t)?, parse_usage(h)?)
        }
        Some(("lt", v)) => {
            let (t, l) = v
                .split_once('/')
                .ok_or("lt needs tap/layer, e.g. lt:tab/mouse")?;
            Action::ModTap(
                parse_usage(t)?,
                steno_common::keymap::layer_hold(parse_layer(l)?),
            )
        }
        Some(("led", v)) => Action::Led(
            steno_common::keymap::led::NAMES
                .iter()
                .position(|n| *n == v)
                .ok_or("led: toggle, up, down, mode or depth")? as u8,
        ),
        Some(("dt", v)) => {
            let (a, b) = v
                .split_once('/')
                .ok_or("dt needs tap/double, e.g. dt:b/c")?;
            Action::TapDance(parse_sub(a)?, parse_sub(b)?)
        }
        Some((other, _)) => return Err(format!("unknown action kind {other:?}")),
        None => match l.as_str() {
            "trans" | "transparent" => Action::Transparent,
            "none" | "noop" => Action::NoOp,
            "fn" => Action::Fn,
            "mouselayer" => Action::MouseLayer,
            "boot" | "bootloader" => Action::Bootloader,
            "wasd" => Action::ToggleWasd,
            "game" => Action::GameMode,
            _ if l.contains('+') => {
                let mut parts: Vec<&str> = l.split('+').collect();
                let key = parts.pop().unwrap_or_default();
                let mut m = 0;
                for p in parts {
                    m |= mod_bit(p).ok_or_else(|| format!("unknown modifier {p:?}"))?;
                }
                Action::KeyMods(parse_usage(key)?, m)
            }
            _ => Action::Key(parse_usage(&l)?),
        },
    };
    a.validate().map_err(str::to_owned)?;
    Ok(a)
}

/// An action as text (round-trips through `parse_action`).
pub fn action_text(a: Action) -> String {
    match a {
        Action::Key(u) => usage_name(u),
        Action::KeyMods(u, m) => mods_text(u, m),
        Action::Consumer(u) => format!("consumer:0x{u:02x}"),
        Action::Knob(u) => format!("knob:{}", steno_common::knob::name(u).unwrap_or("?")),
        Action::Fn => "fn".into(),
        Action::MouseLayer => "mouselayer".into(),
        Action::Bootloader => "boot".into(),
        Action::ToggleWasd => "wasd".into(),
        Action::Mouse(m) => {
            let c = mouse_code(m);
            let names = [
                "left",
                "right",
                "up",
                "down",
                "wheelup",
                "wheeldown",
                "panleft",
                "panright",
            ];
            if c >= 0x10 {
                format!("mouse:btn{}", c - 0x10)
            } else {
                format!("mouse:{}", names[c as usize])
            }
        }
        Action::Transparent => "trans".into(),
        Action::NoOp => "none".into(),
        Action::Mo(l) => format!("mo:{l}"),
        Action::Tg(l) => format!("tg:{l}"),
        Action::To(l) => format!("to:{l}"),
        Action::ModTap(t, h) => steno_common::keymap::held_layer(h).map_or_else(
            || format!("mt:{}/{}", usage_name(t), usage_name(h)),
            |l| format!("lt:{}/{l}", usage_name(t)),
        ),
        Action::TapDance(a, b) => format!("dt:{}/{}", sub_text(a), sub_text(b)),
        Action::OneShot(u) => format!("osm:{}", usage_name(u)),
        Action::Cmd(id) => format!("cmd:{id}"),
        Action::Profile(s, 0) => format!("profile:{s}"),
        Action::Profile(s, l) => format!("profile:{s}/{l}"),
        Action::Socd(u, o) => format!("socd:{}/{}", usage_name(u), usage_name(o)),
        Action::GameMode => "game".into(),
        Action::Led(c) => format!(
            "led:{}",
            steno_common::keymap::led::NAMES
                .get(usize::from(c))
                .copied()
                .unwrap_or("?")
        ),
    }
}

fn need<'a>(a: &'a [String], i: usize, what: &str) -> Result<&'a str, String> {
    a.get(i)
        .map(String::as_str)
        .ok_or_else(|| format!("missing {what}"))
}

/// Positional words and `--flag value` pairs (`--json` is taken by the caller).
fn split(args: &[String]) -> (Vec<String>, Vec<(String, String)>) {
    let mut pos = Vec::new();
    let mut opts = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--json" {
            continue;
        }
        if let Some(f) = a.strip_prefix("--") {
            opts.push((f.to_owned(), it.next().cloned().unwrap_or_default()));
        } else {
            pos.push(a.clone());
        }
    }
    (pos, opts)
}

pub fn parse(group: &str, args: &[String]) -> Result<Cmd, String> {
    let (p, opts) = split(args);
    let sub = p.first().map(String::as_str).unwrap_or_default();
    let opt = |name: &str| {
        opts.iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    };
    Ok(match (group, sub) {
        ("keymap", "get") => Cmd::Get {
            slot: parse_slot(need(&p, 1, "slot")?)?,
            layer: opt("layer").map(parse_layer).transpose()?,
        },
        ("keymap", "set") => Cmd::Set {
            slot: parse_slot(need(&p, 1, "slot")?)?,
            layer: parse_layer(need(&p, 2, "layer")?)?,
            key: parse_key(need(&p, 3, "key")?)?,
            action: parse_action(need(&p, 4, "action")?)?,
        },
        ("keymap", "reset") => Cmd::Reset {
            slot: parse_slot(need(&p, 1, "slot")?)?,
        },
        ("layer", "get") => Cmd::LayerGet {
            slot: parse_slot(need(&p, 1, "slot")?)?,
        },
        ("layer", "set") => {
            let layer = parse_layer(need(&p, 2, "layer")?)?;
            if layer == 0 {
                return Err("the base layer's priority is always 0".into());
            }
            Cmd::LayerSet {
                slot: parse_slot(need(&p, 1, "slot")?)?,
                layer,
                priority: need(&p, 3, "priority")?
                    .parse()
                    .map_err(|_| "priority is 0-255".to_owned())?,
            }
        }
        ("modtap", "get") => Cmd::ModTapGet {
            slot: parse_slot(need(&p, 1, "slot")?)?,
        },
        ("modtap", "set") => {
            if opts.is_empty() {
                return Err("modtap set: nothing to change".into());
            }
            // Checked here so a typo fails before anything is sent.
            apply_opts(MtSettings::DEFAULT, &opts)?;
            Cmd::ModTapSet {
                slot: parse_slot(need(&p, 1, "slot")?)?,
                opts,
            }
        }
        ("mode", "get") => Cmd::ModeGet {
            slot: parse_slot(need(&p, 1, "slot")?)?,
        },
        ("mode", "set") => Cmd::ModeSet {
            slot: parse_slot(need(&p, 1, "slot")?)?,
            mode: match need(&p, 2, "mode")? {
                "normal" => KeyMode::Normal,
                "stream" => KeyMode::Stream,
                "raw" => KeyMode::Raw,
                m => return Err(format!("bad mode {m:?} (normal, stream, raw)")),
            },
            keys: parse_keys(opt("keys").ok_or("mode set needs --keys")?)?,
        },
        ("taps", _) => Cmd::Taps,
        ("heartbeat", _) => Cmd::Heartbeat,
        _ => return Err(format!("unknown command: {group} {sub}")),
    })
}

pub fn apply_opts(mut s: MtSettings, opts: &[(String, String)]) -> Result<MtSettings, String> {
    for (k, v) in opts {
        let ms = || {
            v.parse::<u16>()
                .map_err(|_| format!("--{k} needs milliseconds"))
        };
        let on = || match v.as_str() {
            "on" | "true" | "1" => Ok(true),
            "off" | "false" | "0" => Ok(false),
            _ => Err(format!("--{k} needs on or off")),
        };
        let m = &mut s.mt;
        match k.as_str() {
            "term" => m.tapping_term_ms = ms()?,
            "roll-window" => m.roll_detection_window_ms = ms()?,
            "chord-window" => m.chord_detection_window_ms = ms()?,
            "double-tap-window" => m.double_tap_window_ms = ms()?,
            "margin" => m.adaptive_target_margin_ms = ms()?,
            "dance-window" => s.dance_window_ms = ms()?,
            "oneshot-timeout" => s.oneshot_timeout_ms = ms()?,
            "multimod-threshold" => {
                m.multi_mod_threshold = v
                    .parse()
                    .map_err(|_| "--multimod-threshold needs a number".to_owned())?;
            }
            "tap-scans" => {
                s.tap_scans = v
                    .parse()
                    .map_err(|_| "--tap-scans needs 1-255".to_owned())?;
            }
            "permissive" => m.permissive_hold = on()?,
            "roll" => m.same_hand_roll_detection = on()?,
            "chord" => m.opposite_hand_chord_detection = on()?,
            "multimod" => m.multi_mod_detection = on()?,
            "adaptive" => m.adaptive_timing = on()?,
            "predictive" => m.predictive_scoring = on()?,
            "double-tap-hold" => m.double_tap_then_hold = on()?,
            "unwrap" => m.cross_hand_unwrap = on()?,
            "hold-taps" => m.hold_do_nothing_emits_tap = on()?,
            "learn" => s.learn = on()?,
            _ => return Err(format!("modtap set: unknown option --{k}")),
        }
    }
    s.validate().map_err(str::to_owned)?;
    Ok(s)
}

pub fn ack(link: &dyn KeyLink, req: Request) -> Result<u16, String> {
    match link.call5(req)? {
        Response::Ack {
            status: Status::Ok,
            detail,
            ..
        } => Ok(detail),
        Response::Ack {
            status: Status::UnknownCommand,
            ..
        } => Err("board refused: unknown command (firmware older than protocol 5?)".into()),
        Response::Ack { status, detail, .. } => {
            Err(format!("board refused: {status:?} (detail {detail})"))
        }
        other => Err(format!("unexpected answer {other:?}")),
    }
}

pub fn read_layer(link: &dyn KeyLink, slot: u8, layer: u8) -> Result<Vec<Action>, String> {
    let mut out = Vec::with_capacity(NUM_KEYS);
    while out.len() < NUM_KEYS {
        let first = out.len() as u8;
        match link.call5(Request::GetKeymap { slot, layer, first })? {
            Response::Keymap { count, actions, .. } if count > 0 => {
                out.extend_from_slice(&actions[..count as usize]);
            }
            other => return Err(format!("unexpected answer {other:?}")),
        }
    }
    Ok(out)
}

fn switch_state(link: &dyn KeyLink) -> Result<SwitchState, String> {
    match link.call5(Request::HostHeartbeat)? {
        Response::Switch(s) => Ok(s),
        other => Err(format!(
            "unexpected answer {other:?} (firmware older than protocol 5?)"
        )),
    }
}

fn mt_json(s: &MtSettings) -> String {
    let m = &s.mt;
    format!(
        "{{\"term\":{},\"roll_window\":{},\"chord_window\":{},\"double_tap_window\":{},\"margin\":{},\
         \"dance_window\":{},\"oneshot_timeout\":{},\"multimod_threshold\":{},\"tap_scans\":{},\"permissive\":{},\
         \"roll\":{},\"chord\":{},\"multimod\":{},\"adaptive\":{},\"predictive\":{},\"double_tap_hold\":{},\
         \"unwrap\":{},\"hold_taps\":{},\"learn\":{}}}",
        m.tapping_term_ms,
        m.roll_detection_window_ms,
        m.chord_detection_window_ms,
        m.double_tap_window_ms,
        m.adaptive_target_margin_ms,
        s.dance_window_ms,
        s.oneshot_timeout_ms,
        m.multi_mod_threshold,
        s.tap_scans,
        m.permissive_hold,
        m.same_hand_roll_detection,
        m.opposite_hand_chord_detection,
        m.multi_mod_detection,
        m.adaptive_timing,
        m.predictive_scoring,
        m.double_tap_then_hold,
        m.cross_hand_unwrap,
        m.hold_do_nothing_emits_tap,
        s.learn
    )
}

pub fn read_mt(link: &dyn KeyLink, slot: u8) -> Result<MtSettings, String> {
    match link.call5(Request::GetModTap { slot })? {
        Response::ModTap { settings, .. } => Ok(settings),
        other => Err(format!("unexpected answer {other:?}")),
    }
}

pub fn run(link: &dyn KeyLink, cmd: &Cmd, json: bool) -> Result<String, String> {
    let mut o = String::new();
    match *cmd {
        Cmd::Get { slot, layer } => {
            let layers: Vec<u8> =
                layer.map_or_else(|| (0..NUM_LAYERS as u8).collect(), |l| vec![l]);
            let mut js = Vec::new();
            for l in layers {
                let acts = read_layer(link, slot, l)?;
                if json {
                    let keys: Vec<String> = acts
                        .iter()
                        .enumerate()
                        .map(|(i, a)| {
                            format!(
                                "{{\"key\":\"{}\",\"action\":\"{}\"}}",
                                KEY_IDS[i],
                                action_text(*a)
                            )
                        })
                        .collect();
                    js.push(format!("{{\"layer\":{l},\"keys\":[{}]}}", keys.join(",")));
                } else {
                    let _ = writeln!(o, "slot {slot} layer {l} ({}):", LAYER_NAMES[l as usize]);
                    let set: Vec<String> = acts
                        .iter()
                        .enumerate()
                        .filter(|(_, a)| l == 0 || **a != Action::Transparent)
                        .map(|(i, a)| format!("{}={}", KEY_IDS[i], action_text(*a)))
                        .collect();
                    if set.is_empty() {
                        o.push_str("  (all transparent)\n");
                    }
                    for chunk in set.chunks(8) {
                        let _ = writeln!(o, "  {}", chunk.join("  "));
                    }
                }
            }
            if json {
                o = format!(
                    "{{\"ok\":true,\"slot\":{slot},\"layers\":[{}]}}",
                    js.join(",")
                );
            }
        }
        Cmd::Set {
            slot,
            layer,
            key,
            action,
        } => {
            let mut actions = [Action::Transparent; ACTIONS_PER_REPORT];
            actions[0] = action;
            ack(
                link,
                Request::SetKeymap {
                    slot,
                    layer,
                    first: key as u8,
                    count: 1,
                    actions,
                },
            )?;
            o = if json {
                "{\"ok\":true}".into()
            } else {
                format!(
                    "slot {slot} layer {layer}: {} = {} (RAM; `profile save {slot}` keeps it)",
                    KEY_IDS[key],
                    action_text(action)
                )
            };
        }
        Cmd::Reset { slot } => {
            ack(link, Request::KeymapDefaults { slot })?;
            o = if json {
                "{\"ok\":true}".into()
            } else {
                format!("slot {slot}: keymap back to the defaults (RAM)")
            };
        }
        Cmd::LayerGet { slot } => match link.call5(Request::GetLayers { slot })? {
            Response::Layers { priority, on, .. } => {
                if json {
                    let ls: Vec<String> = (0..NUM_LAYERS)
                        .map(|l| {
                            format!(
                                "{{\"layer\":{l},\"name\":\"{}\",\"priority\":{},\"on\":{}}}",
                                LAYER_NAMES[l],
                                priority[l],
                                on & (1 << l) != 0
                            )
                        })
                        .collect();
                    o = format!(
                        "{{\"ok\":true,\"slot\":{slot},\"layers\":[{}]}}",
                        ls.join(",")
                    );
                } else {
                    for l in 0..NUM_LAYERS {
                        let _ = writeln!(
                            o,
                            "layer {l} {:<6} priority {}{}",
                            LAYER_NAMES[l],
                            priority[l],
                            if on & (1 << l) != 0 { "  on" } else { "" }
                        );
                    }
                }
            }
            other => return Err(format!("unexpected answer {other:?}")),
        },
        Cmd::LayerSet {
            slot,
            layer,
            priority,
        } => {
            ack(
                link,
                Request::SetLayer {
                    slot,
                    layer,
                    priority,
                },
            )?;
            o = if json {
                "{\"ok\":true}".into()
            } else {
                format!("slot {slot} layer {layer}: priority {priority} (RAM)")
            };
        }
        Cmd::ModTapGet { slot } => {
            let s = read_mt(link, slot)?;
            o = if json {
                format!("{{\"ok\":true,\"slot\":{slot},\"modtap\":{}}}", mt_json(&s))
            } else {
                format!("slot {slot}: {}", mt_json(&s))
            };
        }
        Cmd::ModTapSet { slot, ref opts } => {
            let s = apply_opts(read_mt(link, slot)?, opts)?;
            ack(link, Request::SetModTap { slot, settings: s })?;
            o = if json {
                format!("{{\"ok\":true,\"slot\":{slot},\"modtap\":{}}}", mt_json(&s))
            } else {
                format!("slot {slot}: {} (RAM)", mt_json(&s))
            };
        }
        Cmd::ModeGet { slot } => match link.call5(Request::GetKeyModes { slot })? {
            Response::KeyModes { modes, .. } => {
                let special: Vec<(usize, KeyMode)> = modes
                    .iter()
                    .enumerate()
                    .filter(|(_, m)| **m != KeyMode::Normal)
                    .map(|(i, m)| (i, *m))
                    .collect();
                if json {
                    let ks: Vec<String> = special
                        .iter()
                        .map(|(i, m)| {
                            format!("{{\"key\":\"{}\",\"mode\":\"{}\"}}", KEY_IDS[*i], m.name())
                        })
                        .collect();
                    o = format!(
                        "{{\"ok\":true,\"slot\":{slot},\"keys\":[{}]}}",
                        ks.join(",")
                    );
                } else if special.is_empty() {
                    o = format!("slot {slot}: every key normal");
                } else {
                    for (i, m) in special {
                        let _ = writeln!(o, "{} {}", KEY_IDS[i], m.name());
                    }
                }
            }
            other => return Err(format!("unexpected answer {other:?}")),
        },
        Cmd::ModeSet {
            slot,
            mode,
            ref keys,
        } => {
            let n = ack(
                link,
                Request::SetKeyModes {
                    slot,
                    mode,
                    target: Target::keys(keys),
                },
            )?;
            o = if json {
                format!("{{\"ok\":true,\"keys\":{n}}}")
            } else {
                format!("slot {slot}: {n} keys {} (RAM)", mode.name())
            };
        }
        Cmd::Taps => {
            let mut rows = Vec::new();
            let mut first = 0usize;
            while first < NUM_KEYS {
                match link.call5(Request::GetTapStats { first: first as u8 })? {
                    Response::TapStats { count, stats, .. } if count > 0 => {
                        for (i, s) in stats.iter().take(count as usize).enumerate() {
                            rows.push((first + i, *s));
                        }
                        first += count as usize;
                    }
                    other => return Err(format!("unexpected answer {other:?}")),
                }
            }
            let _ = TAP_STATS_PER_REPORT;
            if json {
                let ks: Vec<String> = rows
                    .iter()
                    .map(|(i, s)| {
                        format!(
                            "{{\"key\":\"{}\",\"avg_tap_ms\":{:.1},\"samples\":{},\"threshold_ms\":{},\"mt_threshold_ms\":{}}}",
                            KEY_IDS[*i],
                            f32::from(s.avg_tap_tenths) / 10.0,
                            s.samples,
                            s.threshold_ms,
                            s.mt_threshold_ms
                        )
                    })
                    .collect();
                o = format!("{{\"ok\":true,\"keys\":[{}]}}", ks.join(","));
            } else {
                o.push_str("key     avg tap  samples  threshold  mod-tap threshold (ms; RAM only, since power-up)\n");
                for (i, s) in rows.iter().filter(|(_, s)| s.samples > 0) {
                    let _ = writeln!(
                        o,
                        "{:<6} {:>7.1}  {:>7}  {:>9}  {:>17}",
                        KEY_IDS[*i],
                        f32::from(s.avg_tap_tenths) / 10.0,
                        s.samples,
                        s.threshold_ms,
                        s.mt_threshold_ms
                    );
                }
            }
        }
        Cmd::Heartbeat => {
            let s = switch_state(link)?;
            // only the gaming slot's analog WASD runs (Fn+G steps it from any slot, `profile save` keeps it), or
            // keymux's for the game in front while it has one on gaming (`HostWasd`; an older firmware has none); it
            // is in force while gaming is the active slot, elsewhere W A S D type
            let gaming = steno_common::profile::GAMING_SLOT as u8;
            let host = match link.call5(Request::HostWasd(HostWasdOp::Ask)) {
                Ok(Response::HostWasd(Some(w))) if w.slot == gaming => Some(w),
                _ => None,
            };
            let own = link.wasd(gaming);
            let live = s.active == gaming;
            // keymux's WASD sets mode and map only: the slot's own stick SOCD stays in force
            let wasd = host.map(|w| (w.mode, w.map, own.and_then(|o| o.2))).or(own);
            o = if json {
                format!(
                    "{{\"ok\":true,\"active\":{},\"override\":{},\"raw_on\":{},\"pending\":{},\"keymap_page\":{},\"analog_wasd\":{},\"wasd_mode\":{},\"host_wasd\":{},\"stick_socd\":{}}}",
                    s.active,
                    s.override_on,
                    s.raw_on,
                    s.pending.map_or_else(|| "null".into(), |p| p.to_string()),
                    s.keymap_page,
                    wasd.map_or_else(
                        || "null".into(),
                        |(m, _, _)| (live && m == WasdMode::Analog).to_string()
                    ),
                    wasd.map_or_else(
                        || "null".into(),
                        |(m, map, _)| format!("\"{}\"", show_name(m, map))
                    ),
                    host.is_some(),
                    wasd.and_then(|w| w.2)
                        .map_or_else(|| "null".into(), |s| format!("\"{}\"", s.name()))
                )
            } else {
                format!(
                    "active slot {} ({}){}{}{}{}{}{}, keymap page {}",
                    s.active,
                    SLOT_NAMES.get(s.active as usize).unwrap_or(&"?"),
                    {
                        let what = match wasd {
                            Some((WasdMode::Analog, WasdMap::ROCKET, _)) => {
                                "analog WASD rocket (Rocket League: A D steer on the stick, W S type)"
                            }
                            Some((WasdMode::Analog, _, _)) => {
                                "analog WASD on (W A S D are a gamepad stick)"
                            }
                            Some((WasdMode::Digital, _, _)) => "analog WASD off",
                            None => "",
                        };
                        match wasd {
                            None => String::new(),
                            Some((WasdMode::Analog, ..)) if !live => {
                                format!(
                                    ", W A S D type (the gaming profile's {what}, in gaming only)"
                                )
                            }
                            Some(_) => format!(", {what}"),
                        }
                    },
                    if host.is_some() {
                        " (keymux's for the game in front, RAM only)"
                    } else {
                        ""
                    },
                    match wasd {
                        Some((WasdMode::Analog, _, Some(st))) =>
                            format!(", stick SOCD {}", st.name()),
                        _ => String::new(),
                    },
                    if s.override_on {
                        ", on-board override"
                    } else {
                        ""
                    },
                    if s.raw_on {
                        ", raw keys with the host"
                    } else {
                        ""
                    },
                    s.pending
                        .map_or_else(String::new, |p| format!(", switch to {p} about to happen")),
                    if s.keymap_page == 0 {
                        "loaded from flash"
                    } else {
                        "not saved (defaults)"
                    }
                )
            };
        }
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use steno_common::keymap::Keyboard;
    use steno_common::keymaps::Keymap;
    use steno_common::protocol_keymap::{Request, Response};
    use steno_common::service::ProfileService;

    use super::*;

    /// The real device logic behind the link, with the real wire encoding both ways.
    struct Fake {
        svc: RefCell<ProfileService>,
        kb: Keyboard,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                svc: RefCell::new(ProfileService::from_pages(&[0xFF; 16], &[0xFF; 16])),
                kb: Keyboard::new(),
            }
        }
    }

    impl KeyLink for Fake {
        fn call5(&self, req: Request) -> Result<Response, String> {
            let raw = req.encode();
            let r = match Request::decode_checked(&raw) {
                Ok(req) => self.svc.borrow_mut().handle_keymap(&req, &self.kb, 0),
                Err((status, detail)) => Response::Ack {
                    cmd: raw[0],
                    status,
                    detail,
                },
            };
            Response::decode(raw[0], &r.encode()).ok_or_else(|| "bad response".into())
        }

        fn wasd(&self, slot: u8) -> Option<WasdNow> {
            use steno_common::protocol as p4;
            use steno_common::service::Handled;
            match self
                .svc
                .borrow_mut()
                .handle(&p4::Request::GetExtras { slot })
            {
                Handled::Reply(p4::Response::Extras {
                    mode, map, stick, ..
                }) => Some((mode, map, stick)),
                _ => None,
            }
        }
    }

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    fn go(f: &Fake, group: &str, line: &str, json: bool) -> Result<String, String> {
        run(f, &parse(group, &args(line))?, json)
    }

    #[test]
    fn action_text_round_trips() {
        for t in [
            "a",
            "f13",
            "enter",
            "lshift",
            "left",
            "ctrl+shift+t",
            "trans",
            "none",
            "mo:3",
            "tg:4",
            "to:0",
            "mt:f/lshift",
            "lt:tab/2",
            "dt:b/c",
            "dt:esc/mo:3",
            "dt:osm:lctrl/to:5",
            "osm:ralt",
            "cmd:42",
            "profile:2",
            "profile:1/4",
            "socd:a/d",
            "game",
            "knob:volup",
            "knob:voldown",
            "knob:briup",
            "knob:bridown",
            "knob:scrollup",
            "knob:scrollleft",
            "knob:up",
            "knob:right",
            "knob:ledup",
            "led:toggle",
            "led:up",
            "led:down",
            "led:mode",
            "led:depth",
            "consumer:0xe2",
            "mouse:wheelup",
            "mouse:btn4",
            "fn",
            "mouselayer",
            "boot",
            "wasd",
        ] {
            let a = parse_action(t).unwrap_or_else(|e| panic!("{t}: {e}"));
            assert_eq!(action_text(a), t, "{a:?}");
        }
        for bad in [
            "mo:9",
            "osm:a",
            "mt:f",
            "dt:a",
            "zz:1",
            "hyper+a",
            "mouse:btn9",
            "knob:mute",
            "profile:7",
        ] {
            assert!(parse_action(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn editor_session() {
        let f = Fake::new();
        assert!(
            go(&f, "keymap", "set typing base R4C5 mt:f/lshift", false)
                .unwrap()
                .contains("R4C5 = mt:f/lshift")
        );
        let g = go(&f, "keymap", "get 1 --layer 0", false).unwrap();
        assert!(g.contains("R4C5=mt:f/lshift"), "{g}");
        let j = go(&f, "keymap", "get 1 --layer fn", true).unwrap();
        assert!(
            j.starts_with("{\"ok\":true,\"slot\":1,\"layers\":[{\"layer\":1,"),
            "{j}"
        );
        assert!(j.contains("{\"key\":\"R4C7\",\"action\":\"left\"}"), "{j}");
        go(&f, "layer", "set 1 nav 4", false).unwrap();
        let l = go(&f, "layer", "get 1", false).unwrap();
        assert!(l.contains("layer 3 nav    priority 4"), "{l}");
        assert!(l.contains("layer 0 base   priority 0  on"), "{l}");
        go(
            &f,
            "modtap",
            "set 1 --term 180 --adaptive on --learn off",
            false,
        )
        .unwrap();
        let m = go(&f, "modtap", "get 1", true).unwrap();
        assert!(
            m.contains("\"term\":180")
                && m.contains("\"adaptive\":true")
                && m.contains("\"learn\":false"),
            "{m}"
        );
        assert!(go(&f, "modtap", "set 1 --term 0", false).is_err());
        assert!(go(&f, "modtap", "set 1 --bogus 3", false).is_err());
        go(&f, "mode", "set 0 raw --keys R3C3,R3C4", false).unwrap();
        let md = go(&f, "mode", "get 0", false).unwrap();
        assert_eq!(md, "R3C3 raw\nR3C4 raw\n");
        let hb = go(&f, "heartbeat", "", false).unwrap();
        assert!(hb.starts_with("active slot 1 (typing)"), "{hb}");
        // the gaming profile's analog WASD: off by default; Fn+G in typing (the step the board runs) turns gaming's on,
        // and typing's keys still type
        assert!(hb.contains(", analog WASD off"), "{hb}");
        assert!(
            go(&f, "heartbeat", "", true)
                .unwrap()
                .contains("\"analog_wasd\":false")
        );
        f.svc.borrow_mut().engine.cycle_wasd();
        let hb = go(&f, "heartbeat", "", false).unwrap();
        assert!(
            hb.contains(", W A S D type (the gaming profile's analog WASD on (W A S D are a gamepad stick), in gaming only)"),
            "{hb}"
        );
        assert!(
            go(&f, "heartbeat", "", true)
                .unwrap()
                .contains("\"analog_wasd\":false,\"wasd_mode\":\"analog\"")
        );
        f.svc.borrow_mut().engine.activate(0).unwrap();
        let hb = go(&f, "heartbeat", "", false).unwrap();
        assert!(hb.starts_with("active slot 0 (gaming)"), "{hb}");
        assert!(hb.contains(", analog WASD on"), "{hb}");
        assert!(hb.contains(", stick SOCD auto"), "{hb}");
        assert!(
            go(&f, "heartbeat", "", true)
                .unwrap()
                .contains("\"stick_socd\":\"auto\"")
        );
        assert!(
            go(&f, "heartbeat", "", true)
                .unwrap()
                .contains("\"analog_wasd\":true,\"wasd_mode\":\"analog\"")
        );
        // Rocket League mode (the next Fn+G): its own word; the one after leaves it
        f.svc.borrow_mut().engine.cycle_wasd();
        let hb = go(&f, "heartbeat", "", false).unwrap();
        assert!(hb.contains(", analog WASD rocket (Rocket League"), "{hb}");
        assert!(
            go(&f, "heartbeat", "", true)
                .unwrap()
                .contains("\"analog_wasd\":true,\"wasd_mode\":\"rocket\"")
        );
        f.svc.borrow_mut().engine.cycle_wasd();
        let hb = go(&f, "heartbeat", "", false).unwrap();
        assert!(hb.contains(", analog WASD off"), "{hb}");
        // keymux's WASD for the game in front: shown for the gaming slot only, in place of its own
        let host = steno_common::engine::HostWasd {
            slot: 0,
            mode: WasdMode::Analog,
            map: WasdMap::ROCKET,
        };
        f.svc.borrow_mut().engine.set_host_wasd(Some(host)).unwrap();
        let hb = go(&f, "heartbeat", "", false).unwrap();
        assert!(
            hb.contains(", analog WASD rocket (Rocket League: A D steer on the stick, W S type) (keymux's for the game in front"),
            "{hb}"
        );
        let j = go(&f, "heartbeat", "", true).unwrap();
        assert!(
            j.contains("\"analog_wasd\":true,\"wasd_mode\":\"rocket\",\"host_wasd\":true"),
            "{j}"
        );
        f.svc
            .borrow_mut()
            .engine
            .set_host_wasd(Some(steno_common::engine::HostWasd { slot: 1, ..host }))
            .unwrap();
        let j = go(&f, "heartbeat", "", true).unwrap();
        assert!(
            j.contains("\"analog_wasd\":false,\"wasd_mode\":\"digital\",\"host_wasd\":false"),
            "another slot's: {j}"
        );
        f.svc.borrow_mut().engine.set_host_wasd(None).unwrap();
        let t = go(&f, "taps", "", true).unwrap();
        assert!(t.contains("\"key\":\"R1C1\""), "{t}");
        go(&f, "keymap", "reset 1", false).unwrap();
        assert_eq!(
            *f.svc.borrow().keymap(1).unwrap(),
            Keymap::default_for_slot(1)
        );
    }

    #[test]
    fn rejects_bad_input() {
        for (g, l) in [
            ("keymap", "set 1 base R4C5"),
            ("keymap", "set 1 base R9C9 a"),
            ("keymap", "set 1 9 R4C5 a"),
            ("keymap", "get 7"),
            ("layer", "set 1 base 3"),
            ("mode", "set 1 raw"),
            ("mode", "set 1 weird --keys all"),
            ("modtap", "set 1"),
            ("nope", "x"),
        ] {
            assert!(parse(g, &args(l)).is_err(), "{g} {l}");
        }
    }
}
