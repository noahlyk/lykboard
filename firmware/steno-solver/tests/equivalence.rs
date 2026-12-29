//! The port against lyk. The tests marked `ignore` need lyk's real blob (it is build output of lyk-steno-theory,
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::items_after_statements
)]
//! 28 MB, not in this repo): `LYK_SOLVER_BLOB=~/code/noahlyk/lyk-steno-theory/out/lyk/05-lyk-solver.bin cargo test
//! -p steno-solver --features std --release -- --ignored`. The full comparison with lyk's own decoder on thousands
//! of runs is `solver-bench --compare` (`firmware/docs/solver-bench.md`).

use steno_pages::{MemMapper, Window};
use steno_solver::Paged;
use steno_solver::core::{Deadline, Model};

/// The real model, flattened once and kept 8-aligned.
fn model() -> &'static Model<'static> {
    thread_local! {
        static MODEL: &'static Model<'static> = {
            let path = std::env::var("LYK_SOLVER_BLOB")
                .expect("set LYK_SOLVER_BLOB to lyk's 05-lyk-solver.bin");
            let blob = std::fs::read(path).unwrap();
            let flat = steno_solver::flatten(&blob).expect("a LYKS v12 blob");
            let image: &'static steno_solver::Aligned =
                Box::leak(Box::new(steno_solver::Aligned::from_bytes(&flat)));
            Box::leak(Box::new(Model::open(image.bytes(), true).unwrap()))
        };
    }
    MODEL.with(|m| *m)
}

/// The same image read through a window of 24 pages of 64 KB (1.5 MB of a 37.7 MB image), as the brain reads it
/// (one per test thread: a window is single-threaded).
fn paged() -> &'static Model<'static, Paged> {
    thread_local! {
        static MODEL: &'static Model<'static, Paged> = {
            let path = std::env::var("LYK_SOLVER_BLOB")
                .expect("set LYK_SOLVER_BLOB to lyk's 05-lyk-solver.bin");
            let blob = std::fs::read(path).unwrap();
            let flat: &'static [u8] =
                Box::leak(steno_solver::flatten(&blob).unwrap().into_boxed_slice());
            let window: &'static Window<MemMapper<'static>> =
                Box::leak(Box::new(Window::new(MemMapper::new(flat, 24))));
            Box::leak(Box::new(Model::open_pages(window, true).unwrap()))
        };
    }
    MODEL.with(|m| *m)
}

/// As the brain reads it when the image does not fit: the hot sections mapped whole in 16 MB, the rest through 16
/// pages.
fn pinned() -> &'static Model<'static, Paged> {
    thread_local! {
        static MODEL: &'static Model<'static, Paged> = {
            let path = std::env::var("LYK_SOLVER_BLOB")
                .expect("set LYK_SOLVER_BLOB to lyk's 05-lyk-solver.bin");
            let blob = std::fs::read(path).unwrap();
            let image: &'static steno_solver::Aligned = Box::leak(Box::new(
                steno_solver::Aligned::from_bytes(&steno_solver::flatten(&blob).unwrap()),
            ));
            let flat = image.bytes();
            let window: &'static Window<MemMapper<'static>> =
                Box::leak(Box::new(Window::new(MemMapper::new(flat, 16))));
            let plan = steno_solver::pin_plan(window, 16 << 20);
            assert!(plan.len() >= 3, "{plan:?}");
            let pinned: Vec<(u32, &'static [u8])> = plan
                .iter()
                .map(|&(off, len)| (off, &flat[off as usize..(off + len) as usize]))
                .collect();
            Box::leak(Box::new(Model::open_pages_pinned(window, &pinned, true).unwrap()))
        };
    }
    MODEL.with(|m| *m)
}

fn answer(outline: &str) -> Option<String> {
    let m = model();
    let mut sc = m.scratch();
    let whole = m.answer_with(&mut sc, outline);
    let p = paged();
    let mut sc = p.scratch();
    assert_eq!(p.answer_with(&mut sc, outline), whole, "paged: {outline}");
    let p = pinned();
    let mut sc = p.scratch();
    assert_eq!(p.answer_with(&mut sc, outline), whole, "pinned: {outline}");
    whole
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

/// A run asked again after the deadline cut its reading short goes on inside the stroke it was cut in, not from that
/// stroke's start: asked over and over with a step or none at a time (a stroke takes tens of steps: read from its
/// start each time it would never end), every run comes to the answer of reading it in one go.
#[test]
#[ignore = "needs LYK_SOLVER_BLOB"]
fn a_walk_cut_short_goes_on_where_it_stopped() {
    let m = model();
    for outline in [
        "KOPL/+PU/+TER",
        "TKE/+TER/+PHU/+TPHEUFPL",
        "STOP/+OEFRZ",
        "#KOM/+A/+-N/+-K/+HE",
        "HAP/+PEU/+-PBS",
        "STW-EU",
    ] {
        let full = answer(outline);
        for budget in [0, 1, 2, 3, 7] {
            let mut sc = m.scratch();
            let (mut asked, mut got) = (0, None);
            while asked < 100_000 {
                sc.set_step_budget(Some(budget));
                got = m.answer_with(&mut sc, outline);
                asked += 1;
                if !sc.expired() {
                    break;
                }
            }
            assert!(
                !sc.expired(),
                "{outline}: never read with {budget} steps a call"
            );
            // A run read as sounds takes many calls (one read whole from a known outline takes none of the steps)
            if outline.starts_with("KOPL") || outline.starts_with("TKE") {
                assert!(
                    asked > 3,
                    "{outline}: read in {asked} calls of {budget} steps"
                );
            }
            assert_eq!(got, full, "{outline}, {budget} steps a call");
            // Another run asked in between takes the place of the walk kept: the first is read from its
            // stroke's start again, to the same answer
            let mut sc = m.scratch();
            sc.set_step_budget(Some(budget + 2));
            let _ = m.answer_with(&mut sc, outline);
            sc.set_step_budget(Some(1));
            let _ = m.answer_with(&mut sc, "PWAUL/+-G");
            sc.set_step_budget(None);
            assert_eq!(
                m.answer_with(&mut sc, outline),
                full,
                "{outline} after another run"
            );
        }
    }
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

/// lyk's own `the_vowel_key_reads_as_a_vowel_before_the_stroke` (lyk 8a83394, src/rules/solve/mod.rs), on the real
/// blob: the vowel key `ə` is a vowel sound before the stroke's own.
#[test]
#[ignore = "needs LYK_SOLVER_BLOB"]
fn the_vowel_key_reads_as_a_vowel_before_the_stroke() {
    for (outline, word) in [
        ("əTABG/+-S", "attacks"),
        ("əTABG/+-D", "attacked"),
        ("əHROU/+-D", "allowed"),
        ("'TABG/+-S", "attacks"),
    ] {
        assert_eq!(answer(outline).as_deref(), Some(word), "{outline}");
    }
    assert_ne!(answer("TABG/+-D").as_deref(), Some("attacked"));
    let m = model();
    let groups = m
        .groups_after("əTABG/+-S", "", false)
        .expect("a reading's groups");
    assert_eq!(
        groups[0],
        vec![steno_solver::parse_stroke("-BG").unwrap()],
        "the vowel key is no group of keys"
    );
}

/// The vowel key as lyk parses it, and keymux's bits for it (bit 24) as the solver's `WEAK`, not its spelling mark.
#[test]
fn the_vowel_key_parses_as_lyk_and_comes_from_keymuxs_bit_24() {
    use steno_solver::core::{JOIN, SPELL, WEAK};
    let keys = |text: &str| steno_solver::parse_stroke(text).expect("keys");
    assert_eq!(keys("əTABG"), keys("TABG") | WEAK);
    assert_eq!(keys("'TABG"), keys("əTABG"));
    assert_eq!(keys("+ə#S"), keys("+#əS"));
    assert_eq!(keys("ə"), WEAK);
    assert_eq!(steno_solver::parse_stroke("'"), None);
    assert_eq!(steno_solver::parse_stroke("Sə"), None);
    assert_eq!(steno_solver::parse_stroke("+ə"), None);
    // keymux: S- bit 0, T- 1, A- 7, -B 15, -G 17, # 22, + 23, ə 24
    let host = (1 << 1) | (1 << 7) | (1 << 15) | (1 << 17) | (1 << 24);
    assert_eq!(steno_solver::from_host(host), keys("əTABG"));
    assert_eq!(steno_solver::from_host(host) & SPELL, 0);
    assert_eq!(
        steno_solver::from_host((1 << 23) | (1 << 22) | 1),
        keys("+#S")
    );
    assert_eq!(steno_solver::from_host(1 << 23), JOIN);
}

/// (board) A working memory that remembers readings (`Scratch::remember_readings`) answers every run as a fresh one
/// does, after any text: the readings of a run do not depend on the word before it, and the ones remembered are all
/// that the word before could put first. Asked twice over, in several contexts, the second round from memory.
#[test]
#[ignore = "needs lyk's blob (LYK_SOLVER_BLOB)"]
fn remembered_readings_answer_as_reading_again() {
    let m = model();
    let outlines = [
        "STW-EU",
        "#KOM/+-K",
        "#KOM/+-K/+UL",
        "#KOM/+A/+-N/+-K/+HE",
        "KAT/+HROG",
        "TKOG/+-S",
        "RE/+PHEPL/+PWER",
        "PROB/+-BL",
        "WAUT/+-R",
        "STOP/+OEFRZ",
        "HAP/+PEU/+-PBS",
        "TPHRAOEU/+-S",
        "SKWR*EFRPS",
        "PWAUL",
    ];
    let contexts = ["", "the ", "I ", "of the ", "Mr. ", "very ", "they "];
    let mut memo = m.scratch();
    memo.remember_readings(64);
    for round in 0..2 {
        for outline in outlines {
            for context in contexts {
                let fresh = m.answer_in(&mut m.scratch(), outline, context, false);
                let got = m.answer_in(&mut memo, outline, context, false);
                assert_eq!(got, fresh, "{outline} after {context:?}, round {round}");
            }
        }
    }
    let (hits, misses) = memo.memo_counts();
    assert!(hits > misses, "{hits} hits, {misses} misses");
}
