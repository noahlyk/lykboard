//! Every fault the model can inject, at every transaction of a small programming run: the programmer either finishes
//! with exactly the image in flash, or says why not; it never claims success with wrong data, never writes a word
//! more often than the chip allows, and the pins end parked.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::swd::{Swd, SwdConfig};
use radio_link::swd_nrf::{Nrf, NrfConfig, NrfError};
use radio_sim::nrf_swd::{Fault, SimNrf, test_image};

const BASE: u32 = 0x7000;

/// Erase, write, verify; returns the outcome and the transactions it took.
fn run(sim: &mut SimNrf, img: &[u8], cfg: NrfConfig) -> Result<(), NrfError> {
    let mut swd = Swd::new(sim, SwdConfig::default());
    let mut nrf = Nrf::new(&mut swd, cfg);
    nrf.erase_all()?;
    nrf.write(BASE, img, true)?;
    nrf.verify(BASE, img)
}

fn total_transactions(img: &[u8]) -> u64 {
    let mut sim = SimNrf::new();
    sim.erase_all_ns = 5_000_000;
    run(&mut sim, img, NrfConfig::default()).unwrap();
    sim.txn
}

#[test]
fn a_single_recoverable_fault_anywhere_is_survived() {
    let img = test_image(700, 5);
    let n = total_transactions(&img);
    assert!(n > 300, "{n}");
    let faults = [
        Fault::Wait(1),
        Fault::Wait(30),
        Fault::Fault,
        Fault::NoAck,
        Fault::BadAck(0b011),
        Fault::BadReadParity,
        Fault::FlipReadBit(7),
        Fault::FlipRequestBit(3),
        Fault::FlipRequestBit(5),
    ];
    let mut bad = Vec::new();
    for f in faults {
        for at in 0..n {
            let mut sim = SimNrf::new();
            sim.erase_all_ns = 5_000_000;
            sim.schedule(at, f);
            let r = run(&mut sim, &img, NrfConfig::default());
            let ok = r.is_ok()
                && sim.flash[BASE as usize..BASE as usize + img.len()] == img[..]
                && sim.overwrites == 0
                && sim.contention == 0;
            if !ok {
                bad.push((f, at, r, sim.overwrites));
            }
            assert!(sim.parked, "pins left driven after {f:?} at {at}");
        }
    }
    // A fault that hits the erase handshake or a lone check may fail the whole run; it must then say so. Count them.
    let fatal: Vec<_> = bad.iter().filter(|b| b.2.is_ok()).collect();
    assert!(
        fatal.is_empty(),
        "claimed success with a wrong flash: {fatal:?}"
    );
    // every one of them is recovered inside the run (retries and reconnects), none ends it
    assert!(
        bad.is_empty(),
        "{} of {} single faults ended the run: {:?}",
        bad.len(),
        faults.len() as u64 * n,
        &bad[..bad.len().min(8)]
    );
}

#[test]
fn recoverable_faults_leave_no_overwritten_word() {
    // the retry path reads a block back and writes only what still differs
    let img = test_image(2000, 11);
    let mut sim = SimNrf::new();
    sim.erase_all_ns = 5_000_000;
    // WAIT bursts and a FAULT in the middle of the data
    for (at, f) in [
        (200u64, Fault::Fault),
        (230, Fault::NoAck),
        (260, Fault::Wait(10)),
        (300, Fault::BadReadParity),
    ] {
        sim.schedule(at, f);
    }
    run(&mut sim, &img, NrfConfig::default()).unwrap();
    assert_eq!(&sim.flash[BASE as usize..BASE as usize + 2000], &img[..]);
    assert_eq!(sim.overwrites, 0);
}

#[test]
fn power_loss_mid_word_is_repaired_by_the_next_run() {
    let img = test_image(1000, 21);
    let mut sim = SimNrf::new();
    sim.erase_all_ns = 5_000_000;
    {
        let mut swd = Swd::new(&mut sim, SwdConfig::default());
        let mut nrf = Nrf::new(&mut swd, NrfConfig::default());
        nrf.erase_all().unwrap();
    }
    sim.schedule(0, Fault::TearNextFlashWrite);
    let r = {
        let mut swd = Swd::new(&mut sim, SwdConfig::default());
        let mut nrf = Nrf::new(&mut swd, NrfConfig::default());
        nrf.write(BASE, &img, true)
    };
    assert!(r.is_err(), "the chip lost power: {r:?}");
    assert!(sim.parked);
    assert!(!sim.is_powered());
    // some word is half written
    assert_ne!(&sim.flash[BASE as usize..BASE as usize + 1000], &img[..]);
    sim.power_on();
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    let mut nrf = Nrf::new(&mut swd, NrfConfig::default());
    nrf.probe().unwrap();
    // writing again completes it: the torn word only needs more bits cleared, and no word is written a third time
    nrf.write(BASE, &img, false)
        .unwrap_or_else(|e| panic!("{e}"));
    nrf.verify(BASE, &img).unwrap();
    drop(swd);
    assert_eq!(sim.overwrites, 0);
}

#[test]
fn power_loss_between_commands_is_an_error_not_a_hang() {
    let img = test_image(400, 2);
    for at in [0u64, 5, 40, 100, 200] {
        let mut sim = SimNrf::new();
        sim.erase_all_ns = 5_000_000;
        sim.schedule(at, Fault::PowerLoss);
        let r = run(&mut sim, &img, NrfConfig::default());
        assert!(r.is_err(), "at {at}");
        assert!(sim.parked);
        // bounded: a dead chip is not polled for ever
        assert!(sim.txn < 5000, "{} transactions", sim.txn);
    }
}

#[test]
fn persistent_faults_are_bounded() {
    let img = test_image(256, 1);
    for f in [
        Fault::Fault,
        Fault::NoAck,
        Fault::Wait(u32::MAX),
        Fault::BadReadParity,
    ] {
        let mut sim = SimNrf::new();
        sim.erase_all_ns = 5_000_000;
        // the same fault on 300 transactions in a row from the first
        for i in 0..300 {
            sim.schedule(i, f);
        }
        let r = run(&mut sim, &img, NrfConfig::default());
        assert!(r.is_err(), "{f:?}");
        assert!(sim.txn < 20_000, "{f:?}: {} transactions", sim.txn);
        assert!(sim.parked, "{f:?}");
    }
}

#[test]
fn bad_parity_on_a_read_is_cured_by_resend() {
    let mut sim = SimNrf::new();
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    swd.connect().unwrap();
    drop(swd);
    sim.schedule(0, Fault::BadReadParity);
    let mut swd = Swd::resume(
        &mut sim,
        SwdConfig::default(),
        radio_link::swd::SwdState::lost(),
    );
    // the connect reads DPIDR first: the resend path gives the right value
    assert_eq!(swd.connect().unwrap(), radio_link::swd_nrf::DPIDR);
    assert!(swd.stats.parity >= 1);
}

#[test]
fn a_fault_clears_the_sticky_flag_so_the_next_call_works() {
    let mut sim = SimNrf::new();
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    swd.connect().unwrap();
    drop(swd);
    sim.schedule(0, Fault::Fault);
    let mut swd = Swd::resume(
        &mut sim,
        SwdConfig::default(),
        radio_link::swd::SwdState::default(),
    );
    let _ = swd.connect(); // consumes the fault inside the connect sequence
    // an AP read after a FAULT: sticky is cleared by ABORT and the retry works
    assert!(swd.ap_read(1, 0xFC).is_ok());
}

#[test]
fn line_noise_never_gives_a_wrong_image_silently() {
    let img = test_image(1500, 77);
    let mut good = 0;
    let mut failed = 0;
    for seed in 0..40u64 {
        let mut sim = SimNrf::new();
        sim.erase_all_ns = 5_000_000;
        sim.line_noise(seed, 40_000);
        let r = run(&mut sim, &img, NrfConfig::default());
        match r {
            Ok(()) => {
                // verify read the flash back through the same noisy line, so check the model's own flash too
                assert_eq!(
                    &sim.flash[BASE as usize..BASE as usize + 1500],
                    &img[..],
                    "seed {seed}"
                );
                good += 1;
            }
            Err(e) => {
                let _ = e;
                failed += 1;
            }
        }
        assert!(sim.parked);
        assert_eq!(sim.overwrites, 0, "seed {seed}");
    }
    assert!(good > 10, "good {good}, failed {failed}");
}

#[test]
fn no_wire_error_leaves_the_session_unusable() {
    // after a run of faults the same Swd still works once they stop
    let mut sim = SimNrf::new();
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    swd.connect().unwrap();
    drop(swd);
    for i in 0..5 {
        sim.schedule(i, Fault::NoAck);
    }
    let mut swd = Swd::resume(
        &mut sim,
        SwdConfig::default(),
        radio_link::swd::SwdState::default(),
    );
    let mut errors = 0;
    for _ in 0..10 {
        if swd.connect().is_err() {
            errors += 1;
        }
    }
    assert!(errors <= 2, "{errors}");
    assert!(swd.dp_read(4).is_ok(), "link did not come back");
}
