//! Rapid trigger `auto` mode: which bindings get rapid trigger.
//!
//! A key whose `KeyParams::mode` is `Auto` runs rapid trigger only while the binding it has in the layers that are
//! on is a plain tap key (`classify`): something typed or pressed again and again. Keys whose job is to be held or
//! toggled (modifiers, layer keys, mod-taps, profile keys, ...) run the plain actuation point instead, where a
//! finger easing off a held Shift must not release and re-press it. The binding is the topmost non-transparent
//! action of the layers on, the same one `Keyboard` latches at key-down.
//!
//! `allow_mask` is computed on the layer set and keymap changing (`ProfileService::sync_rt`), never per scan; the
//! engine takes it with `Engine::set_rt_allow` and applies it to a key only while the key is idle (a key that is
//! down, or in its rapid trigger zone, keeps its mode until it is fully up).

use crate::hid::{consumer, key};
use crate::keymap::Action;
use crate::keymaps::Keymap;
use crate::keytable::NUM_KEYS;
use crate::ledsvc;

/// Rapid trigger verdict of one binding, with the reason shown by `lykboard-calib profile get`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub on: bool,
    pub why: &'static str,
}

const fn yes(why: &'static str) -> Verdict {
    Verdict { on: true, why }
}

const fn no(why: &'static str) -> Verdict {
    Verdict { on: false, why }
}

/// Rapid trigger for one resolved binding (the classification table is in `docs/USAGE.md`).
pub const fn classify(a: Action) -> Verdict {
    match a {
        Action::Key(u) => match u {
            0xE0..=0xE7 => no("modifier"),
            key::CAPS_LOCK | key::NUM_LOCK | key::SCROLL_LOCK => no("lock key"),
            _ => yes("tap key"),
        },
        Action::KeyMods(..) => yes("key with modifiers"),
        Action::Consumer(u) => match u {
            consumer::VOLUME_UP | consumer::VOLUME_DOWN => yes("volume step"),
            _ => no("media key"),
        },
        Action::Mouse(_) => yes("mouse key"),
        Action::Socd(..) => yes("SOCD key"),
        Action::Fn => no("Fn layer key"),
        Action::MouseLayer | Action::Mo(_) | Action::Tg(_) | Action::To(_) => no("layer key"),
        Action::ModTap(..) => no("mod-tap"),
        Action::TapDance(..) => no("tap-dance"),
        Action::OneShot(_) => no("one-shot"),
        Action::Cmd(_) => no("host command"),
        Action::Profile(..) => no("profile key"),
        Action::GameMode => no("game mode key"),
        Action::Led(_) => no("LED key"),
        Action::Knob(_) => no("knob key"),
        Action::ToggleWasd => no("WASD toggle"),
        Action::Bootloader => no("bootloader key"),
        Action::Transparent | Action::NoOp => no("no binding"),
    }
}

/// `classify` of the binding of `key` through the layers that are on (bottom first).
pub fn verdict(map: &Keymap, layers: &[u8], key: usize) -> Verdict {
    classify(ledsvc::resolve(map, layers, key))
}

/// Which keys have rapid trigger in auto mode with these layers on.
pub fn allow_mask(map: &Keymap, layers: &[u8]) -> [bool; NUM_KEYS] {
    let mut m = [false; NUM_KEYS];
    for (k, a) in m.iter_mut().enumerate() {
        *a = verdict(map, layers, k).on;
    }
    m
}
