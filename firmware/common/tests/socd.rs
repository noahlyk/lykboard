//! SOCD resolver: the semantics of every mode, tie breaks, and the "at most one key of a pair" property.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]
mod util;

use steno_common::keytable::NUM_KEYS;
use steno_common::socd::{
    MAX_SOCD_PAIRS, PairError, PairState, SocdMode, SocdPair, pairs_consistent,
};

fn pair(mode: SocdMode, hysteresis: u16) -> SocdPair {
    SocdPair {
        key_a: 3,
        key_b: 4,
        mode,
        hysteresis,
    }
}

/// One scan step: (A down, B down, depth A, depth B).
type Step = (bool, bool, u16, u16);

fn run(p: &SocdPair, steps: &[Step]) -> Vec<(bool, bool)> {
    let mut st = PairState::new();
    steps
        .iter()
        .map(|&(da, db, xa, xb)| st.resolve(p, da, db, xa, xb))
        .collect()
}

const NONE: (bool, bool) = (false, false);
const A: (bool, bool) = (true, false);
const B: (bool, bool) = (false, true);

#[test]
fn off_passes_everything_through() {
    let p = pair(SocdMode::Off, 0);
    let out = run(
        &p,
        &[
            (true, false, 500, 0),
            (true, true, 500, 500),
            (false, true, 0, 500),
        ],
    );
    assert_eq!(out, [A, (true, true), B]);
}

#[test]
fn neutral_cancels_both_and_restores_the_survivor() {
    let p = pair(SocdMode::Neutral, 0);
    let out = run(
        &p,
        &[
            (true, false, 500, 0),
            (true, true, 500, 500), // B joins: neither
            (true, true, 500, 700),
            (true, false, 500, 0), // B up: A is back
            (false, false, 0, 0),
        ],
    );
    assert_eq!(out, [A, NONE, NONE, A, NONE]);
}

#[test]
fn last_input_wins_cancels_earlier_key_and_restores_it() {
    let p = pair(SocdMode::LastInputWins, 0);
    // A is far deeper than B throughout: depth does not matter, order does.
    let out = run(
        &p,
        &[
            (true, false, 900, 0),
            (true, false, 900, 0),
            (true, true, 900, 450), // B goes down later: B wins, A cancelled although past actuation
            (true, true, 900, 450),
            (true, false, 900, 0),  // B up: A (still held) is active again
            (true, true, 900, 450), // B again: B wins again
            (false, true, 0, 450),  // A up: B stays
            (false, false, 0, 0),
        ],
    );
    assert_eq!(out, [A, A, B, B, A, B, B, NONE]);
}

#[test]
fn last_input_wins_alternating_taps() {
    let p = pair(SocdMode::LastInputWins, 0);
    let out = run(
        &p,
        &[
            (true, false, 500, 0),
            (true, true, 500, 500),
            (false, true, 0, 500),  // A up
            (true, true, 500, 500), // A again: A newest
            (true, false, 500, 0),  // B up
        ],
    );
    assert_eq!(out, [A, B, B, A, A]);
}

#[test]
fn first_input_wins_ignores_the_later_key_until_the_first_leaves() {
    let p = pair(SocdMode::FirstInputWins, 0);
    let out = run(
        &p,
        &[
            (false, true, 0, 500),  // B first
            (true, true, 900, 500), // A joins, deeper: still B
            (true, true, 900, 500),
            (true, false, 900, 0),  // B up: A takes over
            (true, true, 900, 500), // B again is now the later one: A stays
            (false, true, 0, 500),
            (false, false, 0, 0),
        ],
    );
    assert_eq!(out, [B, B, B, A, A, B, NONE]);
}

#[test]
fn depth_wins_picks_the_deeper_key_and_flips_with_hysteresis() {
    let p = pair(SocdMode::DepthWins, 30);
    let out = run(
        &p,
        &[
            (true, false, 500, 0),
            (true, true, 500, 450), // B joins shallower: A stays
            (true, true, 500, 520), // B deeper by 20 <= 30: still A (inside the band)
            (true, true, 500, 530), // exactly 30: still A
            (true, true, 500, 531), // beyond the band: B
            (true, true, 520, 531), // A deeper by 11: B stays
            (true, true, 562, 531), // A deeper by 31: A again
            (true, false, 562, 0),
        ],
    );
    assert_eq!(out, [A, A, A, A, B, B, A, A]);
}

#[test]
fn depth_wins_joining_key_starts_behind_the_established_winner() {
    let p = pair(SocdMode::DepthWins, 0);
    // B actuates (at 400) while A is already down at 700: B does not take over just because it is new.
    let out = run(&p, &[(true, false, 700, 0), (true, true, 700, 400)]);
    assert_eq!(out, [A, A]);
    // With zero hysteresis it flips as soon as B is strictly deeper, not on equal depth.
    let out = run(
        &p,
        &[
            (true, false, 700, 0),
            (true, true, 700, 700),
            (true, true, 700, 701),
        ],
    );
    assert_eq!(out, [A, A, B]);
}

#[test]
fn depth_wins_does_not_flicker_on_noise_inside_the_band() {
    let p = pair(SocdMode::DepthWins, 25);
    let mut rng = util::Rng::new(7);
    let mut st = PairState::new();
    // Both keys near 600 +- 10 noise (a difference of at most 20, inside the band): the winner is chosen once.
    let mut winners = Vec::new();
    for i in 0..2000 {
        let xa = (600 + rng.range(-10, 10)) as u16;
        let xb = (600 + rng.range(-10, 10)) as u16;
        let o = st.resolve(&p, true, true, xa, xb);
        if i > 0 {
            winners.push(o);
        }
    }
    assert!(winners.windows(2).all(|w| w[0] == w[1]), "winner flickered");
}

#[test]
fn simultaneous_press_goes_to_the_deeper_key_then_key_a() {
    for mode in [
        SocdMode::LastInputWins,
        SocdMode::FirstInputWins,
        SocdMode::DepthWins,
    ] {
        let p = pair(mode, 0);
        assert_eq!(run(&p, &[(true, true, 400, 500)]), [B], "{mode:?} deeper B");
        assert_eq!(run(&p, &[(true, true, 600, 500)]), [A], "{mode:?} deeper A");
        assert_eq!(run(&p, &[(true, true, 500, 500)]), [A], "{mode:?} tie");
    }
    assert_eq!(
        run(&pair(SocdMode::Neutral, 0), &[(true, true, 400, 500)]),
        [NONE]
    );
}

#[test]
fn rapid_trigger_repress_counts_as_a_new_input() {
    let p = pair(SocdMode::LastInputWins, 0);
    let out = run(
        &p,
        &[
            (true, false, 500, 0),
            (true, true, 500, 500),  // B newest
            (false, true, 400, 500), // rapid trigger releases A
            (true, true, 450, 500),  // rapid trigger presses A again: A is now the newest
        ],
    );
    assert_eq!(out, [A, B, B, A]);
}

#[test]
fn output_is_a_subset_of_the_input_and_never_both_keys() {
    let mut rng = util::Rng::new(0xC0FFEE);
    for mode in SocdMode::ALL {
        for hysteresis in [0, 10, 100, 1000] {
            let p = pair(mode, hysteresis);
            let mut st = PairState::new();
            let (mut da, mut db) = (false, false);
            for _ in 0..20_000 {
                // toggle a key now and then so both keys spend time down together
                if rng.range(0, 9) == 0 {
                    da = !da;
                }
                if rng.range(0, 9) == 0 {
                    db = !db;
                }
                let (xa, xb) = (rng.range(0, 1000) as u16, rng.range(0, 1000) as u16);
                let (oa, ob) = st.resolve(&p, da, db, xa, xb);
                assert!(!oa || da, "{mode:?}: output A while A is up");
                assert!(!ob || db, "{mode:?}: output B while B is up");
                if mode == SocdMode::Off {
                    assert_eq!((oa, ob), (da, db));
                } else {
                    assert!(!(oa && ob), "{mode:?}: both keys of the pair output");
                    // a lone key is never suppressed
                    if da != db {
                        assert_eq!((oa, ob), (da, db), "{mode:?}: lone key suppressed");
                    }
                    // a held key always yields an output, except Neutral with both down
                    if (da || db) && !(mode == SocdMode::Neutral && da && db) {
                        assert!(oa || ob, "{mode:?}: key held but nothing output");
                    }
                }
            }
        }
    }
}

#[test]
fn pair_validation() {
    assert_eq!(pair(SocdMode::Neutral, 0).validate(), Ok(()));
    assert_eq!(
        SocdPair {
            key_a: 0,
            key_b: NUM_KEYS as u8,
            ..pair(SocdMode::Neutral, 0)
        }
        .validate(),
        Err(PairError::BadKey)
    );
    assert_eq!(
        SocdPair {
            key_a: 5,
            key_b: 5,
            ..pair(SocdMode::Neutral, 0)
        }
        .validate(),
        Err(PairError::SameKey)
    );
    assert_eq!(
        SocdPair {
            key_a: 5,
            key_b: 5,
            ..pair(SocdMode::Off, 0)
        }
        .validate(),
        Ok(()),
        "an off pair may be the empty default"
    );
    assert_eq!(
        pair(SocdMode::DepthWins, 1001).validate(),
        Err(PairError::BadHysteresis)
    );
    assert_eq!(SocdPair::default().mode, SocdMode::Off);
}

#[test]
fn a_key_may_be_in_one_active_pair_only() {
    let mut pairs = [SocdPair::default(); MAX_SOCD_PAIRS];
    pairs[0] = pair(SocdMode::Neutral, 0);
    assert!(pairs_consistent(&pairs));
    pairs[1] = SocdPair {
        key_a: 4,
        key_b: 9,
        mode: SocdMode::LastInputWins,
        hysteresis: 0,
    };
    assert!(!pairs_consistent(&pairs), "key 4 twice");
    pairs[1].mode = SocdMode::Off;
    assert!(pairs_consistent(&pairs), "an off pair claims no key");
    pairs[1] = SocdPair {
        key_a: 8,
        key_b: 9,
        mode: SocdMode::DepthWins,
        hysteresis: 5,
    };
    assert!(pairs_consistent(&pairs));
}

#[test]
fn mode_wire_values_and_names() {
    for (i, m) in SocdMode::ALL.into_iter().enumerate() {
        assert_eq!(m as u8 as usize, i);
        assert_eq!(SocdMode::from_u8(i as u8), Some(m));
        assert_eq!(SocdMode::from_name(m.name()), Some(m));
    }
    assert_eq!(SocdMode::from_u8(5), None);
    assert_eq!(SocdMode::from_u8(255), None);
    assert_eq!(SocdMode::from_name("snap"), None);
}
