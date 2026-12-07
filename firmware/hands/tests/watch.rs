//! Resetting a brain that stopped answering.

use steno_hands::watch::{BrainWatch, RETRIES, SILENT_MS, STABLE_MS};

/// Polls every ms from `from` to `to`; the times a reset was asked for.
fn run(w: &mut BrainWatch, from: u32, to: u32, alive: bool, busy: bool) -> Vec<u32> {
    (from..to).filter(|&t| w.poll(t, alive, busy)).collect()
}

#[test]
fn a_silent_brain_is_reset_with_backoff_and_then_left_alone() {
    let mut w = BrainWatch::new();
    let resets = run(&mut w, 0, 1_000_000, false, false);
    assert_eq!(resets.len(), usize::from(RETRIES));
    assert_eq!(resets[0], SILENT_MS);
    assert_eq!(resets[1] - resets[0], 2 * SILENT_MS);
    assert_eq!(resets[2] - resets[1], 4 * SILENT_MS);
}

#[test]
fn an_answering_brain_is_never_reset() {
    let mut w = BrainWatch::new();
    assert_eq!(run(&mut w, 0, 100_000, true, false), Vec::<u32>::new());
}

#[test]
fn never_during_an_update_or_rom_recovery() {
    let mut w = BrainWatch::new();
    assert_eq!(run(&mut w, 0, 200_000, false, true), Vec::<u32>::new());
    // and the silence is counted from the end of it, not from before
    assert_eq!(
        run(&mut w, 200_000, 200_000 + SILENT_MS + 1, false, false),
        [200_000 + SILENT_MS]
    );
}

#[test]
fn a_brain_that_stayed_up_gets_its_retries_back() {
    let mut w = BrainWatch::new();
    run(&mut w, 0, 500_000, false, false);
    // a moment of life is not enough (a crash loop would be reset for ever)
    run(&mut w, 500_000, 501_000, true, false);
    assert_eq!(
        run(&mut w, 501_000, 700_000, false, false),
        Vec::<u32>::new()
    );
    run(&mut w, 700_000, 700_001 + STABLE_MS, true, false);
    let from = 700_001 + STABLE_MS;
    assert_eq!(
        run(&mut w, from, from + SILENT_MS + 1, false, false),
        [from + SILENT_MS]
    );
}

#[test]
fn the_clock_wraps() {
    let mut w = BrainWatch::new();
    let start = u32::MAX - 5_000;
    let hit = (0..2 * SILENT_MS)
        .find(|&d| w.poll(start.wrapping_add(d), false, false))
        .unwrap();
    assert_eq!(hit, SILENT_MS);
}
