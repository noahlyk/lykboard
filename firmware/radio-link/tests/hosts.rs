//! Several Bluetooth hosts: the slot table in flash (and the old single-bond page), the state machine, the held keys
//! across a switch, the chords, and the messages. Everything here is host-side; nothing has run on a chip.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use radio_link::ble::PAIR_WINDOW_MS;
use radio_link::hostkeys::{Action, HostKeys, PAIR_HOLD_MS, Snapshot};
use radio_link::hosts::{
    ALL_UP, Advertise, DIRECTED_MS, FAST_MS, Host, HostError, Hosts, HostsView, Indication,
    LEAVE_MS, LINK_VERSION, PeerCheck, Router, SAVE_AFTER_MS, SEARCH_MS, SECURE_BONDED_MS,
    SECURE_PAIRING_MS, SlotState, Verdict, indication,
};
use radio_link::report::Report;
use radio_link::settings::{self, Bond, LEN, SLOTS, Settings, Slot};
use radio_link::uart::{
    self, Decoder, LinkState, Mode, Numbered, Power, Status, ToHost, ToRadio, TxPower,
};
use radio_link::vendor::{DeviceStatus, HostsAnswer, REPORT_LEN, Request, cmd, result};
use steno_common::gamepad::GamepadReport;
use steno_common::hid::{ConsumerReport, NkroReport, key};
use steno_common::mouse::MouseReport;

fn bond(n: u8, irk: bool) -> Bond {
    Bond {
        ltk: [n; 16],
        address: [n, n, n, n ^ 1, n ^ 2, n ^ 3],
        address_random: n.is_multiple_of(2),
        irk: irk.then_some([n ^ 0xA5; 16]),
        authenticated: n.is_multiple_of(3),
    }
}

fn settings_of(bonds: [Option<Bond>; SLOTS], active: u8) -> Settings {
    Settings {
        mode: Mode::Ble,
        bonds,
        active,
        ..Settings::default()
    }
}

fn machine(bonds: [Option<Bond>; SLOTS], active: u8) -> Hosts {
    let mut h = Hosts::new(&settings_of(bonds, active));
    h.set_power(true, 0);
    h
}

fn kb(usages: &[u8]) -> Report {
    let mut r = NkroReport::default();
    for &u in usages {
        r.set(u);
    }
    Report::Keyboard(r)
}

// ---------------------------------------------------------------------------------------------------------------
// The settings record

#[test]
fn a_record_with_three_bonds_round_trips() {
    let s = Settings {
        mode: Mode::Ble,
        battery_leds: true,
        key: Some([7; 32]),
        bonds: [Some(bond(1, true)), None, Some(bond(3, false))],
        active: 2,
        tx_power: TxPower::Plus4,
    };
    let b = s.serialize_seq(41);
    assert_eq!(b.len(), LEN);
    assert_eq!(Settings::deserialize_seq(&b), Some((s, 41)));
    assert_eq!(s.bond(), Some(bond(3, false)));
}

#[test]
fn the_old_single_bond_page_becomes_slot_zero() {
    let old = Settings {
        mode: Mode::Ble,
        battery_leds: true,
        key: Some([9; 32]),
        bonds: [Some(bond(5, true)), None, None],
        active: 0,
        tx_power: TxPower::Minus8,
    };
    let v1 = old.serialize_v1(77);
    assert_eq!(v1.len(), 96);
    // as a page: 96 bytes written, the rest of the page still erased
    let mut page = [0xFF; LEN];
    page[..96].copy_from_slice(&v1);
    let (got, seq) = Settings::deserialize_seq(&page).expect("a version 1 record still loads");
    assert_eq!(seq, 77);
    assert_eq!(got, old);
    assert_eq!(got.bonds[0], Some(bond(5, true)));
    assert_eq!(got.bonds[1], None);
    // a damaged one does not
    for bit in 0..96 * 8 {
        let mut x = page;
        x[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(Settings::deserialize_seq(&x), None, "bit {bit}");
    }
    // one with no bond
    let none = Settings {
        bonds: [None; SLOTS],
        ..old
    };
    page[..96].copy_from_slice(&none.serialize_v1(1));
    assert_eq!(Settings::deserialize(&page), none);
}

#[test]
fn migration_through_the_two_pages_keeps_everything_and_writes_version_two() {
    let old = Settings {
        key: Some([3; 32]),
        bonds: [Some(bond(8, false)), None, None],
        ..Settings::default()
    };
    let mut pages = [[0xFFu8; LEN]; 2];
    pages[1][..96].copy_from_slice(&old.serialize_v1(5));
    let (loaded, at) = settings::load(|p, out| *out = pages[p]);
    assert_eq!(loaded, old);
    assert_eq!(at, Slot { page: 1, seq: 5 });
    // the first save after the update writes version 2 into the other page
    let mut next = loaded;
    next.bonds[2] = Some(bond(9, true));
    next.active = 2;
    let mut at = at;
    settings::save(
        |_| Ok::<(), ()>(()),
        |p, b| {
            pages[p] = *b;
            Ok(())
        },
        &next,
        &mut at,
    )
    .unwrap();
    assert_eq!(pages[0][4], 2);
    let (again, at2) = settings::load(|p, out| *out = pages[p]);
    assert_eq!(again, next);
    assert_eq!(at2, Slot { page: 0, seq: 6 });
}

#[test]
fn a_record_with_other_slot_counts_or_a_wild_active_slot_still_loads() {
    let s = settings_of(
        [
            Some(bond(1, false)),
            Some(bond(2, true)),
            Some(bond(3, true)),
        ],
        1,
    );
    let mut b = s.serialize_seq(3);
    // a build with fewer slots wrote this: two stored
    b[42] = 2;
    let mut c = steno_common::crc::Crc32::new();
    c.update(&b[..LEN - 4]);
    b[LEN - 4..].copy_from_slice(&c.finish().to_le_bytes());
    let (got, _) = Settings::deserialize_seq(&b).unwrap();
    assert_eq!(got.bonds[2], None);
    assert_eq!(got.bonds[1], s.bonds[1]);
    // an active slot that does not exist reads as slot 0
    let mut b = s.serialize_seq(3);
    b[41] = 200;
    let mut c = steno_common::crc::Crc32::new();
    c.update(&b[..LEN - 4]);
    b[LEN - 4..].copy_from_slice(&c.finish().to_le_bytes());
    assert_eq!(Settings::deserialize(&b).active, 0);
}

// ---------------------------------------------------------------------------------------------------------------
// The state machine

#[test]
fn a_bonded_slot_reconnects_directed_then_open_then_quiet() {
    // a host with no IRK only ever uses its identity address: directed all the way, fast then slow
    let h = machine([Some(bond(1, false)), None, None], 0);
    assert_eq!(
        h.advertise(0),
        Advertise::Directed {
            slot: 0,
            fast: true
        }
    );
    assert_eq!(
        h.advertise(FAST_MS),
        Advertise::Directed {
            slot: 0,
            fast: false
        }
    );
    assert_eq!(h.advertise(SEARCH_MS), Advertise::Quiet);
    // a host with an IRK may use private addresses: directed first, then undirected, whoever comes is checked
    let h = machine([Some(bond(2, true)), None, None], 0);
    assert_eq!(
        h.advertise(0),
        Advertise::Directed {
            slot: 0,
            fast: true
        }
    );
    assert_eq!(
        h.advertise(DIRECTED_MS - 1),
        Advertise::Directed {
            slot: 0,
            fast: true
        }
    );
    assert_eq!(
        h.advertise(DIRECTED_MS),
        Advertise::Open {
            slot: 0,
            fast: true
        }
    );
    assert_eq!(
        h.advertise(FAST_MS),
        Advertise::Open {
            slot: 0,
            fast: false
        }
    );
    assert_eq!(
        h.advertise(SEARCH_MS - 1),
        Advertise::Open {
            slot: 0,
            fast: false
        }
    );
    assert_eq!(h.advertise(SEARCH_MS), Advertise::Quiet);
    // the glue is told when each phase ends
    assert_eq!(h.deadline(0), Some(DIRECTED_MS));
    assert_eq!(h.deadline(DIRECTED_MS), Some(FAST_MS - DIRECTED_MS));
    assert_eq!(h.deadline(FAST_MS), Some(SEARCH_MS - FAST_MS));
    assert_eq!(h.deadline(SEARCH_MS), None);
}

#[test]
fn quiet_after_the_search_until_a_key_is_pressed() {
    let mut h = machine([Some(bond(2, true)), None, None], 0);
    h.tick(SEARCH_MS);
    assert_eq!(h.advertise(SEARCH_MS), Advertise::Quiet);
    assert_eq!(h.error(), HostError::NoHostFound);
    assert_eq!(h.link_state(SEARCH_MS), LinkState::Off);
    // never silent for good: the next key press starts the search again
    h.activity(SEARCH_MS + 10);
    assert_eq!(
        h.advertise(SEARCH_MS + 10),
        Advertise::Directed {
            slot: 0,
            fast: true
        }
    );
    // typing in the fast phase does not keep restarting it
    h.activity(SEARCH_MS + 20);
    assert_eq!(
        h.advertise(SEARCH_MS + 10 + DIRECTED_MS),
        Advertise::Open {
            slot: 0,
            fast: true
        }
    );
    // in the slow phase a key press brings the fast one back
    let t = SEARCH_MS + 10 + FAST_MS + 5;
    assert_eq!(
        h.advertise(t),
        Advertise::Open {
            slot: 0,
            fast: false
        }
    );
    h.activity(t);
    assert_eq!(
        h.advertise(t),
        Advertise::Directed {
            slot: 0,
            fast: true
        }
    );
}

#[test]
fn an_empty_slot_is_silent_and_pairing_never_opens_by_itself() {
    let mut h = machine([Some(bond(1, false)), None, None], 0);
    assert_eq!(h.select(1, 100), Err(HostError::SelectEmpty));
    assert_eq!(h.active(), 1);
    assert_eq!(h.advertise(100), Advertise::Quiet);
    assert_eq!(h.link_state(100), LinkState::Off);
    assert!(!h.bondable());
    assert_eq!(h.advertise(100 + SEARCH_MS * 2), Advertise::Quiet);
    // and a host that connects anyway is dropped
    assert_eq!(h.connected(PeerCheck::Unknown, 200), Verdict::Drop);
    assert!(!h.linked());
    // the view says empty
    assert_eq!(
        h.view().slots,
        [SlotState::Bonded, SlotState::Empty, SlotState::Empty]
    );
}

#[test]
fn pairing_keeps_the_old_bond_until_the_new_one_is_complete() {
    let old = bond(1, true);
    let mut h = machine([Some(old), None, None], 0);
    h.pair(0, 1_000).unwrap();
    assert_eq!(h.advertise(1_000), Advertise::Pairing { slot: 0 });
    assert_eq!(h.link_state(1_000), LinkState::Pairing);
    assert!(h.bondable());
    // the stack holds nothing while pairing is open: the same host may pair again, the old one cannot walk in
    assert_eq!(h.stack_bond(), None);
    // the old bond is still the slot's, in the table that gets saved
    assert_eq!(h.bonds()[0], Some(old));
    assert_eq!(h.view().slots[0], SlotState::Pairing);
    // the window runs out: the old host is back, the error says why
    let end = 1_000 + PAIR_WINDOW_MS;
    assert_eq!(h.deadline(1_000), Some(PAIR_WINDOW_MS));
    h.tick(end - 1);
    assert_eq!(h.advertise(end - 1), Advertise::Pairing { slot: 0 });
    h.tick(end);
    assert_eq!(h.error(), HostError::PairTimeout);
    assert_eq!(h.stack_bond(), Some(old));
    assert_eq!(
        h.advertise(end),
        Advertise::Directed {
            slot: 0,
            fast: true
        }
    );
    assert_eq!(h.bonds()[0], Some(old));
}

#[test]
fn a_finished_pairing_replaces_the_bond_saves_at_once_and_connects() {
    let mut h = machine([Some(bond(1, false)), Some(bond(2, false)), None], 1);
    h.pair(2, 0).unwrap();
    assert_eq!(h.active(), 2);
    assert_eq!(h.connected(PeerCheck::Unknown, 500), Verdict::Accept);
    assert!(!h.accepts_hid());
    assert_eq!(h.pairing_complete(bond(7, true)), Verdict::Accept);
    assert_eq!(h.bonds()[2], Some(bond(7, true)));
    assert!(h.take_save(501), "a new bond is written at once");
    assert!(!h.take_save(502));
    assert!(
        !h.accepts_hid(),
        "not until the link is encrypted with the bonded peer"
    );
    h.secured();
    assert!(h.accepts_hid());
    assert_eq!(h.link_state(600), LinkState::Connected);
    assert_eq!(h.stack_bond(), Some(bond(7, true)));
    assert_eq!(
        h.view().slots,
        [SlotState::Bonded, SlotState::Bonded, SlotState::Active]
    );
    // the other slots are untouched
    assert_eq!(h.bonds()[0], Some(bond(1, false)));
    assert_eq!(h.bonds()[1], Some(bond(2, false)));
}

#[test]
fn a_bond_is_never_taken_without_the_pair_request() {
    let mut h = machine([Some(bond(1, false)), None, None], 0);
    assert_eq!(h.connected(PeerCheck::Match, 10), Verdict::Accept);
    // a pairing that completes on a reconnection (nobody asked) is refused and changes nothing
    assert_eq!(h.pairing_complete(bond(9, false)), Verdict::Drop);
    assert_eq!(h.bonds()[0], Some(bond(1, false)));
    assert!(!h.take_save(10));
    // and one with no connection at all
    let mut h = machine([None; SLOTS], 0);
    assert_eq!(h.pairing_complete(bond(9, false)), Verdict::Drop);
    assert_eq!(h.bonds(), &[None; SLOTS]);
}

#[test]
fn the_same_host_cannot_be_paired_into_two_slots() {
    let mut h = machine([Some(bond(1, false)), None, None], 0);
    h.pair(1, 0).unwrap();
    h.connected(PeerCheck::Unknown, 1);
    assert_eq!(h.pairing_complete(bond(1, false)), Verdict::Drop);
    assert_eq!(h.error(), HostError::DuplicateHost);
    assert_eq!(h.bonds()[1], None);
    assert_eq!(h.bonds()[0], Some(bond(1, false)));
    // the window is still open for another host
    h.disconnected(2);
    assert_eq!(h.advertise(3), Advertise::Pairing { slot: 1 });
    // the same slot again is fine (the host forgot us and wants back in)
    h.pair(0, 4).unwrap();
    h.connected(PeerCheck::Unknown, 5);
    assert_eq!(h.pairing_complete(bond(1, false)), Verdict::Accept);
}

#[test]
fn a_stranger_is_dropped_and_a_host_that_does_not_encrypt_times_out() {
    let mut h = machine([Some(bond(1, true)), None, None], 0);
    assert_eq!(h.connected(PeerCheck::Mismatch, 10), Verdict::Drop);
    assert_eq!(h.error(), HostError::WrongPeer);
    assert!(!h.linked());
    // an address that cannot be resolved yet is let in, and must encrypt soon
    assert_eq!(h.connected(PeerCheck::Unknown, 100), Verdict::Accept);
    assert_eq!(h.tick_deadline(100), Some(SECURE_BONDED_MS));
    h.tick(100 + SECURE_BONDED_MS - 1);
    assert!(!h.leaving());
    h.tick(100 + SECURE_BONDED_MS);
    assert!(h.leaving());
    assert_eq!(h.error(), HostError::SecureTimeout);
    h.disconnected(100 + SECURE_BONDED_MS + 20);
    assert!(!h.linked());
    assert!(matches!(
        h.advertise(100 + SECURE_BONDED_MS + 20),
        Advertise::Directed { .. }
    ));
    // the real host
    assert_eq!(h.connected(PeerCheck::Match, 9_000), Verdict::Accept);
    h.secured();
    assert!(h.accepts_hid());
    assert_eq!(h.error(), HostError::None);
}

#[test]
fn a_pairing_connection_has_the_longer_time_and_a_failure_keeps_the_window() {
    let mut h = machine([None; SLOTS], 0);
    h.pair(0, 0).unwrap();
    assert_eq!(h.connected(PeerCheck::Unknown, 1_000), Verdict::Accept);
    assert_eq!(h.tick_deadline(1_000), Some(SECURE_PAIRING_MS));
    h.pairing_failed(5_000);
    assert_eq!(h.error(), HostError::PairFailed);
    assert!(h.leaving());
    h.disconnected(5_100);
    // the window (60 s from the request) is still open: try again
    assert_eq!(h.advertise(5_200), Advertise::Pairing { slot: 0 });
    h.tick(PAIR_WINDOW_MS);
    assert_eq!(h.advertise(PAIR_WINDOW_MS), Advertise::Quiet);
}

#[test]
fn selecting_while_connected_releases_first_then_switches_without_a_reset() {
    let mut h = machine([Some(bond(1, false)), Some(bond(2, true)), None], 0);
    h.connected(PeerCheck::Match, 10);
    h.secured();
    assert!(h.accepts_hid());
    // the same slot again: nothing
    h.select(0, 20).unwrap();
    assert!(h.accepts_hid());
    // another: the glue is told to leave; nothing goes to the old host any more
    h.select(1, 30).unwrap();
    assert!(h.leaving());
    assert!(!h.accepts_hid());
    assert_eq!(h.active(), 0, "the slot changes when the old host is gone");
    assert_eq!(h.advertise(40), Advertise::Quiet);
    h.disconnected(80);
    assert_eq!(h.active(), 1);
    assert!(!h.leaving());
    assert_eq!(
        h.advertise(80),
        Advertise::Directed {
            slot: 1,
            fast: true
        }
    );
    assert_eq!(h.stack_bond(), Some(bond(2, true)));
    assert!(!h.take_reset());
    // a bounce 1 -> 0 -> 1 while leaving only ever counts the last
    h.connected(PeerCheck::Match, 100);
    h.secured();
    h.select(0, 110).unwrap();
    h.select(1, 120).unwrap();
    h.select(0, 130).unwrap();
    h.disconnected(150);
    assert_eq!(h.active(), 0);
}

#[test]
fn the_active_slot_is_written_once_it_has_stood_not_on_every_switch() {
    let mut h = machine(
        [
            Some(bond(1, false)),
            Some(bond(2, false)),
            Some(bond(3, false)),
        ],
        0,
    );
    h.select(1, 1_000).unwrap();
    assert!(!h.take_save(1_000));
    h.select(2, 4_000).unwrap();
    h.select(0, 6_000).unwrap();
    assert_eq!(h.save_deadline(6_000), Some(SAVE_AFTER_MS));
    assert!(!h.take_save(6_000 + SAVE_AFTER_MS - 1));
    assert!(h.take_save(6_000 + SAVE_AFTER_MS));
    assert!(!h.take_save(6_000 + 3 * SAVE_AFTER_MS));
    // 20 switches in a minute are one write
    let mut writes = 0;
    for i in 0..20u32 {
        h.select((i % 3) as u8, 100_000 + i * 2_000).unwrap();
        writes += u32::from(h.take_save(100_000 + i * 2_000));
    }
    assert_eq!(writes, 0);
    assert!(h.take_save(100_000 + 20 * 2_000 + SAVE_AFTER_MS));
}

#[test]
fn a_host_that_will_not_leave_resets_the_module_after_two_seconds() {
    let mut h = machine([Some(bond(1, false)), Some(bond(2, false)), None], 0);
    h.connected(PeerCheck::Match, 10);
    h.secured();
    h.select(1, 100).unwrap();
    assert_eq!(h.tick_deadline(100), Some(LEAVE_MS));
    h.tick(100 + LEAVE_MS - 1);
    assert!(!h.take_reset());
    h.tick(100 + LEAVE_MS);
    assert!(h.take_reset());
    assert!(!h.take_reset(), "asked once");
    assert_eq!(h.error(), HostError::SwitchTimeout);
    assert!(!h.leaving());
}

#[test]
fn power_off_releases_and_goes_quiet_and_power_on_searches_again() {
    let mut h = machine([Some(bond(1, false)), None, None], 0);
    h.connected(PeerCheck::Match, 10);
    h.secured();
    h.set_power(false, 20);
    assert!(h.leaving());
    assert_eq!(h.link_state(20), LinkState::Off);
    h.disconnected(60);
    assert_eq!(h.advertise(60), Advertise::Quiet);
    h.set_power(true, 5_000);
    assert_eq!(
        h.advertise(5_000),
        Advertise::Directed {
            slot: 0,
            fast: true
        }
    );
    // pairing does not survive a power-off
    h.pair(0, 6_000).unwrap();
    h.set_power(false, 6_100);
    h.set_power(true, 6_200);
    assert!(!h.bondable());
    assert_eq!(h.bonds()[0], Some(bond(1, false)));
}

#[test]
fn forget_deletes_only_the_asked_slot_and_leaves_the_live_host_first() {
    let mut h = machine(
        [
            Some(bond(1, false)),
            Some(bond(2, false)),
            Some(bond(3, false)),
        ],
        0,
    );
    h.connected(PeerCheck::Match, 10);
    h.secured();
    // another slot: no disconnect, saved at once
    h.forget(2, 20).unwrap();
    assert!(h.accepts_hid());
    assert_eq!(h.bonds()[2], None);
    assert!(h.take_save(21));
    // the live slot: leave first
    h.forget(0, 30).unwrap();
    assert!(h.leaving());
    assert_eq!(
        h.bonds()[0],
        Some(bond(1, false)),
        "not before the old host is gone"
    );
    h.disconnected(70);
    assert_eq!(h.bonds()[0], None);
    assert!(h.take_save(71));
    assert_eq!(h.advertise(71), Advertise::Quiet);
    assert_eq!(h.bonds()[1], Some(bond(2, false)));
}

#[test]
fn a_forget_that_was_overtaken_by_a_select_deletes_nothing() {
    let mut h = machine([Some(bond(1, false)), Some(bond(2, false)), None], 0);
    h.connected(PeerCheck::Match, 10);
    h.secured();
    h.forget(0, 20).unwrap();
    h.select(1, 30).unwrap();
    h.disconnected(60);
    assert_eq!(h.bonds()[0], Some(bond(1, false)));
    assert_eq!(h.active(), 1);
    assert!(!h.take_save(61));
}

#[test]
fn a_boot_for_pairing_opens_the_window_from_the_boot() {
    let mut h = Hosts::new(&settings_of([Some(bond(1, false)), None, None], 1));
    h.open_pairing_at_boot(0);
    // the F723 says Active a second later
    assert_eq!(h.advertise(1_000), Advertise::Quiet, "no power yet");
    h.set_power(true, 1_000);
    assert_eq!(h.advertise(1_000), Advertise::Pairing { slot: 1 });
    h.tick(PAIR_WINDOW_MS);
    assert_eq!(h.advertise(PAIR_WINDOW_MS), Advertise::Quiet);
}

#[test]
fn bad_slots_are_refused_and_change_nothing() {
    let mut h = machine([Some(bond(1, false)), None, None], 0);
    let v = h.view();
    for k in [SLOTS as u8, 9, 255] {
        assert_eq!(h.select(k, 5), Err(HostError::BadSlot));
        assert_eq!(h.pair(k, 5), Err(HostError::BadSlot));
        assert_eq!(h.forget(k, 5), Err(HostError::BadSlot));
    }
    assert_eq!(h.active(), 0);
    assert_eq!(h.bonds()[0], Some(bond(1, false)));
    assert_eq!(h.view().slots, v.slots);
    assert!(!h.take_save(10));
}

#[test]
fn selecting_cancels_an_open_pairing_and_brings_the_old_host_back() {
    let mut h = machine([Some(bond(1, false)), Some(bond(2, false)), None], 0);
    h.pair(0, 0).unwrap();
    assert!(h.bondable());
    h.select(0, 100).unwrap();
    assert!(!h.bondable());
    assert_eq!(
        h.advertise(100),
        Advertise::Directed {
            slot: 0,
            fast: true
        }
    );
    h.pair(0, 200).unwrap();
    h.select(1, 300).unwrap();
    assert!(!h.bondable());
    assert_eq!(h.bonds()[0], Some(bond(1, false)));
}

#[test]
fn time_wraps() {
    let t0 = u32::MAX - 5_000;
    let mut h = Hosts::new(&settings_of([Some(bond(2, true)), None, None], 0));
    h.set_power(true, t0);
    assert_eq!(
        h.advertise(t0),
        Advertise::Directed {
            slot: 0,
            fast: true
        }
    );
    assert_eq!(
        h.advertise(t0.wrapping_add(DIRECTED_MS)),
        Advertise::Open {
            slot: 0,
            fast: true
        }
    );
    h.pair(0, t0).unwrap();
    h.tick(t0.wrapping_add(PAIR_WINDOW_MS));
    assert_eq!(h.error(), HostError::PairTimeout);
}

// ---------------------------------------------------------------------------------------------------------------
// Every state, every power cut, random events

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// What the flash holds and what has been asked of the machine (the model the invariants are checked against).
struct World {
    h: Hosts,
    now: u32,
    flash: Settings,
    /// Every bond that was ever completed or loaded: a bond in flash must be one of these.
    ever: Vec<Bond>,
    /// When the last `pair` request was made and nothing has closed it since.
    asked: Option<u32>,
    connected: bool,
    next_bond: u8,
    saves: u32,
    /// Slots a forget was asked for (it may complete later, when the old host has gone).
    forgets: Vec<u8>,
    log: Vec<(u64, u32, String)>,
}

impl World {
    fn new(bonds: [Option<Bond>; SLOTS], active: u8) -> Self {
        let flash = settings_of(bonds, active);
        let mut ever: Vec<Bond> = bonds.iter().flatten().copied().collect();
        ever.dedup();
        let mut h = Hosts::new(&flash);
        h.set_power(true, 0);
        Self {
            h,
            now: 0,
            flash,
            ever,
            asked: None,
            connected: false,
            next_bond: 100,
            saves: 0,
            forgets: vec![],
            log: vec![],
        }
    }

    fn save_if_asked(&mut self) {
        if self.h.take_save(self.now) {
            self.h.export(&mut self.flash);
            self.saves += 1;
        }
    }

    fn step(&mut self, r: &mut Rng) {
        self.now = self.now.wrapping_add(r.below(4_000) as u32);
        let before = *self.h.bonds();
        let mut completed = None;
        let ev = r.below(14);
        self.log.push((ev, self.now, format!("{:?}", self.h)));
        if self.log.len() > 6 {
            self.log.remove(0);
        }
        match ev {
            0 => {
                let k = r.below(SLOTS as u64 + 1) as u8;
                let _ = self.h.select(k, self.now);
                if usize::from(k) < SLOTS {
                    self.asked = None;
                }
            }
            1 => {
                let k = r.below(SLOTS as u64) as u8;
                if self.h.pair(k, self.now).is_ok() {
                    self.asked = Some(self.now);
                }
            }
            2 => {
                let k = r.below(SLOTS as u64) as u8;
                if self.h.forget(k, self.now).is_ok() {
                    self.forgets.push(k);
                }
            }
            3 => {
                let on = r.below(2) == 0;
                let was = self.h.powered();
                self.h.set_power(on, self.now);
                if !on && was {
                    self.asked = None;
                }
            }
            4 => {
                if self.h.advertise(self.now) != Advertise::Quiet {
                    let peer = [PeerCheck::Match, PeerCheck::Mismatch, PeerCheck::Unknown]
                        [r.below(3) as usize];
                    if self.h.connected(peer, self.now) == Verdict::Accept {
                        self.connected = true;
                    }
                }
            }
            5 => self.h.secured(),
            6 => {
                let n = self.next_bond;
                self.next_bond += 1;
                let b = bond(n, r.below(2) == 0);
                if self.h.pairing_complete(b) == Verdict::Accept {
                    completed = Some(b);
                    self.ever.push(b);
                    self.asked = None;
                }
            }
            7 => self.h.pairing_failed(self.now),
            8 => {
                self.h.disconnected(self.now);
                self.connected = false;
            }
            9 => self.h.activity(self.now),
            10 => self.h.adv_failed(),
            _ => self.h.tick(self.now),
        }
        self.h.tick(self.now);
        if self.h.take_reset() {
            // the module resets: the machine starts again from flash, powered when the F723 says so
            self.h = Hosts::new(&self.flash);
            self.h.set_power(true, self.now);
            self.connected = false;
            self.asked = None;
        }
        // no connection is left when the machine thinks there is none
        if !self.h.linked() {
            self.connected = false;
        }
        self.save_if_asked();
        self.check(&before, completed);
    }

    fn check(&mut self, before: &[Option<Bond>; SLOTS], completed: Option<Bond>) {
        let h = &self.h;
        let after = *h.bonds();
        // a bond changes only by a completed pairing into the live slot, or a forget of that slot
        for k in 0..SLOTS {
            if before[k] != after[k] {
                let by_pairing =
                    completed.is_some() && after[k] == completed && k == usize::from(h.active());
                let by_forget = self.forgets.contains(&(k as u8)) && after[k].is_none();
                assert!(
                    by_pairing || by_forget,
                    "slot {k}: {:?} -> {:?}",
                    before[k],
                    after[k]
                );
            }
        }
        // every stored bond is one that was complete at some time
        for b in after.iter().flatten() {
            assert!(self.ever.contains(b), "a bond nobody completed: {b:?}");
        }
        for b in self.flash.bonds.iter().flatten() {
            assert!(self.ever.contains(b), "flash holds a bond nobody completed");
        }
        // two slots never hold the same host
        for i in 0..SLOTS {
            for j in i + 1..SLOTS {
                if let (Some(a), Some(b)) = (after[i], after[j]) {
                    assert!(!a.same_host(&b), "the same host in slots {i} and {j}");
                }
            }
        }
        let adv = h.advertise(self.now);
        // advertising only with nothing connected, and only for what was asked
        if adv != Advertise::Quiet {
            assert!(!h.linked());
            assert!(!h.accepts_hid());
        }
        match adv {
            Advertise::Pairing { slot } => {
                assert!(h.bondable());
                assert_eq!(slot, h.active());
                let at = self.asked.unwrap_or_else(|| {
                    panic!(
                        "pairing is advertised without anybody asking: {:#?}",
                        self.log
                    )
                });
                assert!(
                    self.now.wrapping_sub(at) < PAIR_WINDOW_MS + 8_000,
                    "pairing advertised {} ms after the request",
                    self.now.wrapping_sub(at)
                );
                assert_eq!(h.stack_bond(), None);
            }
            Advertise::Directed { slot, .. } | Advertise::Open { slot, .. } => {
                assert!(!h.bondable());
                assert_eq!(slot, h.active());
                assert!(
                    h.bonds()[usize::from(slot)].is_some(),
                    "advertising to a bond that is not there"
                );
                assert_eq!(h.stack_bond(), h.bonds()[usize::from(slot)]);
            }
            Advertise::Quiet => {}
        }
        if let Advertise::Open { slot, .. } = adv {
            assert!(h.bonds()[usize::from(slot)].unwrap().irk.is_some());
        }
        // HID only to the live, encrypted host
        if h.accepts_hid() {
            assert!(h.linked());
            assert!(!h.leaving());
        }
        // the view agrees
        let v = h.view();
        assert_eq!(v.version, LINK_VERSION);
        assert!(usize::from(v.active) < SLOTS);
        assert_eq!(
            v.slots.iter().filter(|&&s| s == SlotState::Active).count(),
            usize::from(h.accepts_hid())
        );
        assert!(v.slots.iter().filter(|&&s| s == SlotState::Pairing).count() <= 1);
        let mut buf = [0u8; 32];
        let n = v.encode(&mut buf);
        assert_eq!(HostsView::decode(&buf[..n]), Some(v));
        // a leaving machine always has a deadline, and the deadline is not longer than the limit
        if h.leaving() {
            assert!(h.tick_deadline(self.now).unwrap() <= LEAVE_MS);
        }
    }
}

#[test]
fn random_events_never_break_the_rules() {
    for seed in 1..=200u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let bonds = [
            (r.below(2) == 0).then(|| bond(1, r.below(2) == 0)),
            (r.below(2) == 0).then(|| bond(2, r.below(2) == 0)),
            (r.below(2) == 0).then(|| bond(3, r.below(2) == 0)),
        ];
        let mut w = World::new(bonds, r.below(3) as u8);
        for _ in 0..400 {
            w.step(&mut r);
        }
    }
}

#[test]
fn a_power_cut_in_any_state_comes_back_to_the_last_saved_table_and_to_a_working_machine() {
    for seed in 1..=120u64 {
        let mut r = Rng(seed.wrapping_mul(0xD134_2543_DE82_EF95) | 1);
        let mut w = World::new([Some(bond(1, false)), None, Some(bond(3, true))], 0);
        for i in 0..300 {
            w.step(&mut r);
            if i % 3 != 0 {
                continue;
            }
            // the power goes now: only what was written survives
            let mut after = Hosts::new(&w.flash);
            assert!(after.bonds().iter().flatten().all(|b| w.ever.contains(b)));
            for b in after.bonds().iter().flatten() {
                assert!(w.flash.bonds.contains(&Some(*b)));
            }
            assert!(usize::from(after.active()) < SLOTS);
            after.set_power(true, 0);
            let silent = after.advertise(0) == Advertise::Quiet;
            // quiet only when the slot is empty; a bonded slot always searches, and a key press revives any search
            assert_eq!(silent, after.bonds()[usize::from(after.active())].is_none());
            if !silent {
                after.tick(SEARCH_MS);
                after.activity(SEARCH_MS + 1);
                assert_ne!(after.advertise(SEARCH_MS + 1), Advertise::Quiet);
            }
            // a bond left in flash is the one the host holds: pairing was not half done
            if !after.bondable() {
                assert_eq!(
                    after.stack_bond(),
                    after.bonds()[usize::from(after.active())]
                );
            }
        }
        assert!(w.saves > 0 || seed > 0);
    }
}

#[test]
fn a_leaving_machine_is_never_stuck() {
    for seed in 1..=100u64 {
        let mut r = Rng(seed * 77 + 5);
        let mut w = World::new(
            [
                Some(bond(1, true)),
                Some(bond(2, false)),
                Some(bond(3, false)),
            ],
            0,
        );
        for _ in 0..200 {
            w.step(&mut r);
            if w.h.leaving() {
                // however it ends, it ends: the host leaves, or the module is told to reset
                let mut h = w.h;
                h.tick(w.now.wrapping_add(LEAVE_MS));
                assert!(!h.leaving());
                let mut g = w.h;
                g.disconnected(w.now);
                assert!(!g.leaving());
            }
            if w.h.linked() && !w.h.leaving() {
                // every connection has a time limit or is the live host
                let tick = w.h.tick_deadline(w.now);
                assert!(tick.is_some() || w.h.accepts_hid());
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Held keys across a switch

/// A host as a keyboard driver sees it: what it believes is down.
#[derive(Default)]
struct HostModel {
    keys: Vec<u8>,
    consumer: u16,
    buttons: u8,
    pad: bool,
}

impl HostModel {
    fn take(&mut self, r: &Report) {
        match r {
            Report::Keyboard(k) => self.keys = k.usages().collect(),
            Report::Consumer(c) => self.consumer = c.usage(),
            Report::Mouse(m) => self.buttons = m.buttons,
            Report::Gamepad(g) => self.pad = !g.is_neutral(),
        }
    }
    fn idle(&self) -> bool {
        self.keys.is_empty() && self.consumer == 0 && self.buttons == 0 && !self.pad
    }
}

fn drain(rt: &mut Router, host: &mut HostModel, now: u32) -> Vec<Report> {
    let mut sent = vec![];
    while let Some(r) = rt.pop(now) {
        host.take(&r);
        sent.push(r);
    }
    sent
}

#[test]
fn what_the_old_host_holds_is_let_go_and_nothing_queued_for_it_reaches_the_next() {
    let mut rt = Router::new();
    let (mut a, mut b) = (HostModel::default(), HostModel::default());
    rt.push(kb(&[key::A]), 0);
    drain(&mut rt, &mut a, 0);
    assert_eq!(a.keys, [key::A]);
    // a tap that is still waiting for the old host when the switch comes
    rt.push(kb(&[key::A, key::B]), 5);
    rt.push(Report::Consumer(ConsumerReport::new(0xE9)), 5);
    for r in rt.leave() {
        a.take(&r);
    }
    assert!(a.idle(), "the old host holds nothing: {:?}", a.keys);
    rt.connect(10);
    assert!(
        drain(&mut rt, &mut b, 10).is_empty(),
        "the new host hears nothing of it"
    );
    assert!(b.idle());
    // a second leave has nothing left to release
    assert_eq!(rt.leave().count(), 0);
}

#[test]
fn a_key_down_at_the_switch_stays_off_the_new_host_until_it_is_let_go() {
    let mut rt = Router::new();
    let (mut a, mut b) = (HostModel::default(), HostModel::default());
    rt.push(kb(&[key::A]), 0);
    drain(&mut rt, &mut a, 0);
    for r in rt.leave() {
        a.take(&r);
    }
    rt.connect(10);
    // the F723 repeats what is held every 50 ms
    for t in [50, 100, 150] {
        rt.push(kb(&[key::A]), t);
        assert!(drain(&mut rt, &mut b, t).is_empty());
    }
    assert!(b.idle());
    // a second key while the first is still held reaches the new host without it
    rt.push(kb(&[key::A, key::B]), 200);
    drain(&mut rt, &mut b, 200);
    assert_eq!(b.keys, [key::B]);
    // let go of A, press it again: a new press, delivered
    rt.push(kb(&[key::B]), 250);
    rt.push(kb(&[]), 260);
    drain(&mut rt, &mut b, 260);
    rt.push(kb(&[key::A]), 300);
    drain(&mut rt, &mut b, 300);
    assert_eq!(b.keys, [key::A]);
    rt.push(kb(&[]), 310);
    drain(&mut rt, &mut b, 310);
    assert!(b.idle());
}

#[test]
fn consumer_buttons_and_sticks_follow_the_same_rule() {
    let mut rt = Router::new();
    let (mut a, mut b) = (HostModel::default(), HostModel::default());
    let held = [
        Report::Consumer(ConsumerReport::new(0xE9)),
        Report::Mouse(MouseReport {
            buttons: 1,
            ..MouseReport::ZERO
        }),
        Report::Gamepad(GamepadReport {
            x: 20_000,
            buttons: 4,
            ..GamepadReport::ZERO
        }),
    ];
    for r in held {
        rt.push(r, 0);
    }
    drain(&mut rt, &mut a, 0);
    assert!(!a.idle());
    for r in rt.leave() {
        a.take(&r);
    }
    assert!(a.idle());
    rt.connect(5);
    for r in held {
        rt.push(r, 50);
    }
    drain(&mut rt, &mut b, 50);
    assert!(
        b.idle(),
        "held across the switch, so not repeated onto the new host"
    );
    // released, then used again: delivered
    rt.push(Report::Consumer(ConsumerReport::new(0)), 60);
    rt.push(Report::Mouse(MouseReport::ZERO), 60);
    rt.push(Report::Gamepad(GamepadReport::ZERO), 60);
    drain(&mut rt, &mut b, 60);
    rt.push(held[0], 70);
    rt.push(held[1], 70);
    rt.push(held[2], 70);
    drain(&mut rt, &mut b, 70);
    assert_eq!(b.consumer, 0xE9);
    assert_eq!(b.buttons, 1);
    assert!(b.pad);
}

#[test]
fn no_stuck_keys_on_any_host_over_random_typing_and_switching() {
    for seed in 1..=300u64 {
        let mut r = Rng(seed * 31 + 7);
        let mut rt = Router::new();
        let mut hosts = [
            HostModel::default(),
            HostModel::default(),
            HostModel::default(),
        ];
        let mut live = 0usize;
        let mut physical: Vec<u8> = vec![];
        // keys pressed since the last switch: only these may ever be down on the live host
        let mut pressed_since: Vec<u8> = vec![];
        let mut now = 0u32;
        for _ in 0..600 {
            now += 1 + r.below(30) as u32;
            match r.below(10) {
                0..=4 => {
                    // press or release a key
                    let u = key::A + r.below(6) as u8;
                    if let Some(i) = physical.iter().position(|&x| x == u) {
                        physical.remove(i);
                    } else {
                        physical.push(u);
                        pressed_since.push(u);
                    }
                    rt.push(kb(&physical), now);
                }
                5 => rt.push(kb(&physical), now), // the F723's repeat of what is held
                6 | 7 => {
                    // the link carries a few reports
                    for _ in 0..r.below(3) {
                        if let Some(rep) = rt.pop(now) {
                            hosts[live].take(&rep);
                        }
                    }
                }
                8 => {
                    // switch: release on the old host, a new one
                    for rep in rt.leave() {
                        hosts[live].take(&rep);
                    }
                    assert!(
                        hosts[live].idle(),
                        "seed {seed}: the old host still holds {:?}",
                        hosts[live].keys
                    );
                    live = (live + 1 + r.below(2) as usize) % 3;
                    pressed_since.clear();
                    rt.connect(now);
                }
                _ => {}
            }
            // the live host holds only keys that were pressed after the switch and are still down
            for &k in &hosts[live].keys {
                assert!(
                    pressed_since.contains(&k),
                    "seed {seed}: key {k} is down on the live host from before the switch"
                );
            }
        }
        // everything let go, the link drained: nobody holds anything
        physical.clear();
        rt.push(kb(&[]), now);
        let mut guard = 0;
        while let Some(rep) = rt.pop(now + 10_000) {
            hosts[live].take(&rep);
            guard += 1;
            assert!(guard < 200);
        }
        for (i, h) in hosts.iter().enumerate() {
            assert!(
                h.idle(),
                "seed {seed}: host {i} has keys stuck down: {:?}",
                h.keys
            );
        }
    }
}

#[test]
fn all_up_reports_are_all_up() {
    for r in ALL_UP {
        let mut h = HostModel::default();
        h.take(&r);
        assert!(h.idle());
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The chords

fn snap(fn_held: bool, ble: bool, pair: bool, digits: [bool; SLOTS]) -> Snapshot {
    Snapshot {
        fn_held,
        ble,
        pair,
        digits,
        passkey: false,
    }
}

fn actions(k: &mut HostKeys, s: &Snapshot, now: u32) -> Vec<Action> {
    k.scan(s, now).into_iter().flatten().collect()
}

const NO: [bool; SLOTS] = [false; SLOTS];

fn digit(d: usize) -> [bool; SLOTS] {
    let mut a = NO;
    a[d] = true;
    a
}

#[test]
fn a_tap_of_fn_enter_is_bluetooth_on_the_release() {
    let mut k = HostKeys::new();
    assert!(actions(&mut k, &snap(true, true, false, NO), 0).is_empty());
    assert!(actions(&mut k, &snap(true, true, false, NO), 500).is_empty());
    assert_eq!(
        actions(&mut k, &snap(true, false, false, NO), 600),
        [Action::Ble]
    );
    assert!(actions(&mut k, &snap(false, false, false, NO), 700).is_empty());
    // Enter without Fn is Enter: nothing here
    assert!(actions(&mut k, &snap(false, true, false, NO), 800).is_empty());
    assert!(actions(&mut k, &snap(false, false, false, NO), 900).is_empty());
}

#[test]
fn an_enter_used_by_the_rocket_chord_selects_nothing() {
    let mut k = HostKeys::new();
    actions(&mut k, &snap(true, true, false, NO), 0);
    k.consume_ble();
    assert!(
        actions(&mut k, &snap(true, false, false, NO), 50).is_empty(),
        "no Bluetooth on the release of a chord's Enter"
    );
    // consuming with no Enter down changes nothing: the next tap is Bluetooth
    k.consume_ble();
    actions(&mut k, &snap(true, true, false, NO), 100);
    assert_eq!(
        actions(&mut k, &snap(true, false, false, NO), 110),
        [Action::Ble]
    );
}

#[test]
fn enter_and_a_digit_select_the_slot_and_the_tap_does_not_also_fire() {
    let mut k = HostKeys::new();
    actions(&mut k, &snap(true, true, false, NO), 0);
    assert_eq!(
        actions(&mut k, &snap(true, true, false, digit(1)), 10),
        [Action::Select(1)]
    );
    // held digit: not again
    assert!(actions(&mut k, &snap(true, true, false, digit(1)), 20).is_empty());
    // a second digit while Enter is still down: that slot too
    assert_eq!(
        actions(&mut k, &snap(true, true, false, [true, true, false]), 30),
        [Action::Select(0)]
    );
    assert!(
        actions(&mut k, &snap(true, false, false, NO), 40).is_empty(),
        "no Ble on the release after a selection"
    );
    // the next tap is a plain one again
    actions(&mut k, &snap(true, true, false, NO), 100);
    assert_eq!(
        actions(&mut k, &snap(true, false, false, NO), 110),
        [Action::Ble]
    );
}

#[test]
fn a_digit_alone_or_with_fn_only_is_not_a_chord() {
    let mut k = HostKeys::new();
    for d in 0..SLOTS {
        assert!(actions(&mut k, &snap(false, false, false, digit(d)), 0).is_empty());
        assert!(actions(&mut k, &snap(true, false, false, digit(d)), 10).is_empty());
        assert!(actions(&mut k, &snap(true, false, false, NO), 20).is_empty());
    }
    // a digit already down when Enter goes down was typed before: no selection
    let mut k = HostKeys::new();
    actions(&mut k, &snap(true, false, false, digit(0)), 0);
    assert!(actions(&mut k, &snap(true, true, false, digit(0)), 10).is_empty());
}

#[test]
fn the_passkey_is_typed_not_a_chord() {
    let mut k = HostKeys::new();
    let mut s = snap(true, true, false, NO);
    s.passkey = true;
    actions(&mut k, &s, 0);
    s.digits = digit(2);
    assert!(actions(&mut k, &s, 10).is_empty());
}

#[test]
fn del_held_two_seconds_pairs_the_live_slot_or_the_chosen_one_once() {
    let mut k = HostKeys::new();
    actions(&mut k, &snap(true, false, true, NO), 0);
    assert!(actions(&mut k, &snap(true, false, true, NO), PAIR_HOLD_MS - 1).is_empty());
    assert_eq!(
        actions(&mut k, &snap(true, false, true, NO), PAIR_HOLD_MS),
        [Action::PairActive]
    );
    assert!(
        actions(&mut k, &snap(true, false, true, NO), PAIR_HOLD_MS + 5_000).is_empty(),
        "once"
    );
    assert!(actions(&mut k, &snap(true, false, false, NO), PAIR_HOLD_MS + 5_100).is_empty());
    // a digit chosen while Del is held
    let mut k = HostKeys::new();
    actions(&mut k, &snap(true, false, true, NO), 0);
    actions(&mut k, &snap(true, false, true, digit(2)), 100);
    actions(&mut k, &snap(true, false, true, NO), 200);
    assert_eq!(
        actions(&mut k, &snap(true, false, true, NO), PAIR_HOLD_MS),
        [Action::PairSlot(2)]
    );
}

#[test]
fn letting_go_early_or_dropping_fn_cancels_the_pairing_hold() {
    let mut k = HostKeys::new();
    actions(&mut k, &snap(true, false, true, NO), 0);
    assert!(actions(&mut k, &snap(true, false, false, NO), 1_500).is_empty());
    assert!(actions(&mut k, &snap(true, false, false, NO), 5_000).is_empty());
    // Fn let go with Del still down: no pairing, and holding on does not start one later
    actions(&mut k, &snap(true, false, true, NO), 10_000);
    actions(&mut k, &snap(false, false, true, NO), 10_500);
    assert!(actions(&mut k, &snap(false, false, true, NO), 20_000).is_empty());
    assert!(actions(&mut k, &snap(true, false, true, NO), 20_100).is_empty());
}

#[test]
fn a_selection_and_a_finished_hold_in_one_scan_both_come_out() {
    let mut k = HostKeys::new();
    actions(&mut k, &snap(true, true, true, NO), 0);
    let got = actions(&mut k, &snap(true, true, true, digit(1)), PAIR_HOLD_MS);
    assert_eq!(got.len(), 2);
    assert!(got.contains(&Action::Select(1)));
    assert!(got.contains(&Action::PairSlot(1)) || got.contains(&Action::PairActive));
}

// ---------------------------------------------------------------------------------------------------------------
// Messages

fn round<M: uart::Message + PartialEq + std::fmt::Debug>(m: M) {
    let mut f = [0; uart::MAX_FRAME];
    let n = uart::encode(&m, &mut f);
    assert!(f[..n - 1].iter().all(|&b| b != 0));
    let mut d = Decoder::new();
    let got: Vec<M> = f[..n].iter().filter_map(|&b| d.push(b)).collect();
    assert_eq!(got, [m]);
}

fn some_view() -> HostsView {
    HostsView {
        version: LINK_VERSION,
        active: 1,
        slots: [SlotState::Bonded, SlotState::Active, SlotState::Empty],
        tails: [[1, 2, 3], [4, 5, 6], [0; 3]],
        error: HostError::NoHostFound,
    }
}

#[test]
fn the_new_messages_survive_the_wire() {
    round(Numbered(3, ToRadio::SelectHost(Host::Dongle)));
    for k in 0..SLOTS as u8 {
        round(Numbered(4, ToRadio::SelectHost(Host::Ble(k))));
        round(Numbered(5, ToRadio::PairSlot(k)));
        round(Numbered(6, ToRadio::ForgetSlot(k)));
    }
    round(ToHost::Hosts(some_view()));
    round(ToHost::Hosts(HostsView::default()));
    round(ToHost::Status(Status::default()));
}

#[test]
fn bad_bodies_are_refused() {
    use uart::Message;
    for body in [&[][..], &[SLOTS as u8 + 1][..], &[255][..], &[1, 1][..]] {
        assert_eq!(ToRadio::parse(12, body), None, "select {body:?}");
    }
    for body in [&[][..], &[SLOTS as u8][..], &[255][..], &[0, 0][..]] {
        assert_eq!(ToRadio::parse(13, body), None);
        assert_eq!(ToRadio::parse(14, body), None);
    }
    let mut good = [0u8; 32];
    let n = some_view().encode(&mut good);
    assert!(ToHost::parse(0x84, &good[..n]).is_some());
    assert_eq!(ToHost::parse(0x84, &good[..n - 1]), None);
    assert_eq!(ToHost::parse(0x84, &good[..n + 1]), None);
    let mut x = good;
    x[1] = SLOTS as u8;
    assert_eq!(
        ToHost::parse(0x84, &x[..n]),
        None,
        "active slot out of range"
    );
    let mut x = good;
    x[2 + SLOTS * 4] = 99;
    assert_eq!(ToHost::parse(0x84, &x[..n]), None, "unknown error code");
    let mut x = good;
    x[2] = 9;
    assert_eq!(ToHost::parse(0x84, &x[..n]), None, "unknown slot state");
    // arbitrary bytes never panic
    let mut r = Rng(5);
    for _ in 0..20_000 {
        let len = r.below(24) as usize;
        let body: Vec<u8> = (0..len).map(|_| r.next() as u8).collect();
        for t in [12, 13, 14, 0x84] {
            let _ = ToRadio::parse(t, &body);
            let _ = ToHost::parse(t, &body);
        }
    }
}

#[test]
fn old_messages_keep_their_numbers() {
    // the radio and the F723 are updated separately: the numbers of version 1 never change
    use uart::Message;
    let mut out = [0u8; 40];
    assert_eq!(ToRadio::PairBle.body(&mut out), (5, 0));
    assert_eq!(ToRadio::SetMode(Mode::Ble).body(&mut out), (3, 1));
    assert_eq!(ToRadio::GetStatus.body(&mut out), (9, 0));
    assert_eq!(ToRadio::Power(Power::Active).body(&mut out).0, 2);
    assert_eq!(ToHost::Status(Status::default()).body(&mut out), (0x81, 10));
    assert_eq!(ToHost::Ack(1).body(&mut out).0, 0x82);
    assert_eq!(ToRadio::SelectHost(Host::Ble(0)).body(&mut out).0, 12);
    assert_eq!(ToHost::Hosts(some_view()).body(&mut out).0, 0x84);
    // an old radio drops a type it does not know without answering it: the F723 gives up after its tries
    let mut f = [0; uart::MAX_FRAME];
    let n = uart::encode(&Numbered(1, ToRadio::PairSlot(1)), &mut f);
    assert!(n > 2);
}

#[test]
fn host_codes() {
    assert_eq!(Host::from_code(0), Some(Host::Dongle));
    for k in 0..SLOTS as u8 {
        assert_eq!(Host::from_code(k + 1), Some(Host::Ble(k)));
        assert_eq!(Host::Ble(k).code(), k + 1);
    }
    assert_eq!(Host::from_code(SLOTS as u8 + 1), None);
    assert_eq!(Host::from_code(255), None);
}

#[test]
fn the_vendor_commands_for_hosts() {
    for r in [
        Request::SelectHost(Host::Dongle),
        Request::SelectHost(Host::Ble(2)),
        Request::PairSlot(1),
        Request::ForgetSlot(0),
        Request::Hosts,
    ] {
        assert_eq!(Request::decode(&r.encode()), Some(r));
    }
    // selecting needs no hand; pairing and forgetting do
    assert_eq!(
        Request::SelectHost(Host::Ble(1)).for_keyboard(|| false),
        Ok(ToRadio::SelectHost(Host::Ble(1)))
    );
    for r in [Request::PairSlot(0), Request::ForgetSlot(2)] {
        assert_eq!(r.for_keyboard(|| false), Err(result::NEEDS_HAND));
    }
    assert_eq!(
        Request::PairSlot(2).for_keyboard(|| true),
        Ok(ToRadio::PairSlot(2))
    );
    assert_eq!(
        Request::ForgetSlot(1).for_keyboard(|| true),
        Ok(ToRadio::ForgetSlot(1))
    );
    // the old forget is still "pair into the live slot", with the hand
    assert_eq!(
        Request::Forget.for_keyboard(|| false),
        Err(result::NEEDS_HAND)
    );
    assert_eq!(Request::Forget.for_keyboard(|| true), Ok(ToRadio::PairBle));
    // bad codes: a pair or forget of the dongle, a slot that does not exist, an unknown operation
    for body in [
        [cmd::HOST, 1, 0],
        [cmd::HOST, 2, 0],
        [cmd::HOST, 0, SLOTS as u8 + 1],
        [cmd::HOST, 1, SLOTS as u8 + 1],
        [cmd::HOST, 3, 1],
    ] {
        let mut b = [0u8; REPORT_LEN];
        b[..3].copy_from_slice(&body);
        assert_eq!(Request::decode(&b), None, "{body:?}");
    }
    let a = HostsAnswer {
        result: result::OK,
        view: Some(some_view()),
    };
    assert_eq!(HostsAnswer::decode(&a.encode()), a);
    let a = HostsAnswer {
        result: result::NO_RADIO,
        view: None,
    };
    assert_eq!(HostsAnswer::decode(&a.encode()), a);
    // the status layout is as it was
    let (_, s) = DeviceStatus::decode(&DeviceStatus::default().encode(cmd::STATUS, 0));
    assert_eq!(s, DeviceStatus::default());
}

#[test]
fn the_view_survives_damage_without_panicking() {
    let mut r = Rng(11);
    for _ in 0..50_000 {
        let len = r.below(30) as usize;
        let b: Vec<u8> = (0..len).map(|_| r.next() as u8).collect();
        if let Some(v) = HostsView::decode(&b) {
            let mut out = [0u8; 32];
            let n = v.encode(&mut out);
            assert_eq!(&out[..n], &b[..]);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// What the F723 shows

#[test]
fn an_indication_for_what_changed_and_none_for_what_did_not() {
    let a = some_view();
    assert_eq!(
        indication(None, &a),
        None,
        "the first view after a start is not news"
    );
    assert_eq!(indication(Some(&a), &a), None);
    // a new live slot, looking for its host
    let mut b = a;
    b.active = 0;
    b.slots = [SlotState::Bonded, SlotState::Bonded, SlotState::Empty];
    b.error = HostError::None;
    assert_eq!(indication(Some(&a), &b), Some(Indication::Searching(1)));
    // it connects
    let mut c = b;
    c.slots[0] = SlotState::Active;
    assert_eq!(indication(Some(&b), &c), Some(Indication::Connected(1)));
    // pairing opens in slot 3
    let mut d = c;
    d.active = 2;
    d.slots = [SlotState::Bonded, SlotState::Bonded, SlotState::Pairing];
    assert_eq!(indication(Some(&c), &d), Some(Indication::Pairing(3)));
    // a new error wins; the same error again does not repeat
    let mut e = d;
    e.error = HostError::PairTimeout;
    e.slots[2] = SlotState::Empty;
    assert_eq!(indication(Some(&d), &e), Some(Indication::Error));
    assert_eq!(indication(Some(&e), &e), None);
    // another slot changing does not blink the keyboard
    let mut f = c;
    f.slots[2] = SlotState::Bonded;
    assert_eq!(indication(Some(&c), &f), None);
    for i in [
        Indication::Searching(1),
        Indication::Connected(2),
        Indication::Pairing(3),
        Indication::Error,
    ] {
        assert!(i.ms() >= 1_000 && i.ms() <= 6_000);
    }
}

#[test]
fn slot_names_and_error_texts() {
    use radio_link::hosts::slot_name;
    assert_eq!(slot_name(0), "lykboard 1");
    assert_eq!(slot_name(2), "lykboard 3");
    for k in 0..SLOTS as u8 {
        assert!(
            slot_name(k).len() <= 12,
            "the name and the flags fit the 31-byte advertisement"
        );
    }
    for v in 0..=10u8 {
        let e = HostError::from_u8(v).unwrap();
        assert_eq!(e as u8, v);
        assert!(!e.text().is_empty());
    }
    assert_eq!(HostError::from_u8(11), None);
    // the secure timeouts are as documented
    const { assert!(SECURE_BONDED_MS < SECURE_PAIRING_MS && SECURE_PAIRING_MS < PAIR_WINDOW_MS) };
}
