//! The per-scan key engine: active profile, rapid trigger per key, SOCD per pair.
//!
//! One `Engine` owns the RAM copy of every slot, which slot is active, and the running state (rapid trigger state per
//! key, SOCD state per pair). The host protocol edits slots through it; the scan calls `process` once per scan.
//!
//! Atomic application: nothing the protocol does touches the running configuration directly. `activate`, edits to
//! the active slot and `load_defaults` only mark the engine; `process` applies them at its start, before reading
//! this scan's depths, so a scan always runs entirely on one configuration. When settings change, the state of
//! every key whose parameters changed (all keys on a slot switch) is re-seeded from the current depth
//! (`KeyState::resync`) and the state of every pair whose configuration changed is reset: a key still held beyond its
//! new release point stays down, nothing is released or pressed just because the profile changed, and no stale rapid
//! trigger extreme survives.
//!
//! Nothing here writes flash: persistence is `ProfileSet::saved` plus the app's store.
//!
//! Cost per scan: O(keys + pairs), one division per key (`RtConfig::scale`), no heap, no floats. Recompiling the
//! configuration (O(keys + pairs)) only happens on a boundary where something changed.

use crate::keytable::NUM_KEYS;
use crate::profile::{KeyParams, NUM_SLOTS, Profile, ProfileError, ProfileSet};
use crate::rt::{KeyState, RtConfig};
use crate::socd::{MAX_SOCD_PAIRS, PairState, SocdPair};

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
    cfg: [RtConfig; NUM_KEYS],
    pairs: [SocdPair; MAX_SOCD_PAIRS],
    rt: [KeyState; NUM_KEYS],
    pair_state: [PairState; MAX_SOCD_PAIRS],
    out: [bool; NUM_KEYS],
}

impl Engine {
    /// Starts in `set.boot_slot`. The set must hold valid slots (defaults and pages that passed `deserialize` do).
    pub fn new(set: ProfileSet) -> Self {
        let active = (set.boot_slot as usize).min(NUM_SLOTS - 1);
        let mut e = Self {
            slots: set.slots,
            active,
            pending_slot: None,
            dirty: false,
            cfg: [KeyParams::typing().to_rt(); NUM_KEYS],
            pairs: [SocdPair::default(); MAX_SOCD_PAIRS],
            rt: [KeyState::new(); NUM_KEYS],
            pair_state: [PairState::new(); MAX_SOCD_PAIRS],
            out: [false; NUM_KEYS],
        };
        e.compile(None);
        e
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

    /// Selects slot `n`; takes effect at the start of the next scan. RAM only.
    pub const fn activate(&mut self, n: usize) -> Result<(), ProfileError> {
        if n >= NUM_SLOTS {
            return Err(ProfileError::BadSlot);
        }
        self.pending_slot = Some(n);
        Ok(())
    }

    /// Edits parameters of slot `n` (fields in `mask`, see `field`). All or nothing. An edit to the active slot takes
    /// effect at the start of the next scan. RAM only. Returns the number of keys changed.
    pub fn set_key_params(
        &mut self,
        n: usize,
        mask: u8,
        target: KeyTarget<'_>,
        params: &KeyParams,
    ) -> Result<usize, ProfileError> {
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
        *self.slots.get_mut(n).ok_or(ProfileError::BadSlot)? = Profile::default_for_slot(n);
        self.touched(n);
        Ok(())
    }

    const fn touched(&mut self, n: usize) {
        if n == self.active {
            self.dirty = true;
        }
    }

    /// Compiles the active slot into the running configuration. With `reseed = Some((depths, all))`, keys and pairs
    /// that differ from the old configuration (every one if `all`) get their state re-seeded from `depths`.
    fn compile(&mut self, reseed: Option<(&[u16; NUM_KEYS], bool)>) {
        let slot = &self.slots[self.active];
        for i in 0..NUM_KEYS {
            let new = slot.keys[i].to_rt();
            let changed = new != self.cfg[i];
            self.cfg[i] = new;
            if let Some((depths, all)) = reseed
                && (all || changed)
            {
                let d = new.scale(depths[i]);
                self.rt[i].resync(&new, d);
            }
        }
        for p in 0..MAX_SOCD_PAIRS {
            let new = slot.socd[p];
            let changed = new != self.pairs[p];
            self.pairs[p] = new;
            if changed || reseed.is_some_and(|(_, all)| all) {
                self.pair_state[p] = PairState::new();
            }
        }
    }

    /// Runs one scan on calibrated depths (0..=`TRAVEL_FULL`, before dead zones) and returns which keys are down.
    pub fn process(&mut self, depths: &[u16; NUM_KEYS]) -> &[bool; NUM_KEYS] {
        if let Some(n) = self.pending_slot.take() {
            let switched = n != self.active;
            self.active = n;
            self.dirty = false;
            // Switching to the slot already active still recompiles (it may have been edited), without a full reseed.
            self.compile(Some((depths, switched)));
        } else if self.dirty {
            self.dirty = false;
            self.compile(Some((depths, false)));
        }

        let mut scaled = [0u16; NUM_KEYS];
        for i in 0..NUM_KEYS {
            let d = self.cfg[i].scale(depths[i]);
            scaled[i] = d;
            self.rt[i].update_scaled(&self.cfg[i], d);
            self.out[i] = self.rt[i].pressed();
        }
        // Rapid trigger said when; SOCD only picks which key of a pair goes through.
        for p in 0..MAX_SOCD_PAIRS {
            let pair = self.pairs[p];
            if !pair.is_active() {
                continue;
            }
            let (a, b) = (pair.key_a as usize, pair.key_b as usize);
            let (oa, ob) = self.pair_state[p].resolve(
                &pair,
                self.rt[a].pressed(),
                self.rt[b].pressed(),
                scaled[a],
                scaled[b],
            );
            self.out[a] = oa;
            self.out[b] = ob;
        }
        &self.out
    }
}

