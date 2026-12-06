//! Tap statistics (keymux `RollingStats` in `actions/mt.rs` and `adaptive.rs`).
//!
//! An exponential moving average of how long a key is held when it is tapped, and an adaptive threshold that
//! follows it `margin` milliseconds above. Mod-tap keys use their own copy for adaptive timing (`mt`); `TapStats`
//! keeps one for every key, for the host to read (keymux's `all_key_stats.json`).
//!
//! keymux computes `alpha * x + (1 - alpha) * y` with a fused multiply-add (std only); here it is two float
//! operations, which differs in the last bit at most. The board does not persist the statistics: they live in RAM
//! and start over at power-up (the host reads them over HID).

use crate::{Ms, elapsed};

/// Smoothing for about a 100-sample window (keymux `ALPHA`).
pub const ALPHA: f32 = 0.02;
/// Taps longer than this are not counted in `TapStats` (keymux `TAP_THRESHOLD_MS`).
pub const TAP_THRESHOLD_MS: u32 = 130;
/// keymux `TARGET_MARGIN_MS` for `TapStats`.
pub const TARGET_MARGIN_MS: u32 = 30;
/// Clamp of the adaptive threshold, milliseconds.
pub const THRESHOLD_MIN: f32 = 50.0;
pub const THRESHOLD_MAX: f32 = 500.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RollingStats {
    /// Average tap duration, milliseconds.
    pub avg_tap_ms: f32,
    pub samples: u32,
    /// Adaptive threshold, milliseconds: stays about `margin` above the average tap.
    pub threshold_ms: f32,
}

impl RollingStats {
    pub const fn new(base_threshold_ms: f32) -> Self {
        Self {
            avg_tap_ms: 0.0,
            samples: 0,
            threshold_ms: base_threshold_ms,
        }
    }

    /// Adds one tap of `duration_ms`.
    // `mul_add` needs std (libm); see the module comment.
    #[allow(clippy::suboptimal_flops)]
    pub fn update_tap(&mut self, duration_ms: f32, margin_ms: f32) {
        if self.samples == 0 {
            self.avg_tap_ms = duration_ms;
        } else {
            self.avg_tap_ms = ALPHA * duration_ms + (1.0 - ALPHA) * self.avg_tap_ms;
        }
        self.samples = self.samples.saturating_add(1);
        let target = self.avg_tap_ms + margin_ms;
        self.threshold_ms = ALPHA * target + (1.0 - ALPHA) * self.threshold_ms;
        self.threshold_ms = self.threshold_ms.clamp(THRESHOLD_MIN, THRESHOLD_MAX);
    }
}

impl Default for RollingStats {
    fn default() -> Self {
        Self::new(200.0)
    }
}

/// Tap statistics of every key, by key index (keymux `AdaptiveProcessor`).
#[derive(Clone, Debug)]
pub struct TapStats<const N: usize> {
    pressed_at: [Option<Ms>; N],
    stats: [RollingStats; N],
}

impl<const N: usize> Default for TapStats<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> TapStats<N> {
    pub const fn new() -> Self {
        Self {
            pressed_at: [None; N],
            stats: [RollingStats::new(TAP_THRESHOLD_MS as f32); N],
        }
    }

    pub fn record_press(&mut self, key: usize, at: Ms) {
        if let Some(p) = self.pressed_at.get_mut(key) {
            *p = Some(at);
        }
    }

    /// The key came up at `at`; a press shorter than `TAP_THRESHOLD_MS` counts as a tap unless `learning` is off
    /// (keymux pauses it in game mode).
    pub fn record_release(&mut self, key: usize, at: Ms, learning: bool) {
        let Some(press) = self.pressed_at.get_mut(key).and_then(Option::take) else {
            return;
        };
        let d = elapsed(at, press);
        if d < TAP_THRESHOLD_MS && learning {
            self.stats[key].update_tap(d as f32, TARGET_MARGIN_MS as f32);
        }
    }

    pub fn get(&self, key: usize) -> Option<&RollingStats> {
        self.stats.get(key)
    }

    pub const fn clear(&mut self) {
        *self = Self::new();
    }
}
