//! The port against lyk. The tests marked `ignore` need lyk's real blob (it is build output of lyk-steno-theory,
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::items_after_statements
)]
//! 28 MB, not in this repo): `LYK_SOLVER_BLOB=~/code/noahlyk/lyk-steno-theory/out/lyk/05-lyk-solver.bin cargo test
//! -p steno-solver --features std --release -- --ignored`. The full comparison with lyk's own decoder on thousands
//! of runs is `solver-bench --compare` (`firmware/docs/solver-bench.md`).

use steno_solver::core::{Deadline, Model};

/// The real model, flattened once and kept 8-aligned.
fn model() -> &'static Model<'static> {
    static MODEL: std::sync::OnceLock<Model<'static>> = std::sync::OnceLock::new();
    MODEL.get_or_init(|| {
        let path = std::env::var("LYK_SOLVER_BLOB")
            .expect("set LYK_SOLVER_BLOB to lyk's 05-lyk-solver.bin");
        let blob = std::fs::read(path).unwrap();
        let flat = steno_solver::flatten(&blob).expect("a LYKS v12 blob");
        let image: &'static steno_solver::Aligned =
            Box::leak(Box::new(steno_solver::Aligned::from_bytes(&flat)));
        Model::open(image.bytes(), true).unwrap()
    })
}

fn answer(outline: &str) -> Option<String> {
    let m = model();
    let mut sc = m.scratch();
    m.answer_with(&mut sc, outline)
}

/// lyk's own `a_run_reads_as_the_word_its_keys_sound_like` (src/rules/solve/mod.rs), on the real blob.
#[test]
#[ignore = "needs LYK_SOLVER_BLOB"]
fn a_run_reads_as_the_word_its_keys_sound_like() {
    for (outline, word) in [
        ("KOPL/+PU/+TER", "computer"),
        ("S/+TA/+SHUPB", "station"),
        ("TPO/+TPHE/+TEUBG", "phonetic"),
        ("TKE/+TER/+PHU/+TPHEUFPL", "determinism"),
        ("PHART/+TPHUL", "maternal"),
        ("TOLT", "total"),
        ("OER/+WEU/+-S/+E", "otherwise"),
        ("HROBG/+-L", "local"),
        ("KUB/+EUZ/+-PL", "cubism"),
    ] {
        assert_eq!(answer(outline).as_deref(), Some(word), "{outline}");
    }
}

/// Out of steps inside a run: the strokes read so far are answered, the rest read back, and the next call goes
/// on from there to lyk's answer.
#[test]
#[ignore = "needs LYK_SOLVER_BLOB"]
fn a_deadline_gives_the_best_so_far_and_the_next_call_goes_on() {
    let m = model();
    let full = answer("KOPL/+PU/+TER").unwrap();
    let mut sc = m.scratch();
    sc.set_step_budget(Some(40));
    let cut = m.answer_with(&mut sc, "KOPL/+PU/+TER").unwrap();
    assert!(sc.expired());
    assert!(sc.strokes_done() < 3);
    assert_ne!(cut, full);
    sc.set_step_budget(None);
    assert_eq!(m.answer_with(&mut sc, "KOPL/+PU/+TER").unwrap(), full);
    // A clock deadline already past: nothing read, the keys read back
    fn late() -> u64 {
        10
    }
    sc.set_deadline(Some(Deadline {
        now: late,
        until: 5,
    }));
    let read_back = m.answer_with(&mut sc, "TKE/+TER/+PHU/+TPHEUFPL").unwrap();
    assert_eq!(sc.strokes_done(), 0);
    assert_ne!(read_back, "");
}

/// The one float in the decoder: a word's rarity from its rank. `libm` (the brain's) must round as `std` (lyk's
/// native) does for every rank a blob can hold (lyk ranks words by web frequency, up to a few million).
#[test]
fn the_rank_costs_of_libm_are_std_s() {
    for rank in 0..4_000_000u32 {
        let weight = 5u32;
        let std = (f64::from(rank + 2).log2() * f64::from(weight) / 10.0).round() as u32;
        let libm = libm::round(libm::log2(f64::from(rank + 2)) * f64::from(weight) / 10.0) as u32;
        assert_eq!(std, libm, "rank {rank}");
    }
}
