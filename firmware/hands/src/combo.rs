//! Plover's key combination language (`{#Control_L(BackSpace)}`, `{#super(l) Return}`) as US QWERTY key events.
//!
//! Key names are X keysyms, matched without regard to case, as Plover and keymux match them: modifiers
//! (`Control_L`, `shift`, `alt`, `super`), letters and digits, `Return`, `Tab`, `BackSpace`, `Delete`, `Escape`,
//! arrows, `Home` `End` `Prior`/`Page_Up` `Next`/`Page_Down` `Insert`, `F1`-`F24`, `space` and the punctuation
//! keysyms (`minus`, `plus`, `bracketleft`, ...). A name followed by `(` holds that key until the matching `)`.
//! Media, brightness and launcher keys (`AudioPlay`, `XF86AudioMute`, `playpause`) are consumer controls: their
//! events carry the placeholder usages from [`MEDIA`] on ([`consumer`] gives the control).
//! A combination with a name the table lacks is not sent at all, as keymux drops a combination it cannot parse.

use steno_common::hid::key as k;

/// The first placeholder usage of a consumer control (above the modifiers, 0xE0-0xE7).
pub const MEDIA: u8 = 0xE8;

/// keymux's media keys: both its names for each, and the consumer usage.
const MEDIA_KEYS: [(&str, &str, u16); 23] = {
    use steno_common::hid::consumer as c;
    [
        ("audioraisevolume", "volumeup", c::VOLUME_UP),
        ("audiolowervolume", "volumedown", c::VOLUME_DOWN),
        ("audiomute", "mute", c::MUTE),
        ("audioplay", "playpause", c::PLAY_PAUSE),
        ("audiopause", "pausecd", c::PLAY_PAUSE),
        ("audioprev", "previoussong", c::PREV_TRACK),
        ("audionext", "nextsong", c::NEXT_TRACK),
        ("audiostop", "stopcd", c::STOP),
        ("audiorecord", "record", c::RECORD),
        ("audiorewind", "rewind", c::REWIND),
        ("audioforward", "fastforward", c::FAST_FORWARD),
        ("play", "play", c::PLAY_PAUSE),
        ("eject", "ejectcd", c::EJECT),
        ("monbrightnessup", "brightnessup", c::BRIGHTNESS_UP),
        ("monbrightnessdown", "brightnessdown", c::BRIGHTNESS_DOWN),
        ("mail", "email", c::AL_EMAIL),
        ("back", "back", c::AC_BACK),
        ("forward", "forward", c::AC_FORWARD),
        ("homepage", "homepage", c::AC_HOME),
        ("refresh", "reload", c::AC_REFRESH),
        ("search", "search", c::AC_SEARCH),
        // AL Consumer Control Configuration and AL Internet Browser: not among the board's own keys
        ("audiomedia", "media", 0x0183),
        ("www", "www", 0x0196),
    ]
};

/// The consumer usage a placeholder stands for (0: none).
pub fn consumer(usage: u8) -> u16 {
    usage
        .checked_sub(MEDIA)
        .and_then(|i| MEDIA_KEYS.get(usize::from(i)))
        .map_or(0, |key| key.2)
}

fn media(name: &str) -> Option<u8> {
    let name = match name.get(..4) {
        Some(head) if head.eq_ignore_ascii_case("xf86") => &name[4..],
        _ => name,
    };
    MEDIA_KEYS
        .iter()
        .position(|(a, b, _)| name.eq_ignore_ascii_case(a) || name.eq_ignore_ascii_case(b))
        .map(|i| MEDIA + i as u8)
}

/// Events one combination may make.
pub const MAX_EVENTS: usize = 48;

/// Marks a table entry US QWERTY types with Shift (only in the table: modifier usages are 0xE0 and up, so the
/// flag is taken off before any usage leaves this module).
const SHIFT_ON: u16 = 0x100;

/// A keysym's usage, and whether US QWERTY needs Shift for it.
fn keysym(name: &str) -> Option<(u8, bool)> {
    let lower = |s: &str| name.eq_ignore_ascii_case(s);
    if name.len() == 1 {
        let c = name.as_bytes()[0].to_ascii_lowercase();
        return crate::typing::ascii_key(c).map(|u| (u & 0x7F, u & 0x80 != 0));
    }
    if let Some(n) = name
        .strip_prefix(['F', 'f'])
        .and_then(|d| d.parse::<u8>().ok())
    {
        return match n {
            1..=12 => Some((k::F1 + n - 1, false)),
            13..=24 => Some((k::F13 + n - 13, false)),
            _ => None,
        };
    }
    if let Some(placeholder) = media(name) {
        return Some((placeholder, false));
    }
    const TABLE: &[(&str, u16)] = &[
        ("control_l", k::LCTRL as u16),
        ("control", k::LCTRL as u16),
        ("ctrl", k::LCTRL as u16),
        ("ctrl_l", k::LCTRL as u16),
        ("control_r", k::RCTRL as u16),
        ("ctrl_r", k::RCTRL as u16),
        ("break", k::PAUSE as u16),
        ("sys_req", k::PRINT_SCREEN as u16),
        ("linefeed", k::ENTER as u16),
        // xkb reads F20 as XF86AudioMicMute
        ("audiomicmute", k::F13 as u16 + 7),
        ("micmute", k::F13 as u16 + 7),
        ("shift_l", k::LSHIFT as u16),
        ("shift", k::LSHIFT as u16),
        ("shift_r", k::RSHIFT as u16),
        ("alt_l", k::LALT as u16),
        ("alt", k::LALT as u16),
        ("option", k::LALT as u16),
        ("alt_r", k::RALT as u16),
        ("super_l", k::LGUI as u16),
        ("super", k::LGUI as u16),
        ("windows", k::LGUI as u16),
        ("command", k::LGUI as u16),
        ("meta_l", k::LGUI as u16),
        ("super_r", k::RGUI as u16),
        ("meta_r", k::RGUI as u16),
        ("return", k::ENTER as u16),
        ("enter", k::ENTER as u16),
        ("kp_enter", k::ENTER as u16),
        ("tab", k::TAB as u16),
        ("iso_left_tab", k::TAB as u16),
        ("backspace", k::BACKSPACE as u16),
        ("delete", k::DELETE as u16),
        ("escape", k::ESC as u16),
        ("space", k::SPACE as u16),
        ("left", k::LEFT as u16),
        ("right", k::RIGHT as u16),
        ("up", k::UP as u16),
        ("down", k::DOWN as u16),
        ("home", k::HOME as u16),
        ("end", k::END as u16),
        ("prior", k::PAGE_UP as u16),
        ("page_up", k::PAGE_UP as u16),
        ("next", k::PAGE_DOWN as u16),
        ("page_down", k::PAGE_DOWN as u16),
        ("insert", k::INSERT as u16),
        ("print", k::PRINT_SCREEN as u16),
        ("scroll_lock", k::SCROLL_LOCK as u16),
        ("pause", k::PAUSE as u16),
        ("caps_lock", k::CAPS_LOCK as u16),
        ("num_lock", k::NUM_LOCK as u16),
        ("menu", k::APPLICATION as u16),
        ("minus", k::MINUS as u16),
        ("underscore", SHIFT_ON | k::MINUS as u16),
        ("equal", k::EQUAL as u16),
        ("plus", SHIFT_ON | k::EQUAL as u16),
        ("bracketleft", k::LBRACKET as u16),
        ("braceleft", SHIFT_ON | k::LBRACKET as u16),
        ("bracketright", k::RBRACKET as u16),
        ("braceright", SHIFT_ON | k::RBRACKET as u16),
        ("backslash", k::BACKSLASH as u16),
        ("bar", SHIFT_ON | k::BACKSLASH as u16),
        ("semicolon", k::SEMICOLON as u16),
        ("colon", SHIFT_ON | k::SEMICOLON as u16),
        ("apostrophe", k::QUOTE as u16),
        ("quoteright", k::QUOTE as u16),
        ("quotedbl", SHIFT_ON | k::QUOTE as u16),
        ("grave", k::GRAVE as u16),
        ("quoteleft", k::GRAVE as u16),
        ("asciitilde", SHIFT_ON | k::GRAVE as u16),
        ("comma", k::COMMA as u16),
        ("less", SHIFT_ON | k::COMMA as u16),
        ("period", k::DOT as u16),
        ("greater", SHIFT_ON | k::DOT as u16),
        ("slash", k::SLASH as u16),
        ("question", SHIFT_ON | k::SLASH as u16),
        ("exclam", SHIFT_ON | k::N1 as u16),
        ("at", SHIFT_ON | k::N2 as u16),
        ("numbersign", SHIFT_ON | k::N3 as u16),
        ("dollar", SHIFT_ON | k::N4 as u16),
        ("percent", SHIFT_ON | k::N5 as u16),
        ("asciicircum", SHIFT_ON | k::N6 as u16),
        ("ampersand", SHIFT_ON | k::N7 as u16),
        ("asterisk", SHIFT_ON | k::N8 as u16),
        ("parenleft", SHIFT_ON | k::N9 as u16),
        ("parenright", SHIFT_ON | k::N0 as u16),
    ];
    TABLE
        .iter()
        .find(|(n, _)| lower(n))
        .map(|&(_, u)| ((u & 0xFF) as u8, u & SHIFT_ON != 0))
}

/// The events of `text`, `(usage, pressed)` in order, into `out`; how many, or `None` when a name is unknown, the
/// parentheses do not match, or there are more than [`MAX_EVENTS`].
pub fn parse(text: &str, out: &mut [(u8, bool); MAX_EVENTS]) -> Option<usize> {
    let mut n = 0usize;
    let mut stack = [(0u8, false); 8];
    let mut depth = 0usize;
    let mut push = |e: (u8, bool), n: &mut usize| -> Option<()> {
        *out.get_mut(*n)? = e;
        *n += 1;
        Some(())
    };
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b')' {
            depth = depth.checked_sub(1)?;
            push((stack[depth].0, false), &mut n)?;
            if stack[depth].1 {
                push((k::LSHIFT, false), &mut n)?;
            }
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'('
            && bytes[i] != b')'
        {
            i += 1;
        }
        let name = &text[start..i];
        let (usage, shift) = keysym(name)?;
        let opens = i < bytes.len() && bytes[i] == b'(';
        if shift {
            push((k::LSHIFT, true), &mut n)?;
        }
        push((usage, true), &mut n)?;
        if opens {
            // A shifted key holds its Shift until its `)`
            *stack.get_mut(depth)? = (usage, shift);
            depth += 1;
            i += 1;
        } else {
            push((usage, false), &mut n)?;
            if shift {
                push((k::LSHIFT, false), &mut n)?;
            }
        }
    }
    (depth == 0).then_some(n)
}
