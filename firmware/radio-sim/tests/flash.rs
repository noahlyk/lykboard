//! The settings record in two flash pages with the power cut at every step of a save. The save and load are the real
//! `radio_link::settings` code (the firmware calls the same functions); the flash under them is a model.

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
        bonds: [
            (i % 4 == 1).then_some(Bond {
                ltk: [i; 16],
                address: [i; 6],
                address_random: true,
                irk: None,
                authenticated: false,
            }),
            (i % 3 == 1).then_some(Bond {
                ltk: [i ^ 0x55; 16],
                address: [i ^ 0x55; 6],
                address_random: false,
                irk: Some([i; 16]),
                authenticated: true,
            }),
            None,
        ],
        active: i % 3,
        tx_power: TxPower::from_u8(i % 5).unwrap(),
    }
}

#[test]
fn a_cut_at_every_step_of_a_save_leaves_the_old_or_the_new_record() {
    let steps = FakeFlash::save_steps();
    for saves_before in [1u8, 2, 3, 6] {
        for cut in 0..=steps {
            for seed in 0..4u64 {
                let mut f = FakeFlash::blank(seed);
                f.reboot();
                for i in 0..saves_before {
                    f.save(&settings(10 + i)).unwrap();
                }
                let old = settings(10 + saves_before - 1);
                assert_eq!(f.load(), old);
                f.budget = Some(cut);
                let r = f.save(&settings(9));
                f.budget = None;
                // the power comes back: the firmware reads the pages again
                let got = f.reboot();
                if r.is_ok() {
                    assert_eq!(got, settings(9));
                } else {
                    assert!(
                        got == old || got == settings(9),
                        "cut at step {cut} of {steps} ({saves_before} saves before): the record reads as {got:?}"
                    );
                    assert_ne!(got, Settings::default());
                }
                // and the next save always works, whatever the pages look like
                f.save(&settings(11)).unwrap();
                assert_eq!(f.reboot(), settings(11));
            }
        }
    }
}

#[test]
fn two_power_cuts_in_two_consecutive_saves_never_lose_the_record() {
    // The old design lost the record when a cut in the second page's write was followed by another in the next save.
    // Every pair of cut points, from several histories.
    let steps = FakeFlash::save_steps();
    for saves_before in [1u8, 2, 3] {
        for cut1 in 0..=steps {
            for cut2 in 0..=steps {
                for seed in 0..3u64 {
                    let mut f = FakeFlash::blank(seed);
                    f.reboot();
                    for i in 0..saves_before {
                        f.save(&settings(10 + i)).unwrap();
                    }
                    let a = settings(10 + saves_before - 1);
                    f.budget = Some(cut1);
                    let _ = f.save(&settings(20));
                    f.budget = None;
                    f.reboot();
                    f.budget = Some(cut2);
                    let _ = f.save(&settings(21));
                    f.budget = None;
                    let got = f.reboot();
                    assert!(
                        got == a || got == settings(20) || got == settings(21),
                        "cuts at {cut1} and {cut2}: the record reads as {got:?}"
                    );
                    assert_ne!(got, Settings::default());
                }
            }
        }
    }
}

#[test]
fn the_very_first_save_cut_anywhere_reads_as_defaults_or_the_record() {
    for cut in 0..=FakeFlash::save_steps() {
        let mut f = FakeFlash::blank(1);
        f.reboot();
        f.budget = Some(cut);
        let _ = f.save(&settings(3));
        f.budget = None;
        let got = f.reboot();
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
        // and a save still works on top of them
        f.reboot();
        f.save(&settings(4)).unwrap();
        assert_eq!(f.reboot(), settings(4));
    }
}

#[test]
fn many_saves_with_random_cuts_never_lose_a_record_that_was_saved() {
    let mut r = Rng::new(77);
    let mut f = FakeFlash::blank(3);
    f.reboot();
    let mut done = settings(1);
    f.save(&done).unwrap();
    let mut cuts = 0;
    for i in 0..20_000u32 {
        let next = settings(2 + (i % 200) as u8);
        f.budget = r.chance(0.6).then(|| r.range(0, FakeFlash::save_steps()));
        let r1 = f.save(&next);
        f.budget = None;
        // a cut is followed by a power-up; without one the firmware keeps running
        if r1.is_err() {
            cuts += 1;
            f.reboot();
        }
        let got = f.load();
        if r1.is_ok() {
            assert_eq!(got, next);
            done = next;
        } else {
            assert!(got == done || got == next, "step {i}: {got:?}");
            done = got;
        }
    }
    println!("{cuts} saves cut in 20000, no record lost");
}

#[test]
fn records_written_before_the_sequence_number_existed_still_load_and_are_replaced() {
    // an old record: the sequence bytes are zeros, CRC over them
    let old = settings(7).serialize();
    let mut f = FakeFlash::blank(1);
    f.pages[0][..old.len()].copy_from_slice(&old);
    assert_eq!(f.reboot(), settings(7));
    f.save(&settings(8)).unwrap();
    assert_eq!(f.reboot(), settings(8));
    // the old copy is still in page 0 until the next save; the new one (sequence 1) wins
    f.save(&settings(9)).unwrap();
    assert_eq!(f.reboot(), settings(9));
}

#[test]
fn sequence_numbers_wrap_without_confusing_which_is_newest() {
    use radio_link::settings::{LEN, Slot};
    let a = settings(30);
    let b = settings(31);
    let mut f = FakeFlash::blank(1);
    // page 0 holds u32::MAX, page 1 the record after it (0)
    f.pages[0][..LEN].copy_from_slice(&a.serialize_seq(u32::MAX));
    f.pages[1][..LEN].copy_from_slice(&b.serialize_seq(0));
    assert_eq!(f.reboot(), b);
    assert_eq!(f.slot, Slot { page: 1, seq: 0 });
}
