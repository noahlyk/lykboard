//! The per-scan key engine: active profile, rapid trigger per key, SOCD per pair.
//!
//! One `Engine` owns the RAM copy of every slot, which slot is active, and the running state. The host protocol edits
//! slots through it; the scan calls `process` once per scan.
//!
//! Hot path (`process`, once per scan): per key one scaler step (compares and one multiply), the rapid trigger
//! state machine (integer compares), one store; then one `resolve` per ACTIVE SOCD pair (none when no pair is on:
//! one compare). Fixed-size arrays, no heap, no float, no division, no profile logic per key.
//!
//! Profile management stays out of the per-key work: `activate`, edits to the active slot and `load_defaults` only
//! mark the engine; the first thing `process` does is two flag tests and, if something is pending, `compile`: it
//! precomputes every key's thresholds and scaler and the list of active pairs from the new slot. A key that is down
//! (or in its rapid trigger zone) when the **slot** changes keeps the thresholds it went down with until it is up
//! again and back above the new slot's release point ("held over"), as a keymux key keeps the action it latched: a
//! switch never releases a held key, and never presses it again (a light press in gaming, 12 %, is not let go by
//! typing's 35 % release point and pressed again at its 40 % actuation). An **edit** of the active slot re-seeds the
//! state of the keys and pairs it changed (`KeyState::resync`: a key still held beyond its new release point stays
//! down), except a key still held over. So a scan always runs entirely on one configuration, and switching costs one
//! O(keys + pairs) pass between two scans, never inside one.
//!
//! Extras (`extras`): in analog WASD mode the four WASD keys send no keyboard output and their scaled depths become the
//! left stick or the triggers, as the slot's `WasdMap` says (`gamepad()`), each stick axis through the slot's stick SOCD
//! (`stick`: direction by the SOCD rule, magnitude by the deeper key; in a function of its own, out of the ITCM, run
//! only in analog mode); depth binds add taps to the keyboard report (`taps()`), optionally muting the key's own
//! press. A mode change releases the keys it hands over: going analog drops their key output at once, going digital
//! keeps a key that is still held silent until it has been released (no stray press from the switch itself).
//!
//! Only the gaming slot's WASD mode runs (`GAMING_SLOT`): while any other slot is active its WASD keys are plain keys,
//! whatever mode it has stored (kept for the page and the host, never compiled). Fn+G (`cycle_wasd`) steps the gaming
//! slot's mode from whichever profile is active.
//!
//! The host can set a slot's WASD mode and map on top of the slot's own (`HostWasd`, keymux's for the game in front):
//! it is compiled in while that slot is active (so only the gaming slot's has an effect) and is never part of the
//! slot, so a save never stores it.
//!
//! Nothing here writes flash: persistence is `ProfileSet::saved` plus the app's store.

use crate::extras::{
    A, BindState, D, DepthBind, Extras, MAX_BINDS, S, W, WasdKeys, WasdMap, WasdMode, WasdState,
    WasdTarget,
};
use crate::frontend::{LEAD_SLOTS, Led};
use crate::gamepad::{GamepadReport, stick_from_axes, trigger};
use crate::gametune::unscaled;
use crate::hid::NkroReport;
use crate::keytable::NUM_KEYS;
use crate::noisefloor::NoiseFloor;
use crate::profile::{
    GAMING_SLOT, KeyParams, NUM_SLOTS, Profile, ProfileError, ProfileSet, RtMode, STENO_SLOT,
    TYPING_SLOT, field,
};
use crate::rt::{KeyState, RtConfig, Scaler};
use crate::settings::TRAVEL_FULL;
use crate::socd::{MAX_SOCD_PAIRS, PairState, SocdPair};
use crate::stick::{AxisRule, AxisState, StickSocd};
use crate::strokecfg::DepthStrokeCfg;

/// A second rapid trigger step on the same depth does nothing with these thresholds (`rt::KeyState::update_scaled`:
/// with a zero sensitivity a key at its extreme would flip on every step).
const fn steady_cfg(c: &RtConfig) -> bool {
    c.release_hysteresis != 0 && c.rt_press_sensitivity != 0 && c.rt_release_sensitivity != 0
}

/// A key at `depth` (before the dead zones) is up by `c`: at or above its release point.
const fn at_rest(c: &RtConfig, depth: u16) -> bool {
    c.scale(depth) <= c.reset_point()
}

/// The host's WASD for one slot (`protocol_keymap::Request::HostWasd`): keymux's, for the game in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostWasd {
    pub slot: u8,
    pub mode: WasdMode,
    pub map: WasdMap,
}

/// The longest a press that only a leading reading made waits for the filtered depth.
///
/// To come to the actuation point (`Engine::lead_begin`): 6 ms, longer than a key's rebounds, shorter than anything a finger does.
pub const TRIAL_SCANS: u8 = 48;

/// A key that a leading reading pressed and the filtered depth has not confirmed yet.
#[derive(Clone, Copy, Debug, Default)]
struct Trial {
    key: u8,
    /// Scans left.
    left: u8,
    /// Its filtered depth on this scan and the deepest since the press (scaled).
    depth: u16,
    deepest: u16,
}

/// [`Engine::wasd_run`].
#[derive(Clone, Copy, Debug)]
pub struct WasdRun<'a> {
    pub extras: &'a Extras,
    pub pairs: &'a [SocdPair; MAX_SOCD_PAIRS],
    pub rt: &'a [KeyState; NUM_KEYS],
}

/// Which keys a `set_key_params` call covers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyTarget<'a> {
    One(usize),
    All,
    List(&'a [usize]),
}

#[derive(Clone, Debug)]
pub struct Engine {
    slots: [Profile; NUM_SLOTS],
    active: usize,
    pending_slot: Option<usize>,
    /// The active slot was edited since the running configuration was compiled.
    dirty: bool,
    /// The host asked to forget the learned stroke envelope (`take_stroke_reset`).
    stroke_reset: bool,
    /// A window takes typed text (`set_text_keys`): in the steno slot the keys run on the typing slot's parameters.
    text_keys: bool,
    /// `text_keys` or a key's tuning mark changed since the running configuration was compiled: a key not at rest
    /// keeps what it has until it is up (`compile`).
    gentle: bool,
    // Running configuration, precomputed by `compile`.
    cfg: [RtConfig; NUM_KEYS],
    scaler: [Scaler; NUM_KEYS],
    /// Auto mode: which keys' bindings want rapid trigger (`rtauto::allow_mask`); all true until the app says.
    rt_allow: [bool; NUM_KEYS],
    /// `rt_allow` or the slot changed for a key that was not idle: `apply_allow` retries each scan.
    allow_dirty: bool,
    pairs: [SocdPair; MAX_SOCD_PAIRS],
    /// Indices into `pairs` of the pairs that are not off, `n_active` of them.
    active_pairs: [u8; MAX_SOCD_PAIRS],
    n_active: usize,
    // Running state.
    rt: [KeyState; NUM_KEYS],
    pair_state: [PairState; MAX_SOCD_PAIRS],
    scaled: [u16; NUM_KEYS],
    out: [bool; NUM_KEYS],
    // Extras: running copy of the active slot's, bind run state, WASD keys that stay silent until released.
    extras: Extras,
    bind_state: [BindState; MAX_BINDS],
    /// Indices of the enabled binds, `n_binds` of them.
    bind_idx: [u8; MAX_BINDS],
    n_binds: usize,
    wasd_masked: [bool; 4],
    any_masked: bool,
    /// The map each slot had before Rocket League mode came on (`cycle_wasd`), put back when Fn+G leaves it.
    rocket_prev: [Option<WasdMap>; NUM_SLOTS],
    /// keymux's WASD for one slot (`HostWasd`), in place of that slot's own while it is active.
    host_wasd: Option<HostWasd>,
    /// Stick SOCD of the X (A/D) and Y (W/S) axes: the rule compiled from the slot (`compile_extras`) and its state.
    axis_rule: [AxisRule; 2],
    axis: [AxisState; 2],
    stick: GamepadReport,
    taps: NkroReport,
    // Wireless mode only (both off, and not touched by `process`'s wired loop, until the app sets them).
    /// Per-key thresholds raised to the key's rest noise (`noisefloor`).
    noise: Option<NoiseFloor>,
    /// A press needs two scans in a row over the threshold; releases stay immediate.
    confirm: bool,
    /// Rapid trigger said "pressed" at the previous scan (confirm mode).
    seen: [bool; NUM_KEYS],
    /// Keys still on the thresholds of the slot they went down in (see the module), and whether any is.
    held_over: [bool; NUM_KEYS],
    any_held_over: bool,
    /// Every held-over key only waits to be at rest for its tuned thresholds and runs on the slot's plain ones until
    /// then: which keys (bit k = key k), 0 when some other key is held over. And the depth above which none of
    /// them needs a look (`apply_held_over`).
    waiting: u128,
    wake_at: u16,
    /// Pressed and confirmed (confirm mode), what SOCD sees.
    conf: [bool; NUM_KEYS],
    /// The depths the last `process` ran on, valid while `memo`: a key whose depth is the same is not looked at again
    /// (its scaler step and rapid trigger step are functions of the depth and of state that only they change).
    last_depths: [u16; NUM_KEYS],
    /// `last_depths` is the last scan's and nothing since has changed what a key's step works with (`compile` and
    /// `set_confirm` clear it, `apply_allow` and `apply_held_over` when they change a key).
    memo: bool,
    /// Every key's hysteresis and sensitivities in force are non-zero (a validated profile's are): what makes a
    /// repeated rapid trigger step a no-op. Without it no key is ever skipped.
    steady: bool,
    /// Counts the changes of the running configuration (`steps_stamp`).
    stamp: u8,
    /// The keys on trial (`lead_begin`), `n_trials` of them.
    trials: [Trial; LEAD_SLOTS],
    n_trials: u8,
    /// What the last `process` did (`moved`, `scaled_moved`).
    moved: bool,
    scaled_moved: bool,
}

impl Engine {
    /// Starts in `set.boot_slot`. The set must hold valid slots (defaults and pages that passed `deserialize` do).
    pub fn new(set: ProfileSet) -> Self {
        let typing = KeyParams::typing().to_rt();
        let mut e = Self {
            slots: set.slots,
            active: (set.boot_slot as usize).min(NUM_SLOTS - 1),
            pending_slot: None,
            dirty: false,
            stroke_reset: false,
            text_keys: false,
            gentle: false,
            cfg: [typing; NUM_KEYS],
            scaler: [Scaler::new(&typing); NUM_KEYS],
            rt_allow: [true; NUM_KEYS],
            allow_dirty: false,
            pairs: [SocdPair::default(); MAX_SOCD_PAIRS],
            active_pairs: [0; MAX_SOCD_PAIRS],
            n_active: 0,
            rt: [KeyState::new(); NUM_KEYS],
            pair_state: [PairState::new(); MAX_SOCD_PAIRS],
            scaled: [0; NUM_KEYS],
            out: [false; NUM_KEYS],
            extras: Extras::new(),
            bind_state: [BindState::new(); MAX_BINDS],
            bind_idx: [0; MAX_BINDS],
            n_binds: 0,
            wasd_masked: [false; 4],
            any_masked: false,
            rocket_prev: [None; NUM_SLOTS],
            host_wasd: None,
            axis_rule: [AxisRule::LAST; 2],
            axis: [AxisState::new(); 2],
            stick: GamepadReport::ZERO,
            taps: NkroReport([0; crate::hid::NKRO_REPORT_LEN]),
            noise: None,
            confirm: false,
            seen: [false; NUM_KEYS],
            conf: [false; NUM_KEYS],
            held_over: [false; NUM_KEYS],
            any_held_over: false,
            waiting: 0,
            wake_at: 0,
            last_depths: [0; NUM_KEYS],
            memo: false,
            steady: false,
            stamp: 0,
            trials: [Trial::default(); LEAD_SLOTS],
            n_trials: 0,
            moved: true,
            scaled_moved: true,
        };
        e.compile(None);
        e
    }

    /// Changes whenever a key's thresholds in force may have (wrapping).
    pub const fn steps_stamp(&self) -> u8 {
        self.stamp
    }

    /// Key `i`'s smallest step in force, thousandths of the whole travel: its release hysteresis, and with rapid
    /// trigger its press and release steps.
    pub fn least_step(&self, i: usize) -> u16 {
        let c = &self.cfg[i];
        let mut step = c.release_hysteresis;
        if c.rapid_trigger {
            step = step
                .min(c.rt_press_sensitivity)
                .min(c.rt_release_sensitivity);
        }
        let usable = u32::from(TRAVEL_FULL - c.top_deadzone - c.bottom_deadzone);
        (u32::from(step) * usable / u32::from(TRAVEL_FULL)) as u16
    }

    /// A key is on trial (`lead_begin`): the next `process` goes between `lead_begin` and `lead_end` too.
    pub const fn on_trial(&self) -> bool {
        self.n_trials != 0
    }

    /// Before the `process` of a scan on which readings led (`Frontend::leads`) or a key is on trial.
    ///
    /// `depths` is the scan's, the filtered travel, for the engine alone: here the keys on trial, those that a leading
    /// reading pressed and whose filtered depth has not been at the actuation point yet, get the actuation point's, so they stay down through a rebound that the filter alone would not have seen as a release (it had
    /// no press yet). The trial ends when the filtered depth is at the point (from then on the key is the filter's, as
    /// if it had pressed it) or after `TRIAL_SCANS`, whatever the depth: then the filtered depth decides, so a key
    /// cannot stick. Not when the key is all the way up: a key with a low point (`gametune`) rebounds into its top
    /// dead zone.
    ///
    /// Returns the keys pressed by a reading now, bit k = key k: for `Frontend::led`.
    pub fn lead_begin(&mut self, leads: &[Led], depths: &mut [u16; NUM_KEYS]) -> u128 {
        let mut kept = 0;
        let mut pressed = 0;
        for n in 0..usize::from(self.n_trials) {
            let mut t = self.trials[n];
            let i = usize::from(t.key);
            t.depth = self.scaler[i].apply(depths[i]);
            t.deepest = t.deepest.max(t.depth);
            t.left -= 1;
            if t.left == 0 || t.depth >= self.cfg[i].actuation || !self.rt[i].pressed() {
                self.rt[i].set_deepest(t.deepest);
                self.memo = false;
                continue;
            }
            self.trials[kept] = t;
            kept += 1;
        }
        for l in leads {
            let i = usize::from(l.key);
            if self.trials[..kept].iter().any(|t| t.key == l.key) {
                continue;
            }
            let depth = self.scaler[i].apply(depths[i]);
            let now = self.scaler[i].apply(l.now);
            let act = self.cfg[i].actuation;
            if kept < LEAD_SLOTS && self.rt[i].idle() && depth < act && now >= act {
                self.trials[kept] = Trial {
                    key: l.key,
                    left: TRIAL_SCANS,
                    depth,
                    deepest: depth,
                };
                kept += 1;
                pressed |= 1 << i;
            }
        }
        self.n_trials = kept as u8;
        for t in &self.trials[..kept] {
            let i = usize::from(t.key);
            depths[i] = self.act_depth(i);
        }
        pressed
    }

    /// After it: rapid trigger's deepest points of the keys on trial are what their filtered depths have reached.
    pub fn lead_end(&mut self) {
        self.unlead();
        for t in &self.trials[..usize::from(self.n_trials)] {
            self.rt[usize::from(t.key)].set_deepest(t.deepest);
            // (the next scan may bring the very depth fed here: it is news to that state)
            self.memo = false;
        }
    }

    /// Everything after rapid trigger that reads depths gets the filtered ones of the keys on trial.
    #[cold]
    #[inline(never)]
    fn unlead(&mut self) {
        for t in &self.trials[..usize::from(self.n_trials)] {
            self.scaled[usize::from(t.key)] = t.depth;
        }
    }

    /// The least travel, before the dead zones, that is at key `i`'s actuation point.
    fn act_depth(&self, i: usize) -> u16 {
        let c = &self.cfg[i];
        let usable = u32::from(TRAVEL_FULL - c.top_deadzone - c.bottom_deadzone);
        let past = (u32::from(c.actuation) * usable).div_ceil(u32::from(TRAVEL_FULL));
        c.top_deadzone + past as u16
    }

    /// What the WASD fast path takes over (`crate::wasd`): the gaming slot's running extras, SOCD pairs and rapid
    /// trigger states; `None` in another slot, with a switch, an edit or a held-over key pending, a WASD key still
    /// silent after a mode change, a key on trial, or the cell's confirming scans on.
    pub fn wasd_run(&self) -> Option<WasdRun<'_>> {
        (self.active == GAMING_SLOT
            && self.settled()
            && !self.any_masked
            && !self.confirm
            && self.n_trials == 0)
            .then_some(WasdRun {
                extras: &self.extras,
                pairs: &self.pairs,
                rt: &self.rt,
            })
    }

    /// Key `i`'s output of the last `process` is `on` (the WASD fast path's word, `crate::wasd::feed`).
    pub const fn set_output(&mut self, i: usize, on: bool) {
        self.moved |= self.out[i] != on;
        self.out[i] = on;
    }

    /// Rapid trigger's state of key `i` as the WASD fast path hands it back. A key that is down is on trial for `left`
    /// scans at most (`lead_begin`): the front end's filter may not be where the fast path's readings were. For the same reason the point the next step
    /// is measured from starts again at the engine's next depth.
    pub fn set_state(&mut self, i: usize, state: KeyState, left: u8) {
        self.rt[i] = state.reseeded();
        self.memo = false;
        let n = usize::from(self.n_trials);
        if state.pressed() && n < LEAD_SLOTS {
            self.trials[n] = Trial {
                key: i as u8,
                left: left.max(4),
                depth: 0,
                deepest: 0,
            };
            self.n_trials += 1;
        }
    }

    /// The slot that is active, or will be at the start of the next scan.
    pub fn active_slot(&self) -> usize {
        self.pending_slot.unwrap_or(self.active)
    }

    pub fn slot(&self, n: usize) -> Option<&Profile> {
        self.slots.get(n)
    }

    /// RT parameters in force for key `i` (changes at scan boundaries only).
    pub fn running_config(&self, i: usize) -> Option<&RtConfig> {
        self.cfg.get(i)
    }

    /// Output of the last `process`: which keys are down after rapid trigger and SOCD.
    pub const fn outputs(&self) -> &[bool; NUM_KEYS] {
        &self.out
    }

    /// The last `process` changed something a reader of `outputs`, `actuated`, `actuation`, `rt_active` or
    /// `held_over` can see: a key went down or up (by its own thresholds or after SOCD, binds and WASD), a slot
    /// switch or an edit was applied, or a key took another configuration (the auto rapid trigger mask, a
    /// held-over key that came up). False: all of those read as they did after the `process` before. Depths alone
    /// (`scaled`, the stick, the bind taps) are `scaled_moved`.
    pub const fn moved(&self) -> bool {
        self.moved
    }

    /// The last `process` gave some key another scaled depth than the one before (`scaled`), or `moved`.
    pub const fn scaled_moved(&self) -> bool {
        self.scaled_moved || self.moved
    }

    /// The next `process` looks at every key again, whether its depth stood still or not. Nothing needs this: it is
    /// what the tests compare the skipping against.
    pub const fn forget_depths(&mut self) {
        self.memo = false;
        self.waiting = 0;
    }

    /// Nothing waits for the next `process` but the depths: no switch or edit to apply, no auto rapid trigger change
    /// or held-over key to retry. A tuned key that waits for the finger resting on it to lift is no such key: it has
    /// the plain thresholds, only its depth ends that, and `moved` says so then.
    pub const fn settled(&self) -> bool {
        self.pending_slot.is_none()
            && !self.dirty
            && !self.allow_dirty
            && (!self.any_held_over || self.waiting != 0)
    }

    /// Key `i` actuated at the last `process` by its own thresholds (rapid trigger, the noise floor, the confirm scan),
    /// before SOCD, binds or WASD masking pick what goes out: what the range learner counts as "typed".
    #[inline]
    pub const fn actuated(&self, i: usize) -> bool {
        if self.confirm {
            self.conf[i]
        } else {
            self.rt[i].pressed()
        }
    }

    /// Key `i`'s actuation point in force, thousandths of travel after the dead zones.
    #[inline]
    pub const fn actuation(&self, i: usize) -> u16 {
        self.cfg[i].actuation
    }

    /// Calibrated depths after the dead zones of the last `process`, 0..=`TRAVEL_FULL`.
    pub const fn scaled(&self) -> &[u16; NUM_KEYS] {
        &self.scaled
    }

    /// Key `i` was, at the last `process`, deeper than its release point (actuation minus hysteresis), whatever
    /// rapid trigger says. Knob keys stay down by this (`knob::keep_down`).
    pub const fn above_release(&self, i: usize) -> bool {
        self.scaled[i] > self.release_point(i)
    }

    /// Key `i`'s release point in force.
    pub const fn release_point(&self, i: usize) -> u16 {
        self.cfg[i].actuation - self.cfg[i].release_hysteresis
    }

    /// Left stick and triggers of the last `process` (neutral unless the gaming slot is active in analog WASD mode).
    pub const fn gamepad(&self) -> GamepadReport {
        self.stick
    }

    /// Taps the depth binds hold down in the last `process`; OR them into the keyboard report.
    pub const fn taps(&self) -> &NkroReport {
        &self.taps
    }

    /// WASD mode in force (changes at scan boundaries only): digital in every slot but gaming.
    pub const fn wasd_mode(&self) -> WasdMode {
        self.extras.mode
    }

    /// Fn+G (and `ToggleWasd`): the gaming slot's WASD to the next of digital, analog, Rocket League, digital ...
    /// (`WasdState::next`), whichever slot is active: the mode only runs in the gaming slot, so a press in typing or
    /// steno changes what gaming will do and nothing the keys do now. Takes effect at the start of the next scan
    /// (while gaming is active). RAM only (a save of the gaming slot keeps it). Returns the new state. Analog is the slot's own map (`stick` by default, `racing` if set). Rocket League mode (analog, map
    /// `rocket`: A and D steer on the stick, W and S type) remembers the map it replaces, and leaving it puts that back
    /// (`stick` when it is not known, as after a power cycle with rocket saved).
    ///
    /// A host WASD on the gaming slot ends here: the step goes from what the keys did with it, so Fn + G always
    /// changes what the keys do, and the host's is not put back until the host sets it again.
    pub fn cycle_wasd(&mut self) -> WasdState {
        let n = GAMING_SLOT;
        let from = self
            .extras_in_force(n)
            .map_or(WasdState::Digital, |e| WasdState::of(&e));
        if self.host_wasd.is_some_and(|h| h.slot as usize == n) {
            self.host_wasd = None;
        }
        let e = &mut self.slots[n].extras;
        if from == WasdState::Analog {
            if e.map != WasdMap::ROCKET {
                self.rocket_prev[n] = Some(e.map);
            }
            e.map = WasdMap::ROCKET;
        } else if e.map == WasdMap::ROCKET {
            // to digital from Rocket League, or to analog from digital with the rocket map left on the slot
            e.map = self.rocket_prev[n].take().unwrap_or(WasdMap::STICK);
        }
        e.mode = if from == WasdState::Rocket {
            WasdMode::Digital
        } else {
            WasdMode::Analog
        };
        let to = WasdState::of(e);
        self.touched(n);
        to
    }

    /// The gaming slot is in Rocket League mode (its own, or the host's WASD), whether it is active or not.
    pub fn rocket(&self) -> bool {
        self.gaming_wasd().is_rocket()
    }

    /// The gaming slot's extras in force (`extras_in_force`): the WASD mode Fn+G steps and the LEDs show, which runs
    /// while the gaming slot is active ([`Self::wasd_runs`]).
    pub fn gaming_wasd(&self) -> Extras {
        self.extras_in_force(GAMING_SLOT)
            .unwrap_or(self.slots[GAMING_SLOT].extras)
    }

    /// Whether slot `n`'s WASD mode runs while it is active: only the gaming slot's does. The others' stored mode
    /// (`wasd set`, older pages) is kept but never compiled: their WASD keys type.
    pub const fn wasd_runs(n: usize) -> bool {
        n == GAMING_SLOT
    }

    /// Slot `n`'s extras with the host's WASD mode and map in place of its own while the host has one on it (`slot`
    /// has the slot's own). What its keys run while it is active, except that only the gaming slot's WASD mode runs
    /// ([`Self::wasd_runs`]).
    pub fn extras_in_force(&self, n: usize) -> Option<Extras> {
        let mut e = self.slots.get(n)?.extras;
        if let Some(h) = self.host_wasd
            && h.slot as usize == n
        {
            e.mode = h.mode;
            e.map = h.map;
        }
        Some(e)
    }

    /// The host's WASD (`HostWasd`), if one is set.
    pub const fn host_wasd(&self) -> Option<HostWasd> {
        self.host_wasd
    }

    /// Sets (`Some`) or ends (`None`) the host's WASD: its slot runs with its mode and map in place of the slot's
    /// own while it is active, from the start of the next scan, with every WASD output handed over as in a mode change.
    /// RAM only and never part of the slot: `GetExtras` and a save see the slot's own.
    pub fn set_host_wasd(&mut self, wasd: Option<HostWasd>) -> Result<(), ProfileError> {
        if let Some(h) = wasd
            && h.slot as usize >= NUM_SLOTS
        {
            return Err(ProfileError::BadSlot);
        }
        for h in [self.host_wasd, wasd].into_iter().flatten() {
            self.touched(h.slot as usize);
        }
        self.host_wasd = wasd;
        Ok(())
    }

    /// Sets mode, WASD keys, their map and tap length of slot `n`. All or nothing. RAM only.
    pub fn set_extras(
        &mut self,
        n: usize,
        mode: WasdMode,
        wasd: WasdKeys,
        map: WasdMap,
        tap_hold: u16,
    ) -> Result<(), ProfileError> {
        Extras::validate_wasd(&wasd, tap_hold).map_err(ProfileError::BadExtras)?;
        let e = &mut self.slots.get_mut(n).ok_or(ProfileError::BadSlot)?.extras;
        e.mode = mode;
        e.wasd = wasd;
        e.map = map;
        e.tap_hold = tap_hold;
        // a map set by hand: leaving Rocket League mode later goes back to `stick`, not to an older map
        self.rocket_prev[n] = None;
        self.touched(n);
        Ok(())
    }

    /// Sets the stick SOCD of slot `n` (`stick::StickSocd`). RAM only; a save keeps it with the slot's extras.
    pub fn set_stick_socd(&mut self, n: usize, stick: StickSocd) -> Result<(), ProfileError> {
        self.slots
            .get_mut(n)
            .ok_or(ProfileError::BadSlot)?
            .extras
            .stick = stick;
        self.touched(n);
        Ok(())
    }

    /// The stick SOCD rules in force on the X (A/D) and Y (W/S) axes (what `auto` gave, with the band).
    pub const fn stick_rules(&self) -> [AxisRule; 2] {
        self.axis_rule
    }

    /// Sets depth bind `index` of slot `n`. All or nothing. RAM only.
    pub fn set_bind(
        &mut self,
        n: usize,
        index: usize,
        bind: DepthBind,
    ) -> Result<(), ProfileError> {
        bind.validate().map_err(ProfileError::BadExtras)?;
        let e = &mut self.slots.get_mut(n).ok_or(ProfileError::BadSlot)?.extras;
        *e.binds
            .get_mut(index)
            .ok_or(ProfileError::BadExtras("bind index out of range"))? = bind;
        self.touched(n);
        Ok(())
    }

    /// Sets the depth-stroke settings of slot `n`. All or nothing. RAM only. `reset` asks the steno path to forget
    /// what it learned (`take_stroke_reset`).
    pub fn set_stroke(
        &mut self,
        n: usize,
        cfg: DepthStrokeCfg,
        reset: bool,
    ) -> Result<(), ProfileError> {
        cfg.validate().map_err(ProfileError::BadExtras)?;
        let p = self.slots.get_mut(n).ok_or(ProfileError::BadSlot)?;
        let reach = p.stroke.reach;
        p.stroke = cfg;
        p.stroke.reach = reach; // the parameters never touch the per-key reach
        self.stroke_reset |= reset;
        Ok(())
    }

    /// Sets the reach of keys `first ..` of slot `n` to `values`. All or nothing. RAM only.
    pub fn set_reach(&mut self, n: usize, first: usize, values: &[u8]) -> Result<(), ProfileError> {
        let p = self.slots.get_mut(n).ok_or(ProfileError::BadSlot)?;
        if first + values.len() > NUM_KEYS {
            return Err(ProfileError::BadKey(first + values.len() - 1));
        }
        let mut trial = p.stroke;
        trial.reach[first..first + values.len()].copy_from_slice(values);
        trial.validate().map_err(ProfileError::BadExtras)?;
        p.stroke = trial;
        Ok(())
    }

    /// Whether the host asked to forget the learned stroke envelope, once.
    pub const fn take_stroke_reset(&mut self) -> bool {
        let r = self.stroke_reset;
        self.stroke_reset = false;
        r
    }

    /// Selects slot `n`; takes effect at the start of the next scan. RAM only.
    pub const fn activate(&mut self, n: usize) -> Result<(), ProfileError> {
        if n >= NUM_SLOTS {
            return Err(ProfileError::BadSlot);
        }
        self.pending_slot = Some(n);
        Ok(())
    }

    /// Edits parameters of slot `n` (fields in `mask`, see `profile::field`). All or nothing. An edit to the active
    /// slot takes effect at the start of the next scan. RAM only. Returns the number of keys changed.
    pub fn set_key_params(
        &mut self,
        n: usize,
        mask: u8,
        target: KeyTarget<'_>,
        params: &KeyParams,
    ) -> Result<usize, ProfileError> {
        if mask & field::TUNE != 0 && params.tune && n != GAMING_SLOT {
            return Err(ProfileError::BadParams(
                0,
                "only the gaming slot's keys are tuned",
            ));
        }
        // before the edit: a mark that goes away counts too
        self.gentle |= mask & field::TUNE != 0 && n == self.keys_slot();
        let slot = self.slots.get_mut(n).ok_or(ProfileError::BadSlot)?;
        let changed = match target {
            KeyTarget::One(k) => slot.set_keys(&[k], mask, params)?,
            KeyTarget::All => slot.set_all_keys(mask, params)?,
            KeyTarget::List(l) => slot.set_keys(l, mask, params)?,
        };
        self.touched(n);
        Ok(changed)
    }

    /// Sets SOCD pair `pair` of slot `n`. Same rules as `set_key_params`.
    pub fn set_socd(&mut self, n: usize, pair: usize, cfg: SocdPair) -> Result<(), ProfileError> {
        self.slots
            .get_mut(n)
            .ok_or(ProfileError::BadSlot)?
            .set_pair(pair, cfg)?;
        self.touched(n);
        Ok(())
    }

    /// Resets slot `n` to its named default (SOCD off). RAM only.
    pub fn load_defaults(&mut self, n: usize) -> Result<(), ProfileError> {
        self.gentle |= n == self.keys_slot()
            && self
                .slots
                .get(n)
                .is_some_and(|s| s.keys.iter().any(|k| k.tune));
        *self.slots.get_mut(n).ok_or(ProfileError::BadSlot)? = Profile::default_for_slot(n);
        self.touched(n);
        Ok(())
    }

    const fn touched(&mut self, n: usize) {
        if n == self.active || n == self.keys_slot() {
            self.dirty = true;
        }
    }

    /// Whether rapid trigger runs on key `i` now: its mode in the active slot (`auto`: its binding wants it, and the
    /// slot is not steno).
    const fn rt_wanted(&self, i: usize) -> bool {
        let slot = self.keys_slot();
        let k = &self.slots[slot].keys[i];
        match k.mode() {
            RtMode::Off => false,
            RtMode::On => true,
            RtMode::Auto => self.rt_allow[i] && slot != STENO_SLOT,
        }
    }

    /// The slot whose per-key parameters run: the active one, or the typing slot's in the steno slot while a window
    /// takes typed text ([`Self::set_text_keys`]).
    const fn keys_slot(&self) -> usize {
        if self.text_keys && self.active == STENO_SLOT {
            TYPING_SLOT
        } else {
            self.active
        }
    }

    /// A lookup or add window takes typed text (or no longer does): in the steno slot every key runs on the typing
    /// slot's parameters meanwhile (actuation, release point, rapid trigger, dead zones), so what is typed into the
    /// window is typed as in the typing profile, not at steno's deep actuation with rapid trigger off. Takes effect
    /// at the start of the next scan; a key that is not at rest then keeps the thresholds it has until it is up (held
    /// over), so the change itself never presses or releases a key. Everything else of the slot (SOCD, WASD, binds,
    /// stroke settings) stays the steno slot's.
    pub const fn set_text_keys(&mut self, on: bool) {
        if on != self.text_keys {
            self.text_keys = on;
            if self.active_or_pending() == STENO_SLOT {
                self.gentle = true;
                self.dirty = true;
            }
        }
    }

    const fn active_or_pending(&self) -> usize {
        match self.pending_slot {
            Some(n) => n,
            None => self.active,
        }
    }

    /// Whether rapid trigger is running on key `i` (the result of its mode and binding).
    pub const fn rt_active(&self, i: usize) -> bool {
        self.cfg[i].rapid_trigger
    }

    /// Auto mode: the keys whose binding wants rapid trigger with the layers that are on now. Keys that are down
    /// (or in their zone) switch when they are fully up; the others at the start of the next scan.
    pub fn set_rt_allow(&mut self, allow: &[bool; NUM_KEYS]) {
        if self.rt_allow != *allow {
            self.rt_allow = *allow;
            self.allow_dirty = true;
        }
    }

    /// Returns whether any key's rapid trigger was switched.
    #[cold]
    #[inline(never)]
    fn apply_allow(&mut self) -> bool {
        let mut left = false;
        let mut changed = false;
        for i in 0..NUM_KEYS {
            // a held-over key takes its whole configuration, rapid trigger included, once it is up
            if self.held_over[i] {
                continue;
            }
            let want = self.rt_wanted(i);
            if self.cfg[i].rapid_trigger != want {
                if self.tuned(i) {
                    // its thresholds change with it: at rest only (`apply_held_over`, next)
                    self.held_over[i] = true;
                    self.any_held_over = true;
                } else if self.rt[i].idle() {
                    self.cfg[i].rapid_trigger = want;
                    changed = true;
                } else {
                    left = true;
                }
            }
        }
        self.allow_dirty = left;
        // a waiting key's plain configuration may have changed with it
        self.waiting = 0;
        self.memo &= !changed;
        self.stamp = self.stamp.wrapping_add(u8::from(changed));
        changed
    }

    /// Key `i`'s configuration in the active slot as things are now: its parameters, the noise floor, its rapid
    /// trigger mode.
    fn key_cfg(&self, i: usize) -> RtConfig {
        let c = self.plain_cfg(i);
        match &self.noise {
            Some(floor) if self.tuned(i) => floor.tuned(i, c),
            _ => c,
        }
    }

    /// `key_cfg` without the tuning to the key's noise (`gametune`).
    fn plain_cfg(&self, i: usize) -> RtConfig {
        let k = self.slots[self.keys_slot()].keys[i].to_rt();
        let mut c = self.noise.as_ref().map_or(k, |floor| floor.apply(i, k));
        c.rapid_trigger = self.rt_wanted(i);
        c
    }

    /// Key `i` is marked for tuning to its own noise (`gametune`), in the slot whose parameters run.
    const fn tuned(&self, i: usize) -> bool {
        self.keys_slot() == GAMING_SLOT && self.slots[GAMING_SLOT].keys[i].tune
    }

    /// Whether key `i` still runs on the thresholds of the slot it went down in (see the module).
    pub const fn held_over(&self, i: usize) -> bool {
        i < NUM_KEYS && self.held_over[i]
    }

    /// The held-over keys that are up again, and back above the active slot's release point, take its
    /// configuration (so the new thresholds cannot press a key on its way up). Before the scan's samples.
    /// A key marked for tuning that is up but has a finger resting on it past the tuned point has the slot's plain
    /// thresholds meanwhile. Returns whether any key took another configuration.
    #[cold]
    #[inline(never)]
    fn apply_held_over(&mut self, depths: &[u16; NUM_KEYS]) -> bool {
        if self.waiting != 0 && !self.wakes(depths) {
            return false;
        }
        let (mut changed, mut left, mut only_waiting) = (false, false, true);
        (self.waiting, self.wake_at) = (0, 0);
        for i in 0..NUM_KEYS {
            if !self.held_over[i] {
                continue;
            }
            let new = self.key_cfg(i);
            let plain = self.plain_cfg(i);
            if self.rt[i].idle() {
                if at_rest(&new, depths[i]) {
                    self.held_over[i] = false;
                    self.take(i, new, depths[i]);
                    changed = true;
                    continue;
                }
                if self.tuned(i) && self.cfg[i] != plain && at_rest(&plain, depths[i]) {
                    self.take(i, plain, depths[i]);
                    changed = true;
                }
            }
            left = true;
            if self.tuned(i) && self.cfg[i] == plain {
                self.waiting |= 1 << i;
                self.wake_at = self.wake_at.max(unscaled(&new, new.reset_point()));
            } else {
                only_waiting = false;
            }
        }
        if !only_waiting {
            self.waiting = 0;
        }
        self.any_held_over = left;
        self.memo &= !changed;
        self.stamp = self.stamp.wrapping_add(u8::from(changed));
        changed
    }

    /// A waiting key may be at rest by its tuned thresholds.
    const fn wakes(&self, depths: &[u16; NUM_KEYS]) -> bool {
        let mut left = self.waiting;
        while left != 0 {
            if depths[left.trailing_zeros() as usize] <= self.wake_at {
                return true;
            }
            left &= left - 1;
        }
        false
    }

    /// Key `i` runs on `new` from here on, its state re-seeded from its depth.
    const fn take(&mut self, i: usize, new: RtConfig, depth: u16) {
        self.steady &= steady_cfg(&new);
        self.cfg[i] = new;
        self.scaler[i] = Scaler::new(&new);
        self.rt[i].resync(&new, self.scaler[i].apply(depth));
    }

    /// Compiles the active slot into the running configuration. With `reseed = Some((depths, all))`, keys and pairs
    /// that differ from the old configuration (every one if `all`) get their state re-seeded from `depths`.
    fn compile(&mut self, reseed: Option<(&[u16; NUM_KEYS], bool)>) {
        self.memo = false;
        self.stamp = self.stamp.wrapping_add(1);
        self.allow_dirty = false;
        let switched = reseed.is_some_and(|(_, all)| all);
        self.any_held_over = false;
        self.waiting = 0;
        for i in 0..NUM_KEYS {
            let mut new = self.key_cfg(i);
            let idle = self.rt[i].idle();
            // A key tuned to its noise takes its thresholds at rest only: a finger may rest on it past the new
            // actuation point. Until then a key that is up runs on the slot's plain ones, a key that is down on what
            // it has.
            let wait = self.tuned(i)
                && new != self.cfg[i]
                && reseed.is_some_and(|(depths, _)| !(idle && at_rest(&new, depths[i])));
            if wait && idle {
                new = self.plain_cfg(i);
            }
            let changed = new != self.cfg[i];
            // A key that is down when the slot changes stays on what it went down with, until it is up; so does a key
            // not at rest when the typed-text parameters come or go (`set_text_keys`: typing's shallower actuation
            // must not press a key that is on its way up from a stroke) or when the tuning is taken off (its plain
            // release point may lie under the finger that holds it)
            let resting =
                !self.gentle || reseed.is_none_or(|(depths, _)| idle && at_rest(&new, depths[i]));
            if reseed.is_some()
                && changed
                && (!resting || !idle && (switched || self.held_over[i] || wait))
            {
                self.held_over[i] = true;
                self.any_held_over = true;
                continue;
            }
            self.any_held_over |= wait;
            self.held_over[i] = wait;
            self.cfg[i] = new;
            self.scaler[i] = Scaler::new(&new);
            if let Some((depths, all)) = reseed
                && (all || changed)
            {
                let d = self.scaler[i].apply(depths[i]);
                self.rt[i].resync(&new, d);
            }
        }
        self.steady = self.cfg.iter().all(steady_cfg);
        let slot = &self.slots[self.active];
        self.n_active = 0;
        for p in 0..MAX_SOCD_PAIRS {
            let new = slot.socd[p];
            let changed = new != self.pairs[p];
            self.pairs[p] = new;
            if changed || reseed.is_some_and(|(_, all)| all) {
                self.pair_state[p] = PairState::new();
            }
            if new.is_active() {
                self.active_pairs[self.n_active] = p as u8;
                self.n_active += 1;
            }
        }
        self.compile_extras(reseed.is_some_and(|(_, all)| all));
    }

    /// Takes over the active slot's extras (the host's WASD mode and map in place of its own, while it has one).
    /// Outside the gaming slot the WASD mode is digital whatever is stored ([`Self::wasd_runs`]); its binds still run.
    /// `all`: the slot changed, so every bind starts fresh.
    fn compile_extras(&mut self, all: bool) {
        let mut new = self
            .extras_in_force(self.active)
            .unwrap_or(self.slots[self.active].extras);
        if !Self::wasd_runs(self.active) {
            new.mode = WasdMode::Digital;
        }
        for k in [W, A, S, D] {
            if new.on_pad(k) {
                self.wasd_masked[k] = false;
            } else if self.extras.on_pad(k) {
                // Hand a key back from the pad silent: a key still down stays quiet until it is up (digital mode, or
                // a map that puts it on `none`, as Rocket League mode does with W and S).
                self.wasd_masked[k] = self.rt[self.extras.wasd[k] as usize].pressed();
            }
        }
        self.any_masked = self.wasd_masked.contains(&true);
        self.n_binds = 0;
        for i in 0..MAX_BINDS {
            if all || new.binds[i] != self.extras.binds[i] {
                self.bind_state[i] = BindState::new();
            }
            if new.binds[i].enabled() {
                self.bind_idx[self.n_binds] = i as u8;
                self.n_binds += 1;
            }
        }
        self.taps = NkroReport([0; crate::hid::NKRO_REPORT_LEN]);
        // The stick's axes: the slot's rule against its SOCD pairs (compiled above). A new rule, other keys or another
        // mode or map starts the axes afresh (keys held then: the deeper one has the axis).
        let w = new.wasd;
        let rules = [
            AxisRule::resolve(new.stick, w[A], w[D], &self.pairs),
            AxisRule::resolve(new.stick, w[W], w[S], &self.pairs),
        ];
        let o = &self.extras;
        if all
            || rules != self.axis_rule
            || (o.mode, o.wasd, o.map) != (new.mode, new.wasd, new.map)
        {
            self.axis = [AxisState::new(); 2];
        }
        self.axis_rule = rules;
        self.extras = new;
        if self.extras.mode == WasdMode::Digital {
            self.stick = GamepadReport::ZERO;
        }
    }

    /// Runs one scan on calibrated depths (0..=`TRAVEL_FULL`, before dead zones) and returns which keys are down.
    pub fn process(&mut self, depths: &[u16; NUM_KEYS]) -> &[bool; NUM_KEYS] {
        // a switch or an edit, or a key that took another configuration at last (the auto rapid trigger mask, a
        // held-over key that is up): readers must look again. The retries that changed nothing are not that.
        self.moved = self.pending_slot.is_some() || self.dirty;
        self.scaled_moved = false;
        if self.moved {
            self.apply_pending(depths);
        }
        if self.allow_dirty {
            self.moved |= self.apply_allow();
        }
        if self.any_held_over {
            self.moved |= self.apply_held_over(depths);
        }
        // Rapid trigger alone decides the outputs (no confirm scan, no SOCD pair, digital WASD with no key still
        // masked, no bind): `out[i]` is `rt[i].pressed()` for every key, and stays so for a key that is skipped.
        let plain = self.steady
            && !self.confirm
            && self.n_active == 0
            && self.n_binds == 0
            && !self.any_masked
            && self.extras.mode == WasdMode::Digital;
        if plain && self.memo {
            // Only the keys whose depth moved: for the others the scaler gives the same scaled depth, and a rapid
            // trigger step on the depth it has already seen changes nothing (`rt` tests: `update_is_idempotent`).
            for i in 0..NUM_KEYS {
                let depth = depths[i];
                if depth == self.last_depths[i] {
                    continue;
                }
                self.last_depths[i] = depth;
                let d = self.scaler[i].apply(depth);
                if d == self.scaled[i] {
                    continue;
                }
                self.scaled[i] = d;
                self.scaled_moved = true;
                if self.rt[i].update_scaled(&self.cfg[i], d).is_some() {
                    self.out[i] = self.rt[i].pressed();
                    self.moved = true;
                }
            }
            return &self.out;
        }
        let before = self.out;
        if self.confirm {
            self.scan_confirmed(depths);
        } else {
            for i in 0..NUM_KEYS {
                let d = self.scaler[i].apply(depths[i]);
                self.scaled_moved |= d != self.scaled[i];
                self.scaled[i] = d;
                self.moved |= self.rt[i].update_scaled(&self.cfg[i], d).is_some();
                self.out[i] = self.rt[i].pressed();
            }
        }
        self.last_depths = *depths;
        self.memo = plain;
        if self.n_trials != 0 {
            self.unlead();
        }
        // Rapid trigger said when; SOCD only picks which key of a pair goes through. Nothing runs without pairs.
        for n in 0..self.n_active {
            let p = self.active_pairs[n] as usize;
            let pair = self.pairs[p];
            let (a, b) = (pair.key_a as usize, pair.key_b as usize);
            let (pa, pb) = if self.confirm {
                (self.conf[a], self.conf[b])
            } else {
                (self.rt[a].pressed(), self.rt[b].pressed())
            };
            let (oa, ob) =
                self.pair_state[p].resolve(&pair, pa, pb, self.scaled[a], self.scaled[b]);
            self.out[a] = oa;
            self.out[b] = ob;
        }
        self.process_extras();
        self.moved |= before != self.out;
        &self.out
    }

    /// Wireless: the same per-key step, but a press is passed on only when the scan before also said pressed. A
    /// single-sample excursion (an RF burst) therefore never types; a release is immediate. Costs one scan of press
    /// latency (1 ms in the Active tier).
    fn scan_confirmed(&mut self, depths: &[u16; NUM_KEYS]) {
        for i in 0..NUM_KEYS {
            let d = self.scaler[i].apply(depths[i]);
            self.scaled_moved |= d != self.scaled[i];
            self.scaled[i] = d;
            self.rt[i].update_scaled(&self.cfg[i], d);
            let now = self.rt[i].pressed();
            let conf = now && self.seen[i];
            // a press is confirmed a scan after rapid trigger saw it: that scan moves something too
            self.moved |= conf != self.conf[i] || now != self.seen[i];
            self.conf[i] = conf;
            self.out[i] = conf;
            self.seen[i] = now;
        }
    }

    /// Wireless mode: raise every key's thresholds to its rest noise (`None`: back to the profile's own). Takes
    /// effect at the start of the next scan, like any profile edit; keys held beyond their new release point stay
    /// down.
    pub fn set_noise_floor(&mut self, floor: Option<NoiseFloor>) {
        // the held-down noise and the tuning only matter to a marked key
        let same = match (&self.noise, &floor) {
            (Some(a), Some(b)) if self.slots[GAMING_SLOT].keys.iter().all(|k| !k.tune) => {
                a.same_floor(b)
            }
            (a, b) => a == b,
        };
        self.dirty |= !same;
        self.noise = floor;
    }

    pub const fn noise_floor(&self) -> Option<&NoiseFloor> {
        self.noise.as_ref()
    }

    /// Wireless mode: a press must be seen in two scans in a row. Switching it on or off never presses or releases
    /// a key by itself.
    pub fn set_confirm(&mut self, on: bool) {
        if on == self.confirm {
            return;
        }
        self.memo = false;
        for i in 0..NUM_KEYS {
            let down = self.rt[i].pressed();
            self.seen[i] = down;
            self.conf[i] = down;
        }
        self.confirm = on;
    }

    pub const fn confirming(&self) -> bool {
        self.confirm
    }

    /// Analog WASD and depth binds, on top of rapid trigger and SOCD. Nothing runs in digital mode without binds.
    fn process_extras(&mut self) {
        if self.extras.mode == WasdMode::Analog {
            self.analog_pad();
        }
        if self.any_masked {
            let wasd = self.extras.wasd.map(usize::from);
            for (m, &k) in self.wasd_masked.iter_mut().zip(&wasd) {
                if *m && !self.rt[k].pressed() {
                    *m = false;
                }
                if *m {
                    self.out[k] = false;
                }
            }
            self.any_masked = self.wasd_masked.contains(&true);
        }
        if self.n_binds > 0 {
            self.taps = NkroReport([0; crate::hid::NKRO_REPORT_LEN]);
            let hold = self.extras.tap_hold;
            for n in 0..self.n_binds {
                let i = self.bind_idx[n] as usize;
                let b = self.extras.binds[i];
                let key = b.key as usize;
                if self.bind_state[i].step(b.flags, b.depth, self.scaled[key], hold) {
                    self.taps.set(b.usage);
                }
                if b.mutes_key() {
                    self.out[key] = false;
                }
            }
        }
    }

    /// Analog WASD: the stick and the triggers from the keys on the pad, which send no key output. Every scan in analog
    /// mode only, so a function of its own in flash: the pass that calls it runs from the ITCM, which has no room
    /// for what a digital pass never runs.
    #[inline(never)]
    fn analog_pad(&mut self) {
        let wasd = self.extras.wasd.map(usize::from);
        let map = self.extras.map;
        let (mut stick, mut down, mut lt, mut rt) = ([0u16; 4], [false; 4], 0u16, 0u16);
        for k in [W, A, S, D] {
            let i = wasd[k];
            let d = self.scaled[i];
            match map.target(k) {
                WasdTarget::Stick => {
                    stick[k] = d;
                    down[k] = if self.confirm {
                        self.conf[i]
                    } else {
                        self.rt[i].pressed()
                    };
                }
                // two keys on one trigger give the deeper one
                WasdTarget::LeftTrigger => lt = lt.max(d),
                WasdTarget::RightTrigger => rt = rt.max(d),
                // not on the pad: it types as a normal key
                WasdTarget::Off => continue,
            }
            self.out[i] = false;
        }
        let x = self.axis[0].step(self.axis_rule[0], [stick[A], stick[D]], [down[A], down[D]]);
        let y = self.axis[1].step(self.axis_rule[1], [stick[W], stick[S]], [down[W], down[S]]);
        let (x, y) = stick_from_axes(i32::from(x), i32::from(y));
        self.stick = GamepadReport {
            x,
            y,
            lt: trigger(lt),
            rt: trigger(rt),
            ..GamepadReport::ZERO
        };
    }

    /// Cold: a slot switch or an edit of the active slot, applied between scans.
    #[cold]
    fn apply_pending(&mut self, depths: &[u16; NUM_KEYS]) {
        let switched = match self.pending_slot.take() {
            Some(n) => {
                let s = n != self.active;
                self.active = n;
                s
            }
            None => false,
        };
        self.dirty = false;
        self.compile(Some((depths, switched)));
        self.gentle = false;
    }
}
