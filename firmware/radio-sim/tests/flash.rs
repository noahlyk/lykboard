//! The settings record in two flash pages with the power cut at every step of a save. The store is a model of
//! `radio-fw/nrf/src/store.rs` (same order of erase and write, same load); the record is the real one.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::settings::{Bond, Settings};
use radio_link::uart::{Mode, TxPower};
use radio_sim::fakeflash::FakeFlash;
use radio_sim::rng::Rng;

fn settings(i: u8) -> Settings {
    Settings {
        mode: Mode::from_u8(i % 3).unwrap(),
        battery_leds: i.is_multiple_of(2),
        key: (!i.is_multiple_of(5)).then_some([i; 32]),
        bond: (i % 4 == 1).then_some(Bond {
            ltk: [i; 16],
            address: [i; 6],
            address_random: true,
            irk: None,
            authenticated: false,
        }),
        tx_power: TxPower::from_u8(i % 5).unwrap(),
    }
}

#[test]
fn a_cut_at_every_step_of_a_save_leaves_the_old_or_the_new_record() {
    let steps = FakeFlash::save_steps();
    for old in [0u8, 1, 2, 7] {
        for cut in 0..=steps {
            for seed in 0..4u64 {
                let mut f = FakeFlash::blank(seed);
                f.save(&settings(old)).unwrap();
                let was = f.load();
                assert_eq!(was, settings(old));
                f.budget = Some(cut);
                let r = f.save(&settings(9));
                f.budget = None;
                let got = f.load();
                if r.is_ok() {
                    assert_eq!(got, settings(9));
                } else {
                    assert!(
                        got == settings(old) || got == settings(9),
                        "cut at step {cut} of {steps} (old {old}): the record reads as {got:?}"
                    );
                }
                // and the next save always works, whatever the pages look like
                f.save(&settings(11)).unwrap();
                assert_eq!(f.load(), settings(11));
            }
        }
    }
}

#[test]
fn the_very_first_save_cut_anywhere_reads_as_defaults_or_the_record() {
    for cut in 0..=FakeFlash::save_steps() {
        let mut f = FakeFlash::blank(1);
        f.budget = Some(cut);
        let _ = f.save(&settings(3));
        f.budget = None;
        let got = f.load();
        assert!(
            got == Settings::default() || got == settings(3),
            "cut {cut}: {got:?}"
        );
    }
}

#[test]
fn pages_full_of_garbage_read_as_defaults() {
    let mut r = Rng::new(5);
    for _ in 0..2000 {
        let mut f = FakeFlash::blank(1);
        for p in &mut f.pages {
            r.fill(p);
        }
        assert_eq!(f.load(), Settings::default());
    }
}

#[test]
fn a_thousand_saves_with_random_cuts_lose_a_record_only_after_two_cuts_in_a_row() {
    // A cut during the second page leaves one good copy; nothing re-syncs the other at boot, so a second cut during
    // the next save's first erase leaves none and the radio reads defaults (no key, no bond). Needs two power cuts
    // in two consecutive saves, each inside a window of milliseconds. Pinned here as a known limit; a boot-time
    // re-sync of the two pages would shrink it (see docs/wireless-sim-report.md).
    let mut r = Rng::new(77);
    let mut f = FakeFlash::blank(3);
    let mut done = settings(1);
    f.save(&done).unwrap();
    let mut consecutive_cuts = 0;
    let mut lost = 0;
    for i in 0..3000u32 {
        let next = settings(2 + (i % 200) as u8);
        f.budget = r.chance(0.5).then(|| r.range(0, FakeFlash::save_steps()));
        let r1 = f.save(&next);
        f.budget = None;
        let got = f.load();
        if r1.is_ok() {
            assert_eq!(got, next);
            done = next;
            consecutive_cuts = 0;
            continue;
        }
        consecutive_cuts += 1;
        if got == next {
            done = next;
        } else if got == Settings::default() {
            if done != Settings::default() {
                assert!(
                    consecutive_cuts >= 2,
                    "step {i}: lost the record after a single cut"
                );
                lost += 1;
            }
            done = got;
        } else {
            // the older copy is the one before the last completed save
            assert!(
                got == done || got == settings(0) || consecutive_cuts >= 2,
                "step {i}: {got:?}"
            );
            done = got;
        }
    }
    println!(
        "records lost to two consecutive cuts: {lost} in 3000 saves with a cut in half of them"
    );
}
