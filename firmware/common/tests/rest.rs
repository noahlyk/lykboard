//! The gate of the scan's rest passes (`steno_common::rest`). What it guards is tested with the stages themselves
//! (`hands/tests/rest.rs`).

use steno_common::rest::{Kept, Probe, Rest};

const KEPT: Kept = Kept {
    any_down: true,
    esc: false,
    fn_held: true,
};

const fn probe() -> Probe {
    Probe {
        epoch: 7,
        slot: 1,
        boot: false,
        dry: false,
        host_alive: true,
        brain: true,
        leave: false,
    }
}

#[test]
fn nothing_rests_before_a_calm_pass() {
    let mut r = Rest::new();
    assert_eq!(r.rests(&probe(), false), None);
    r.ran(false, false, probe(), KEPT);
    assert_eq!(r.rests(&probe(), false), None);
    assert_eq!((r.rested, r.full), (0, 2));
}

#[test]
fn passes_rest_after_a_calm_one_until_something_moves() {
    let mut r = Rest::new();
    assert_eq!(r.rests(&probe(), false), None);
    r.ran(true, true, probe(), KEPT);
    for _ in 0..1000 {
        assert_eq!(r.rests(&probe(), false), Some(KEPT));
    }
    // a key moved: this pass runs, and so does the next whatever it finds, until one is calm again
    assert_eq!(r.rests(&probe(), true), None);
    assert_eq!(r.rests(&probe(), false), None);
    r.ran(false, false, probe(), KEPT);
    assert_eq!(r.rests(&probe(), false), None);
    let other = Kept {
        any_down: false,
        ..KEPT
    };
    r.ran(true, true, probe(), other);
    assert_eq!(r.rests(&probe(), false), Some(other));
    assert_eq!((r.rested, r.full), (1001, 4));
}

#[test]
fn every_field_of_the_probe_ends_the_rest() {
    let changes: [fn(&mut Probe); 7] = [
        |p| p.epoch += 1,
        |p| p.slot = 2,
        |p| p.boot = true,
        |p| p.dry = true,
        |p| p.host_alive = false,
        |p| p.brain = false,
        |p| p.leave = true,
    ];
    for change in changes {
        let mut r = Rest::new();
        r.ran(true, true, probe(), KEPT);
        assert!(r.rests(&probe(), false).is_some());
        let mut p = probe();
        change(&mut p);
        assert_eq!(r.rests(&p, false), None);
        // and back: still a full pass, the calm one is gone
        assert_eq!(r.rests(&probe(), false), None);
    }
}

#[test]
fn clear_owes_a_full_pass() {
    let mut r = Rest::new();
    r.ran(true, true, probe(), KEPT);
    r.clear();
    assert_eq!(r.rests(&probe(), false), None);
}

/// A pass that was quiet but for its keys lets the next key's report go first (`steno_common::early`), and does not
/// let the next pass rest; a calm pass is quiet; another probe, a pass that was neither, or `clear` ends it.
#[test]
fn a_quiet_pass_lets_the_next_keys_report_go_first() {
    let mut r = Rest::new();
    assert!(!r.quiet_at(&probe()));
    r.ran(false, true, probe(), KEPT);
    assert!(r.quiet_at(&probe()));
    assert_eq!(r.rests(&probe(), false), None);
    // (asked before `rests`: its no forgets the calm pass, not the quiet one, which the pass that follows renews)
    assert!(r.quiet_at(&probe()));
    r.ran(true, false, probe(), KEPT);
    assert!(r.quiet_at(&probe()));
    assert!(r.rests(&probe(), false).is_some());
    assert!(r.quiet_at(&probe()));
    let other = Probe {
        epoch: 99,
        ..probe()
    };
    assert!(!r.quiet_at(&other));
    r.ran(false, false, probe(), KEPT);
    assert!(!r.quiet_at(&probe()));
    r.ran(true, true, probe(), KEPT);
    r.clear();
    assert!(!r.quiet_at(&probe()));
}
