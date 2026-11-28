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
//! precomputes every key's thresholds and scaler and the list of active pairs from the new slot, and re-seeds the
//! state of the keys and pairs that changed (`KeyState::resync`: a key still held beyond its new release point stays
//! down, nothing is released or pressed just because the profile changed). So a scan always runs entirely on one
//! configuration, and switching costs one O(keys + pairs) pass between two scans, never inside one.
//!
//! Nothing here writes flash: persistence is `ProfileSet::saved` plus the app's store.

use crate::keytable::NUM_KEYS;
use crate::profile::{KeyParams, NUM_SLOTS, Profile, ProfileError, ProfileSet};
use crate::rt::{KeyState, RtConfig, Scaler};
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
    // Running configuration, precomputed by `compile`.
    cfg: [RtConfig; NUM_KEYS],
    scaler: [Scaler; NUM_KEYS],
    pairs: [SocdPair; MAX_SOCD_PAIRS],
    /// Indices into `pairs` of the pairs that are not off, `n_active` of them.
    active_pairs: [u8; MAX_SOCD_PAIRS],
    n_active: usize,
    // Running state.
    rt: [KeyState; NUM_KEYS],
    pair_state: [PairState; MAX_SOCD_PAIRS],
    scaled: [u16; NUM_KEYS],
    out: [bool; NUM_KEYS],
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
            cfg: [typing; NUM_KEYS],
            scaler: [Scaler::new(&typing); NUM_KEYS],
            pairs: [SocdPair::default(); MAX_SOCD_PAIRS],
            active_pairs: [0; MAX_SOCD_PAIRS],
            n_active: 0,
            rt: [KeyState::new(); NUM_KEYS],
            pair_state: [PairState::new(); MAX_SOCD_PAIRS],
            scaled: [0; NUM_KEYS],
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

    /// Edits parameters of slot `n` (fields in `mask`, see `profile::field`). All or nothing. An edit to the active
    /// slot takes effect at the start of the next scan. RAM only. Returns the number of keys changed.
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
            self.scaler[i] = Scaler::new(&new);
            if let Some((depths, all)) = reseed
                && (all || changed)
            {
                let d = self.scaler[i].apply(depths[i]);
                self.rt[i].resync(&new, d);
            }
        }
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
    }

    /// Runs one scan on calibrated depths (0..=`TRAVEL_FULL`, before dead zones) and returns which keys are down.
    pub fn process(&mut self, depths: &[u16; NUM_KEYS]) -> &[bool; NUM_KEYS] {
        if self.pending_slot.is_some() || self.dirty {
            self.apply_pending(depths);
        }
        for i in 0..NUM_KEYS {
            let d = self.scaler[i].apply(depths[i]);
            self.scaled[i] = d;
            self.rt[i].update_scaled(&self.cfg[i], d);
            self.out[i] = self.rt[i].pressed();
        }
        // Rapid trigger said when; SOCD only picks which key of a pair goes through. Nothing runs without pairs.
        for n in 0..self.n_active {
            let p = self.active_pairs[n] as usize;
            let pair = self.pairs[p];
            let (a, b) = (pair.key_a as usize, pair.key_b as usize);
            let (oa, ob) = self.pair_state[p].resolve(
                &pair,
                self.rt[a].pressed(),
                self.rt[b].pressed(),
                self.scaled[a],
                self.scaled[b],
            );
            self.out[a] = oa;
            self.out[b] = ob;
        }
        &self.out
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
    }
}
