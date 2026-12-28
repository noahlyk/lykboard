//! Parity with keymux's layer engine, step by step: `tests/golden/keymux_layers.txt` is written by keymux
//! (`src/event_processor/lykboard_parity_tests.rs` in the keymux repository, `UPDATE_GOLDEN=1 cargo test --lib
//! lykboard_parity`) from its own `KeymapProcessor` on the same keymap, and copied here unchanged. This test replays
//! every scenario's steps through the board's engine and must print exactly what keymux printed.
//!
//! The keymap (keymux names): `KC_RALT` is Fn (`MO("fn")`, priority 2), `KC_LALT` holds nav (priority 1), `KC_F9`
//! toggles nohrm, `KC_F10` is `TO("nohrm")`; on Fn, `KC_GRV` is the game mode key (`KC_F24`). A press of it toggles
//! the game mode once: keymux's `set_game_mode` (only the base remaps change), the board's typing / gaming switch
//! (the gaming base layer, the same engine state: `ProfileService::sync_keyboard` keeps the layers).

#![allow(clippy::cast_possible_truncation, clippy::format_push_string)]

use keyengine::Hand;
use keyengine::engine::{Action, Engine, ExtraAction, Keymap, Sink, Timing};
use keyengine::layers::{LayerId, MAX_LAYERS};
use keyengine::mt::MtConfig;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NoExtra;

impl ExtraAction for NoExtra {
    fn is_key_like(&self) -> bool {
        false
    }
}

/// The physical keys, by keymux source keycode.
const KEYS: [&str; 8] = [
    "KC_RALT", "KC_LALT", "KC_F9", "KC_F10", "KC_GRV", "KC_A", "KC_H", "KC_W",
];
/// Output usages (HID) and their keymux names.
const USAGES: [(u8, &str); 12] = [
    (0x04, "KC_A"),
    (0x0B, "KC_H"),
    (0x1A, "KC_W"),
    (0x14, "KC_Q"),
    (0x1D, "KC_Z"),
    (0x29, "KC_ESC"),
    (0x50, "KC_LEFT"),
    (0x4A, "KC_HOME"),
    (0x52, "KC_UP"),
    (0xE3, "KC_LGUI"),
    (0xE0, "KC_LCTL"),
    (0x73, "KC_F24"),
];
const F24: u8 = 0x73;
const BASE: LayerId = 0;
const FN: LayerId = 1;
const NAV: LayerId = 2;
const NOHRM: LayerId = 3;

fn usage(name: &str) -> u8 {
    USAGES
        .iter()
        .find(|u| u.1 == name)
        .unwrap_or_else(|| panic!("{name}"))
        .0
}

fn name(u: u8) -> &'static str {
    USAGES.iter().find(|x| x.0 == u).unwrap().1
}

fn key(name: &str) -> u8 {
    KEYS.iter()
        .position(|k| *k == name)
        .unwrap_or_else(|| panic!("{name}")) as u8
}

struct Map {
    game: bool,
}

impl Keymap<NoExtra> for Map {
    fn layer_count(&self) -> usize {
        4
    }

    fn action(&self, layer: LayerId, k: u8) -> Action<NoExtra> {
        let kc = |n: &str| Action::Key(usage(n));
        match (layer, KEYS[k as usize]) {
            (BASE, "KC_RALT") => Action::Mo(FN),
            (BASE, "KC_LALT") => Action::Mo(NAV),
            (BASE, "KC_F9") => Action::Tg(NOHRM),
            (BASE, "KC_F10") => Action::To(NOHRM),
            (BASE, "KC_GRV") => kc("KC_ESC"),
            // the gaming base layer: the game mode remaps over the base
            (BASE, "KC_A") if self.game => kc("KC_Z"),
            (BASE, "KC_W") if self.game => kc("KC_UP"),
            (BASE, n) => kc(n),
            (FN, "KC_GRV") => kc("KC_F24"),
            (FN, "KC_H") => kc("KC_LEFT"),
            (FN, "KC_A") => kc("KC_LGUI"),
            (NAV, "KC_H") => kc("KC_HOME"),
            (NAV, "KC_A") => kc("KC_LCTL"),
            (NOHRM, "KC_A") => kc("KC_Q"),
            _ => Action::Transparent,
        }
    }

    fn hand(&self, _: u8) -> Hand {
        Hand::Unknown
    }
}

#[derive(Default)]
struct Out(Vec<(u8, bool)>);

impl Sink<NoExtra> for Out {
    fn key(&mut self, usage: u8, down: bool, _: bool) {
        self.0.push((usage, down));
    }

    fn tap(&mut self, usage: u8) {
        self.0.push((usage, true));
        self.0.push((usage, false));
    }

    fn extra(&mut self, _: u8, _: NoExtra, _: bool) {}
}

const PRIORITY: [u8; MAX_LAYERS] = [0, 2, 1, 1, 1, 1, 1, 1];

/// The board's engine on the golden file's steps, printed as keymux prints them.
fn replay(golden: &str) -> String {
    let mut out = String::new();
    let mut state = None;
    for line in golden.lines() {
        if let Some(scenario) = line.strip_prefix("scenario ") {
            state = Some((
                Engine::<NoExtra, 8>::new(4, PRIORITY, MtConfig::DEFAULT, Timing::DEFAULT),
                Map { game: false },
                0u32,
            ));
            out.push_str(line);
            out.push('\n');
            let _ = scenario;
            continue;
        }
        let (e, map, t) = state.as_mut().expect("a step before its scenario");
        let step = line.split(" =>").next().unwrap();
        let (down, k) = (step.starts_with('+'), key(&step[1..]));
        *t += 10;
        let mut sink = Out::default();
        if down {
            e.press(map, k, *t, &mut sink);
        } else {
            e.release(map, k, *t, &mut sink);
        }
        let mut said = Vec::new();
        for (u, d) in sink.0 {
            if u == F24 {
                if d {
                    map.game = !map.game;
                    // the typing / gaming switch: the other slot's settings, the layers kept
                    e.configure(4, PRIORITY, MtConfig::DEFAULT, Timing::DEFAULT);
                    said.push(format!("game {}", if map.game { "on" } else { "off" }));
                }
            } else {
                said.push(format!("{}{}", if d { '+' } else { '-' }, name(u)));
            }
        }
        out.push_str(&format!("{step} => {}\n", said.join(" ")));
    }
    out
}

#[test]
fn the_board_gives_keymux_s_events_for_every_step() {
    let golden = include_str!("golden/keymux_layers.txt");
    let got = replay(golden);
    for (n, (g, w)) in got.lines().zip(golden.lines()).enumerate() {
        assert_eq!(g, w, "line {}", n + 1);
    }
    assert_eq!(got, golden);
}
