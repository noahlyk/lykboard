//! The measured reference frame of a key: one struct for the stroke engine and the knobs.

use steno_common::refs::{HELD_FROM_REST, KeyRefs, flag, problems, spring_or_default};

#[test]
fn the_frame_is_in_thousandths_of_the_keys_own_travel() {
    // 1000 LSB of travel, 5 LSB rest noise, 20 LSB held-down noise, spring 80 per ms
    let r = KeyRefs::from_parts(2000, 3000, 5, 20, 80);
    assert_eq!((r.noise, r.held, r.spring), (5, 20, 80));
    assert_eq!(r.flags, flag::CALIBRATED);
    assert_eq!(r.rest_guard(), 12);
    assert_eq!(r.held_guard(), 42);
    // twice the travel: the same noise in LSB is half as much of it
    let r = KeyRefs::from_parts(2000, 4000, 5, 20, 80);
    assert_eq!((r.noise, r.held), (3, 10));
    // the same on a key that reads downward
    assert_eq!(
        KeyRefs::from_parts(3000, 2000, 5, 20, 80),
        KeyRefs::from_parts(2000, 3000, 5, 20, 80)
    );
}

#[test]
fn what_was_not_measured_is_a_stated_default_and_is_flagged() {
    let r = KeyRefs::from_parts(2000, 3000, 6, 0, 0);
    assert!(r.flags & flag::HELD_GUESSED != 0 && r.flags & flag::SPRING_DEFAULT != 0);
    assert_eq!(r.held_in_use(), 6 * HELD_FROM_REST);
    assert_eq!(r.spring_speed(), spring_or_default(0));
    assert_eq!(
        spring_or_default(0),
        steno_common::settings::KNOB_SPRING_SPEED
    );
    assert_eq!(spring_or_default(77), 77);
    let probs: Vec<&str> = problems(&r).into_iter().flatten().collect();
    assert_eq!(probs.len(), 2, "{probs:?}");
    assert!(
        problems(&KeyRefs::from_parts(2000, 3000, 6, 20, 80))
            .iter()
            .all(Option::is_none)
    );
    // large held-down noise, rest noise high, clipping
    let r = KeyRefs::from_parts(2000, 4090, 60, 300, 80);
    assert!(
        r.flags & (flag::HELD_LARGE | flag::REST_NOISY | flag::CLIPPING)
            == flag::HELD_LARGE | flag::REST_NOISY | flag::CLIPPING
    );
    assert!(KeyRefs::DEFAULT.flags & flag::CALIBRATED == 0);
}
