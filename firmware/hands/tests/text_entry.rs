//! A lookup or add window that takes typed text: keymux's (tag-team `CAPTURE` `[0x92, 2]`, cap `TEXT_ENTRY`) or
//! the brain's own (`link::flags::TEXT_ENTRY`). The steno keys are the steno profile's plain QWERTY keys meanwhile,
//! switched with every key up; Esc ends it at once and is the window's escape; Enter confirms the brain's own window;
//! keymux's lapses by itself when keymux stops saying so.

#![allow(clippy::missing_const_for_fn, clippy::assert_is_empty)]

mod util;
use steno_common::hid::key as k;
use steno_common::keymap::Action;
use steno_common::keymaps::Keymap;
use steno_hands::link::{Event, HandsLink};
use steno_hands::tagteam::TagTeam;
use steno_protocol::link::{self as sl, FRAME_LEN, Header, Message, decode, keys as typed};
use steno_protocol::tagteam::{self as tt, REPORT_LEN, caps, cmd, status};
use util::*;

/// The Q key: a steno key in the steno profile, Q on its plain keymap.
const Q: &str = "R3C2";

fn steno() -> Board {
    let mut b = Board::in_slot(STENO, true);
    b.clear();
    b
}

/// What the brain is told (keys and strokes), as a made-up brain that takes every frame.
#[derive(Debug, PartialEq, Eq)]
enum Told {
    Keys(String),
    Stroke(u32),
}

fn told(b: &mut Board) -> Vec<Told> {
    let mut got = Vec::new();
    let mut frame = [0u8; FRAME_LEN];
    for seq in 2000..2064 {
        b.link.next_frame(b.ms, &mut frame);
        let (header, message) = decode(&frame).unwrap();
        match message {
            Message::Keys { text } => {
                got.push(Told::Keys(String::from_utf8(text.to_vec()).unwrap()));
            }
            Message::Stroke { bits, .. } => got.push(Told::Stroke(bits)),
            _ => {}
        }
        Message::Heartbeat { uptime_ms: b.ms }
            .encode(
                Header {
                    seq,
                    ack: header.seq,
                    flags: 0,
                },
                &mut frame,
            )
            .unwrap();
        b.link.on_frame(b.ms, &frame);
    }
    got
}

fn strokes(got: &[Told]) -> usize {
    got.iter().filter(|t| matches!(t, Told::Stroke(_))).count()
}

fn key_told(got: &[Told], c: char) -> bool {
    got.iter().any(|t| *t == Told::Keys(c.to_string()))
}

/// The key the typing profile's keymap has `usage` on.
fn typing_key(usage: u8) -> &'static str {
    let map = Keymap::default_for_slot(TYPING);
    let i = (0..steno_common::keytable::NUM_KEYS)
        .find(|&i| map.layers[0][i] == Action::Key(usage))
        .expect("the typing keymap has it");
    id(i)
}

fn enter_key(_: &Board) -> &'static str {
    typing_key(k::ENTER)
}

#[test]
fn a_window_that_takes_text_makes_the_steno_keys_plain_qwerty_and_steno_comes_back() {
    let mut b = steno();
    told(&mut b);
    b.tap(Q);
    assert!(b.reports.is_empty(), "steno: no key reached the PC");
    assert_eq!(strokes(&told(&mut b)), 1);
    for (host, board) in [(true, false), (false, true)] {
        b.keys.set_text_entry(host, board);
        b.scan();
        b.clear();
        b.tap(Q);
        assert_eq!(b.reports, [vec![k::Q], vec![]], "{host} {board}: Q typed");
        assert_eq!(
            b.keys.typing_elsewhere(),
            host,
            "into keymux's window, not the screen"
        );
        assert_eq!(strokes(&told(&mut b)), 0, "no stroke");
        b.keys.set_text_entry(false, false);
        b.scan();
        b.clear();
        b.tap(Q);
        assert!(b.reports.is_empty(), "steno again");
        let got = told(&mut b);
        assert_eq!(strokes(&got), 1);
        assert!(
            !key_told(&got, typed::ENTERED),
            "the steno profile was never left"
        );
    }
}

/// The steno profile's own keymap has no bottom row (Z X C V B N M are no keys there): the typing profile's keymap
/// runs meanwhile, every letter, and the steno one again after.
#[test]
fn the_typing_profiles_keymap_types_every_letter() {
    let mut b = steno();
    let c = typing_key(k::C);
    b.tap(c);
    assert!(b.reports.is_empty());
    b.keys.set_text_entry(true, false);
    b.wait(3);
    b.clear();
    b.tap(c);
    assert_eq!(b.reports, [vec![k::C], vec![]]);
    for usage in [k::Z, k::X, k::V, k::B, k::N, k::M] {
        b.clear();
        b.tap(typing_key(usage));
        assert_eq!(b.reports, [vec![usage], vec![]]);
    }
    assert_eq!(b.slot(), STENO, "the profile is steno all along");
    b.keys.set_text_entry(false, false);
    b.wait(3);
    b.clear();
    b.tap(c);
    assert!(b.reports.is_empty(), "the steno keymap again");
}

#[test]
fn the_keys_change_only_with_every_key_up() {
    let mut b = steno();
    told(&mut b);
    b.set(Q, true);
    b.keys.set_text_entry(true, false);
    b.wait(5);
    b.set(Q, false);
    b.wait(2);
    assert!(b.reports.is_empty(), "the stroke held stays a stroke");
    assert_eq!(strokes(&told(&mut b)), 1);
    b.tap(Q);
    assert_eq!(b.reports, [vec![k::Q], vec![]]);
    b.clear();
    b.set(Q, true);
    b.keys.set_text_entry(false, false);
    b.wait(5);
    b.set(Q, false);
    b.wait(2);
    assert_eq!(b.reports, [vec![k::Q], vec![]], "the key held stays a key");
    assert_eq!(strokes(&told(&mut b)), 0);
}

#[test]
fn esc_ends_it_at_once_and_is_the_windows_escape() {
    // the brain's own window: `keys::ESCAPE`, nothing typed
    let mut b = steno();
    b.keys.set_text_entry(false, true);
    b.scan();
    told(&mut b);
    b.tap(ESC);
    assert!(b.reports.is_empty(), "Esc does not reach the PC");
    assert!(key_told(&told(&mut b), typed::ESCAPE));
    b.clear();
    b.tap(Q);
    assert!(
        b.reports.is_empty(),
        "steno again, though the window still asks"
    );
    assert_eq!(strokes(&told(&mut b)), 1);
    // until neither asks: then the next window takes text again
    b.keys.set_text_entry(false, false);
    b.scan();
    b.keys.set_text_entry(false, true);
    b.scan();
    b.clear();
    b.tap(Q);
    assert_eq!(b.reports, [vec![k::Q], vec![]]);
    // keymux's window (its strokes are handed over): a stroke with no keys, its escape
    let mut b = steno();
    b.keys.set_text_entry(true, false);
    b.link.set_divert(true);
    b.scan();
    b.tap(ESC);
    assert!(b.reports.is_empty());
    assert_eq!(b.link.take_handed().map(|(bits, ..)| bits), Some(0));
    assert_eq!(b.link.take_handed(), None);
}

#[test]
fn enter_confirms_the_brains_own_window_and_types_into_keymuxs() {
    let mut b = steno();
    let enter = enter_key(&b);
    b.keys.set_text_entry(false, true);
    b.scan();
    told(&mut b);
    b.clear();
    b.tap(enter);
    assert!(b.reports.is_empty(), "the board keeps Enter");
    assert!(key_told(&told(&mut b), typed::CONFIRM));
    // keymux reads its window's Enter from the keyboard
    let mut b = steno();
    b.keys.set_text_entry(true, false);
    b.scan();
    b.clear();
    b.tap(enter);
    assert_eq!(b.reports, [vec![k::ENTER], vec![]]);
}

#[test]
fn fn_esc_is_still_caps_lock() {
    let mut b = steno();
    b.keys.set_text_entry(false, true);
    b.scan();
    told(&mut b);
    b.clear();
    b.fn_esc();
    assert!(!key_told(&told(&mut b), typed::ESCAPE));
    b.clear();
    b.tap(Q);
    assert_eq!(b.reports, [vec![k::Q], vec![]], "still typed text");
}

/// The same with the typing profile on while the board's window takes text, whichever of the two keys comes up first.
#[test]
fn fn_esc_is_still_caps_lock_in_the_typing_profile() {
    for fn_first in [false, true] {
        let mut b = Board::in_slot(TYPING, true);
        b.keys.set_text_entry(false, true);
        b.scan();
        told(&mut b);
        b.clear();
        b.set(FN, true);
        b.set(ESC, true);
        b.wait(5);
        b.set(if fn_first { FN } else { ESC }, false);
        b.wait(5);
        b.set(if fn_first { ESC } else { FN }, false);
        b.wait(5);
        assert!(b.seen.contains(&k::CAPS_LOCK), "{fn_first}");
        assert!(!key_told(&told(&mut b), typed::ESCAPE), "{fn_first}");
        b.tap(ESC);
        assert!(key_told(&told(&mut b), typed::ESCAPE), "Esc alone is");
    }
}

/// A letter still held when Enter or Esc is pressed (the next key rolled over it) comes before it for the brain, also
/// a home-row one, which the keymap types only as it is let go: Enter searched for the word without it, and after Esc
/// it was on screen once the brain had counted what to take back.
#[test]
fn a_letter_rolled_into_enter_or_esc_comes_before_it() {
    for (end, told_as) in [(enter_key(&steno()), typed::CONFIRM), (ESC, typed::ESCAPE)] {
        for usage in k::A..=k::Z {
            let map = Keymap::default_for_slot(TYPING);
            let i = (0..steno_common::keytable::NUM_KEYS)
                .find(|&i| matches!(map.layers[0][i], Action::Key(u) | Action::ModTap(u, _) if u == usage))
                .expect("a key for the letter");
            let mut b = steno();
            b.keys.set_text_entry(false, true);
            b.wait(3);
            b.clear();
            told(&mut b);
            let mut typist = steno_hands::typist::Typist::new();
            let mut seen = Vec::new();
            for (key, down, ms) in [
                (id(i), true, 30),
                (end, true, 20),
                (id(i), false, 20),
                (end, false, 60),
            ] {
                b.held[idx(key)] = down;
                for _ in 0..ms {
                    b.scan();
                    let mut report = steno_common::hid::NkroReport::default();
                    for &u in b.reports.last().into_iter().flatten() {
                        report.set(u);
                    }
                    let link = &mut b.link;
                    typist.observe(&report, 0, None, b.ms, |c| {
                        link.key(c);
                    });
                }
                seen.extend(told(&mut b));
            }
            let letter = char::from(b'a' + (usage - k::A));
            assert_eq!(
                seen,
                [
                    Told::Keys(letter.to_string()),
                    Told::Keys(told_as.to_string())
                ],
                "{letter} then {end}"
            );
        }
    }
}

/// A link with a live brain that translates, and a board that knows it.
fn up() -> (TagTeam, HandsLink) {
    let mut link = HandsLink::new(b"test", 0);
    let mut team = TagTeam::new(true);
    let mut frame = [0u8; FRAME_LEN];
    link.next_frame(0, &mut frame);
    Message::HelloReply {
        caps: sl::caps::ENGINE,
        slot: 0,
        blob_id: 0,
        dict_version: 0,
        fw: b"brain",
    }
    .encode(
        Header {
            seq: 1,
            ack: 1,
            flags: 0,
        },
        &mut frame,
    )
    .unwrap();
    let ev = link.on_frame(0, &frame);
    team.on_event(&mut link, &ev, 0);
    (team, link)
}

/// A heartbeat from the brain at `now`, with header `flags`.
fn beat(link: &mut HandsLink, seq: u16, flags: u8, now: u32) {
    let mut frame = [0u8; FRAME_LEN];
    link.next_frame(now, &mut frame);
    let (header, _) = decode(&frame).unwrap();
    Message::Heartbeat { uptime_ms: now }
        .encode(
            Header {
                seq,
                ack: header.seq,
                flags,
            },
            &mut frame,
        )
        .unwrap();
    let ev = link.on_frame(now, &frame);
    assert!(matches!(ev, Event::None | Event::Ack { .. }), "{ev:?}");
}

fn ask(team: &mut TagTeam, link: &mut HandsLink, r: &[u8; REPORT_LEN], now: u32) -> u8 {
    team.request(link, r, b"test", 0, now).unwrap()[1]
}

fn hello(host_caps: u32) -> [u8; REPORT_LEN] {
    tt::Hello {
        version: tt::TAGTEAM_VERSION,
        caps: host_caps,
        blob_id: 0,
        dict_version: 0,
        board_fw: b"keymux",
        brain_fw: &[],
    }
    .encode()
}

fn capture(what: u8) -> [u8; REPORT_LEN] {
    let mut r = [0u8; REPORT_LEN];
    r[0] = cmd::CAPTURE;
    r[1] = what;
    r
}

#[test]
fn keymux_asks_for_typed_text_only_with_the_cap_and_must_keep_asking() {
    let (mut team, mut link) = up();
    let all = caps::STENO_ON_BOARD | caps::STROKE_HANDOFF | caps::STROKE_CAPTURE;
    // a keymux without the cap: refused, the strokes window stays as before
    ask(&mut team, &mut link, &hello(all), 10);
    assert_eq!(
        ask(&mut team, &mut link, &capture(tt::capture::KEYS), 10),
        status::BAD_ARGUMENT
    );
    assert_eq!(
        ask(&mut team, &mut link, &capture(tt::capture::STROKES), 10),
        status::OK
    );
    assert!(team.handing_off(true, 10));
    assert!(!team.text_entry(10));
    // with it
    ask(&mut team, &mut link, &hello(all | caps::TEXT_ENTRY), 20);
    assert_eq!(team.agreed(true, 20) & caps::TEXT_ENTRY, caps::TEXT_ENTRY);
    assert_eq!(
        ask(&mut team, &mut link, &capture(tt::capture::KEYS), 20),
        status::OK
    );
    assert!(team.text_entry(21));
    assert!(team.handing_off(true, 21), "Esc's stroke goes to keymux");
    assert_eq!(
        ask(&mut team, &mut link, &capture(3), 22),
        status::BAD_ARGUMENT
    );
    // said again within the time: it lasts
    let again = 20 + tt::TEXT_ENTRY_MS - 100;
    assert_eq!(
        ask(&mut team, &mut link, &capture(tt::capture::KEYS), again),
        status::OK
    );
    assert!(team.text_entry(again + tt::TEXT_ENTRY_MS - 1));
    // not said again (the closing lost, keymux stuck): over by itself, strokes to the brain again
    let late = again + tt::TEXT_ENTRY_MS;
    team.host_seen(late);
    assert!(!team.text_entry(late));
    team.poll(&mut link, late);
    assert!(!team.handing_off(true, late));
    // closed: over at once
    assert_eq!(
        ask(&mut team, &mut link, &capture(tt::capture::KEYS), late + 1),
        status::OK
    );
    assert_eq!(
        ask(&mut team, &mut link, &capture(tt::capture::OFF), late + 2),
        status::OK
    );
    assert!(!team.text_entry(late + 2));
    // a hello without the cap ends it
    assert_eq!(
        ask(&mut team, &mut link, &capture(tt::capture::KEYS), late + 3),
        status::OK
    );
    ask(&mut team, &mut link, &hello(all), late + 4);
    assert!(!team.text_entry(late + 4));
}

#[test]
fn keymux_gone_ends_typed_text() {
    let (mut team, mut link) = up();
    let all = caps::STENO_ON_BOARD | caps::STROKE_HANDOFF | caps::STROKE_CAPTURE | caps::TEXT_ENTRY;
    ask(&mut team, &mut link, &hello(all), 10);
    assert_eq!(
        ask(&mut team, &mut link, &capture(tt::capture::KEYS), 10),
        status::OK
    );
    let gone = 10 + steno_hands::tagteam::HOST_LOST_MS;
    team.poll(&mut link, gone);
    assert!(!team.text_entry(gone));
    assert!(!team.handing_off(true, gone));
}

#[test]
fn the_brains_flag_is_read_from_every_frame_and_goes_with_the_brain() {
    let (_, mut link) = up();
    assert!(!link.brain_text_entry(5));
    beat(&mut link, 2, sl::flags::TEXT_ENTRY, 5);
    assert!(link.brain_text_entry(6));
    beat(&mut link, 3, 0, 7);
    assert!(!link.brain_text_entry(8));
    beat(&mut link, 4, sl::flags::TEXT_ENTRY, 9);
    assert!(link.brain_text_entry(10));
    // the brain silent (frames clocked, none answered): lost, and its window with it
    let mut frame = [0u8; FRAME_LEN];
    let mut now = 10;
    while link.alive(now) {
        now += 10;
        link.next_frame(now, &mut frame);
        assert!(now < 10_000, "never lost");
    }
    assert!(!link.brain_text_entry(now));
}

/// The owner's board: keymux mirrors the steno keys for its overlay (Plover HID) and crack assist is on. The
/// window's typed text is still every letter of the typing keymap, home-row mods and the bottom row included.
#[test]
fn typed_text_with_the_keys_mirror_and_crack_assist_on() {
    let mut b = steno();
    let mut cfg = b.svc.engine.slot(STENO).unwrap().stroke;
    cfg.crack = [42, 60, 40, 0, 0, 0, 60, 40, 43, 40, 60];
    b.svc.engine.set_stroke(STENO, cfg, false).unwrap();
    b.keys.set_keys_mirror(true);
    b.wait(3);
    told(&mut b);
    b.tap(Q);
    assert!(b.reports.is_empty(), "steno");
    assert_eq!(strokes(&told(&mut b)), 1);
    b.keys.set_text_entry(true, false);
    b.wait(3);
    b.clear();
    assert!(b.keys.text_mode());
    let map = Keymap::default_for_slot(TYPING);
    for usage in k::A..=k::Z {
        let i = (0..steno_common::keytable::NUM_KEYS)
            .find(|&i| matches!(map.layers[0][i], Action::Key(u) | Action::ModTap(u, _) if u == usage))
            .expect("a key for the letter");
        b.clear();
        b.tap(id(i));
        b.wait(300);
        assert_eq!(b.reports, [vec![usage], vec![]], "letter {usage:#x}");
    }
    assert_eq!(strokes(&told(&mut b)), 0, "no stroke");
    b.keys.set_text_entry(false, false);
    b.wait(3);
    b.clear();
    b.tap(Q);
    assert!(b.reports.is_empty(), "steno again");
    assert_eq!(strokes(&told(&mut b)), 1);
}

/// The window's text is typed on the typing profile's key settings too: steno's actuation is deep and its rapid
/// trigger off (a chord's keys must not flutter), which drops the light, fast presses of ordinary typing. A key on its
/// way up from the stroke that opened the window is not pressed by the change.
#[test]
fn typed_text_runs_on_the_typing_profiles_actuation_and_rapid_trigger() {
    let mut b = steno();
    let (typing, steno_keys) = {
        let slot = |n: usize| b.svc.engine.slot(n).unwrap().keys[idx(Q)];
        (slot(TYPING), slot(STENO))
    };
    assert!(typing.actuation + 100 < steno_keys.actuation);
    let light = typing.actuation + 50;
    told(&mut b);
    b.set_depth(Q, light);
    b.wait(3);
    b.set(Q, false);
    b.wait(3);
    assert!(b.reports.is_empty());
    assert_eq!(
        strokes(&told(&mut b)),
        0,
        "steno: too light a press for a stroke"
    );
    // the window opens while a key is still on its way up from the stroke: it is not pressed by the change
    b.set_depth(Q, light);
    b.keys.set_text_entry(true, false);
    b.wait(5);
    assert!(b.keys.text_mode());
    assert!(
        b.reports.is_empty(),
        "a key part-way down types nothing when the settings change"
    );
    b.set(Q, false);
    b.wait(3);
    b.clear();
    // typed text: the light press types
    b.set_depth(Q, light);
    b.wait(3);
    b.set(Q, false);
    b.wait(3);
    assert_eq!(b.reports, [vec![k::Q], vec![]], "typing's actuation");
    assert!(b.svc.engine.rt_active(idx(Q)), "typing's rapid trigger");
    assert_eq!(b.slot(), STENO);
    // steno again: its own settings
    b.keys.set_text_entry(false, false);
    b.wait(5);
    b.clear();
    assert!(!b.svc.engine.rt_active(idx(Q)));
    b.set_depth(Q, light);
    b.wait(3);
    b.set(Q, false);
    b.wait(3);
    assert!(b.reports.is_empty());
    assert_eq!(strokes(&told(&mut b)), 0);
    b.tap(Q);
    assert_eq!(strokes(&told(&mut b)), 1, "a full press is a stroke again");
}
