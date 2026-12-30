//! Scans on which nothing can happen: the scan task's work after the rapid-trigger engine, left out.
//!
//! A pass of the scan task filters every reading and runs the rapid-trigger engine; what comes after (the Fn + Space
//! gesture, the radio's chords, the steno capture, key modes, the rescue light, the keymap's presses and releases,
//! profile keys, reports, mouse and knobs) only does something when a key went down or up, when one of those stages
//! waits on the clock, or when another task changed what they work with. On the F723 that part is most of a pass
//! (`lykboard-calib diag`, scan loop), so a pass on which none of the three holds skips it: a **rest pass**.
//!
//! [`Rest`] decides. After every full pass the scan task tells it whether that pass was **calm**: nothing happened in
//! it (no key edge, no report rebuilt, no event taken, no gesture, no switch) and every stage says that it would do
//! nothing on the same keys at any later time (`Keyboard::calm`, `ProfileService::settled`, `Knobs::idle`,
//! `steno_hands::scankeys::ScanKeys::calm`, the radio keys on the wireless board). The next pass may rest when the
//! one before was a calm full pass or a rest pass, the engine moved no key on it (`Engine::moved`; `scaled_moved`
//! where a stage reads depths), and the [`Probe`] is the same: the handful of things the skipped stages read that
//! change without a key (the clock's verdicts, another task's edits). A pass with a key edge is therefore always
//! followed by one more full pass before any rests, which takes in whatever the edge's own pass left for the next
//! (the keymap's release seen by the steno filter a scan later, a switch applied at the next scan).
//!
//! What a rest pass hands on in place of the skipped part's results is [`Kept`], from the calm pass.
//! The whole of it is checked against passes that never rest (`hands/tests/rest.rs`: the same key sequences through
//! both, every output and every state compared).

/// What the skipped stages read that can change with no key moving. Equal probes: they read the same.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Probe {
    /// Counts every access to the shared state by another task that may have changed it (a host command, a save).
    pub epoch: u32,
    /// The profile slot the scan runs (`ProfileService::target_slot`).
    pub slot: u8,
    /// The host asked for the boot protocol.
    pub boot: bool,
    /// Dry mode cuts the output now (`dry::Dry::quiet`).
    pub dry: bool,
    /// The host's heartbeat is fresh (`modes::Modes::host_alive`).
    pub host_alive: bool,
    /// Strokes have somewhere to go (`HandsLink::takes_strokes` or `diverting`).
    pub brain: bool,
    /// A stroke asked to leave steno and the scan has not taken that yet.
    pub leave: bool,
}

/// What a rest pass uses of the calm pass before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// `Scan::any_down`: a finger is on a key, taken or not.
    pub any_down: bool,
    /// The Esc key is down and the Fn layer is on (the dry escape gesture's keys).
    pub esc: bool,
    pub fn_held: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Rest {
    /// The probe and results of the last full pass, if it was calm and no full pass is owed since.
    calm: Option<(Probe, Kept)>,
    /// The probe of the last full pass, if nothing but its keys kept it from being calm (`ran`).
    quiet: Option<Probe>,
    /// Passes rested and passes run in full since power-up (wrapping), for `diag`.
    pub rested: u32,
    pub full: u32,
}

impl Rest {
    pub const fn new() -> Self {
        Self {
            calm: None,
            quiet: None,
            rested: 0,
            full: 0,
        }
    }

    /// The next pass runs in full whatever it finds (a failed scan, a reset of the keys, the bench switch).
    pub const fn clear(&mut self) {
        self.calm = None;
        self.quiet = None;
    }

    /// This pass may rest: the last one was calm (or rested) and `probe` is that pass's. `moved`: the engine moved
    /// a key on this pass, or a depth that a skipped stage reads (the caller knows which stages are on), or
    /// anything else of this pass forbids it. Counts the pass either way.
    pub fn rests(&mut self, probe: &Probe, moved: bool) -> Option<Kept> {
        match self.calm {
            Some((p, kept)) if !moved && p == *probe => {
                self.rested = self.rested.wrapping_add(1);
                Some(kept)
            }
            _ => {
                self.calm = None;
                self.full = self.full.wrapping_add(1);
                None
            }
        }
    }

    /// The last pass in full was quiet (or calm, or the passes since rested) and `probe` is that pass's: whatever
    /// makes this pass run in full is of this pass's keys alone. A key edge's report may then go first
    /// (`crate::early`).
    pub fn quiet_at(&self, probe: &Probe) -> bool {
        self.quiet == Some(*probe)
    }

    /// A full pass has run with `probe`: `calm` as in the module comment, `kept` its results for rest passes.
    /// `quiet`: calm but for the keys the engine moved on it and the report they made (every stage still says that
    /// it would do nothing on the same keys at any later time); a calm pass is quiet.
    pub const fn ran(&mut self, calm: bool, quiet: bool, probe: Probe, kept: Kept) {
        self.calm = if calm { Some((probe, kept)) } else { None };
        self.quiet = if calm || quiet { Some(probe) } else { None };
    }
}
