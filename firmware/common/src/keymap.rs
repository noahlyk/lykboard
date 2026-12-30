//! The keymap: the default tables from the locked layout (`layout/layout.html`, a QWERTY base layer, a small Fn
//! layer and the mouse layer) and the `Keyboard` that runs a key's action.
//!
//! The **defaults** follow the layout page's rules: every key is a plain key (no tap-hold, double-tap or
//! tap-dance), Fn is a flat key held by the right pinky, and the Fn layer holds only things the board has no key
//! for, with one deliberate exception: modifiers. A S D F are Super, Alt, Ctrl, Shift and `;` is Super on the Fn
//! layer (the keymux home-row order), plain modifiers while Fn is held. Keys without an Fn binding fall through to
//! their base action. Bindings are written by key id, resolved against the generated key table at compile time (an
//! unknown id, a duplicate or a key left unbound is a build error); the tests compare every binding with the legends
//! in `pcb/layout.json`.
//!
//! At run time each profile slot has its own `keymaps::Keymap` (6 layers, editable over HID and saved in flash),
//! which starts as these tables: layer 0 = `BASE`, 1 = `FN_LAYER`, 2 = `MOUSE_LAYER`, 3-5 empty, plus that slot's
//! profile keys (`slot_defaults`). Those keymaps may use
//! everything keymux has (MO / TG / TO with priorities, mod-tap, tap-dance, one-shot modifiers, keys with
//! modifiers), run by `keyengine`. **The action is latched when a key goes down**: releasing Fn before H sends the
//! release of Left, never a stray H, and a layer change never changes a key that is already down.

use crate::hid::{ConsumerReport, NkroReport, consumer as c, key as k};
use crate::keymaps::{
    Extra, Keymap, LAYER_BASE, LAYER_CMD, LAYER_FN, LAYER_MOUSE, LAYER_NAV, LAYER_NOHRM,
};
use crate::keytable::{NUM_KEYS, key_index};
use crate::knob::{self, KnobInput, codes};
use crate::mouse::{MouseAction, MouseInput};
use keyengine::Ms as Millis;
use keyengine::buf::Buf;
pub use keyengine::engine::Sub;
use keyengine::engine::{Engine, Sink};
use keyengine::queue::OutQueue;
pub use keyengine::{held_layer, layer_hold};

/// What a key does on one layer. The default tables use only the first group (no dual-role keys); the rest are
/// for keymaps edited at run time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Keyboard page usage (modifiers included, 0xE0-0xE7).
    Key(u8),
    /// Consumer page usage (media, brightness, launch keys).
    Consumer(u16),
    /// The Fn layer key.
    Fn,
    /// Reboot into the DFU bootloader.
    Bootloader,
    /// Flip W A S D between keys and the analog left stick (the engine does it; see `extras`). Acts once, when the
    /// key goes down.
    ToggleWasd,
    /// The mouse layer key (`MOUSE_BINDINGS`): the layer is on while it is down, for keys pressed meanwhile.
    MouseLayer,
    /// A mouse key: pointer, wheel or button (`mouse`). Pointer and wheel speed follow the key's depth.
    Mouse(MouseAction),
    /// Fall through to the layer below (the base layer: nothing).
    Transparent,
    /// Nothing.
    NoOp,
    /// A keyboard usage with modifiers (HID modifier byte: bit 0 Left Ctrl .. bit 7 Right GUI), e.g. Ctrl+C.
    KeyMods(u8, u8),
    /// Layer on while held.
    Mo(u8),
    /// Layer toggled at key-down.
    Tg(u8),
    /// Every other layer off, this one on (`To(0)`: back to base).
    To(u8),
    /// Tap usage, hold usage (keymux `MT`).
    ModTap(u8, u8),
    /// Tap (or hold past the term), double tap (keymux `DT`).
    TapDance(Sub, Sub),
    /// One-shot modifier usage (keymux `OSM`).
    OneShot(u8),
    /// Sends command id to the host (keymux maps the id to a command); nothing else.
    Cmd(u16),
    /// On-board profile toggle: switch to the slot (at once; keys that are down keep what they latched), leave every
    /// layer but the given one and the layers held keys are holding (0: the base alone), and keep the host from
    /// switching until the next on-board toggle or a focus change. Slot 1 (typing) means the base: gaming while the
    /// game mode is on.
    Profile(u8, u8),
    /// Of this usage and the opposing one, the one pressed last is the only one down (keymux `SOCD`).
    Socd(u8, u8),
    /// The game mode on or off (keymux's follows the focused window; this is the stand-in without a host).
    GameMode,
    /// An LED control (`led::TOGGLE`, `BRIGHTNESS_UP`, `BRIGHTNESS_DOWN`, `NEXT_MODE`, `DEPTH_VIEW`); acts once, at
    /// key-down.
    Led(u8),
    /// One end of an analog knob (`knob::KNOBS`, by `knob::codes`): steps whose rate follows the key's depth.
    Knob(u8),
}

/// The `Action::Led` codes.
pub mod led {
    /// LEDs on or off (the master switch).
    pub const TOGGLE: u8 = 0;
    pub const BRIGHTNESS_UP: u8 = 1;
    pub const BRIGHTNESS_DOWN: u8 = 2;
    /// The next mode (solid, reactive, breathe, dark, wave, aurora, ripple, then solid again).
    pub const NEXT_MODE: u8 = 3;
    /// The depth view on or off (every key shows its travel, red to green; RAM only, off at power-up).
    pub const DEPTH_VIEW: u8 = 4;
    pub const COUNT: u8 = 5;
    pub const NAMES: [&str; COUNT as usize] = ["toggle", "up", "down", "mode", "depth"];
}

use Action::{
    Bootloader as BOOT, Consumer as Cc, Fn as FN_KEY, Key as K, Knob as Kn, Mouse as Ms,
    MouseLayer as MOUSE, ToggleWasd as WASD,
};

/// (key id, base action, Fn-layer action). `None` on the Fn layer = transparent (base action).
const BINDINGS: &[(&str, Action, Option<Action>)] = &[
    // Row 1: the base-profile key, F1-F11 and the steno key; Fn: the media and system keys stay on the F row;
    // volume and brightness are analog knobs. The top-left key types nothing: it goes to the base profile (typing,
    // or gaming with the game mode on) and out of every layer, in every profile, so it is the one key that is
    // guaranteed not to be steno. The top-right key enters steno (F12 with Fn).
    ("R1C1", Action::Profile(1, 0), None),
    ("R1C2", K(k::F1), Some(Cc(c::MUTE))),
    ("R1C3", K(k::F2), Some(Kn(codes::VOL_DOWN))),
    ("R1C4", K(k::F3), Some(Kn(codes::VOL_UP))),
    ("R1C5", K(k::F4), Some(Cc(c::PREV_TRACK))),
    ("R1C6", K(k::F5), Some(Cc(c::PLAY_PAUSE))),
    ("R1C7", K(k::F6), Some(Cc(c::NEXT_TRACK))),
    ("R1C8", K(k::F7), Some(Kn(codes::BRI_DOWN))),
    ("R1C9", K(k::F8), Some(Kn(codes::BRI_UP))),
    ("R1C10", K(k::F9), Some(K(k::PRINT_SCREEN))),
    ("R1C11", K(k::F10), Some(K(k::SCROLL_LOCK))),
    ("R1C12", K(k::F11), Some(K(k::PAUSE))),
    ("R1C13", Action::Profile(2, 0), Some(K(k::F12))),
    // Row 2: number row; Fn: F13-F24.
    ("R2C1", K(k::GRAVE), None),
    ("R2C2", K(k::N1), Some(K(k::F13))),
    ("R2C3", K(k::N2), Some(K(k::F14))),
    ("R2C4", K(k::N3), Some(K(k::F15))),
    ("R2C5", K(k::N4), Some(K(k::F16))),
    ("R2C6", K(k::N5), Some(K(k::F17))),
    ("R2C7", K(k::N6), Some(K(k::F18))),
    ("R2C8", K(k::N7), Some(K(k::F19))),
    ("R2C9", K(k::N8), Some(K(k::F20))),
    ("R2C10", K(k::N9), Some(K(k::F21))),
    ("R2C11", K(k::N0), Some(K(k::F22))),
    ("R2C12", K(k::MINUS), Some(K(k::F23))),
    ("R2C13", K(k::EQUAL), Some(K(k::F24))),
    // Row 3: Tab, QWERTY; Fn: transport on Q to T (left hand), Home above Left, End above Right, Insert, Zoom out and in on [ ].
    ("R3C1", MOUSE, Some(K(k::TAB))),
    ("R3C2", K(k::Q), Some(Cc(c::REWIND))),
    ("R3C3", K(k::W), Some(Cc(c::STOP))),
    ("R3C4", K(k::E), Some(Cc(c::FAST_FORWARD))),
    ("R3C5", K(k::R), Some(Cc(c::EJECT))),
    ("R3C6", K(k::T), Some(Cc(c::RECORD))),
    ("R3C7", K(k::Y), Some(K(k::HOME))),
    ("R3C8", K(k::U), None),
    ("R3C9", K(k::I), None),
    ("R3C10", K(k::O), Some(K(k::END))),
    ("R3C11", K(k::P), Some(K(k::INSERT))),
    ("R3C12", K(k::LBRACKET), Some(Cc(c::AC_ZOOM_OUT))),
    ("R3C13", K(k::RBRACKET), Some(Cc(c::AC_ZOOM_IN))),
    // Row 4: Esc (Caps Lock with Fn), home row; Fn: modifiers on A S D F and ; (the keymux order), arrows on H J K L, lock screen on backslash.
    ("R4C1", K(k::ESC), Some(K(k::CAPS_LOCK))),
    ("R4C2", K(k::A), Some(K(k::LGUI))),
    ("R4C3", K(k::S), Some(K(k::LALT))),
    ("R4C4", K(k::D), Some(K(k::LCTRL))),
    ("R4C5", K(k::F), Some(K(k::LSHIFT))),
    ("R4C6", K(k::G), Some(WASD)),
    ("R4C7", K(k::H), Some(K(k::LEFT))),
    ("R4C8", K(k::J), Some(K(k::DOWN))),
    ("R4C9", K(k::K), Some(K(k::UP))),
    ("R4C10", K(k::L), Some(K(k::RIGHT))),
    ("R4C11", K(k::SEMICOLON), Some(K(k::RGUI))),
    ("R4C12", K(k::QUOTE), None),
    ("R4C13", K(k::BACKSLASH), Some(Cc(c::AL_LOCK))),
    // Row 5: Shift, bottom letter row, Shift, PgUp; Fn: apps on Z to V, bootloader on B, the browser toolbar under the arrows on N M , . /.
    ("R5C1", K(k::LSHIFT), None),
    ("R5C2", K(k::Z), Some(Cc(c::AL_EMAIL))),
    ("R5C3", K(k::X), Some(Cc(c::AL_FILE_BROWSER))),
    ("R5C4", K(k::C), Some(Cc(c::AL_CALCULATOR))),
    ("R5C5", K(k::V), Some(Cc(c::AL_TASK_MANAGER))),
    ("R5C6", K(k::B), Some(BOOT)),
    ("R5C7", K(k::N), Some(Cc(c::AC_BACK))),
    ("R5C8", K(k::M), Some(Cc(c::AC_FORWARD))),
    ("R5C9", K(k::COMMA), Some(Cc(c::AC_REFRESH))),
    ("R5C10", K(k::DOT), Some(Cc(c::AC_SEARCH))),
    ("R5C11", K(k::SLASH), Some(Cc(c::AC_HOME))),
    ("R5C12", K(k::RSHIFT), None),
    // Fn+PgUp is the Application (menu) key, parked where the Fn layer had nothing (it was on the top-right key).
    ("R5C13", K(k::PAGE_UP), Some(K(k::APPLICATION))),
    // Row 6: Ctrl Super Alt | Alt Fn Ctrl PgDn. No right Super.
    ("R6C1", K(k::LCTRL), None),
    ("R6C2", K(k::LGUI), None),
    ("R6C3", K(k::LALT), None),
    ("R6C10", K(k::RALT), None),
    ("R6C11", FN_KEY, None),
    ("R6C12", K(k::RCTRL), None),
    ("R6C13", K(k::PAGE_DOWN), None),
    // Tilted thumb pairs, left to right: Space Enter | Del Bksp (steno A O | E U).
    ("T1", K(k::SPACE), None),
    ("T2", K(k::ENTER), None),
    ("T3", K(k::DELETE), None),
    ("T4", K(k::BACKSPACE), None),
];

/// The mouse layer, on while the left-hand Tab key is held (Tab itself types on the Fn layer). Only these keys
/// change, the rest of the board types as usual, and the Fn layer still wins while Fn is held. Right hand moves and
/// scrolls, left hand clicks: H J K L move the pointer (the arrow order), Y U I O pan left, scroll down, scroll up,
/// pan right, and F D S are the left, right and middle buttons with A and G as back and forward.
///
/// Like every layer here it is decided when a key goes DOWN (`Keyboard::press` latches the action): a mouse key
/// keeps being a mouse key, with its depth still setting the speed, after the layer key is let go, until that key
/// itself comes up; and a key already down when the layer key is pressed keeps its own action. The layer key has no
/// second role by time.
const MOUSE_BINDINGS: &[(&str, MouseAction)] = &[
    ("R4C7", MouseAction::Left),
    ("R4C8", MouseAction::Down),
    ("R4C9", MouseAction::Up),
    ("R4C10", MouseAction::Right),
    ("R3C7", MouseAction::PanLeft),
    ("R3C8", MouseAction::WheelDown),
    ("R3C9", MouseAction::WheelUp),
    ("R3C10", MouseAction::PanRight),
    ("R4C5", MouseAction::Button(1)),
    ("R4C4", MouseAction::Button(2)),
    ("R4C3", MouseAction::Button(3)),
    ("R4C2", MouseAction::Button(4)),
    ("R4C6", MouseAction::Button(5)),
];

const fn build_mouse_layer() -> [Option<Action>; NUM_KEYS] {
    let mut layer = [None; NUM_KEYS];
    let mut i = 0;
    while i < MOUSE_BINDINGS.len() {
        let Some(idx) = key_index(MOUSE_BINDINGS[i].0) else {
            panic!("mouse layer names a key id that is not in pcb/layout.json");
        };
        assert!(layer[idx].is_none(), "mouse layer binds the same key twice");
        layer[idx] = Some(Ms(MOUSE_BINDINGS[i].1));
        i += 1;
    }
    layer
}

/// Mouse layer, by key index; `None` falls through to `BASE`.
pub const MOUSE_LAYER: [Option<Action>; NUM_KEYS] = build_mouse_layer();

const fn build_layers() -> ([Action; NUM_KEYS], [Option<Action>; NUM_KEYS]) {
    let mut base = [K(0); NUM_KEYS];
    let mut fnl = [None; NUM_KEYS];
    let mut bound = [false; NUM_KEYS];
    let mut i = 0;
    while i < BINDINGS.len() {
        let Some(idx) = key_index(BINDINGS[i].0) else {
            panic!("keymap names a key id that is not in pcb/layout.json");
        };
        assert!(!bound[idx], "keymap binds the same key twice");
        bound[idx] = true;
        base[idx] = BINDINGS[i].1;
        fnl[idx] = BINDINGS[i].2;
        i += 1;
    }
    let mut j = 0;
    while j < NUM_KEYS {
        assert!(bound[j], "a key in pcb/layout.json has no keymap binding");
        j += 1;
    }
    (base, fnl)
}

const LAYERS: ([Action; NUM_KEYS], [Option<Action>; NUM_KEYS]) = build_layers();
/// Base layer, by key index.
pub const BASE: [Action; NUM_KEYS] = LAYERS.0;
/// Fn layer, by key index; `None` falls through to `BASE`.
pub const FN_LAYER: [Option<Action>; NUM_KEYS] = LAYERS.1;

/// One default that differs from the common tables: (layer, key id, action).
pub type SlotDefault = (u8, &'static str, Action);

// ---- The default profiles follow the owner's keymux config (base layer with the Glove80 overrides, its layers,
// `game_mode` and steno keys). `docs/USAGE.md` has the tables; `hands/tests/parity.rs` pins the behaviour. ----

use Action::{Cmd, GameMode, ModTap as Mt, NoOp, Socd};

/// "Back to base": every layer off, in typing, or in gaming while the game mode is on.
const P_BASE: Action = Action::Profile(1, 0);
/// From steno, F9 goes to the base slot with the layer without home-row mods on.
const P_NOHRM: Action = Action::Profile(1, LAYER_NOHRM);

const B: u8 = LAYER_BASE;
const NAV: u8 = LAYER_NAV;
const NH: u8 = LAYER_NOHRM;
const CMDS: u8 = LAYER_CMD;

/// The key left of Q: tap Tab, hold the mouse layer, by the mod-tap rules. Gaming has plain Tab (keymux's game mode
/// leaves Tab alone, so it is Tab there).
const TAB_MOUSE: Action = Mt(k::TAB, layer_hold(LAYER_MOUSE));

/// Home-row mods of the right hand (keymux keeps these in game mode).
const HRM_RIGHT: [SlotDefault; 4] = [
    (B, "R4C8", Mt(k::J, k::RSHIFT)),
    (B, "R4C9", Mt(k::K, k::RCTRL)),
    (B, "R4C10", Mt(k::L, k::RALT)),
    (B, "R4C11", Mt(k::SEMICOLON, k::RGUI)),
];
const HRM_LEFT: [SlotDefault; 4] = [
    (B, "R4C2", Mt(k::A, k::LGUI)),
    (B, "R4C3", Mt(k::S, k::LALT)),
    (B, "R4C4", Mt(k::D, k::LCTRL)),
    (B, "R4C5", Mt(k::F, k::LSHIFT)),
];

/// keymux `game_mode` on the left hand: W/S and A/D are SOCD pairs; F and left Alt are plain, as the common tables
/// have them.
const GAME_KEYS: [SlotDefault; 4] = [
    (B, "R3C3", Socd(k::W, k::S)),
    (B, "R4C3", Socd(k::S, k::W)),
    (B, "R4C2", Socd(k::A, k::D)),
    (B, "R4C4", Socd(k::D, k::A)),
];

/// The nav layer (held by the left Alt key). Y U I O scroll in the directions of H J K L (analog, `knob`). The command
/// key sends id 1.
const NAV_LAYER: [SlotDefault; 19] = [
    (NAV, "R4C2", K(k::LGUI)),
    (NAV, "R4C3", K(k::LALT)),
    (NAV, "R4C4", K(k::LCTRL)),
    (NAV, "R4C5", K(k::LSHIFT)),
    (NAV, "R4C7", K(k::LEFT)),
    (NAV, "R4C8", K(k::DOWN)),
    (NAV, "R4C9", K(k::UP)),
    (NAV, "R4C10", K(k::RIGHT)),
    (NAV, "R3C9", Kn(codes::SCROLL_UP)),
    (NAV, "R3C8", Kn(codes::SCROLL_DOWN)),
    (NAV, "R3C7", Kn(codes::SCROLL_LEFT)),
    (NAV, "R3C10", Kn(codes::SCROLL_RIGHT)),
    (NAV, "R3C11", K(k::DELETE)),
    (NAV, "R5C7", K(k::DELETE)),
    (NAV, "R5C8", K(k::ENTER)),
    (NAV, "R5C9", Cc(c::VOLUME_DOWN)),
    (NAV, "R5C10", Cc(c::VOLUME_UP)),
    (NAV, "R5C11", Cc(c::MUTE)),
    (NAV, "T4", Cmd(1)),
];

/// The layer without home-row mods (F9): F9 types F9, the top-left key leaves it (and goes to the base profile).
const NOHRM_LAYER: [SlotDefault; 10] = [
    (NH, "R4C2", K(k::A)),
    (NH, "R4C3", K(k::S)),
    (NH, "R4C4", K(k::D)),
    (NH, "R4C5", K(k::F)),
    (NH, "R4C8", K(k::J)),
    (NH, "R4C9", K(k::K)),
    (NH, "R4C10", K(k::L)),
    (NH, "R4C11", K(k::SEMICOLON)),
    (NH, "R1C10", K(k::F9)),
    (NH, "R1C1", P_BASE),
];

/// The command layer (held by the right Shift key): Space, Bksp, a-z, 1-9, 0 send ids 2-39 to the host. What an id
/// does is the host's business; without one nothing happens.
const CMD_LAYER: [SlotDefault; 38] = [
    (CMDS, "T1", Cmd(2)),
    (CMDS, "T4", Cmd(3)),
    (CMDS, "R4C2", Cmd(4)),   // a
    (CMDS, "R5C6", Cmd(5)),   // b
    (CMDS, "R5C4", Cmd(6)),   // c
    (CMDS, "R4C4", Cmd(7)),   // d
    (CMDS, "R3C4", Cmd(8)),   // e
    (CMDS, "R4C5", Cmd(9)),   // f
    (CMDS, "R4C6", Cmd(10)),  // g
    (CMDS, "R4C7", Cmd(11)),  // h
    (CMDS, "R3C9", Cmd(12)),  // i
    (CMDS, "R4C8", Cmd(13)),  // j
    (CMDS, "R4C9", Cmd(14)),  // k
    (CMDS, "R4C10", Cmd(15)), // l
    (CMDS, "R5C8", Cmd(16)),  // m
    (CMDS, "R5C7", Cmd(17)),  // n
    (CMDS, "R3C10", Cmd(18)), // o
    (CMDS, "R3C11", Cmd(19)), // p
    (CMDS, "R3C2", Cmd(20)),  // q
    (CMDS, "R3C5", Cmd(21)),  // r
    (CMDS, "R4C3", Cmd(22)),  // s
    (CMDS, "R3C6", Cmd(23)),  // t
    (CMDS, "R3C8", Cmd(24)),  // u
    (CMDS, "R5C5", Cmd(25)),  // v
    (CMDS, "R3C3", Cmd(26)),  // w
    (CMDS, "R5C3", Cmd(27)),  // x
    (CMDS, "R3C7", Cmd(28)),  // y
    (CMDS, "R5C2", Cmd(29)),  // z
    (CMDS, "R2C2", Cmd(30)),
    (CMDS, "R2C3", Cmd(31)),
    (CMDS, "R2C4", Cmd(32)),
    (CMDS, "R2C5", Cmd(33)),
    (CMDS, "R2C6", Cmd(34)),
    (CMDS, "R2C7", Cmd(35)),
    (CMDS, "R2C8", Cmd(36)),
    (CMDS, "R2C9", Cmd(37)),
    (CMDS, "R2C10", Cmd(38)),
    (CMDS, "R2C11", Cmd(39)),
];

/// The LED keys, on the Fn layer of every slot (keys whose Fn legend is empty, so no existing binding changes): Fn+U
/// brightness down, Fn+I brightness up, Fn+' next mode, Fn+` LEDs on / off.
pub const LED_KEYS: [SlotDefault; 4] = [
    (LAYER_FN, "R3C8", Action::Knob(codes::LED_DOWN)),
    (LAYER_FN, "R3C9", Action::Knob(codes::LED_UP)),
    (LAYER_FN, "R4C12", Action::Led(led::NEXT_MODE)),
    (LAYER_FN, "R2C1", Action::Led(led::TOGGLE)),
];

/// What typing and gaming share. The top-left key (the base profile, in the common tables), the steno key at the
/// top right (common tables too) and Fn+Esc (Caps Lock, common tables) need no entry here; F8 and F10 are plain.
const BASE_KEYS: [SlotDefault; 4] = [
    (B, "R1C2", P_BASE),
    (B, "R1C10", Action::To(LAYER_NOHRM)),
    (B, "R5C12", Action::Mo(LAYER_CMD)),
    (LAYER_FN, "R1C1", GameMode),
];

const TYPING_OWN: [SlotDefault; 2] = [(B, "R3C1", TAB_MOUSE), (B, "R6C3", Action::Mo(LAYER_NAV))];

const GAMING_OWN: [SlotDefault; 1] = [(B, "R3C1", K(k::TAB))];

/// keymux swallows every key of a steno layer that neither strokes nor is remapped on it. The Fn key and the
/// Tab / mouse key stay (the board's own). F1 and the top-left key leave to the base profile (the top-left key is
/// the one that always does); Esc, F8, F10 and the top-right key do nothing here.
const STENO_DEFAULTS: &[SlotDefault] = &[
    (B, "R1C1", P_BASE),
    (B, "R1C2", P_BASE),
    (B, "R1C3", NoOp),
    (B, "R1C4", NoOp),
    (B, "R1C5", NoOp),
    (B, "R1C6", NoOp),
    (B, "R1C7", NoOp),
    (B, "R1C8", NoOp),
    (B, "R1C9", NoOp),
    (B, "R1C10", P_NOHRM),
    (B, "R1C11", NoOp),
    (B, "R1C12", NoOp),
    (B, "R1C13", NoOp),
    (B, "R2C1", NoOp),
    (B, "R2C12", NoOp),
    (B, "R2C13", NoOp),
    (B, "R3C1", TAB_MOUSE),
    (B, "R3C13", NoOp),
    (B, "R4C1", NoOp),
    (B, "R4C13", NoOp),
    (B, "R5C1", NoOp),
    (B, "R5C2", NoOp),
    (B, "R5C3", NoOp),
    (B, "R5C4", NoOp),
    (B, "R5C5", NoOp),
    (B, "R5C6", NoOp),
    (B, "R5C7", NoOp),
    (B, "R5C8", NoOp),
    (B, "R5C9", NoOp),
    (B, "R5C10", NoOp),
    (B, "R5C11", NoOp),
    (B, "R5C12", NoOp),
    (B, "R5C13", NoOp),
    (B, "R6C1", NoOp),
    (B, "R6C2", NoOp),
    (B, "R6C3", NoOp),
    (B, "R6C10", NoOp),
    (B, "R6C12", NoOp),
    (B, "R6C13", NoOp),
    (LAYER_FN, "R1C1", GameMode),
];

/// The raw profile: the common tables on the base layer and nothing else. No layers (the Fn key turns an empty one
/// on), no mod-tap, home-row mods or tap-dance, no nav, mouse or command layer, no SOCD, no game mode, no LED keys,
/// no steno. Tab is Tab, the top-right key is F12, the top-left key leaves for the base profile. Everything else
/// that leaves raw is the Fn+Space gesture (`rawgesture`).
const RAW_BASE: [SlotDefault; 2] = [(B, "R3C1", K(k::TAB)), (B, "R1C13", K(k::F12))];

/// What profile slot `slot` (`profile::SLOT_NAMES`) has on top of the common tables, in groups. Slots beyond the
/// last get typing's.
pub const fn slot_defaults(slot: usize) -> &'static [&'static [SlotDefault]] {
    match slot {
        0 => &[
            &LED_KEYS,
            &BASE_KEYS,
            &GAMING_OWN,
            &GAME_KEYS,
            &HRM_RIGHT,
            &NOHRM_LAYER,
            &CMD_LAYER,
        ],
        2 => &[STENO_DEFAULTS, &LED_KEYS],
        3 => &[&RAW_BASE],
        _ => &[
            &LED_KEYS,
            &BASE_KEYS,
            &TYPING_OWN,
            &HRM_LEFT,
            &HRM_RIGHT,
            &NAV_LAYER,
            &NOHRM_LAYER,
            &CMD_LAYER,
        ],
    }
}

/// The action a key produces when pressed now, with the mouse layer off (common tables, no slot defaults).
pub const fn resolve(key: usize, fn_held: bool) -> Action {
    resolve_layers(key, fn_held, false)
}

/// The action a key produces when pressed now: Fn layer first, then the mouse layer if it is on, then the base.
pub const fn resolve_layers(key: usize, fn_held: bool, mouse_on: bool) -> Action {
    if fn_held && let Some(a) = FN_LAYER[key] {
        return a;
    }
    if mouse_on && let Some(a) = MOUSE_LAYER[key] {
        return a;
    }
    BASE[key]
}

/// The legend `layout/layout.html` prints for an action (used by tests and the calibration tool).
pub const fn legend(a: Action) -> &'static str {
    match a {
        Action::Fn => "Fn",
        Action::Led(c) => match c {
            led::TOGGLE => "LED",
            led::BRIGHTNESS_UP => "LED+",
            led::BRIGHTNESS_DOWN => "LED-",
            led::NEXT_MODE => "LEDm",
            led::DEPTH_VIEW => "LEDd",
            _ => "?",
        },
        Action::Bootloader => "Boot",
        Action::ToggleWasd => "Wasd",
        Action::MouseLayer => "Mouse",
        Action::Mouse(m) => match m {
            MouseAction::Left => "M\u{2190}",
            MouseAction::Right => "M\u{2192}",
            MouseAction::Up => "M\u{2191}",
            MouseAction::Down => "M\u{2193}",
            MouseAction::WheelUp => "Wh\u{2191}",
            MouseAction::WheelDown => "Wh\u{2193}",
            MouseAction::PanLeft => "Wh\u{2190}",
            MouseAction::PanRight => "Wh\u{2192}",
            MouseAction::Button(_) => "Btn",
        },
        Action::Knob(c) => match knob::find(c) {
            Some((k, end)) => knob::KNOBS[k].legends[end],
            None => "?",
        },
        Action::Consumer(u) => match u {
            c::MUTE => "Mute",
            c::VOLUME_DOWN => "Vol-",
            c::VOLUME_UP => "Vol+",
            c::PREV_TRACK => "Prev",
            c::PLAY_PAUSE => "Play",
            c::NEXT_TRACK => "Next",
            c::BRIGHTNESS_DOWN => "Br-",
            c::BRIGHTNESS_UP => "Br+",
            c::AL_LOCK => "Lock",
            c::AL_CALCULATOR => "Calc",
            c::AL_EMAIL => "Mail",
            c::AL_FILE_BROWSER => "Files",
            c::AC_HOME => "Web",
            c::STOP => "Stop",
            c::REWIND => "Rew",
            c::FAST_FORWARD => "FF",
            c::EJECT => "Eject",
            c::RECORD => "Rec",
            c::AC_BACK => "Back",
            c::AC_FORWARD => "Fwd",
            c::AC_REFRESH => "Reload",
            c::AC_SEARCH => "Search",
            c::AC_ZOOM_IN => "Zoom+",
            c::AC_ZOOM_OUT => "Zoom-",
            c::AL_TASK_MANAGER => "Tasks",
            _ => "?",
        },
        Action::Key(u) | Action::KeyMods(u, _) => key_legend(u),
        Action::Transparent => "",
        Action::NoOp => "-",
        Action::Mo(_) => "MO",
        Action::Tg(_) => "TG",
        Action::To(_) => "TO",
        Action::ModTap(t, _) => key_legend(t),
        Action::TapDance(..) => "DT",
        Action::OneShot(_) => "OSM",
        Action::Cmd(_) => "Cmd",
        Action::Profile(0, _) => "Game",
        Action::Profile(1, _) => "Base",
        Action::Profile(2, _) => "Steno",
        Action::Profile(3, _) => "Raw",
        Action::Profile(..) => "Prof",
        Action::Socd(u, _) => key_legend(u),
        Action::GameMode => "Game",
    }
}

const fn key_legend(u: u8) -> &'static str {
    const LETTERS: [&str; 26] = [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R",
        "S", "T", "U", "V", "W", "X", "Y", "Z",
    ];
    const DIGITS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
    const FKEYS: [&str; 12] = [
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
    ];
    const FKEYS_HI: [&str; 12] = [
        "F13", "F14", "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
    ];
    match u {
        k::A..=k::Z => LETTERS[(u - k::A) as usize],
        k::N1..=k::N0 => DIGITS[(u - k::N1) as usize],
        k::F1..=k::F12 => FKEYS[(u - k::F1) as usize],
        k::F13..=k::F24 => FKEYS_HI[(u - k::F13) as usize],
        k::ENTER => "Enter",
        k::ESC => "Esc",
        k::BACKSPACE => "Bksp",
        k::TAB => "Tab",
        k::SPACE => "Space",
        k::MINUS => "-",
        k::EQUAL => "=",
        k::LBRACKET => "[",
        k::RBRACKET => "]",
        k::BACKSLASH => "\\",
        k::SEMICOLON => ";",
        k::QUOTE => "'",
        k::GRAVE => "`",
        k::COMMA => ",",
        k::DOT => ".",
        k::SLASH => "/",
        k::CAPS_LOCK => "Caps",
        k::PRINT_SCREEN => "PrtSc",
        k::SCROLL_LOCK => "ScrLk",
        k::PAUSE => "Pause",
        k::INSERT => "Ins",
        k::HOME => "Home",
        k::PAGE_UP => "PgUp",
        k::DELETE => "Del",
        k::END => "End",
        k::PAGE_DOWN => "PgDn",
        k::RIGHT => "\u{2192}",
        k::LEFT => "\u{2190}",
        k::DOWN => "\u{2193}",
        k::UP => "\u{2191}",
        k::NUM_LOCK => "NumLk",
        k::APPLICATION => "Menu",
        k::LCTRL | k::RCTRL => "Ctrl",
        k::LSHIFT | k::RSHIFT => "Shift",
        k::LALT | k::RALT => "Alt",
        k::LGUI | k::RGUI => "Super",
        _ => "?",
    }
}

/// Everything the host should currently see.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Reports {
    pub keyboard: NkroReport,
    pub consumer: ConsumerReport,
    /// The bootloader key is down: send empty reports, then reboot into DFU.
    pub bootloader: bool,
}

/// Something a key asks of the board or the host, besides keyboard output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardEvent {
    /// A `Cmd` key went down or up.
    Cmd { id: u16, down: bool },
    /// A `Profile` key went down.
    Profile(u8, u8),
    /// A `GameMode` key went down.
    GameMode,
    /// An `Led` key went down (the `led` code).
    Led(u8),
}

/// The common tables alone (`Keymap::plain`): the boot protocol's keymap, `Keyboard::press` and tests.
pub static DEFAULT_KEYMAP: Keymap = Keymap::plain();

/// Board actions held per key, the WASD toggle and the events for the board: the engine's `Sink`.
#[derive(Clone, Debug)]
struct Out {
    queue: OutQueue,
    extras: [Option<Extra>; NUM_KEYS],
    toggle: bool,
    mouse_held: u8,
    knob_held: u8,
    /// The knob keys pressed since `take_knobs`.
    knob_pressed: KnobInput,
    events: Buf<BoardEvent, 16>,
}

impl Sink<Extra> for Out {
    fn key(&mut self, usage: u8, down: bool, ordered: bool) {
        self.queue.event(usage, down, ordered);
    }

    fn tap(&mut self, usage: u8) {
        self.queue.tap(usage);
    }

    fn extra(&mut self, key: u8, x: Extra, down: bool) {
        let k = key as usize;
        if k >= NUM_KEYS {
            return;
        }
        if down {
            self.extras[k] = Some(x);
            match x {
                Extra::ToggleWasd => self.toggle = true,
                Extra::Mouse(_) => self.mouse_held += 1,
                Extra::Knob(u) => {
                    self.knob_held += 1;
                    if let Some((k, end)) = knob::find(u) {
                        self.knob_pressed.0[k].pressed[end] = Some(key);
                    }
                }
                Extra::Cmd(id) => {
                    self.events.push(BoardEvent::Cmd { id, down: true });
                }
                Extra::Profile(slot, layer) => {
                    self.events.push(BoardEvent::Profile(slot, layer));
                }
                Extra::GameMode => {
                    self.events.push(BoardEvent::GameMode);
                }
                Extra::Led(code) => {
                    self.events.push(BoardEvent::Led(code));
                }
                Extra::Consumer(_) | Extra::Bootloader => {}
            }
        } else {
            self.extras[k] = None;
            match x {
                Extra::Mouse(_) => self.mouse_held = self.mouse_held.saturating_sub(1),
                Extra::Knob(_) => self.knob_held = self.knob_held.saturating_sub(1),
                Extra::Cmd(id) => {
                    self.events.push(BoardEvent::Cmd { id, down: false });
                }
                _ => {}
            }
        }
    }
}

/// Pressed keys and what each latched when it went down, run through `keyengine` on the active keymap.
#[derive(Clone, Debug)]
pub struct Keyboard {
    engine: Engine<Extra, NUM_KEYS>,
    out: Out,
    now: Millis,
    /// How many `SCAN_HZ` scans one scan stands for (1 at full rate), and the keymap's tap length in those.
    scan_div: u8,
    tap_scans: u8,
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Keyboard {
    /// Set up for the default keymap; `configure` for another.
    pub fn new() -> Self {
        let m = &DEFAULT_KEYMAP;
        let mut engine = Engine::new(
            crate::keymaps::NUM_LAYERS,
            m.engine_priorities(),
            m.mt.engine(),
            m.mt.timing(),
        );
        engine.set_learning(m.mt.learn);
        let mut queue = OutQueue::new();
        queue.set_tap_scans(m.mt.tap_scans);
        Self {
            engine,
            out: Out {
                queue,
                extras: [None; NUM_KEYS],
                toggle: false,
                mouse_held: 0,
                knob_held: 0,
                knob_pressed: KnobInput::IDLE,
                events: Buf::new(),
            },
            scan_div: 1,
            tap_scans: m.mt.tap_scans,
            now: 0,
        }
    }

    /// Takes over the settings of `map` (a profile switch or an edit): layer priorities, mod-tap and tap-dance
    /// timing, learning. Keys that are down keep what they latched.
    pub fn configure(&mut self, map: &Keymap) {
        self.engine.configure(
            crate::keymaps::NUM_LAYERS,
            map.engine_priorities(),
            map.mt.engine(),
            map.mt.timing(),
        );
        self.engine.set_learning(map.mt.learn);
        self.tap_scans = map.mt.tap_scans;
        self.apply_tap_scans();
    }

    /// Scans now come `div` times less often (battery): engine-made taps stay down as long in time.
    pub fn set_scan_div(&mut self, div: u8) {
        self.scan_div = div.max(1);
        self.apply_tap_scans();
    }

    const fn apply_tap_scans(&mut self) {
        self.out
            .queue
            .set_tap_scans(self.tap_scans.div_ceil(self.scan_div));
    }

    /// A profile switch: `map`'s settings, and every layer off but the base and the layers held keys are holding.
    pub fn switch_to(&mut self, map: &Keymap) {
        self.configure(map);
        self.engine.leave_to_base();
    }

    /// Every layer off but the base and `layer` (0: the base alone), as a profile key asks.
    pub fn go_to_layer(&mut self, layer: u8) {
        self.engine.go_to(layer);
    }

    /// Once per scan, before its presses and releases: the time (milliseconds), the next report step, and what time
    /// decides (tap-dance terms and windows, one-shot timeouts).
    pub fn tick(&mut self, map: &Keymap, now: Millis) {
        self.now = now;
        self.out.queue.tick();
        self.engine.tick(map, now, &mut self.out);
    }

    /// Key went down: latch its action from `map` through the layers that are on now.
    pub fn press_in(&mut self, map: &Keymap, key: usize) {
        if key < NUM_KEYS {
            self.engine.press(map, key as u8, self.now, &mut self.out);
        }
    }

    pub fn release_in(&mut self, map: &Keymap, key: usize) {
        if key < NUM_KEYS {
            self.engine.release(map, key as u8, self.now, &mut self.out);
        }
    }

    /// Whether a layer above the base binds `key` as things are now (`Engine::bound_above_base`).
    pub fn layer_binds(&self, map: &Keymap, key: usize) -> bool {
        key < NUM_KEYS && self.engine.bound_above_base(map, key as u8)
    }

    /// `key` goes down where the keymap may never see it: an undecided layer-tap is decided first.
    pub fn decide_layer_taps(&mut self, map: &Keymap, key: usize, now: Millis) {
        if key < NUM_KEYS {
            self.engine
                .decide_layer_taps(map, key as u8, now, &mut self.out);
        }
    }

    /// `press_in` on the default keymap.
    pub fn press(&mut self, key: usize) {
        self.press_in(&DEFAULT_KEYMAP, key);
    }

    /// `release_in` on the default keymap.
    pub fn release(&mut self, key: usize) {
        self.release_in(&DEFAULT_KEYMAP, key);
    }

    /// True once per press of a `ToggleWasd` key (the action happens at key-down, never on release).
    pub const fn take_toggle(&mut self) -> bool {
        let t = self.out.toggle;
        self.out.toggle = false;
        t
    }

    /// The next event for the board (command keys, profile keys), oldest first.
    pub fn take_event(&mut self) -> Option<BoardEvent> {
        self.out.events.remove(0)
    }

    /// The mouse layer is on.
    pub fn mouse_layer(&self) -> bool {
        self.engine.layers().is_on(crate::keymaps::LAYER_MOUSE)
    }

    /// The Fn layer is on.
    pub fn fn_held(&self) -> bool {
        self.engine.layers().is_on(crate::keymaps::LAYER_FN)
    }

    /// A mouse key is down.
    pub const fn mouse_active(&self) -> bool {
        self.out.mouse_held > 0
    }

    /// What the held mouse keys ask for, from each key's scaled depth. Call only when `mouse_active`.
    pub fn mouse_input(&self, scaled: &[u16; NUM_KEYS]) -> MouseInput {
        let mut input = MouseInput::default();
        for (x, &d) in self.out.extras.iter().zip(scaled) {
            if let Some(Extra::Mouse(m)) = *x {
                input.add(m, d);
            }
        }
        input
    }

    /// A knob key is down.
    pub const fn knob_active(&self) -> bool {
        self.out.knob_held > 0
    }

    /// Key `key` latched a knob action and is down.
    pub fn is_knob(&self, key: usize) -> bool {
        matches!(self.out.extras.get(key), Some(Some(Extra::Knob(_))))
    }

    /// The knob keys for `knob::Knobs`: presses since the last call, and the deepest held key of each end.
    pub fn take_knobs(&mut self, scaled: &[u16; NUM_KEYS]) -> KnobInput {
        let mut input = core::mem::take(&mut self.out.knob_pressed);
        if self.knob_active() {
            for (i, (x, &d)) in self.out.extras.iter().zip(scaled).enumerate() {
                if let Some(Extra::Knob(u)) = *x {
                    input.hold(u, i as u8, d);
                }
            }
        }
        input
    }

    pub fn is_pressed(&self, key: usize) -> bool {
        self.engine.is_down(key)
    }

    /// No key is down.
    pub const fn all_up(&self) -> bool {
        self.engine.all_up()
    }

    /// Nothing happens here until a key goes down or up: `tick` would change nothing at any time (no report step
    /// pending or being counted out, no tap dance or one-shot in flight), nothing waits to be taken (`take_event`,
    /// `take_toggle`, `take_knobs`), and no mouse or knob key is held (those are read by depth every scan).
    pub fn calm(&self) -> bool {
        self.out.queue.settled()
            && self.engine.time_idle()
            && self.out.events.is_empty()
            && !self.out.toggle
            && self.out.mouse_held == 0
            && self.out.knob_held == 0
            && self.out.knob_pressed == KnobInput::IDLE
    }

    /// Nothing but keyboard usages came of the presses and releases so far: no event for the board, no WASD toggle,
    /// no mouse or knob key down. With it `reports` is all that the scan's later stages make of them
    /// (`early`).
    pub fn only_keys(&self) -> bool {
        self.out.events.is_empty()
            && !self.out.toggle
            && self.out.mouse_held == 0
            && self.out.knob_held == 0
            && self.out.knob_pressed == KnobInput::IDLE
    }

    /// Something is still to be shown (taps, ordered events): reports may change without a key edge.
    pub const fn busy(&self) -> bool {
        self.out.queue.busy()
    }

    /// Output is still on its way: a tap being stepped out, or a tap dance / one-shot waiting on time.
    pub fn pending(&self) -> bool {
        self.busy() || self.next_deadline().is_some()
    }

    /// When time next decides something (tap-dance, one-shot), if anything waits on it.
    pub fn next_deadline(&self) -> Option<Millis> {
        self.engine.next_deadline()
    }

    /// The layers that are on, bottom first.
    pub fn layers(&self) -> &[u8] {
        self.engine.layers().layers()
    }

    pub const fn engine(&self) -> &Engine<Extra, NUM_KEYS> {
        &self.engine
    }

    /// Every key up, layers back to base, nothing pending (calibration, a reset).
    pub const fn release_all(&mut self) {
        self.engine.reset();
        self.out.queue.clear();
        self.out.extras = [None; NUM_KEYS];
        self.out.mouse_held = 0;
        self.out.knob_held = 0;
        self.out.knob_pressed = KnobInput::IDLE;
        self.out.toggle = false;
    }

    pub fn reports(&self) -> Reports {
        let mut r = Reports::default();
        for u in self.out.queue.down() {
            r.keyboard.set(u);
        }
        for x in self.out.extras.iter().flatten() {
            match *x {
                // Lowest key index wins if several consumer keys are held (the report carries one usage).
                Extra::Consumer(u) if r.consumer.usage() == 0 => {
                    r.consumer = ConsumerReport::new(u);
                }
                Extra::Bootloader => r.bootloader = true,
                _ => {}
            }
        }
        r
    }
}
