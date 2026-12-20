//! The SWD host against the bit-level nRF52840 model: the sequences of the specification, one fault at a time.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::swd::{ACK_OK, Swd, SwdConfig, SwdError, SwdPort, dp, request_byte};
use radio_link::swd_nrf::{DPIDR, Lock, Nrf, NrfConfig, NrfError};
use radio_sim::nrf_swd::{Fault, Recorder, SimNrf, test_image};

fn bits_of(v: u64, n: u32) -> Vec<Option<bool>> {
    (0..n).map(|i| Some(v >> i & 1 == 1)).collect()
}

fn clean(sim: &SimNrf) {
    assert_eq!(sim.contention, 0, "both ends drove SWDIO");
    assert_eq!(sim.violations, 0, "the host broke the protocol order");
}

#[test]
fn connect_puts_the_specified_bits_on_the_wire() {
    let mut rec = Recorder::new(SimNrf::new());
    {
        let mut swd = Swd::new(&mut rec, SwdConfig::default());
        assert_eq!(swd.connect().unwrap(), DPIDR);
    }
    let b = &rec.bits;
    let mut at = 0;
    let mut expect = |want: Vec<Option<bool>>| {
        assert_eq!(&b[at..at + want.len()], &want[..], "at bit {at}");
        at += want.len();
    };
    // line reset: at least 50 ones
    expect(vec![Some(true); 56]);
    // JTAG to SWD: 0xE79E, least significant bit first
    expect(bits_of(0xE79E, 16));
    expect(vec![Some(true); 56]);
    // at least two idle cycles low (four sent)
    expect(vec![Some(false); 4]);
    // DPIDR read: start 1, APnDP 0, RnW 1, A2 0, A3 0, parity 1, stop 0, park 1
    expect(bits_of(0xA5, 8));
    // turnaround: nobody drives. then the ACK is the target's, so the host drives nothing for 1 + 3 cycles, the data
    // (32) and the parity, the turnaround after: 1 + 3 + 33 + 1 = 38 released cycles
    expect(vec![None; 1 + 3 + 33 + 1]);
    // idle
    expect(vec![Some(false); 4]);
    // ABORT write 0x1E: request, TRN, ACK (released), TRN (released), then 32 data bits LSB first and parity
    expect(bits_of(u64::from(request_byte(false, false, dp::ABORT)), 8));
    expect(vec![None; 1 + 3 + 1]);
    expect(bits_of(0x1E, 32));
    expect(vec![Some(false)]); // parity of 0x1E: four ones, even: 0
    clean(&rec.inner);
}

#[test]
fn a_write_is_46_cycles_and_a_read_is_46() {
    let mut sim = SimNrf::new();
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    swd.connect().unwrap();
    let c0 = swd.stats.clocks;
    swd.dp_write(dp::SELECT, 0).unwrap();
    // 8 request + 1 + 3 + 1 + 32 + 1 = 46, plus the idle cycles
    assert_eq!(swd.stats.clocks - c0, 46 + 4);
    let c1 = swd.stats.clocks;
    swd.dp_read(dp::CTRL_STAT).unwrap();
    assert_eq!(swd.stats.clocks - c1, 46 + 4);
    let _ = ACK_OK;
}

#[test]
fn power_up_waits_for_both_acknowledges() {
    let mut sim = SimNrf::new();
    sim.powerup_polls = 7;
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    swd.connect().unwrap();
    let v = swd.dp_read(dp::CTRL_STAT).unwrap();
    assert_eq!(v & 0xF000_0000, 0xF000_0000);
    drop(swd);
    clean(&sim);

    // an ack that never comes: bounded, and an error
    let mut sim = SimNrf::new();
    sim.powerup_polls = 100_000;
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    assert_eq!(swd.connect(), Err(SwdError::PowerUp));
    assert!(
        swd.stats.transactions < 3 * 260,
        "{}",
        swd.stats.transactions
    );
}

#[test]
fn no_chip_means_no_target_and_parked_pins() {
    let mut sim = SimNrf::new();
    sim.power_off();
    {
        let mut swd = Swd::new(&mut sim, SwdConfig::default());
        assert_eq!(swd.connect(), Err(SwdError::NoTarget));
        assert!(
            swd.stats.transactions <= 3 * 3,
            "{}",
            swd.stats.transactions
        );
    }
    assert!(sim.parked, "dropping the host must park the pins");
}

#[test]
fn wait_is_retried_and_bounded() {
    // a burst of WAITs on a transfer is waited out
    let mut sim = SimNrf::new();
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    swd.connect().unwrap();
    drop(swd);
    sim.schedule(0, Fault::Wait(50));
    let mut swd = Swd::resume(
        &mut sim,
        SwdConfig::default(),
        radio_link::swd::SwdState::default(),
    );
    assert_eq!(
        swd.dp_read(dp::CTRL_STAT).unwrap() & 0xA000_0000,
        0xA000_0000
    );
    assert_eq!(swd.stats.waits, 50, "every WAIT is retried, none lost");
    drop(swd);

    // WAIT for ever: gives up after wait_retries, aborts, and says so
    let mut sim = SimNrf::new();
    let cfg = SwdConfig {
        wait_retries: 100,
        ..SwdConfig::default()
    };
    let mut swd = Swd::new(&mut sim, cfg);
    swd.connect().unwrap();
    drop(swd);
    sim.schedule(0, Fault::Wait(u32::MAX));
    let mut swd = Swd::resume(&mut sim, cfg, radio_link::swd::SwdState::default());
    assert_eq!(swd.dp_read(dp::CTRL_STAT), Err(SwdError::WaitTimeout));
    assert!(
        swd.stats.transactions < 600,
        "unbounded: {}",
        swd.stats.transactions
    );
    drop(swd);
}

fn open_probe(sim: &mut SimNrf) -> radio_link::swd_nrf::Info {
    let mut swd = Swd::new(sim, SwdConfig::default());
    Nrf::new(&mut swd, NrfConfig::default()).probe().unwrap()
}

#[test]
fn probe_reads_the_part_and_the_lock_state() {
    let mut sim = SimNrf::new();
    let i = open_probe(&mut sim);
    assert_eq!(i.dpidr, DPIDR);
    assert_eq!(i.ctrl_ap_idr, 0x0288_0000);
    assert_eq!(i.lock, Lock::Open);
    assert_eq!(
        (i.part, i.flash_kb, i.ram_kb),
        (Some(0x52840), Some(1024), Some(256))
    );
    clean(&sim);

    let mut sim = SimNrf::locked();
    let i = open_probe(&mut sim);
    assert_eq!(i.lock, Lock::Locked);
    assert_eq!(i.part, None);
    clean(&sim);
}

#[test]
fn a_locked_chip_is_recovered_by_eraseall_and_not_otherwise() {
    let mut sim = SimNrf::locked();
    sim.poke_flash(0, &[0u8; 64]);
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    let mut nrf = Nrf::new(&mut swd, NrfConfig::default());
    assert_eq!(nrf.probe_open(), Err(NrfError::Locked));
    // programming a locked chip fails at the first access
    assert!(nrf.write(0x7000, &[1, 2, 3, 4], true).is_err());
    let info = nrf.erase_all().unwrap();
    assert_eq!(info.lock, Lock::Open);
    assert_eq!(info.part, Some(0x52840));
    drop(swd);
    assert!(sim.flash.iter().all(|b| *b == 0xFF), "flash not blank");
    assert!(
        sim.time_ms() >= 295.0,
        "erase took {} ms of model time",
        sim.time_ms()
    );
    clean(&sim);
}

#[test]
fn eraseall_without_the_reset_leaves_it_locked() {
    let mut sim = SimNrf::locked();
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    let mut nrf = Nrf::new(&mut swd, NrfConfig::default());
    nrf.erase_all_start().unwrap();
    while nrf.erase_all_busy().unwrap() {
        nrf.swd.port().delay_us(2000);
    }
    // no reset yet: still protected
    assert_eq!(nrf.swd.ap_read(1, 0x0C).unwrap() & 1, 0);
    assert!(nrf.erase_all_finish().is_ok());
}

#[test]
fn eraseall_has_a_time_limit() {
    let mut sim = SimNrf::locked();
    sim.erase_all_ns = 60_000_000_000;
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    let mut nrf = Nrf::new(&mut swd, NrfConfig::default());
    assert_eq!(nrf.erase_all(), Err(NrfError::EraseTimeout));
}

fn programmed(sim: &mut SimNrf, addr: u32, img: &[u8], cfg: NrfConfig) {
    let mut swd = Swd::new(sim, SwdConfig::default());
    let mut nrf = Nrf::new(&mut swd, cfg);
    nrf.erase_all().unwrap();
    nrf.write(addr, img, true).unwrap();
    nrf.verify(addr, img).unwrap();
}

#[test]
fn images_of_odd_sizes_land_exactly_and_verify() {
    for (n, base) in [
        (4usize, 0x7000u32),
        (8, 0x7000),
        (252, 0),
        (256, 0x7000),
        (1020, 0x7000),
        (1024, 0x7000),
        (4100, 0x6FF0),
        (12_345 / 4 * 4, 0x7100),
        (70_000, 0x7000),
    ] {
        let img = test_image(n, n as u32);
        let mut sim = SimNrf::new();
        programmed(&mut sim, base, &img, NrfConfig::default());
        assert_eq!(
            &sim.flash[base as usize..base as usize + n],
            &img[..],
            "len {n} at {base:#x}"
        );
        assert!(sim.flash[..base as usize].iter().all(|b| *b == 0xFF));
        assert!(sim.flash[base as usize + n..].iter().all(|b| *b == 0xFF));
        assert_eq!(sim.overwrites, 0);
        clean(&sim);
    }
}

#[test]
fn the_ready_poll_period_does_not_change_the_result() {
    let img = test_image(5000, 3);
    for every in [1u16, 2, 7, 16, 64] {
        let mut sim = SimNrf::new();
        let cfg = NrfConfig {
            ready_every_words: every,
            ..NrfConfig::default()
        };
        programmed(&mut sim, 0x7000, &img, cfg);
        assert_eq!(&sim.flash[0x7000..0x7000 + 5000], &img[..], "every {every}");
    }
}

#[test]
fn the_one_kilobyte_auto_increment_wrap_is_handled() {
    // words around 0x7000 + 1 KB boundaries, written and read as one run each
    let mut sim = SimNrf::new();
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    let mut nrf = Nrf::new(&mut swd, NrfConfig::default());
    nrf.erase_all().unwrap();
    let words: Vec<u32> = (0..600u32).map(|i| 0xA000_0000 | i).collect();
    nrf.write_words(0x73F0, &words, true).unwrap();
    let mut back = vec![0u32; 600];
    nrf.swd.mem_read(0x73F0, &mut back).unwrap();
    assert_eq!(back, words);
    drop(swd);
    for (i, w) in words.iter().enumerate() {
        assert_eq!(sim.word(0x73F0 + 4 * i as u32), *w, "word {i}");
    }
}

#[test]
fn without_the_tar_rewrite_the_model_does_wrap() {
    // the model's own behaviour, so that the test above means something: DRW writes without rewriting TAR wrap
    let mut sim = SimNrf::new();
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    swd.connect().unwrap();
    swd.ap_write(0, 0, radio_link::swd::ap::CSW_32_INC).unwrap();
    swd.ap_write(0, 4, 0x4001_E504).unwrap();
    swd.ap_write(0, 0x0C, 1).unwrap();
    swd.ap_write(0, 4, 0x73F8).unwrap();
    for i in 0..4u32 {
        swd.ap_write(0, 0x0C, 0xB000_0000 | i).unwrap();
    }
    drop(swd);
    assert_eq!(sim.word(0x73F8), 0xB000_0000);
    assert_eq!(sim.word(0x73FC), 0xB000_0001);
    // the third and fourth wrapped to 0x7000 and 0x7004
    assert_eq!(sim.word(0x7000), 0xB000_0002);
    assert_eq!(sim.word(0x7004), 0xB000_0003);
    assert_eq!(sim.word(0x7400), 0xFFFF_FFFF);
}

#[test]
fn verify_catches_a_flipped_bit_anywhere() {
    let img = test_image(3000, 9);
    for at in [0usize, 1, 255, 256, 1023, 1024, 2999] {
        let mut sim = SimNrf::new();
        programmed(&mut sim, 0x7000, &img, NrfConfig::default());
        let mut bad = sim.flash[0x7000 + at];
        bad ^= 0x10;
        sim.flash[0x7000 + at] = bad;
        let mut swd = Swd::new(&mut sim, SwdConfig::default());
        let r = Nrf::new(&mut swd, NrfConfig::default()).verify(0x7000, &img);
        match r {
            Err(NrfError::Verify { addr, .. }) => assert_eq!(addr, 0x7000 + (at as u32 & !3)),
            other => panic!("flip at {at}: {other:?}"),
        }
    }
}

#[test]
fn a_chip_that_is_not_blank_is_refused_not_overwritten() {
    // programming over old data without an erase would AND the two: the retry path says so
    let mut sim = SimNrf::new();
    sim.poke_flash(0x7000, &[0x0F, 0, 0, 0]);
    sim.erase_all_ns = 1;
    let mut swd = Swd::new(&mut sim, SwdConfig::default());
    let mut nrf = Nrf::new(&mut swd, NrfConfig::default());
    nrf.probe().unwrap();
    // WEN write of 0xF0 over 0x0F: the chip would give 0, never 0xF0; verify says so
    nrf.write(0x7000, &[0xF0, 0, 0, 0], false).unwrap();
    assert!(matches!(
        nrf.verify(0x7000, &[0xF0, 0, 0, 0]),
        Err(NrfError::Verify { .. })
    ));
}
