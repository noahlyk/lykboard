//! Ordered output on a state report (`queue::OutQueue`).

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
    clippy::unused_self,
    clippy::missing_const_for_fn,
    clippy::assert_is_empty
)]

use keyengine::queue::OutQueue;

const A: u8 = 0x04;
const S: u8 = 0x16;
const LSFT: u8 = 0xE1;

fn shown(q: &OutQueue) -> Vec<u8> {
    q.down().collect()
}

#[test]
fn plain_presses_in_one_scan_share_one_report() {
    let mut q = OutQueue::new();
    q.tick();
    q.press(A);
    q.press(S);
    assert_eq!(shown(&q), [A, S]);
}

#[test]
fn a_modifier_and_a_key_share_a_report_two_keys_made_up_by_the_engine_do_not() {
    let mut q = OutQueue::new();
    q.tick();
    q.press(LSFT);
    q.press(A);
    assert_eq!(shown(&q), [A, LSFT]);
    let mut q = OutQueue::new();
    q.tick();
    q.event(S, true, true); // e.g. a rolled mod-tap's tap key
    q.press(A);
    // Two non-modifier presses in one scan are split: the host sees S first, then A.
    assert_eq!(shown(&q), [S]);
    q.tick();
    assert_eq!(shown(&q), [A, S]);
}

#[test]
fn a_tap_stays_down_for_its_scans_and_then_comes_up() {
    let mut q = OutQueue::new();
    q.set_tap_scans(3);
    q.tick();
    q.tap(A);
    assert_eq!(shown(&q), [A]);
    q.tick();
    q.tick();
    assert_eq!(shown(&q), [A]);
    q.tick();
    assert!(shown(&q).is_empty());
    assert!(q.is_idle());
}

#[test]
fn events_after_a_tap_wait_their_turn() {
    let mut q = OutQueue::new();
    q.set_tap_scans(2);
    q.tick();
    q.tap(A);
    q.press(S);
    assert_eq!(shown(&q), [A]);
    q.tick();
    assert_eq!(shown(&q), [A]);
    q.tick();
    assert_eq!(shown(&q), [S], "A up and S down in one step");
}

#[test]
fn counted_usages_stay_down_while_any_source_holds_them() {
    let mut q = OutQueue::new();
    q.tick();
    q.press(LSFT);
    q.tick();
    q.press(LSFT);
    q.tick();
    q.release(LSFT);
    assert_eq!(shown(&q), [LSFT]);
    q.tick();
    q.release(LSFT);
    assert!(shown(&q).is_empty());
}

#[test]
fn a_full_queue_never_drops_an_event() {
    let mut q = OutQueue::new();
    q.set_tap_scans(200);
    q.tick();
    for _ in 0..100 {
        q.tap(A);
    }
    q.flush();
    assert!(q.is_idle(), "every press has its release");
}
