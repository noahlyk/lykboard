//! Key actions in keymux's notation, for the settings file: `KC_A`, `MULTI([KC_LCTL, KC_C])`, `MT(KC_F, KC_LSFT)`,
//! `MO("nav")`, `DT(KC_B, KC_C)`, `OSM(KC_LSFT)`, `SOCD(KC_W, [KC_S])`, `Transparent`, `KC_NO`. What only the board
//! has is written in the same style: `Consumer(0xNN)`, `HID(0xNN)`, `Fn`, `Boot`, `Wasd`, `MouseLayer`, `GameMode`,
//! `HostCmd(42)`, `Profile("typing", "nav")`, `Led("toggle")`, `Knob("volup")`, `Mouse("left")`.
//!
//! The words after `Key(` are accepted too (`Key(KC_A)` reads as `KC_A`), as keymux does.

use steno_common::hid::key as hk;
use steno_common::keymap::{Action, Sub, held_layer, layer_hold};
use steno_common::keymaps::LAYER_NAMES;
use steno_common::profile::SLOT_NAMES;

use crate::ronlite::{Node, V, err};

/// (keyboard usage, keymux name).
const KEYS: &[(u8, &str)] = &[
    (0x04, "KC_A"),
    (0x05, "KC_B"),
    (0x06, "KC_C"),
    (0x07, "KC_D"),
    (0x08, "KC_E"),
    (0x09, "KC_F"),
    (0x0A, "KC_G"),
    (0x0B, "KC_H"),
    (0x0C, "KC_I"),
    (0x0D, "KC_J"),
    (0x0E, "KC_K"),
    (0x0F, "KC_L"),
    (0x10, "KC_M"),
    (0x11, "KC_N"),
    (0x12, "KC_O"),
    (0x13, "KC_P"),
    (0x14, "KC_Q"),
    (0x15, "KC_R"),
    (0x16, "KC_S"),
    (0x17, "KC_T"),
    (0x18, "KC_U"),
    (0x19, "KC_V"),
    (0x1A, "KC_W"),
    (0x1B, "KC_X"),
    (0x1C, "KC_Y"),
    (0x1D, "KC_Z"),
    (0x1E, "KC_1"),
    (0x1F, "KC_2"),
    (0x20, "KC_3"),
    (0x21, "KC_4"),
    (0x22, "KC_5"),
    (0x23, "KC_6"),
    (0x24, "KC_7"),
    (0x25, "KC_8"),
    (0x26, "KC_9"),
    (0x27, "KC_0"),
    (0x28, "KC_ENT"),
    (0x29, "KC_ESC"),
    (0x2A, "KC_BSPC"),
    (0x2B, "KC_TAB"),
    (0x2C, "KC_SPC"),
    (0x2D, "KC_MINS"),
    (0x2E, "KC_EQL"),
    (0x2F, "KC_LBRC"),
    (0x30, "KC_RBRC"),
    (0x31, "KC_BSLS"),
    (0x33, "KC_SCLN"),
    (0x34, "KC_QUOT"),
    (0x35, "KC_GRV"),
    (0x36, "KC_COMM"),
    (0x37, "KC_DOT"),
    (0x38, "KC_SLSH"),
    (0x39, "KC_CAPS"),
    (0x3A, "KC_F1"),
    (0x3B, "KC_F2"),
    (0x3C, "KC_F3"),
    (0x3D, "KC_F4"),
    (0x3E, "KC_F5"),
    (0x3F, "KC_F6"),
    (0x40, "KC_F7"),
    (0x41, "KC_F8"),
    (0x42, "KC_F9"),
    (0x43, "KC_F10"),
    (0x44, "KC_F11"),
    (0x45, "KC_F12"),
    (0x46, "KC_PSCR"),
    (0x47, "KC_SLCK"),
    (0x48, "KC_PAUS"),
    (0x49, "KC_INS"),
    (0x4A, "KC_HOME"),
    (0x4B, "KC_PGUP"),
    (0x4C, "KC_DEL"),
    (0x4D, "KC_END"),
    (0x4E, "KC_PGDN"),
    (0x4F, "KC_RGHT"),
    (0x50, "KC_LEFT"),
    (0x51, "KC_DOWN"),
    (0x52, "KC_UP"),
    (0x53, "KC_NLCK"),
    (0x54, "KC_PSLS"),
    (0x55, "KC_PAST"),
    (0x56, "KC_PMNS"),
    (0x57, "KC_PPLS"),
    (0x58, "KC_PENT"),
    (0x59, "KC_P1"),
    (0x5A, "KC_P2"),
    (0x5B, "KC_P3"),
    (0x5C, "KC_P4"),
    (0x5D, "KC_P5"),
    (0x5E, "KC_P6"),
    (0x5F, "KC_P7"),
    (0x60, "KC_P8"),
    (0x61, "KC_P9"),
    (0x62, "KC_P0"),
    (0x63, "KC_PDOT"),
    (0x64, "KC_NUBS"),
    (0x65, "KC_APP"),
    (0x68, "KC_F13"),
    (0x69, "KC_F14"),
    (0x6A, "KC_F15"),
    (0x6B, "KC_F16"),
    (0x6C, "KC_F17"),
    (0x6D, "KC_F18"),
    (0x6E, "KC_F19"),
    (0x6F, "KC_F20"),
    (0x70, "KC_F21"),
    (0x71, "KC_F22"),
    (0x72, "KC_F23"),
    (0x73, "KC_F24"),
    (hk::LCTRL, "KC_LCTL"),
    (hk::LSHIFT, "KC_LSFT"),
    (hk::LALT, "KC_LALT"),
    (hk::LGUI, "KC_LGUI"),
    (hk::RCTRL, "KC_RCTL"),
    (hk::RSHIFT, "KC_RSFT"),
    (hk::RALT, "KC_RALT"),
    (hk::RGUI, "KC_RGUI"),
];

/// (consumer usage, keymux name).
const CONSUMER: &[(u16, &str)] = &[
    (0x00E2, "KC_MUTE"),
    (0x00E9, "KC_VOLU"),
    (0x00EA, "KC_VOLD"),
    (0x00B5, "KC_NEXTSONG"),
    (0x00B6, "KC_PREVIOUSSONG"),
    (0x00CD, "KC_PLAYPAUSE"),
    (0x006F, "KC_BRIU"),
    (0x0070, "KC_BRID"),
    (0x00B7, "KC_STOPCD"),
    (0x00B2, "KC_RECORD"),
    (0x00B3, "KC_FASTFORWARD"),
    (0x00B4, "KC_REWIND"),
    (0x00B8, "KC_EJECTCD"),
    (0x018A, "KC_MAIL"),
    (0x0221, "KC_SEARCH"),
    (0x0224, "KC_BACK"),
    (0x0225, "KC_FORWARD"),
    (0x0227, "KC_REFRESH"),
    (0x0223, "KC_HOMEPAGE"),
];

/// The modifier names in HID modifier-byte order (bit 0 first).
const MODS: [u8; 8] = [
    hk::LCTRL,
    hk::LSHIFT,
    hk::LALT,
    hk::LGUI,
    hk::RCTRL,
    hk::RSHIFT,
    hk::RALT,
    hk::RGUI,
];

pub fn usage_text(u: u8) -> String {
    KEYS.iter()
        .find(|(k, _)| *k == u)
        .map_or_else(|| format!("HID(0x{u:02x})"), |(_, n)| (*n).to_owned())
}

fn consumer_text(c: u16) -> String {
    CONSUMER
        .iter()
        .find(|(k, _)| *k == c)
        .map_or_else(|| format!("Consumer(0x{c:03x})"), |(_, n)| (*n).to_owned())
}

fn mods_text(u: u8, m: u8) -> String {
    let mut parts: Vec<String> = MODS
        .iter()
        .enumerate()
        .filter(|(b, _)| m & (1 << b) != 0)
        .map(|(_, u)| usage_text(*u))
        .collect();
    parts.push(usage_text(u));
    format!("MULTI([{}])", parts.join(", "))
}

fn layer_text(l: u8) -> String {
    format!(
        "\"{}\"",
        LAYER_NAMES.get(usize::from(l)).copied().unwrap_or("?")
    )
}

fn sub_text(s: Sub) -> String {
    match s {
        Sub::Key(u) => usage_text(u),
        Sub::KeyMods(u, m) => mods_text(u, m),
        Sub::Mo(l) => format!("MO({})", layer_text(l)),
        Sub::Tg(l) => format!("TG({})", layer_text(l)),
        Sub::To(l) => format!("TO({})", layer_text(l)),
        Sub::OneShot(u) => format!("OSM({})", usage_text(u)),
    }
}

/// An action in keymux's notation.
pub fn action_text(a: Action) -> String {
    match a {
        Action::Key(u) => usage_text(u),
        Action::KeyMods(u, m) => mods_text(u, m),
        Action::Consumer(c) => consumer_text(c),
        Action::Fn => "Fn".into(),
        Action::Bootloader => "Boot".into(),
        Action::ToggleWasd => "Wasd".into(),
        Action::MouseLayer => "MouseLayer".into(),
        Action::GameMode => "GameMode".into(),
        Action::Transparent => "Transparent".into(),
        Action::NoOp => "KC_NO".into(),
        Action::Mo(l) => format!("MO({})", layer_text(l)),
        Action::Tg(l) => format!("TG({})", layer_text(l)),
        Action::To(l) => format!("TO({})", layer_text(l)),
        Action::ModTap(t, h) => held_layer(h).map_or_else(
            || format!("MT({}, {})", usage_text(t), usage_text(h)),
            |l| format!("MT({}, MO({}))", usage_text(t), layer_text(l)),
        ),
        Action::TapDance(a, b) => format!("DT({}, {})", sub_text(a), sub_text(b)),
        Action::OneShot(u) => format!("OSM({})", usage_text(u)),
        Action::Socd(u, o) => format!("SOCD({}, [{}])", usage_text(u), usage_text(o)),
        Action::Cmd(id) => format!("HostCmd({id})"),
        Action::Profile(s, 0) => format!(
            "Profile(\"{}\")",
            SLOT_NAMES.get(usize::from(s)).copied().unwrap_or("?")
        ),
        Action::Profile(s, l) => format!(
            "Profile(\"{}\", {})",
            SLOT_NAMES.get(usize::from(s)).copied().unwrap_or("?"),
            layer_text(l)
        ),
        Action::Led(c) => format!(
            "Led(\"{}\")",
            steno_common::keymap::led::NAMES
                .get(usize::from(c))
                .copied()
                .unwrap_or("?")
        ),
        Action::Knob(c) => format!("Knob(\"{}\")", steno_common::knob::name(c).unwrap_or("?")),
        Action::Mouse(_) => {
            // the text form of `keymap set` has the names
            let t = crate::keymaps::action_text(a);
            format!("Mouse(\"{}\")", t.strip_prefix("mouse:").unwrap_or("?"))
        }
    }
}

// ---- reading

fn int_arg(n: &Node, what: &str, max: i64) -> Result<i64, String> {
    n.as_int(what, 0, max)
}

pub fn layer_of(n: &Node) -> Result<u8, String> {
    let s = n.as_str("a layer name")?;
    LAYER_NAMES
        .iter()
        .position(|l| *l == s)
        .map(|i| i as u8)
        .ok_or_else(|| {
            err(
                n.line,
                format!(
                    "the board has these layers only: {} (got {s:?})",
                    LAYER_NAMES.join(", ")
                ),
            )
        })
}

pub fn slot_of(n: &Node) -> Result<u8, String> {
    let s = n.as_str("a slot name")?;
    SLOT_NAMES
        .iter()
        .position(|l| *l == s)
        .map(|i| i as u8)
        .ok_or_else(|| {
            err(
                n.line,
                format!("slots are {} (got {s:?})", SLOT_NAMES.join(", ")),
            )
        })
}

fn args<'a>(n: &Node, name: &str, a: &'a [Node], count: usize) -> Result<&'a [Node], String> {
    if a.len() == count {
        Ok(a)
    } else {
        Err(err(
            n.line,
            format!(
                "{name} takes {count} argument{}",
                if count == 1 { "" } else { "s" }
            ),
        ))
    }
}

/// A single keyboard usage: `KC_A`, `Key(KC_A)`, `HID(0x2c)`.
pub fn usage_of(n: &Node) -> Result<u8, String> {
    match action_from(n)? {
        Action::Key(u) => Ok(u),
        _ => Err(err(n.line, "a keyboard key like KC_A is needed here")),
    }
}

fn word_action(n: &Node, s: &str) -> Result<Action, String> {
    if let Some((u, _)) = KEYS.iter().find(|(_, k)| *k == s) {
        return Ok(Action::Key(*u));
    }
    if let Some((c, _)) = CONSUMER.iter().find(|(_, k)| *k == s) {
        return Ok(Action::Consumer(*c));
    }
    Ok(match s {
        "KC_NO" | "NoOp" => Action::NoOp,
        "Transparent" | "KC_TRNS" | "_______" => Action::Transparent,
        "Fn" => Action::Fn,
        "Boot" => Action::Bootloader,
        "Wasd" => Action::ToggleWasd,
        "MouseLayer" => Action::MouseLayer,
        "GameMode" => Action::GameMode,
        _ => {
            return Err(err(
                n.line,
                format!(
                    "unknown key or action {s:?} (a keymux name like KC_A, MT(..), MO(..), Transparent, or HID(0x..) for a usage with no name)"
                ),
            ));
        }
    })
}

fn sub_from(n: &Node) -> Result<Sub, String> {
    if let V::Call(name, a) = &n.v {
        match name.as_str() {
            "MO" => {
                return Ok(Sub::Mo(layer_of(
                    args(n, name, a, 1)?.first().unwrap_or(n),
                )?));
            }
            "TG" => {
                return Ok(Sub::Tg(layer_of(
                    args(n, name, a, 1)?.first().unwrap_or(n),
                )?));
            }
            "TO" => {
                return Ok(Sub::To(layer_of(
                    args(n, name, a, 1)?.first().unwrap_or(n),
                )?));
            }
            "OSM" => {
                return Ok(Sub::OneShot(usage_of(
                    args(n, name, a, 1)?.first().unwrap_or(n),
                )?));
            }
            _ => {}
        }
    }
    match action_from(n)? {
        Action::Key(u) => Ok(Sub::Key(u)),
        Action::KeyMods(u, m) => Ok(Sub::KeyMods(u, m)),
        _ => Err(err(
            n.line,
            "a tap dance takes a key, MULTI([...]), MO/TG/TO(\"layer\") or OSM(key) in each place",
        )),
    }
}

/// An action from its keymux notation (see the module comment).
pub fn action_from(n: &Node) -> Result<Action, String> {
    let a = match &n.v {
        V::Ident(s) => word_action(n, s)?,
        V::Call(name, a) => {
            let one = |what: &str| -> Result<&Node, String> {
                args(n, name, a, 1)?
                    .first()
                    .ok_or_else(|| err(n.line, what.to_owned()))
            };
            match name.as_str() {
                "Key" => action_from(one("Key needs a key")?)?,
                "HID" => Action::Key(int_arg(one("HID needs a number")?, "HID(...)", 255)? as u8),
                "Consumer" => Action::Consumer(int_arg(
                    one("Consumer needs a number")?,
                    "Consumer(...)",
                    0xFFFF,
                )? as u16),
                "HostCmd" => {
                    Action::Cmd(
                        int_arg(one("HostCmd needs a number")?, "HostCmd(...)", 0xFFFF)? as u16,
                    )
                }
                "MO" => Action::Mo(layer_of(one("MO needs a layer")?)?),
                "TG" => Action::Tg(layer_of(one("TG needs a layer")?)?),
                "TO" => Action::To(layer_of(one("TO needs a layer")?)?),
                "OSM" => Action::OneShot(usage_of(one("OSM needs a key")?)?),
                "MULTI" => {
                    let l = one("MULTI needs a [list]")?.as_list("MULTI(...)")?;
                    let (last, mods) = l
                        .split_last()
                        .ok_or_else(|| err(n.line, "MULTI([...]) needs at least one key"))?;
                    let mut m = 0u8;
                    for x in mods {
                        let u = usage_of(x)?;
                        let bit = MODS
                            .iter()
                            .position(|b| *b == u)
                            .ok_or_else(|| err(x.line, "in MULTI([...]) every key but the last must be a modifier (KC_LCTL, KC_LSFT, ...)"))?;
                        m |= 1 << bit;
                    }
                    let u = usage_of(last)?;
                    if m == 0 {
                        Action::Key(u)
                    } else {
                        Action::KeyMods(u, m)
                    }
                }
                "MT" => {
                    let a = args(n, name, a, 2)?;
                    let tap = usage_of(&a[0])?;
                    match &a[1].v {
                        V::Call(h, x) if h == "MO" || h == "TO" => {
                            let l = layer_of(args(&a[1], h, x, 1)?.first().unwrap_or(&a[1]))?;
                            Action::ModTap(tap, layer_hold(l))
                        }
                        _ => Action::ModTap(tap, usage_of(&a[1])?),
                    }
                }
                "DT" => {
                    let a = args(n, name, a, 2)?;
                    Action::TapDance(sub_from(&a[0])?, sub_from(&a[1])?)
                }
                "SOCD" => {
                    let a = args(n, name, a, 2)?;
                    let others = a[1].as_list("the opposing keys of SOCD")?;
                    let [o] = others else {
                        return Err(err(
                            a[1].line,
                            "the board's SOCD action names exactly one opposing key, e.g. SOCD(KC_W, [KC_S])",
                        ));
                    };
                    Action::Socd(usage_of(&a[0])?, usage_of(o)?)
                }
                "Profile" => {
                    if a.is_empty() || a.len() > 2 {
                        return Err(err(
                            n.line,
                            "Profile(\"slot\") or Profile(\"slot\", \"layer\")",
                        ));
                    }
                    let s = slot_of(&a[0])?;
                    let l = a.get(1).map_or(Ok(0), layer_of)?;
                    Action::Profile(s, l)
                }
                "Led" => {
                    let s = one("Led needs a name")?.as_str("Led(...)")?;
                    Action::Led(
                        steno_common::keymap::led::NAMES
                            .iter()
                            .position(|x| *x == s)
                            .ok_or_else(|| {
                                err(
                                    n.line,
                                    "Led(\"toggle\"), \"up\", \"down\", \"mode\" or \"depth\"",
                                )
                            })? as u8,
                    )
                }
                "Knob" => {
                    let s = one("Knob needs a name")?.as_str("Knob(...)")?;
                    Action::Knob(steno_common::knob::by_name(s).ok_or_else(|| {
                        err(
                            n.line,
                            format!("unknown knob {s:?} (volup, scrollup, left, ...)"),
                        )
                    })?)
                }
                "Mouse" => {
                    let s = one("Mouse needs a name")?.as_str("Mouse(...)")?;
                    crate::keymaps::parse_action(&format!("mouse:{s}"))
                        .map_err(|e| err(n.line, e))?
                }
                "CMD" => {
                    return Err(err(
                        n.line,
                        "CMD(\"shell command\") runs on the computer; the board sends a command id for keymux to run: HostCmd(42)",
                    ));
                }
                "MM" | "MMX" => {
                    return Err(err(
                        n.line,
                        format!("{name} (mod-morph) has no firmware equivalent yet"),
                    ));
                }
                other => return Err(err(n.line, format!("unknown action {other}(...)"))),
            }
        }
        _ => {
            return Err(err(
                n.line,
                format!(
                    "an action like KC_A or MT(KC_A, KC_LGUI) is needed, not {}",
                    n.kind()
                ),
            ));
        }
    };
    a.validate().map_err(|e| err(n.line, e))?;
    Ok(a)
}
