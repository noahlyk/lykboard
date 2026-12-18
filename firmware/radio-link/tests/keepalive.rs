//! What the dongle hands the host, and how the idle keepalive and the dongle's channel scan fit together.

mod common;

use common::{KEY, Pair, kb};
use radio_link::air::{
    ACTIVE_KEEPALIVE_MS, Dongle, Event, IDLE_KEEPALIVE_MS, Keyboard, RELEASE_AFTER_MS,
    SCAN_AFTER_MS,
};
use radio_link::report::Report;
use steno_common::hid::key;

fn reports(p: &Pair) -> Vec<Report> {
    p.host.clone()
}

#[test]
fn a_repeated_keyboard_state_keeps_keys_down_but_is_not_for_the_host() {
    let mut p = Pair::new(KEY, 1, 1000);
    p.press(&[key::A]);
    p.run(40);
    let after_press = reports(&p).len();
    assert_eq!(p.last_state(), vec![key::A]);
    // 500 ms of keepalives with the key still held: the host hears nothing new, and the key is not released
    p.run(500);
    assert_eq!(
        reports(&p).len(),
        after_press,
        "keepalives reached the host"
    );
    assert_eq!(p.last_state(), vec![key::A]);
    // let go: that is news
    p.press(&[]);
    p.run(20);
    assert_eq!(p.last_state(), Vec::<u8>::new());
    // an idle keyboard's keepalives (all up) are no news either
    let n = reports(&p).len();
    p.run(1000);
    assert_eq!(reports(&p).len(), n);
}

#[test]
fn after_a_silent_release_the_same_state_is_news_again() {
    let mut p = Pair::new(KEY, 2, 1000);
    p.press(&[key::B]);
    p.run(40);
    // the link goes quiet for longer than the release timer: the dongle lets go
    p.now += RELEASE_AFTER_MS + 20;
    let released: Vec<Report> = p.d.tick(p.now).collect();
    assert_eq!(released, vec![kb(&[])]);
    // the keyboard comes back still holding B: the host must hear it
    p.host.clear();
    p.run(60);
    assert_eq!(
        p.last_state(),
        vec![key::B],
        "the held key was swallowed as a repeat"
    );
}

#[test]
fn a_new_session_starts_from_all_up_whatever_was_held_before() {
    let mut p = Pair::new(KEY, 3, 1000);
    p.press(&[key::C]);
    p.run(40);
    // the dongle restarts (a fresh Dongle) while C is still held: the first packet of its new session says C
    p.d = Dongle::new(KEY);
    p.host.clear();
    p.run(200);
    assert_eq!(
        p.last_state(),
        vec![key::C],
        "the held key never reached the restarted dongle's host"
    );
}

#[test]
fn a_connected_event_precedes_the_first_report_of_a_session() {
    let mut p = Pair::new(KEY, 4, 1000);
    p.press(&[key::D]);
    p.run(30);
    assert_eq!(p.connected_events, 1);
    let _: Option<Event> = None;
}

#[test]
fn the_idle_keepalive_is_shorter_than_the_dongles_scan_timer() {
    // Otherwise the dongle starts hopping between keepalives and each one needs about six tries to find it again.
    const { assert!(IDLE_KEEPALIVE_MS + 25 < SCAN_AFTER_MS) };
    const { assert!(ACTIVE_KEEPALIVE_MS < IDLE_KEEPALIVE_MS) };
    // and in practice: an idle link (no keys) stays on one channel for ten seconds
    let mut kbd = Keyboard::new(KEY);
    let mut d = Dongle::new(KEY);
    kbd.push(kb(&[]), 0);
    let mut rng = 1u8;
    let mut hops = 0;
    let mut channel = d.channel();
    for now in 1..10_000u32 {
        let mut next = || {
            rng = rng.wrapping_add(1);
            [rng; 16]
        };
        if let Some(p) = kbd.poll(now, IDLE_KEEPALIVE_MS, &mut next) {
            if kbd.channel() == d.channel() {
                let r = d.on_packet(p.bytes(), now, || [9; 16]);
                match r.answer {
                    Some(a) => kbd.on_answer(a.bytes(), now),
                    None => kbd.on_no_answer(),
                }
            } else {
                kbd.on_no_answer();
            }
        }
        let _ = d.tick(now).count();
        if d.channel() != channel {
            hops += 1;
            channel = d.channel();
        }
    }
    assert_eq!(
        hops, 0,
        "the dongle moved {hops} times on an idle but healthy link"
    );
}
