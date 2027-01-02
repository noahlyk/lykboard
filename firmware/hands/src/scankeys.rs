//! One scan's keys on their way to the keymap (every scan, after the rapid-trigger engine).
//!
//! In the steno profile with the brain alive the steno keys are taken out and make strokes (`capture`, `mode`).
//! While the calibration procedure runs every key is taken out: nothing is typed, stroked or switched, and a key
//! still held when it ends stays out until it is let go. [`Scan::any_down`] is about the fingers, whatever was
//! taken: the steno mode (strokes) starts and ends only when it is false, i.e. with all keys up; a profile switch
//! does not wait.
//!
//! Quiet (dry mode, `steno_common::dry`, [`ScanKeys::set_quiet`]): the keys are divided as ever (the steno keys are
//! still taken out in steno and machine mode, every other key reaches the keymap), but no stroke is made, nothing
//! about the keys goes to the brain's input and Plover lets go.
//!
//! **Layers**: the keymap's layers are one stack and the capture is part of the steno profile's base layer, the
//! bottom of it. A key that a layer above binds when it goes down ([`Layers`]) stays with the keymap until it is up
//! and never joins a chord; one those layers leave transparent is a steno key as ever, and a key already down when a
//! layer comes on stays in its chord.
//!
//! **Plover HID** (`steno_common::plover`): the steno slot's mode decides. `Off`: nothing changes. `Mirror`: the
//! same strokes go to the brain as ever, and the state of the steno keys (the depth-stroke engine's arrived keys when
//! the slot enables it, else the keys the rapid-trigger engine says are down: what the capture sees) is also reported
//! as a bitmap whenever it changes ([`ScanKeys::take_plover`]), brain or no brain. `Machine`: the steno keys are
//! taken out, so the board types nothing from them and the brain gets no stroke (it stays idle), and the bitmap is
//! reported the same way. Reports stop (one all-zero report) when the slot is left or the mode goes off.

use crate::capture::{Capture, StenoMap};
use crate::crack::Crack;
use crate::depthstroke::DepthStroke;
use crate::link::HandsLink;
use crate::mode::{Mode, ModeSwitch};
use steno_common::crack::is_off;
use steno_common::hid::key as k;
use steno_common::keymap::Action;
use steno_common::keymap::Keyboard;
use steno_common::keymaps::Keymap;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::plover::{self, Mode as PloverMode, Reporter};
use steno_common::refs::Refs;
use steno_common::strokecfg::DepthStrokeCfg;
use steno_protocol::link::{FirstUp, keys as typed, repeat};

const fn at(id: &str) -> usize {
    match key_index(id) {
        Some(i) => i,
        None => panic!("a key id that is not in the key table"),
    }
}

/// The top-left key (with Fn it is the game mode key instead). It leaves steno for the base profile (keymap), and in
/// the steno profile it is also keymux's escape on a steno layer.
const TOP_LEFT: usize = at("R1C1");
/// The Esc key. In the steno profile, with nothing bound to it (the default; Fn+Esc is Caps Lock), it is keymux's
/// escape on a steno layer and types nothing: the stroke held is let go, every mode and everything armed too (the
/// brain's `{:normal}`), or keymux's open window closes. A keymap that binds it keeps its own key, as a layer
/// that remaps Escape does in keymux.
const ESC: usize = at("R4C1");
const FN: usize = at("R6C11");

/// How long a letter is held down for the PC in the brain's own window: less than the shortest repeat delay in use
/// (200 ms, `crate::typist`).
const TEXT_HOLD_MS: u32 = 160;
/// A held Backspace there: let go after [`TEXT_HOLD_MS`], pressed again after so many steps, then every other step.
const ERASE_STEP_MS: u32 = 24;
const ERASE_AFTER: u32 = 6;
/// The longest Esc or Enter waits for the letters before it.
const OWED_MS: u32 = 50;

/// What the keymap's layers above the base say about a key.
pub trait Layers {
    /// The keymap has the key down.
    fn holds(&self, key: usize) -> bool;
    /// The key is about to go down: what waits for another key's press (a layer-tap) is decided.
    fn press(&mut self, key: usize);
    /// A layer above the base binds the key, as things are now.
    fn binds(&self, key: usize) -> bool;
    /// Nothing is bound to the key, on the base or above.
    fn unbound(&self, key: usize) -> bool;
    /// The key is Enter on the base layer and no layer above binds it.
    fn enters(&self, _key: usize) -> bool {
        false
    }
    /// The usage the key is, a plain key on the base layer with no layer above that binds it (a modifier is none).
    fn plain(&self, _key: usize) -> Option<u8> {
        None
    }
    /// A tap the keymap decided on is still on its way out.
    fn tapping(&self) -> bool {
        false
    }
}

/// No layers: every steno key is the capture's.
pub struct NoLayers;

impl Layers for NoLayers {
    fn holds(&self, _: usize) -> bool {
        false
    }

    fn press(&mut self, _: usize) {}

    fn binds(&self, _: usize) -> bool {
        false
    }

    fn unbound(&self, _: usize) -> bool {
        true
    }
}

/// The layers of the running keymap. Call `Keyboard::tick` for this scan first.
pub struct KeymapLayers<'a> {
    pub kb: &'a mut Keyboard,
    pub map: &'a Keymap,
    pub ms: u32,
}

impl Layers for KeymapLayers<'_> {
    fn holds(&self, key: usize) -> bool {
        self.kb.is_pressed(key)
    }

    fn press(&mut self, key: usize) {
        self.kb.decide_layer_taps(self.map, key, self.ms);
    }

    fn binds(&self, key: usize) -> bool {
        self.kb.layer_binds(self.map, key)
    }

    fn unbound(&self, key: usize) -> bool {
        !self.binds(key) && self.map.layers[0].get(key) == Some(&Action::NoOp)
    }

    fn enters(&self, key: usize) -> bool {
        !self.binds(key)
            && self.map.layers[0].get(key) == Some(&Action::Key(steno_common::hid::key::ENTER))
    }

    fn plain(&self, key: usize) -> Option<u8> {
        match self.map.layers[0].get(key) {
            Some(&Action::Key(u)) if !steno_common::hid::key::is_modifier(u) => {
                (!self.binds(key)).then_some(u)
            }
            _ => None,
        }
    }

    fn tapping(&self) -> bool {
        self.kb.busy()
    }
}

/// How a scan with unchanged keys depends on the depths (`steno_common::rest`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthsRead {
    /// Not at all: depth strokes and crack assist are off, or crack assist is on and no strokes are being made.
    No,
    /// Crack assist while strokes are made, or depth strokes on while none are: by the scaled depths of this scan
    /// alone (the same depths, the same result).
    Scaled,
    /// Depth strokes while strokes are made: by the depths and the clock, every scan.
    Always,
}

/// A scan after the filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scan {
    /// The keys for the keymap.
    pub keys: [bool; NUM_KEYS],
    /// Some key is down, taken or not.
    pub any_down: bool,
}

/// The depth side of a scan: the calibrated depths (thousandths of travel after the dead zones), the profile's
/// stroke settings, the reference frame of every key and a microsecond clock.
#[derive(Clone, Copy, Debug)]
pub struct Depths<'a> {
    pub depth: &'a [u16; NUM_KEYS],
    pub cfg: &'a DepthStrokeCfg,
    /// The measured reference frame of every key (`steno_common::refs`).
    pub refs: &'a Refs,
    pub now_us: u32,
    /// Every key's actuation: the crack assist levels are shares of it.
    pub actuation: &'a [u16; NUM_KEYS],
}

#[derive(Debug)]
pub struct ScanKeys {
    mode: ModeSwitch,
    capture: Capture,
    /// Depth-aware stroke detection (`depthstroke`), used when the profile enables it
    depth: DepthStroke,
    /// Keys one finger only got part way down (`crack`), used with the fixed thresholds
    crack: Crack,
    /// The steno keys' state last scan
    down: [bool; NUM_KEYS],
    /// Keys down since calibration ran
    muted: [bool; NUM_KEYS],
    /// Keys that went down for a layer above the base, until they are up
    layered: [bool; NUM_KEYS],
    /// The keys last scan (less the muted ones)
    was: [bool; NUM_KEYS],
    /// Strokes the brain never got
    pub dropped: u32,
    /// The top-left key was down last scan
    esc_down: bool,
    /// Plover HID: when a report is due
    plover: Reporter,
    /// A report waiting for [`Self::take_plover`]
    plover_out: Option<[u8; plover::REPORT_LEN]>,
    /// Machine mode ran last scan
    machine: bool,
    /// Nothing may reach the host (dry mode)
    quiet: bool,
    /// keymux's overlay wants the steno keys on Plover HID: `Off` reads as `Mirror`
    keys_mirror: bool,
    /// Output of strokes sent is still on its way (not answered, or not typed): a held stroke's repeat waits
    output_busy: bool,
    /// A window takes typed text: keymux's (`tagteam`, [`steno_protocol::tagteam::capture::KEYS`]), the brain's own
    /// (`flags::TEXT_ENTRY`)
    text_host: bool,
    text_board: bool,
    /// Esc ended the typed text here, until neither window asks for it
    text_off: bool,
    /// Esc or Enter for the brain's window (`link::keys`), and when it was pressed: sent once the letters of the keys
    /// still down with it are out ([`Self::text_key`])
    owed: Option<(char, u32)>,
    /// Since when each plain key of the brain's window is down (in steps of 8 ms, 0: up), and its
    /// Backspace (ms): [`Self::text_held`]
    text_since: [u8; NUM_KEYS],
    erasing: Option<u32>,
    /// Something outside a scan changed what the next one works with (a setter with a new value, `clear`,
    /// `reset_engine`, `send_early`): [`Self::calm`] is false until a scan has run on it ...
    touched: bool,
    /// ... and one more after that one (`settling`: the scan that took the change in).
    settling: bool,
}

impl Default for ScanKeys {
    fn default() -> Self {
        Self::new()
    }
}

impl ScanKeys {
    pub const fn new() -> Self {
        Self {
            mode: ModeSwitch::new(),
            capture: Capture::new(StenoMap::LYK),
            depth: DepthStroke::new(),
            crack: Crack::new(),
            down: [false; NUM_KEYS],
            muted: [false; NUM_KEYS],
            layered: [false; NUM_KEYS],
            was: [false; NUM_KEYS],
            dropped: 0,
            esc_down: false,
            plover: Reporter::new(),
            plover_out: None,
            machine: false,
            quiet: false,
            keys_mirror: false,
            output_busy: false,
            text_host: false,
            text_board: false,
            text_off: false,
            owed: None,
            text_since: [0; NUM_KEYS],
            erasing: None,
            touched: true,
            settling: true,
        }
    }

    /// A scan with the same keys, profile, Plover mode and link state as the last one would do nothing and return
    /// the same [`Scan`], at any later time: nothing was changed from outside since, no double tap is armed, no
    /// stroke repeats, no first-up question or Plover report waits. Not about depths: with depth strokes on a scan
    /// always works, and crack assist reads the depths ([`depths_read`]).
    /// Something outside a scan changed what the next one works with since the last scan (a setter with a new
    /// value, `clear`, `reset_engine`, `send_early`): the next scan must run.
    pub const fn touched(&self) -> bool {
        self.touched
    }

    /// What a scan now would read of the depths with the steno slot's settings `cfg`. `steno_profile` as given to
    /// the scan. (The mode only changes on a scan with every key up that some other change has made run.)
    pub const fn depths_read(
        &self,
        steno_profile: bool,
        cfg: Option<&DepthStrokeCfg>,
    ) -> DepthsRead {
        // strokes are still being made: the steno profile, or it was left with keys down
        let strokes = steno_profile || matches!(self.mode.mode(), Mode::Steno);
        match cfg {
            Some(c) if c.enabled && strokes => DepthsRead::Always,
            // elsewhere the engine is only reset (a no-op once reset), but a key that was a layer's stays so until
            // its depth is back at 0 (`route`)
            Some(c) if c.enabled => DepthsRead::Scaled,
            // elsewhere crack assist is only reset (a no-op once reset)
            Some(c) if strokes && !is_off(&c.crack) => DepthsRead::Scaled,
            _ => DepthsRead::No,
        }
    }

    /// Outside the steno profile the filter hands every key on that is not muted: steno is off for good (`Mode`
    /// switches only with every key up, so steno may still run after its profile was left) and no machine-mode keys
    /// are being held back, nor is the brain's own window up (its Esc and Enter). One of the conditions of a key edge's
    /// report first (`steno_common::early`).
    pub fn passes_keys(&self) -> bool {
        self.mode.mode() == Mode::Plain && !self.machine && !self.text_board
    }

    pub const fn calm(&self) -> bool {
        !self.touched && !self.settling && self.capture.timers_idle() && self.plover_out.is_none()
    }

    /// keymux's overlay asks for the steno keys (`caps::KEYS_MIRROR`, `TagTeam::keys_mirror`): the steno profile's
    /// Plover HID mode `Off` is `Mirror` meanwhile (the brain types as ever, the keys are also reported as they
    /// change). Mid-chord is fine both ways: a key already down when the reports start stays out until it is up, and
    /// stopping sends one all-up report.
    pub const fn set_keys_mirror(&mut self, on: bool) {
        self.touched |= on != self.keys_mirror;
        self.keys_mirror = on;
    }

    /// A lookup or add window takes typed text: keymux's (`host`) or the brain's own (`board`). The steno keys are
    /// plain keys meanwhile (switched with every key up, as ever), Esc ends it at once and is the window's escape, and
    /// for the brain's own window Enter confirms it (`link::keys::CONFIRM`) instead of reaching the PC.
    pub const fn set_text_entry(&mut self, host: bool, board: bool) {
        self.touched |= host != self.text_host || board != self.text_board;
        self.text_host = host;
        self.text_board = board;
        if !host && !board {
            self.text_off = false;
        }
    }

    /// A window takes typed text now ([`Mode::Text`]): the keys go through the typing profile's keymap
    /// (`ProfileService::set_text_keys`) from the next scan on.
    pub fn text_mode(&self) -> bool {
        self.mode.mode() == Mode::Text
    }

    /// The plain keys of this scan type into keymux's window ([`Mode::Text`] for it), not onto the screen: the
    /// brain's record of hand typing does not follow them.
    pub fn typing_elsewhere(&self) -> bool {
        self.text_host && self.mode.mode() == Mode::Text
    }

    /// The strokes sent have output still on its way: the brain has not answered them, or the typer has not typed it
    /// all. A held stroke's next repeat waits until it is done (`capture`, hold to repeat).
    pub const fn set_output_busy(&mut self, on: bool) {
        self.touched |= on != self.output_busy;
        self.output_busy = on;
    }

    /// Dry mode (or the hold-off after it): from the next scan on no strokes and no Plover keys, see the module.
    pub const fn set_quiet(&mut self, on: bool) {
        self.touched |= on != self.quiet;
        self.quiet = on;
    }

    /// Forgets the chord being held.
    pub fn clear(&mut self) {
        self.touched = true;
        self.capture.clear();
        self.depth.reset_state();
        self.crack.reset();
        self.down = [false; NUM_KEYS];
        self.esc_down = false;
        self.layered = [false; NUM_KEYS];
        self.was = [false; NUM_KEYS];
    }

    /// Whether `key` is part of the stroke being held: a board gesture that comes on now (Fn + thumb) leaves it
    /// alone.
    pub fn in_stroke(&self, key: usize) -> bool {
        key < NUM_KEYS
            && self.mode.mode() == Mode::Steno
            && self.capture.map().is_steno(key)
            && (self.down[key] || (self.was[key] && !self.layered[key]))
    }

    /// Who each key goes to, decided when it goes down: `layered` marks the layers'. Returns the keys the depth
    /// engine must not see: the layered ones, and those not down yet that a layer binds.
    fn route(
        &mut self,
        keys: &[bool; NUM_KEYS],
        depth: Option<&[u16; NUM_KEYS]>,
        layers: &mut impl Layers,
    ) -> [bool; NUM_KEYS] {
        let mut hidden = [false; NUM_KEYS];
        for (i, &d) in keys.iter().enumerate() {
            let held = layers.holds(i);
            if d && !self.was[i] && !self.down[i] && !held {
                layers.press(i);
                self.layered[i] = layers.binds(i);
            } else if !d && !held && depth.is_none_or(|x| x[i] == 0) {
                self.layered[i] = false;
            }
            hidden[i] = self.layered[i] || (!d && !self.down[i] && layers.binds(i));
        }
        self.was = *keys;
        hidden
    }

    /// Forgets the depth-aware detection's stroke in progress (the host asked, or a profile was reloaded).
    pub fn reset_engine(&mut self) {
        self.touched = true;
        self.depth.reset_state();
    }

    /// The depth-aware stroke detection, for reading what it learned.
    pub const fn depth_stroke(&self) -> &DepthStroke {
        &self.depth
    }

    /// [`Self::scan_depth`] without depths: the steno keys are the ones the rapid-trigger engine says are down.
    pub fn scan(
        &mut self,
        link: &mut HandsLink,
        steno_profile: bool,
        calibrating: bool,
        keys: [bool; NUM_KEYS],
        ms: u32,
    ) -> Scan {
        self.scan_depth(link, steno_profile, calibrating, keys, None, ms)
    }

    /// One scan. `keys` are the keys the rapid-trigger engine says are down; with `depths` whose settings are enabled the
    /// steno keys are instead judged by depth and speed (`depthstroke`), and everything after that (chords, the
    /// brain's first-up question, repeat) is as it was. Plover HID is off.
    pub fn scan_depth(
        &mut self,
        link: &mut HandsLink,
        steno_profile: bool,
        calibrating: bool,
        keys: [bool; NUM_KEYS],
        depths: Option<Depths<'_>>,
        ms: u32,
    ) -> Scan {
        self.scan_plover(
            link,
            steno_profile,
            calibrating,
            keys,
            depths,
            PloverMode::Off,
            ms,
        )
    }

    /// The report for the host's Plover HID interface the last scan made, once.
    pub const fn take_plover(&mut self) -> Option<[u8; plover::REPORT_LEN]> {
        self.plover_out.take()
    }

    /// The Plover HID bitmap the host has now.
    pub const fn plover_bitmap(&self) -> u64 {
        self.plover.current()
    }

    /// [`Self::scan_depth`] with the steno slot's Plover HID `mode` (only looked at while `steno_profile`).
    #[allow(clippy::too_many_arguments)]
    pub fn scan_plover(
        &mut self,
        link: &mut HandsLink,
        steno_profile: bool,
        calibrating: bool,
        keys: [bool; NUM_KEYS],
        depths: Option<Depths<'_>>,
        mode: PloverMode,
        ms: u32,
    ) -> Scan {
        self.scan_layers(
            link,
            steno_profile,
            calibrating,
            keys,
            depths,
            mode,
            &mut NoLayers,
            ms,
        )
    }

    /// [`Self::scan_plover`] with the keymap's layers above the steno capture.
    #[allow(clippy::too_many_arguments)]
    pub fn scan_layers(
        &mut self,
        link: &mut HandsLink,
        steno_profile: bool,
        calibrating: bool,
        mut keys: [bool; NUM_KEYS],
        depths: Option<Depths<'_>>,
        mode: PloverMode,
        layers: &mut impl Layers,
        ms: u32,
    ) -> Scan {
        let mode = if self.keys_mirror && mode == PloverMode::Off {
            PloverMode::Mirror
        } else {
            mode
        };
        self.settling = core::mem::replace(&mut self.touched, false);
        // A key still held after its stroke was committed (depth mode) is a finger on the board too
        let any_down = keys.contains(&true) || self.depth.busy() || self.crack.busy();
        if calibrating {
            self.muted = keys;
            self.clear();
            self.plover_step(false, &keys);
            self.machine = false;
            return Scan {
                keys: [false; NUM_KEYS],
                any_down,
            };
        }
        let machine = steno_profile && mode == PloverMode::Machine;
        // Machine mode ended with steno keys held: they were taken out, so they stay out until let go (they are
        // not steno keys pressed now, and not plain keys that were never pressed)
        if self.machine && !machine {
            for (i, k) in keys.iter().enumerate() {
                if *k && self.capture.map().is_steno(i) && !self.layered[i] {
                    self.muted[i] = true;
                }
            }
        }
        self.machine = machine;
        for (k, m) in keys.iter_mut().zip(self.muted.iter_mut()) {
            *m &= *k;
            *k &= !*m;
        }
        let depth_in = depths.as_ref().filter(|d| d.cfg.enabled).map(|d| d.depth);
        // Outside the steno profile there is no capture for the layers to sit on
        let hidden = if steno_profile {
            self.route(&keys, depth_in, layers)
        } else {
            self.route(&keys, depth_in, &mut NoLayers)
        };
        // The keys no layer above took
        let mut own = keys;
        for (k, l) in own.iter_mut().zip(&self.layered) {
            *k &= !*l;
        }
        if self.owed.is_some() {
            self.pay(link, layers.tapping(), ms);
        }
        let report = steno_profile && mode.reports();
        let was = self.mode.mode();
        let steno_mode = self.mode.update_text(
            steno_profile && !machine,
            link.takes_strokes(ms) || link.diverting(),
            (self.text_host || self.text_board) && !self.text_off,
            !any_down,
        );
        if was == Mode::Plain && steno_mode == Mode::Steno {
            link.key(typed::ENTERED);
        }
        // Typed text began or ended: the next scan runs (the keymap changes with it, `text_mode`)
        if (was == Mode::Text) != (steno_mode == Mode::Text) {
            self.touched = true;
        }
        // A window that takes typed text came while a stroke was held: this scan, the one its last key came up on,
        // still makes the stroke; the keys are plain from the next one
        let steno_mode = if was == Mode::Steno && steno_mode == Mode::Text {
            Mode::Steno
        } else {
            steno_mode
        };
        if self.quiet || machine || steno_mode != Mode::Steno {
            // No strokes: plain keys (no brain, not the steno profile, or a window takes typed text), the steno keys
            // taken out (machine), or quiet
            // (the strokes of keys that still waited for a first-up answer are made first: their keys are up)
            if self.capture.waits() {
                let ready = !self.output_busy;
                let Self {
                    capture, dropped, ..
                } = self;
                capture.settle(ms, ready, &mut |stroke, kind, at| {
                    if !link.stroke(stroke, kind, at) {
                        *dropped += 1;
                    }
                });
            }
            self.capture.clear();
            self.down = [false; NUM_KEYS];
            self.esc_down = false;
            if self.quiet || !report {
                self.crack.reset();
            } else {
                own = self.assist(depths.as_ref(), own, &hidden, ms);
            }
            let depths = depths.filter(|d| d.cfg.enabled);
            match (report && !self.quiet, depths) {
                (true, Some(d)) => {
                    // the engine's arrived keys, as in steno with the brain
                    let state = self.depth_state(&d, &hidden);
                    self.plover_step(true, &state);
                }
                (true, None) => {
                    self.depth.reset_state();
                    self.plover_step(true, &own);
                }
                (false, _) => {
                    self.depth.reset_state();
                    self.plover_step(false, &own);
                }
            }
            if machine || steno_mode == Mode::Steno {
                for (i, k) in keys.iter_mut().enumerate() {
                    if self.capture.map().is_steno(i) && !self.layered[i] {
                        *k = false;
                    }
                }
            }
            // (the brain's own window may be up with another profile on, too: its Esc and Enter are the same there)
            if !self.quiet
                && (steno_mode == Mode::Text
                    || steno_mode == Mode::Plain && self.text_board && !self.text_off)
            {
                self.text_keys(link, &mut keys, layers, ms);
            }
            return Scan { keys, any_down };
        }
        let steno_down = own;
        let esc = own[TOP_LEFT] && !keys[FN] || own[ESC] && layers.unbound(ESC);
        let pressed_esc = esc && !self.esc_down;
        self.esc_down = esc;
        if pressed_esc {
            link.escape(ms);
        }
        // Steno was left with keys still down: the stroke is abandoned (keymux `leave_mid_stroke: Discard`), and
        // keys pressed before every key is up make none
        let leaving = !steno_profile;
        if leaving || pressed_esc {
            self.capture.discard();
        }
        let Some(depths) = depths.filter(|d| d.cfg.enabled) else {
            self.depth.reset_state();
            let fingers = self.assist(depths.as_ref(), own, &hidden, ms);
            for (i, d) in keys.iter_mut().enumerate() {
                if !self.capture.map().is_steno(i) || self.layered[i] {
                    continue;
                }
                if fingers[i] != self.down[i] {
                    self.down[i] = fingers[i];
                    self.edge(link, i, fingers[i], leaving, ms);
                }
                *d = false;
            }
            let scan = self.finish(link, keys, any_down, ms);
            self.plover_after(report, &steno_down);
            return scan;
        };
        self.crack.reset();
        // Depth mode: the detector's key states stand in for the steno keys. Whatever calibration muted reads as up.
        if leaving || pressed_esc {
            self.depth.reset_state();
        }
        let virt = self.depth_state(&depths, &hidden);
        // A stroke commits as one scan's key-ups, and a key that lands in the same scan starts the next one: the key-ups
        // go first
        for pass in [false, true] {
            for (i, d) in keys.iter_mut().enumerate() {
                if !self.capture.map().is_steno(i) || self.layered[i] {
                    continue;
                }
                if virt[i] != self.down[i] && virt[i] == pass {
                    self.down[i] = virt[i];
                    self.edge(link, i, virt[i], leaving, ms);
                }
                *d = false;
            }
        }
        let scan = self.finish(link, keys, any_down, ms);
        self.plover_after(report, &steno_down);
        scan
    }

    /// A window takes typed text ([`Mode::Text`]): Esc, and Enter for the brain's own window, are the window's, not
    /// the keymap's. Esc ends the typed text here at once (whatever the window does) and is keymux's escape (a stroke
    /// with no keys) or the brain's (`keys::ESCAPE`); Enter confirms the brain's window (`keys::CONFIRM`). Each stays
    /// out of the keymap until it is let go ([`Self::text_key`]). A key a layer above holds (Fn + Esc) is the layer's.
    #[cold]
    #[inline(never)]
    fn text_keys(
        &mut self,
        link: &mut HandsLink,
        keys: &mut [bool; NUM_KEYS],
        layers: &impl Layers,
        ms: u32,
    ) {
        for i in 0..NUM_KEYS {
            if !keys[i] || self.layered[i] {
                continue;
            }
            let esc = i == ESC;
            if !esc && (self.text_host || !layers.enters(i)) {
                continue;
            }
            self.text_key(link, keys, layers.tapping(), esc, ms);
            return;
        }
        if self.text_board && !self.text_host {
            self.text_held(keys, layers, ms);
        }
    }

    /// Esc (`esc`) or Enter for the window. Every key down with it is let go here and stays out until it is up, and
    /// after Esc the board is steno at once: a letter pressed before Esc is up would else still be typed, onto the
    /// screen, in the middle of the window's erasing. The brain hears of Esc and Enter after the letters of those keys: a
    /// home-row letter still held is typed by being let go, and one that came after Enter was missing in the word, one
    /// that came after Esc was erased in place of the window's first character.
    fn text_key(
        &mut self,
        link: &mut HandsLink,
        keys: &mut [bool; NUM_KEYS],
        tapping: bool,
        esc: bool,
        ms: u32,
    ) {
        let others = keys.iter().filter(|&&d| d).count() > 1;
        for (k, m) in keys.iter_mut().zip(self.muted.iter_mut()) {
            *m |= *k;
            *k = false;
        }
        self.text_since = [0; NUM_KEYS];
        self.erasing = None;
        self.touched = true;
        if esc {
            self.text_off = true;
            self.mode.end_text();
            if link.diverting() && self.text_host {
                link.escape(ms);
                return;
            }
        }
        self.owed = Some((if esc { typed::ESCAPE } else { typed::CONFIRM }, ms));
        if !others && !tapping {
            self.pay(link, false, ms.wrapping_add(1));
        }
    }

    /// The Esc or Enter owed goes to the brain, once the letters before it are out (the scan after it was pressed at the
    /// soonest; `tapping`: one is still on its way, for [`OWED_MS`] at most).
    #[cold]
    #[inline(never)]
    fn pay(&mut self, link: &mut HandsLink, tapping: bool, ms: u32) {
        self.touched = true;
        if let Some((c, at)) = self.owed {
            let waited = ms.wrapping_sub(at);
            if waited > 0 && (!tapping || waited >= OWED_MS) {
                self.owed = None;
                // (with keymux's own window open too, `escape` would be keymux's: this one is the brain's window's)
                if c == typed::ESCAPE && !link.diverting() {
                    link.escape(ms);
                } else {
                    let _ = link.key(c);
                }
            }
        }
    }

    /// The keys held in the brain's window. It takes its line back by counting, so the PC must not repeat a key the
    /// board does not see repeated: a letter is let go after [`TEXT_HOLD_MS`], and a held Backspace repeats here, each
    /// one counted. (A key held until the PC may repeat it made the brain give the window up, its text left behind.)
    fn text_held(&mut self, keys: &mut [bool; NUM_KEYS], layers: &impl Layers, ms: u32) {
        let now = ((ms >> 3) as u8).max(1);
        let mut erasing = None;
        for i in 0..NUM_KEYS {
            if !keys[i] || self.layered[i] {
                self.text_since[i] = 0;
                continue;
            }
            match layers.plain(i) {
                None => {}
                Some(k::BACKSPACE) => {
                    self.touched = true;
                    let since = *erasing.insert(self.erasing.unwrap_or(ms));
                    let held = ms.wrapping_sub(since);
                    if held >= TEXT_HOLD_MS {
                        let phase = (held - TEXT_HOLD_MS) / ERASE_STEP_MS;
                        keys[i] = phase >= ERASE_AFTER && phase.is_multiple_of(2);
                    }
                }
                Some(_) => {
                    self.touched = true;
                    if self.text_since[i] == 0 {
                        self.text_since[i] = now;
                    } else if u32::from(now.wrapping_sub(self.text_since[i])) >= TEXT_HOLD_MS >> 3 {
                        keys[i] = false;
                        self.muted[i] = true;
                    }
                }
            }
        }
        self.erasing = erasing;
    }

    /// `down` with the keys crack assist adds (nothing without depths or with every level off). Whatever calibration
    /// muted, or the layers hide, reads as up.
    fn assist(
        &mut self,
        depths: Option<&Depths<'_>>,
        down: [bool; NUM_KEYS],
        hidden: &[bool; NUM_KEYS],
        ms: u32,
    ) -> [bool; NUM_KEYS] {
        let Some(d) = depths.filter(|d| !d.cfg.enabled && !is_off(&d.cfg.crack)) else {
            self.crack.reset();
            return down;
        };
        let mut depth = *d.depth;
        for ((x, m), h) in depth.iter_mut().zip(&self.muted).zip(hidden) {
            if *m || *h {
                *x = 0;
            }
        }
        let mut out = self
            .crack
            .step(&d.cfg.crack, &down, &depth, d.actuation, ms);
        // only the capture's keys: a pair's key that is no steno key, or a layer's, stays as it was
        for (i, (o, was)) in out.iter_mut().zip(&down).enumerate() {
            if !self.capture.map().is_steno(i) || self.layered[i] {
                *o = *was;
            }
        }
        out
    }

    /// The depth-stroke engine's key states for this scan (whatever calibration muted, or the layers hide, reads
    /// as up).
    fn depth_state(&mut self, depths: &Depths<'_>, hidden: &[bool; NUM_KEYS]) -> [bool; NUM_KEYS] {
        let mut depth = *depths.depth;
        for ((x, m), h) in depth.iter_mut().zip(&self.muted).zip(hidden) {
            if *m || *h {
                *x = 0;
            }
        }
        *self.depth.step(
            depths.cfg,
            depths.refs,
            self.capture.map(),
            &depth,
            depths.now_us,
        )
    }

    /// One scan's Plover HID step: `active` reports `state`, else everything is let go.
    fn plover_step(&mut self, active: bool, state: &[bool; NUM_KEYS]) {
        if let Some(r) = self.plover.step(active, state) {
            self.plover_out = Some(r);
        }
    }

    /// The Plover HID step after a scan that ran the strokes: the state the capture saw is `self.down`.
    fn plover_after(&mut self, report: bool, fingers: &[bool; NUM_KEYS]) {
        if report {
            let state = self.down;
            self.plover_step(true, &state);
        } else {
            self.plover_step(false, fingers);
        }
    }

    /// One steno key changed to `down`: the capture reads it in its turn ([`Self::flush`]).
    fn edge(&mut self, link: &mut HandsLink, i: usize, down: bool, leaving: bool, ms: u32) {
        if down && leaving {
            return;
        }
        let Self {
            capture, dropped, ..
        } = self;
        capture.key(i, down, ms, &mut |stroke, kind, at| {
            if !link.stroke(stroke, kind, at) {
                *dropped += 1;
            }
        });
    }

    /// The capture reads the keys that wait and runs its clock: the strokes go to the link, and so does a first-up
    /// question, which the capture then waits on ([`Self::send_early`]). With no brain to ask the answer is no.
    fn flush(&mut self, link: &mut HandsLink, ms: u32) {
        let ready = !self.output_busy;
        let Self {
            capture, dropped, ..
        } = self;
        // A brain that is gone answers nothing
        if !link.alive(ms) {
            capture.unanswered();
        }
        loop {
            capture.pump(ms, ready, &mut |stroke, kind, at| {
                if !link.stroke(stroke, kind, at) {
                    *dropped += 1;
                }
            });
            let Some((stroke, released)) = capture.take_question() else {
                return;
            };
            if link.key_up(stroke, released) {
                return;
            }
            let _ = capture.answer(stroke, false, FirstUp::Unknown);
        }
    }

    fn finish(
        &mut self,
        link: &mut HandsLink,
        keys: [bool; NUM_KEYS],
        any_down: bool,
        ms: u32,
    ) -> Scan {
        self.flush(link, ms);
        Scan { keys, any_down }
    }

    /// The brain's answer to a first-up question: the stroke goes now if it says so, and the keys that waited for
    /// the answer are read.
    pub fn send_early(
        &mut self,
        link: &mut HandsLink,
        stroke: u32,
        send: bool,
        rule: FirstUp,
        ms: u32,
    ) {
        self.touched = true;
        if let Some((stroke, at)) = self.capture.answer(stroke, send, rule)
            && !link.stroke(stroke, repeat::NO, at)
        {
            self.dropped += 1;
        }
        self.flush(link, ms);
    }
}
