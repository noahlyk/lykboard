//! The dispatcher (keymux `keymap/remap.rs` and the `emit` / `unemit` of `actions/mod.rs`): looks a key's action
//! up through the layer stack when it goes **down**, latches it, and lets go of what it pressed when the key comes
//! up, driving the mod-tap, tap-dance and one-shot processors in keymux's order.
//!
//! Output goes to a `Sink` as ordered events. `ordered` marks events the engine made up (mod-tap and tap-dance
//! resolutions, one-shot modifiers): a state-based output must not let a real key press overtake them
//! (`queue::OutQueue`). Board actions the engine does not know (consumer keys, mouse keys, commands, ...) are
//! `Action::Extra(X)`; the engine latches them and hands their press and release to the sink.

use crate::buf::Buf;
use crate::dt::{DtProcessor, Due};
use crate::layers::{self, LayerId, LayerStack, MAX_LAYERS};
use crate::mt::{MtAction, MtConfig, MtProcessor, MtResolution};
use crate::osm::OsmProcessor;
use crate::stats::TapStats;
use crate::{Hand, Ms, held_layer, is_modifier};

/// What a tap-dance can do on its tap, hold or double tap (keymux allows any action; the board keeps these).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sub {
    Key(u8),
    /// A key with modifiers (bit 0 Left Ctrl .. bit 7 Right GUI, the HID modifier byte).
    KeyMods(u8, u8),
    Mo(LayerId),
    Tg(LayerId),
    To(LayerId),
    OneShot(u8),
}

/// A key's action on one layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action<X> {
    /// Look further down the layer stack.
    Transparent,
    /// Nothing.
    NoOp,
    Key(u8),
    KeyMods(u8, u8),
    Mo(LayerId),
    Tg(LayerId),
    To(LayerId),
    /// Tap key, hold key (both keyboard usages; the hold is normally a modifier).
    ModTap(u8, u8),
    /// Tap / hold action, double-tap action.
    TapDance(Sub, Sub),
    /// One-shot modifier (a modifier usage).
    OneShot(u8),
    /// A key and the key opposing it (keymux `SOCD(key, [other])`): of the two, the one pressed last is the only
    /// one down, and letting it go hands the press back to the one still held.
    Socd(u8, u8),
    /// A board action: latched like a key, pressed and released through `Sink::extra`.
    Extra(X),
}

impl<X> Action<X> {
    pub const fn is_layer(&self) -> bool {
        matches!(self, Self::Mo(_) | Self::Tg(_) | Self::To(_))
    }
}

/// What a board action is to the engine.
pub trait ExtraAction: Copy {
    /// Behaves like a key for mod-tap (permissive hold) and one-shot modifiers (it uses one up).
    fn is_key_like(&self) -> bool;
}

/// The keymap the engine reads: an action per layer and key, and the hand each key is under.
pub trait Keymap<X> {
    fn layer_count(&self) -> usize;
    fn action(&self, layer: LayerId, key: u8) -> Action<X>;
    fn hand(&self, key: u8) -> Hand;
}

/// Where the engine's output goes, in order.
pub trait Sink<X> {
    /// A keyboard usage down or up. `ordered`: made up by the engine, keep it in order with what follows.
    fn key(&mut self, usage: u8, down: bool, ordered: bool);
    /// Down and up again, visibly (a tap).
    fn tap(&mut self, usage: u8);
    /// A board action of physical key `key` went down or up.
    fn extra(&mut self, key: u8, x: X, down: bool);
}

/// What a tap-dance sub-action left held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubHeld {
    Nothing,
    Key(u8),
    KeyMods(u8, u8),
    Layer(LayerId),
    Osm,
}

/// What a key's press left held, to undo on release (keymux `HeldAction`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Held<X> {
    Key(u8),
    KeyMods(u8, u8),
    Layer(LayerId),
    Mt,
    Dt(Option<(Sub, SubHeld)>),
    Osm,
    Socd(u8, u8),
    Extra(X),
    /// A key whose press did nothing to undo (TG, TO, no-op).
    Nothing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timing {
    /// Tap-dance window, milliseconds (keymux `double_tap_window_ms`, 250).
    pub dance_window_ms: u16,
    /// One-shot timeout, milliseconds (keymux `oneshot_timeout_ms`, 5000).
    pub oneshot_timeout_ms: u16,
}

impl Timing {
    pub const DEFAULT: Self = Self {
        dance_window_ms: 250,
        oneshot_timeout_ms: 5000,
    };
}

/// SOCD keys that can be down at once.
const MAX_SOCD_HELD: usize = 8;

#[derive(Clone, Debug)]
pub struct Engine<X: ExtraAction, const N: usize> {
    latched: [Option<Held<X>>; N],
    layers: LayerStack,
    mt: MtProcessor<N>,
    dt: DtProcessor<Sub>,
    osm: OsmProcessor,
    /// SOCD keys physically down, oldest first (the usage each names).
    socd: Buf<u8, MAX_SOCD_HELD>,
    stats: TapStats<N>,
    learning: bool,
    down: usize,
}

impl<X: ExtraAction, const N: usize> Engine<X, N> {
    pub const fn new(
        layer_count: usize,
        priority: [u8; MAX_LAYERS],
        mt: MtConfig,
        t: Timing,
    ) -> Self {
        let term = mt.tapping_term_ms as u32;
        Self {
            latched: [None; N],
            layers: LayerStack::new(layer_count, priority),
            mt: MtProcessor::new(mt),
            dt: DtProcessor::new(term, t.dance_window_ms as u32),
            osm: OsmProcessor::new(term, t.oneshot_timeout_ms as u32),
            socd: Buf::new(),
            stats: TapStats::new(),
            learning: true,
            down: 0,
        }
    }

    /// New settings (a keymap edit or a profile switch). Held keys keep what they latched.
    pub fn configure(
        &mut self,
        layer_count: usize,
        priority: [u8; MAX_LAYERS],
        mt: MtConfig,
        t: Timing,
    ) {
        self.layers.set_priorities(layer_count, priority);
        self.mt.set_config(mt);
        let term = mt.tapping_term_ms as u32;
        self.dt.set_timing(term, t.dance_window_ms as u32);
        self.osm.set_timing(term, t.oneshot_timeout_ms as u32);
    }

    pub const fn layers(&self) -> &LayerStack {
        &self.layers
    }

    pub const fn mt(&self) -> &MtProcessor<N> {
        &self.mt
    }

    pub const fn tap_stats(&self) -> &TapStats<N> {
        &self.stats
    }

    /// Pause or resume learning (tap statistics and adaptive mod-tap timing); keymux pauses it in game mode.
    pub const fn set_learning(&mut self, on: bool) {
        self.learning = on;
        self.mt.set_learning(on);
    }

    pub fn is_down(&self, key: usize) -> bool {
        self.latched.get(key).is_some_and(Option::is_some)
    }

    /// No key is down.
    pub const fn all_up(&self) -> bool {
        self.down == 0
    }

    /// Nothing in flight: no key down, no tap-dance waiting, no one-shot armed.
    pub fn idle(&self) -> bool {
        self.down == 0 && self.dt.is_idle() && self.osm.armed().next().is_none()
    }

    /// `tick` has nothing to do at any time: no tap dance in flight (held ones included) and no one-shot waiting on
    /// its timeout. It stays so until a key goes down or up.
    pub fn time_idle(&self) -> bool {
        self.dt.is_idle() && self.osm.next_deadline().is_none()
    }

    /// When the engine next needs `tick` for time to decide something (tap-dance term or window, one-shot timeout).
    pub fn next_deadline(&self) -> Option<Ms> {
        match (self.dt.next_deadline(), self.osm.next_deadline()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Every layer off but the base and `layer` (a profile key; keymux `TO`), except the layers that a key still
    /// held is holding on (`Mo`): that key's finger is still down, so its layer stays on until it comes up.
    pub fn go_to(&mut self, layer: LayerId) {
        self.leave_to_base();
        self.layers.activate(layer);
    }

    /// Every layer off but the base (a profile switch), except the layers a held key (`Mo`) is holding on. With
    /// all keys up that is the base alone.
    pub fn leave_to_base(&mut self) {
        self.layers.leave_to_base();
        for held in self.latched.iter().flatten() {
            if let Held::Layer(l) = *held {
                self.layers.activate(l);
            }
        }
    }

    /// Everything back to rest: layers to base, every key forgotten. The caller drops what its output holds.
    pub const fn reset(&mut self) {
        self.latched = [None; N];
        self.layers.leave_to_base();
        self.mt.reset_keys();
        self.dt.clear();
        self.osm.clear();
        self.socd.clear();
        self.down = 0;
    }

    /// The action `key` would latch if it went down now.
    pub fn lookup(&self, map: &impl Keymap<X>, key: u8) -> Action<X> {
        Self::resolve_on(self.layers.layers().iter().copied(), map, key)
            .map_or(Action::NoOp, |(_, a)| a)
    }

    /// `layers::resolve` over a stack of this keymap's layers.
    fn resolve_on(
        stack: impl DoubleEndedIterator<Item = LayerId>,
        map: &impl Keymap<X>,
        key: u8,
    ) -> Option<(LayerId, Action<X>)> {
        layers::resolve(stack, |l| {
            Some(map.action(l, key)).filter(|a| !matches!(a, Action::Transparent))
        })
    }

    /// Whether a layer above the base takes `key`: one that is on, or one an undecided layer-tap holds. What
    /// sits in the base layer outside the keymap (the board's steno capture) gets the key only if not.
    pub fn bound_above_base(&self, map: &impl Keymap<X>, key: u8) -> bool {
        // Only the base layer on and no layer-tap undecided (the usual case: the board asks this for most keys every
        // scan): nothing above the base can take the key, so nothing needs looking up.
        if self.layers.layers().len() <= 1 && !self.mt.any_undecided() {
            return false;
        }
        let stack = self.layers.layers().iter().copied();
        Self::resolve_on(stack.chain(self.mt.undecided_layers()), map, key)
            .is_some_and(|(l, _)| l != 0)
    }

    /// `key`, which the engine may never see, goes down at `at`: undecided layer-taps are decided first, as
    /// `press` does.
    pub fn decide_layer_taps(
        &mut self,
        map: &impl Keymap<X>,
        key: u8,
        at: Ms,
        sink: &mut impl Sink<X>,
    ) {
        // Layer keys decide nothing, as in `press`
        if self.mt.any_undecided_layer() && !self.lookup(map, key).is_layer() {
            self.resolve_mod_taps(map, key, at, sink);
        }
    }

    /// Time passed: tap-dances past their term or window and one-shots past their timeout are decided.
    pub fn tick(&mut self, map: &impl Keymap<X>, at: Ms, sink: &mut impl Sink<X>) {
        if !self.dt.is_idle() {
            self.settle_dances(map, at, sink);
        }
        self.expire_oneshots(at, sink);
    }

    /// `key` went down at `at`.
    pub fn press(&mut self, map: &impl Keymap<X>, key: u8, at: Ms, sink: &mut impl Sink<X>) {
        let k = key as usize;
        if k >= N || self.latched[k].is_some() {
            return;
        }
        self.stats.record_press(k, at);
        self.settle_dances(map, at, sink);
        let mut due = Buf::<Due<Sub>, { crate::dt::MAX_DANCES }>::new();
        self.dt.interrupted_by(key, &mut |d| {
            due.push(d);
        });
        for &d in due.iter() {
            self.perform_due(map, d, at, sink);
        }
        self.expire_oneshots(at, sink);
        let mut action = self.lookup(map, key);
        // An undecided layer-tap is decided before the key is looked up, so the key is read on its layer. Layer
        // keys decide nothing, as for any mod-tap.
        if !action.is_layer() && self.mt.any_undecided_layer() {
            self.resolve_mod_taps(map, key, at, sink);
            action = self.lookup(map, key);
        }
        let held = self.emit(map, action, key, at, sink);
        self.latched[k] = Some(held);
        self.down += 1;
        if action.is_layer() {
            // The layer under an armed one-shot changed: it comes up.
            self.osm.release_all(&mut |m| sink.key(m, false, true));
        } else if consumes_one_shot(&action) {
            self.osm.on_other_key_press(key);
        }
    }

    /// `key` came up at `at`.
    pub fn release(&mut self, map: &impl Keymap<X>, key: u8, at: Ms, sink: &mut impl Sink<X>) {
        let k = key as usize;
        if k >= N {
            return;
        }
        self.stats.record_release(k, at, self.learning);
        self.settle_dances(map, at, sink);
        self.expire_oneshots(at, sink);
        if let Some(held) = self.latched[k].take() {
            self.down -= 1;
            self.unemit(held, key, at, sink);
        }
        self.osm
            .on_other_key_release(key, &mut |m| sink.key(m, false, true));
    }

    /// `u` (opposed by `other`) went down or up: the old winner of the pair comes up, the new one goes down.
    fn socd_change(&mut self, u: u8, other: u8, down: bool, sink: &mut impl Sink<X>) {
        let winner = |held: &Buf<u8, MAX_SOCD_HELD>| {
            held.iter().rev().find(|&&h| h == u || h == other).copied()
        };
        let before = winner(&self.socd);
        let at = self.socd.position(|&h| h == u);
        match (down, at) {
            (true, None) => {
                self.socd.push(u);
            }
            (false, Some(i)) => {
                self.socd.remove(i);
            }
            _ => {}
        }
        let after = winner(&self.socd);
        if before != after {
            if let Some(b) = before {
                sink.key(b, false, false);
            }
            if let Some(a) = after {
                sink.key(a, true, false);
            }
        }
    }

    fn expire_oneshots(&mut self, at: Ms, sink: &mut impl Sink<X>) {
        self.osm.expire(at, &mut |m| sink.key(m, false, true));
    }

    fn settle_dances(&mut self, map: &impl Keymap<X>, at: Ms, sink: &mut impl Sink<X>) {
        let mut due = Buf::<Due<Sub>, { crate::dt::MAX_DANCES }>::new();
        self.dt.due(at, &mut |d| {
            due.push(d);
        });
        for &d in due.iter() {
            self.perform_due(map, d, at, sink);
        }
    }

    fn perform_due(
        &mut self,
        map: &impl Keymap<X>,
        due: Due<Sub>,
        at: Ms,
        sink: &mut impl Sink<X>,
    ) {
        match due {
            Due::Hold(key, sub) => {
                let held = self.emit_sub(map, sub, key, at, sink);
                match self.latched.get_mut(key as usize) {
                    // The key is down, so its release lets go of what was just pressed.
                    Some(Some(Held::Dt(pressed))) => *pressed = Some((sub, held)),
                    _ => self.unemit_sub(held, key, at, sink),
                }
            }
            Due::Tap(key, sub) => {
                let held = self.emit_sub(map, sub, key, at, sink);
                self.unemit_sub(held, key, at, sink);
            }
        }
    }

    fn mt_out(r: MtResolution, layers: &mut LayerStack, sink: &mut impl Sink<X>) {
        // A layer-tap's hold turns its layer on and off.
        let (MtAction::TapPress(u)
        | MtAction::TapPressRelease(u)
        | MtAction::HoldPress(u)
        | MtAction::HoldPressRelease(u)
        | MtAction::ReleaseHold(u)) = r.action;
        if let Some(l) = held_layer(u) {
            match r.action {
                MtAction::HoldPress(_) => layers.activate(l),
                MtAction::ReleaseHold(_) => layers.deactivate(l),
                _ => {}
            }
            return;
        }
        match r.action {
            MtAction::TapPress(u) | MtAction::HoldPress(u) => sink.key(u, true, true),
            MtAction::TapPressRelease(u) | MtAction::HoldPressRelease(u) => sink.tap(u),
            MtAction::ReleaseHold(u) => sink.key(u, false, true),
        }
    }

    /// A key-like press: undecided mod-taps resolve first (permissive hold), so a modifier is down before it.
    fn resolve_mod_taps(&mut self, map: &impl Keymap<X>, key: u8, at: Ms, sink: &mut impl Sink<X>) {
        if self.mt.any_undecided() {
            let layers = &mut self.layers;
            self.mt.on_other_key_press(map.hand(key), at, &mut |r| {
                Self::mt_out(r, layers, sink);
            });
        }
    }

    fn emit(
        &mut self,
        map: &impl Keymap<X>,
        action: Action<X>,
        key: u8,
        at: Ms,
        sink: &mut impl Sink<X>,
    ) -> Held<X> {
        match action {
            Action::Transparent | Action::NoOp => Held::Nothing,
            Action::Key(u) => {
                self.resolve_mod_taps(map, key, at, sink);
                sink.key(u, true, false);
                Held::Key(u)
            }
            Action::KeyMods(u, mods) => {
                self.resolve_mod_taps(map, key, at, sink);
                press_mods(mods, true, sink);
                sink.key(u, true, false);
                Held::KeyMods(u, mods)
            }
            Action::Mo(l) => {
                self.layers.activate(l);
                Held::Layer(l)
            }
            Action::Tg(l) => {
                self.layers.toggle(l);
                Held::Nothing
            }
            Action::To(l) => {
                self.layers.to(l);
                Held::Nothing
            }
            Action::ModTap(tap, hold) => {
                // keymux `handle_press`: other undecided mod-taps resolve as for any key, then this one starts.
                self.resolve_mod_taps(map, key, at, sink);
                if let Some(r) = self.mt.on_press(key, tap, hold, map.hand(key), at) {
                    Self::mt_out(r, &mut self.layers, sink);
                }
                Held::Mt
            }
            Action::TapDance(tap, double) => match self.dt.on_press(key, tap, double, at) {
                Some(second) => {
                    let h = self.emit_sub(map, second, key, at, sink);
                    Held::Dt(Some((second, h)))
                }
                None => Held::Dt(None),
            },
            Action::OneShot(m) => {
                if self.osm.on_press(key, m, at) {
                    sink.key(m, true, true);
                }
                Held::Osm
            }
            Action::Socd(u, other) => {
                // No mod-tap is decided here, as in keymux `emit_socd`.
                self.socd_change(u, other, true, sink);
                Held::Socd(u, other)
            }
            Action::Extra(x) => {
                if x.is_key_like() {
                    self.resolve_mod_taps(map, key, at, sink);
                }
                sink.extra(key, x, true);
                Held::Extra(x)
            }
        }
    }

    fn emit_sub(
        &mut self,
        map: &impl Keymap<X>,
        sub: Sub,
        key: u8,
        at: Ms,
        sink: &mut impl Sink<X>,
    ) -> SubHeld {
        match sub {
            Sub::Key(u) => {
                self.resolve_mod_taps(map, key, at, sink);
                sink.key(u, true, true);
                SubHeld::Key(u)
            }
            Sub::KeyMods(u, mods) => {
                self.resolve_mod_taps(map, key, at, sink);
                press_mods(mods, true, sink);
                sink.key(u, true, true);
                SubHeld::KeyMods(u, mods)
            }
            Sub::Mo(l) => {
                self.layers.activate(l);
                SubHeld::Layer(l)
            }
            Sub::Tg(l) => {
                self.layers.toggle(l);
                SubHeld::Nothing
            }
            Sub::To(l) => {
                self.layers.to(l);
                SubHeld::Nothing
            }
            Sub::OneShot(m) => {
                if self.osm.on_press(key, m, at) {
                    sink.key(m, true, true);
                }
                SubHeld::Osm
            }
        }
    }

    fn unemit_sub(&mut self, held: SubHeld, key: u8, at: Ms, sink: &mut impl Sink<X>) {
        match held {
            SubHeld::Key(u) => sink.key(u, false, true),
            SubHeld::KeyMods(u, mods) => {
                sink.key(u, false, true);
                press_mods(mods, false, sink);
            }
            SubHeld::Layer(l) => self.layers.deactivate(l),
            // A one-shot decided once the dance key is up (a tap, or a hold settled late) is let go at once, as a
            // tap of an OSM key: it arms for the next key and expires on its timeout. One the dance key holds is let
            // go by that key's release (`unemit`, `Held::Dt`), which never comes here.
            SubHeld::Osm => {
                if let Some(m) = self.osm.on_release(key, at) {
                    sink.key(m, false, true);
                }
            }
            SubHeld::Nothing => {}
        }
    }

    fn unemit(&mut self, held: Held<X>, key: u8, at: Ms, sink: &mut impl Sink<X>) {
        match held {
            Held::Key(u) => sink.key(u, false, false),
            Held::KeyMods(u, mods) => {
                sink.key(u, false, false);
                press_mods(mods, false, sink);
            }
            Held::Layer(l) => self.layers.deactivate(l),
            Held::Mt => {
                if let Some(r) = self.mt.on_release(key, at) {
                    Self::mt_out(r, &mut self.layers, sink);
                }
            }
            Held::Dt(pressed) => {
                self.dt.on_release(key, at);
                if let Some((sub, h)) = pressed {
                    if let Sub::OneShot(_) = sub {
                        if let Some(m) = self.osm.on_release(key, at) {
                            sink.key(m, false, true);
                        }
                    } else {
                        self.unemit_sub(h, key, at, sink);
                    }
                }
            }
            Held::Osm => {
                if let Some(m) = self.osm.on_release(key, at) {
                    sink.key(m, false, true);
                }
            }
            Held::Socd(u, other) => self.socd_change(u, other, false, sink),
            Held::Extra(x) => sink.extra(key, x, false),
            Held::Nothing => {}
        }
    }
}

fn press_mods<X>(mods: u8, down: bool, sink: &mut impl Sink<X>) {
    for b in 0..8u8 {
        if mods & (1 << b) != 0 {
            sink.key(0xE0 + b, down, false);
        }
    }
}

/// Whether pressing `action` is what an armed one-shot waits for (keymux `consumes_one_shot`): a key to go under
/// it, not another modifier, a layer switch or a command.
pub fn consumes_one_shot<X: ExtraAction>(action: &Action<X>) -> bool {
    match action {
        Action::Key(u) | Action::KeyMods(u, _) => !is_modifier(*u),
        Action::ModTap(..) | Action::TapDance(..) | Action::Socd(..) => true,
        Action::Extra(x) => x.is_key_like(),
        Action::OneShot(_)
        | Action::Mo(_)
        | Action::Tg(_)
        | Action::To(_)
        | Action::Transparent
        | Action::NoOp => false,
    }
}
