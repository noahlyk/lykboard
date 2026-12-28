//! Mod-tap (keymux `actions/mt.rs`): a key that is its tap key when tapped and a modifier when held.
//!
//! Decided by key events only, never by a timer while the key is down (as in keymux):
//! - **Permissive hold**: another key goes down while the mod-tap is undecided → hold.
//! - **Same-hand roll** (before permissive hold): the other key is on the same hand and went down within
//!   `roll_window` of the mod-tap → tap.
//! - **Opposite-hand chord**: the other key is on the other hand and within `chord_window` → hold.
//! - **Multi-mod**: `multi_mod_threshold` or more undecided mod-taps on one hand → all hold.
//! - **Release**: held shorter than the threshold → tap; longer → hold, except that with `hold_do_nothing_emits_tap`
//!   a hold that did nothing types the tap key.
//! - **Double-tap then hold**: pressed again within `double_tap_window` of a tap → the tap key is held until
//!   release.
//! - **Cross-hand unwrap**: pressed while a mod-tap of the other hand is held as a modifier → its tap key, at
//!   once.
//! - **Adaptive timing**: the threshold of each key follows its own average tap (`stats::RollingStats`) once it
//!   has a sample; learning can be paused (keymux pauses it in game mode).
//! - **Predictive scoring** (off by default in keymux too): a small hold-intent score from context.
//!
//! Differences from keymux, on purpose:
//! - Undecided keys are resolved in the order they went down (keymux walks a `HashMap`: arbitrary order).
//! - A mod-tap resolved to its tap by a same-hand roll keeps the tap key down until the mod-tap comes up and then
//!   releases it. keymux up to `fix/mt-roll-release` sent the tap key's press and forgot the key, so nothing ever
//!   released it.

use crate::stats::RollingStats;
use crate::{Hand, Ms, elapsed};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MtConfig {
    pub tapping_term_ms: u16,
    pub permissive_hold: bool,
    pub same_hand_roll_detection: bool,
    pub opposite_hand_chord_detection: bool,
    pub multi_mod_detection: bool,
    pub multi_mod_threshold: u8,
    pub adaptive_timing: bool,
    pub predictive_scoring: bool,
    pub roll_detection_window_ms: u16,
    pub chord_detection_window_ms: u16,
    pub double_tap_then_hold: bool,
    pub double_tap_window_ms: u16,
    pub cross_hand_unwrap: bool,
    pub adaptive_target_margin_ms: u16,
    pub hold_do_nothing_emits_tap: bool,
}

impl MtConfig {
    /// keymux's defaults (`MtConfig::default`, tapping term 130 ms from `default_tapping_term`).
    pub const DEFAULT: Self = Self {
        tapping_term_ms: 130,
        permissive_hold: true,
        same_hand_roll_detection: true,
        opposite_hand_chord_detection: true,
        multi_mod_detection: true,
        multi_mod_threshold: 2,
        adaptive_timing: false,
        predictive_scoring: false,
        roll_detection_window_ms: 150,
        chord_detection_window_ms: 50,
        double_tap_then_hold: false,
        double_tap_window_ms: 300,
        cross_hand_unwrap: true,
        adaptive_target_margin_ms: 30,
        hold_do_nothing_emits_tap: true,
    };
}

impl Default for MtConfig {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What a resolution asks the output to do, with a keyboard usage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MtAction {
    /// Tap key down (stays down until a later `ReleaseHold`).
    TapPress(u8),
    /// Tap key down and up.
    TapPressRelease(u8),
    /// Modifier down.
    HoldPress(u8),
    /// Modifier down and up.
    HoldPressRelease(u8),
    /// Let go of what an earlier `TapPress` or `HoldPress` of this key pressed.
    ReleaseHold(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MtResolution {
    pub key: u8,
    pub action: MtAction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct MtKey {
    tap: u8,
    hold: u8,
    pressed_at: Ms,
    score: f32,
    hand: Hand,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    Free,
    Undecided(MtKey),
    /// Resolved to hold: the modifier is down.
    Hold(MtKey),
    /// Cross-hand unwrap: the tap key is down.
    Unwrapped(MtKey),
    /// Same-hand roll: the tap key is down (board only, see the module comment).
    Tapped(u8),
    /// Double-tap then hold: the tap key is down.
    HoldingTap(u8),
}

const RECENT: usize = 10;

#[derive(Clone, Debug)]
pub struct MtProcessor<const N: usize> {
    cfg: MtConfig,
    slots: [Slot; N],
    /// Undecided keys in the order they went down.
    order: crate::buf::Buf<u8, N>,
    last_tap: [Option<Ms>; N],
    stats: [RollingStats; N],
    recent: crate::buf::Buf<(Hand, Ms), RECENT>,
    learning: bool,
}

impl<const N: usize> MtProcessor<N> {
    pub const fn new(cfg: MtConfig) -> Self {
        Self {
            cfg,
            slots: [Slot::Free; N],
            order: crate::buf::Buf::new(),
            last_tap: [None; N],
            stats: [RollingStats::new(cfg.tapping_term_ms as f32); N],
            recent: crate::buf::Buf::new(),
            learning: true,
        }
    }

    pub const fn config(&self) -> &MtConfig {
        &self.cfg
    }

    /// New settings. Keys mid-decision keep going; learned statistics are kept.
    pub const fn set_config(&mut self, cfg: MtConfig) {
        self.cfg = cfg;
    }

    /// Pause or resume adaptive learning (keymux pauses it in game mode).
    pub const fn set_learning(&mut self, on: bool) {
        self.learning = on;
    }

    /// The learned statistics of `key` (meaningful once `samples` > 0).
    pub fn stats(&self, key: usize) -> Option<&RollingStats> {
        self.stats.get(key)
    }

    /// The threshold `key` is decided with now, milliseconds.
    pub fn threshold(&self, key: usize) -> u32 {
        if self.cfg.adaptive_timing
            && let Some(s) = self.stats.get(key)
            && s.samples >= 1
        {
            return s.threshold_ms as u32;
        }
        self.cfg.tapping_term_ms as u32
    }

    /// True while `key` is a mod-tap that has not been decided.
    pub fn is_undecided(&self, key: usize) -> bool {
        matches!(self.slots.get(key), Some(Slot::Undecided(_)))
    }

    /// A layer-tap is undecided.
    pub fn any_undecided_layer(&self) -> bool {
        self.order.iter().any(|&k| {
            matches!(self.slots[k as usize], Slot::Undecided(m) if crate::held_layer(m.hold).is_some())
        })
    }

    /// The layers that the undecided layer-taps hold if they are decided as holds, oldest first.
    pub fn undecided_layers(&self) -> impl DoubleEndedIterator<Item = u8> {
        self.order
            .iter()
            .filter_map(|&k| match self.slots[k as usize] {
                Slot::Undecided(m) => crate::held_layer(m.hold),
                _ => None,
            })
    }

    /// Any mod-tap undecided.
    pub const fn any_undecided(&self) -> bool {
        !self.order.is_empty()
    }

    /// Forget every key in flight (all keys released at once, e.g. calibration); statistics stay.
    pub const fn reset_keys(&mut self) {
        self.slots = [Slot::Free; N];
        self.order.clear();
        self.recent.clear();
    }

    /// A mod-tap key went down at `at`. `Some` when it is decided at once: a double tap (tap key held) or a
    /// cross-hand unwrap (tap key down). Call `on_other_key_press` first, as for any key (keymux `handle_press`).
    pub fn on_press(
        &mut self,
        key: u8,
        tap: u8,
        hold: u8,
        hand: Hand,
        at: Ms,
    ) -> Option<MtResolution> {
        let k = key as usize;
        if k >= N {
            return None;
        }
        if self.cfg.double_tap_then_hold
            && let Some(last) = self.last_tap[k]
            && elapsed(at, last) < self.cfg.double_tap_window_ms as u32
        {
            self.slots[k] = Slot::HoldingTap(tap);
            return Some(MtResolution {
                key,
                action: MtAction::HoldPress(tap),
            });
        }
        let mut mt = MtKey {
            tap,
            hold,
            pressed_at: at,
            score: 0.0,
            hand,
        };
        if self.cfg.cross_hand_unwrap && hand != Hand::Unknown {
            // keymux checks every key it keeps as held, the unwrapped ones included.
            let opposite = self.slots.iter().any(|s| match s {
                // A held layer is not a modifier: it unwraps nothing.
                Slot::Hold(h) | Slot::Unwrapped(h) => {
                    crate::held_layer(h.hold).is_none() && h.hand != Hand::Unknown && h.hand != hand
                }
                _ => false,
            });
            if opposite {
                self.slots[k] = Slot::Unwrapped(mt);
                return Some(MtResolution {
                    key,
                    action: MtAction::TapPress(tap),
                });
            }
        }
        if self.cfg.predictive_scoring {
            mt.score = self.hold_intent(&mt, at);
        }
        if self.recent.is_full() {
            self.recent.remove(0);
        }
        self.recent.push((hand, at));
        if let Slot::Undecided(_) = self.slots[k]
            && let Some(i) = self.order.position(|&o| o == key)
        {
            self.order.remove(i);
        }
        self.slots[k] = Slot::Undecided(mt);
        self.order.push(key);
        None
    }

    /// Another key (on `other_hand`) went down at `at` while mod-taps may be undecided: roll, chord, permissive
    /// hold and multi-mod decide them now. Resolutions go to `out` in the order the mod-taps went down.
    pub fn on_other_key_press(
        &mut self,
        other_hand: Hand,
        at: Ms,
        out: &mut impl FnMut(MtResolution),
    ) {
        let c = self.cfg;
        if !c.permissive_hold && !c.same_hand_roll_detection && !c.opposite_hand_chord_detection {
            return;
        }
        let pending = self.order;
        for &key in pending.iter() {
            let Slot::Undecided(mt) = self.slots[key as usize] else {
                continue;
            };
            let since = elapsed(at, mt.pressed_at);
            if c.same_hand_roll_detection
                && mt.hand != Hand::Unknown
                && mt.hand == other_hand
                && since < c.roll_detection_window_ms as u32
            {
                out(self.resolve_to_tap(key));
                continue;
            }
            if c.opposite_hand_chord_detection
                && mt.hand != Hand::Unknown
                && other_hand != Hand::Unknown
                && mt.hand != other_hand
                && since < c.chord_detection_window_ms as u32
            {
                out(self.resolve_to_hold(key));
                continue;
            }
            if c.permissive_hold {
                out(self.resolve_to_hold(key));
            }
        }
        if c.multi_mod_detection {
            self.detect_multi_mod(out);
        }
    }

    /// The mod-tap key came up at `at`.
    pub fn on_release(&mut self, key: u8, at: Ms) -> Option<MtResolution> {
        let k = key as usize;
        if k >= N {
            return None;
        }
        let slot = core::mem::replace(&mut self.slots[k], Slot::Free);
        let action = match slot {
            Slot::Free => return None,
            Slot::HoldingTap(tap) | Slot::Tapped(tap) => MtAction::ReleaseHold(tap),
            Slot::Hold(mt) => MtAction::ReleaseHold(mt.hold),
            Slot::Unwrapped(mt) => MtAction::ReleaseHold(mt.tap),
            Slot::Undecided(mt) => {
                if let Some(i) = self.order.position(|&o| o == key) {
                    self.order.remove(i);
                }
                let duration = elapsed(at, mt.pressed_at);
                let threshold = self.threshold(k);
                let past = duration >= threshold;
                let should_hold = if self.cfg.predictive_scoring {
                    mt.score > 0.5 || past
                } else {
                    past
                };
                let tap_anyway = past && self.cfg.hold_do_nothing_emits_tap && mt.score <= 0.5;
                if tap_anyway || !should_hold {
                    // keymux records this duration as a tap in both cases, also a long hold that did nothing.
                    self.record_tap(k, duration, at);
                    MtAction::TapPressRelease(mt.tap)
                } else {
                    MtAction::HoldPressRelease(mt.hold)
                }
            }
        };
        Some(MtResolution { key, action })
    }

    fn record_tap(&mut self, k: usize, duration: u32, at: Ms) {
        if self.cfg.double_tap_then_hold {
            self.last_tap[k] = Some(at);
        }
        if self.cfg.adaptive_timing && self.learning {
            self.stats[k].update_tap(duration as f32, self.cfg.adaptive_target_margin_ms as f32);
        }
    }

    fn take_undecided(&mut self, key: u8) -> Option<MtKey> {
        let k = key as usize;
        if let Slot::Undecided(mt) = self.slots[k] {
            if let Some(i) = self.order.position(|&o| o == key) {
                self.order.remove(i);
            }
            Some(mt)
        } else {
            None
        }
    }

    fn resolve_to_tap(&mut self, key: u8) -> MtResolution {
        let mt = self.take_undecided(key).expect("undecided");
        self.slots[key as usize] = Slot::Tapped(mt.tap);
        MtResolution {
            key,
            action: MtAction::TapPress(mt.tap),
        }
    }

    fn resolve_to_hold(&mut self, key: u8) -> MtResolution {
        let mt = self.take_undecided(key).expect("undecided");
        self.slots[key as usize] = Slot::Hold(mt);
        MtResolution {
            key,
            action: MtAction::HoldPress(mt.hold),
        }
    }

    fn detect_multi_mod(&mut self, out: &mut impl FnMut(MtResolution)) {
        let threshold = self.cfg.multi_mod_threshold as usize;
        for hand in [Hand::Left, Hand::Right] {
            let count = self
                .order
                .iter()
                .filter(
                    |&&k| matches!(self.slots[k as usize], Slot::Undecided(m) if m.hand == hand),
                )
                .count();
            if count >= threshold {
                let pending = self.order;
                for &k in pending.iter() {
                    if matches!(self.slots[k as usize], Slot::Undecided(m) if m.hand == hand) {
                        out(self.resolve_to_hold(k));
                    }
                }
            }
        }
    }

    fn hold_intent(&self, mt: &MtKey, at: Ms) -> f32 {
        let mut score: f32 = 0.0;
        if !self.order.is_empty() {
            score += 0.3;
        }
        let recent_same_hand = self
            .recent
            .iter()
            .filter(|(hand, t)| *hand == mt.hand && elapsed(at, *t) < 200)
            .count();
        if recent_same_hand > 1 {
            score -= 0.2;
        }
        score.clamp(0.0, 1.0)
    }
}
