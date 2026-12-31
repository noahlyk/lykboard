//! Per-key actuation with rapid trigger.
//!
//! Input is the calibrated travel `distance` (0 = rest, `TRAVEL_FULL` = bottom-out). Without rapid trigger a key
//! presses at `actuation` and releases at `actuation - release_hysteresis`. With rapid trigger, once a key has
//! crossed `actuation` it is in the rapid trigger zone: it releases as soon as it rises `rt_release_sensitivity`
//! above its deepest point and presses again as soon as it goes `rt_press_sensitivity` below its highest point,
//! anywhere in the zone. The zone ends when the key comes back above the reset point (`actuation -
//! release_hysteresis`, or the top dead zone with `continuous`), and the next press needs `actuation` again.
//! Thresholds apply after the dead zones are stretched out (`RtConfig::scale`). Noise smaller than both
//! sensitivities and the hysteresis, times the usable fraction of travel, cannot produce an edge: no chatter.

use crate::settings::TRAVEL_FULL;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RtConfig {
    pub actuation: u16,
    pub release_hysteresis: u16,
    pub rapid_trigger: bool,
    pub rt_press_sensitivity: u16,
    pub rt_release_sensitivity: u16,
    /// Stay in the rapid trigger zone until the key is fully up (top dead zone), not just above the actuation point.
    pub continuous: bool,
    /// Distances at or below this read as 0 (key at rest); thresholds are measured from here.
    pub top_deadzone: u16,
    /// Distances at or above `TRAVEL_FULL - bottom_deadzone` read as `TRAVEL_FULL` (bottomed out).
    pub bottom_deadzone: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Press,
    Release,
}

impl RtConfig {
    /// Checks the settings make sense; used in a const assertion on `settings::RT`.
    pub const fn validate(&self) -> Result<(), &'static str> {
        // Every value is bounded by the travel first, so the sums below cannot overflow or underflow on hostile
        // input (the settings now also arrive over USB).
        if self.actuation > TRAVEL_FULL
            || self.release_hysteresis > TRAVEL_FULL
            || self.rt_press_sensitivity > TRAVEL_FULL
            || self.rt_release_sensitivity > TRAVEL_FULL
            || self.top_deadzone > TRAVEL_FULL
            || self.bottom_deadzone > TRAVEL_FULL
        {
            return Err("value beyond the full travel");
        }
        if self.release_hysteresis == 0
            || self.rt_press_sensitivity == 0
            || self.rt_release_sensitivity == 0
        {
            return Err("hysteresis and sensitivities must be non-zero");
        }
        if self.top_deadzone + self.bottom_deadzone >= TRAVEL_FULL {
            return Err("dead zones overlap");
        }
        if self.actuation >= TRAVEL_FULL - self.bottom_deadzone {
            return Err("actuation point inside the bottom dead zone");
        }
        if self.release_hysteresis >= self.actuation
            || self.actuation - self.release_hysteresis <= self.top_deadzone
        {
            return Err("release point must lie below actuation and above the top dead zone");
        }
        Ok(())
    }

    /// Applies the dead zones: the travel between them is stretched to 0..=`TRAVEL_FULL`. Stretching instead of
    /// clipping keeps the mapping continuous, so noise near a dead-zone edge cannot jump by the dead zone's width
    /// (a clipped bottom dead zone turns 40 units of noise at its edge into a release and re-press).
    pub const fn scale(&self, distance: u16) -> u16 {
        let usable = (TRAVEL_FULL - self.top_deadzone - self.bottom_deadzone) as u32;
        if distance <= self.top_deadzone {
            0
        } else if distance >= TRAVEL_FULL - self.bottom_deadzone {
            TRAVEL_FULL
        } else {
            ((distance - self.top_deadzone) as u32 * TRAVEL_FULL as u32 / usable) as u16
        }
    }

    /// At or below this distance (after scaling) a key without rapid trigger releases and a key leaves the zone.
    pub const fn reset_point(&self) -> u16 {
        if self.rapid_trigger && self.continuous {
            0
        } else {
            self.actuation - self.release_hysteresis
        }
    }
}

/// `RtConfig::scale` with the division precomputed.
///
/// Built once per profile activation, off the hot path; per sample it is a compare chain and one 32x32 -> 64
/// multiply. Equal to `scale` for every input (tested for every usable width, and random dead-zone splits).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Scaler {
    top: u16,
    bottom_edge: u16,
    /// `ceil(TRAVEL_FULL * 2^32 / usable)`
    recip: u64,
}

impl Scaler {
    /// For a validated config (dead zones leave a positive usable width).
    pub const fn new(cfg: &RtConfig) -> Self {
        let usable = (TRAVEL_FULL - cfg.top_deadzone - cfg.bottom_deadzone) as u64;
        Self {
            top: cfg.top_deadzone,
            bottom_edge: TRAVEL_FULL - cfg.bottom_deadzone,
            recip: ((TRAVEL_FULL as u64) << 32).div_ceil(usable),
        }
    }

    #[inline]
    pub const fn apply(&self, distance: u16) -> u16 {
        if distance <= self.top {
            0
        } else if distance >= self.bottom_edge {
            TRAVEL_FULL
        } else {
            (((distance - self.top) as u64 * self.recip) >> 32) as u16
        }
    }
}

/// State of one key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyState {
    pressed: bool,
    in_zone: bool,
    /// Deepest point while pressed, highest point while released inside the zone.
    extreme: u16,
}

impl KeyState {
    pub const fn new() -> Self {
        Self {
            pressed: false,
            in_zone: false,
            extreme: 0,
        }
    }

    pub const fn pressed(&self) -> bool {
        self.pressed
    }

    /// Fully up: not pressed and not in the rapid trigger zone, so a mode change cannot cut a stroke in half.
    pub const fn idle(&self) -> bool {
        !self.pressed && !self.in_zone
    }

    /// The deepest point of a key that is down is `f` (scaled): what the filtered depth has reached, for a key that
    /// was fed another (`engine::Engine::lead_end`).
    pub const fn set_deepest(&mut self, f: u16) {
        if self.pressed {
            self.extreme = f;
        }
    }

    /// One sample of a key read ahead of its filter (`crate::wasd`): `f` the filtered depth, `now` the newest reading's
    /// (both scaled). `rested`: the key has been at rest since it was last down. `trial`: samples left in which the press
    /// waits for the filtered depth, 0 otherwise; the caller keeps it with the state.
    ///
    /// - The press at the actuation point is the reading's, for a `rested` key; it is then on trial, as after a leading
    ///   reading (`engine::Engine::lead_begin`): nothing lets go of the key until the filtered depth is at the point,
    ///   for `engine::TRIAL_SCANS` at the longest. Any other key is pressed by the filtered depth.
    /// - A release is the filtered depth's and the reading's together (neither alone lets a held key go), or the
    ///   reading's alone once it is `margin` past the step; a press again inside the zone likewise.
    /// - The deepest and highest points the steps are measured from are the filtered depth's, always.
    pub fn update_ahead(
        &mut self,
        cfg: &RtConfig,
        f: u16,
        now: u16,
        margin: u16,
        rested: bool,
        trial: &mut u8,
    ) -> Option<Edge> {
        if !self.in_zone {
            if f >= cfg.actuation || rested && now >= cfg.actuation {
                self.in_zone = true;
                self.pressed = true;
                self.extreme = f;
                *trial = if f >= cfg.actuation {
                    0
                } else {
                    crate::engine::TRIAL_SCANS
                };
                return Some(Edge::Press);
            }
            return None;
        }
        // where the key is for a release: the deeper of the two, or the reading once it is well past
        let held = f.max(now).min(now.saturating_add(margin));
        if *trial != 0 {
            *trial -= 1;
            self.extreme = self.extreme.max(f);
            if f >= cfg.actuation {
                *trial = 0;
            } else if *trial != 0 {
                return None;
            }
        }
        if held <= cfg.reset_point() {
            self.in_zone = false;
            if self.pressed {
                self.pressed = false;
                return Some(Edge::Release);
            }
            return None;
        }
        if !cfg.rapid_trigger {
            return None;
        }
        if self.pressed {
            self.extreme = self.extreme.max(f);
            if self.extreme.saturating_sub(held) >= cfg.rt_release_sensitivity {
                self.pressed = false;
                // (no deeper than the step below the point it was measured from: going all the way back down presses
                // it again, whatever the filter has not seen)
                self.extreme = f.min(self.extreme - cfg.rt_release_sensitivity);
                return Some(Edge::Release);
            }
        } else {
            self.extreme = self.extreme.min(f);
            let deep = f.min(now).max(now.saturating_sub(margin));
            if deep.saturating_sub(self.extreme) >= cfg.rt_press_sensitivity {
                self.pressed = true;
                self.extreme = f.max(self.extreme + cfg.rt_press_sensitivity);
                return Some(Edge::Press);
            }
        }
        None
    }

    /// The same key down or up, its deepest or highest point taken from the next depth it is given.
    #[must_use]
    pub const fn reseeded(mut self) -> Self {
        self.extreme = if self.pressed { 0 } else { TRAVEL_FULL };
        self
    }

    /// In the rapid trigger zone (down, or up without having left it).
    pub const fn in_zone(&self) -> bool {
        self.in_zone
    }

    /// The deepest point while pressed, the highest while let go in the zone.
    pub const fn extreme(&self) -> u16 {
        self.extreme
    }

    /// The depth at which the next edge towards `d` comes.
    pub fn next_point(&self, cfg: &RtConfig, d: u16) -> u16 {
        if !self.in_zone {
            return cfg.actuation;
        }
        let reset = cfg.reset_point();
        if !cfg.rapid_trigger {
            return reset;
        }
        if self.pressed {
            let from = self.extreme.max(d);
            from.saturating_sub(cfg.rt_release_sensitivity).max(reset)
        } else {
            self.extreme.min(d) + cfg.rt_press_sensitivity
        }
    }

    /// Feeds one sample; returns the edge it caused, if any.
    pub const fn update(&mut self, cfg: &RtConfig, distance: u16) -> Option<Edge> {
        self.update_scaled(cfg, cfg.scale(distance))
    }

    /// Re-seeds the state from the current scaled depth `d` (from `RtConfig::scale`) after the settings changed,
    /// without reporting an edge: a key still beyond the new release point stays pressed, a key not beyond the new
    /// actuation point is up, and a rapid trigger zone starts from here.
    pub const fn resync(&mut self, cfg: &RtConfig, d: u16) {
        let pressed = (self.pressed && d > cfg.reset_point()) || d >= cfg.actuation;
        self.pressed = pressed;
        self.in_zone = pressed;
        self.extreme = d;
    }

    /// Like `update`, with the distance already passed through `RtConfig::scale` (the engine needs the scaled depth
    /// for SOCD too, so it scales once).
    #[allow(clippy::inline_always)] // compiled into the engine's pass, which the app links into the ITCM
    #[inline(always)]
    pub const fn update_scaled(&mut self, cfg: &RtConfig, d: u16) -> Option<Edge> {
        if !cfg.rapid_trigger {
            if !self.pressed && d >= cfg.actuation {
                self.pressed = true;
                return Some(Edge::Press);
            }
            if self.pressed && d <= cfg.reset_point() {
                self.pressed = false;
                return Some(Edge::Release);
            }
            return None;
        }

        if !self.in_zone {
            if d >= cfg.actuation {
                self.in_zone = true;
                self.pressed = true;
                self.extreme = d;
                return Some(Edge::Press);
            }
            return None;
        }

        if d <= cfg.reset_point() {
            self.in_zone = false;
            if self.pressed {
                self.pressed = false;
                return Some(Edge::Release);
            }
            return None;
        }

        if self.pressed {
            if d > self.extreme {
                self.extreme = d;
            } else if self.extreme - d >= cfg.rt_release_sensitivity {
                self.pressed = false;
                self.extreme = d;
                return Some(Edge::Release);
            }
        } else if d < self.extreme {
            self.extreme = d;
        } else if d - self.extreme >= cfg.rt_press_sensitivity {
            self.pressed = true;
            self.extreme = d;
            return Some(Edge::Press);
        }
        None
    }
}

const _: () = assert!(
    crate::settings::RT.validate().is_ok(),
    "settings::RT is invalid"
);
