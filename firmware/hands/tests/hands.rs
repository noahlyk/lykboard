//! The F723's steno side on the host: capture, typing, key combinations, the link's state, the mode switch.

#![allow(clippy::format_push_string, clippy::range_plus_one)]

use steno_common::hid::{NkroReport, key as k};
use steno_common::keytable::key_index;
use steno_hands::capture::{Capture, StenoMap, bit};
use steno_hands::combo;
use steno_hands::link::{Event, HandsLink, LOST_MS, RESEND_MS, TRIES};
use steno_hands::mode::{Mode, ModeSwitch};
use steno_hands::typing::{Typer, Unicode, ascii_key};
use steno_protocol::link::{FRAME_LEN, Header, Message, decode};

const fn key(id: &str) -> usize {
    key_index(id).expect("a key id")
}

#[test]
fn a_chord_of_board_keys_is_a_stroke_once_every_key_is_up() {
    let mut c = Capture::new(StenoMap::PLOVER);
    // K (S key), A (left outer thumb), -T (P key): KAT
    for id in ["R4C3", "T1", "R3C11"] {
        assert!(c.press(key(id)));
    }
    assert_eq!(c.release(key("T1")), (true, None));
    assert_eq!(c.release(key("R3C11")), (true, None));
    assert_eq!(
        c.release(key("R4C3")),
        (true, Some(bit::K | bit::A | bit::RT))
    );
    assert!(c.idle());
}

#[test]
fn keys_outside_the_map_are_left_to_the_keyboard() {
    let mut c = Capture::new(StenoMap::PLOVER);
    assert!(!c.press(key("R1C1")));
    assert_eq!(c.release(key("R1C1")), (false, None));
    assert!(!c.press(key("R6C11")));
}

#[test]
fn two_keys_of_one_steno_key_count_until_both_are_up() {
    let mut c = Capture::new(StenoMap::PLOVER);
    c.press(key("R4C2")); // A: S-
    c.press(key("R3C2")); // Q: S-
    assert_eq!(c.release(key("R4C2")), (true, None));
    assert_eq!(c.release(key("R3C2")), (true, Some(bit::S)));
}

#[test]
fn the_number_row_is_the_number_bar_and_lyk_has_its_join_key() {
    let mut c = Capture::new(StenoMap::PLOVER);
    c.press(key("R2C5"));
    c.press(key("R3C3"));
    c.release(key("R3C3"));
    assert_eq!(c.release(key("R2C5")).1, Some(bit::NUM | bit::T));
    assert_eq!(StenoMap::PLOVER.bits(key("R3C6")), bit::STAR);
    assert_eq!(StenoMap::LYK.bits(key("R3C6")), bit::JOIN);
    assert_eq!(StenoMap::LYK.bits(key("R4C6")), bit::JOIN);
    assert_eq!(StenoMap::LYK.bits(key("R3C7")), bit::STAR);
    assert_eq!(
        StenoMap::LYK.bits(key("R4C7")),
        bit::STAR,
        "H, as keymux binds it"
    );
}

/// What a stream of reports types on a US QWERTY host: each usage newly down, shifted or not.
fn typed(reports: &[NkroReport]) -> String {
    let mut out = String::new();
    let mut last = NkroReport::default();
    for r in reports {
        let shift = r.contains(k::LSHIFT) || r.contains(k::RSHIFT);
        let ctrl = r.contains(k::LCTRL);
        for u in r
            .usages()
            .filter(|&u| !k::is_modifier(u) && !last.contains(u))
        {
            if u == k::BACKSPACE {
                out.pop();
                continue;
            }
            if ctrl {
                out.push_str(&format!("<C-{u:02x}>"));
                continue;
            }
            let c = (0u8..128)
                .find(|&c| ascii_key(c).is_some_and(|x| x & 0x7F == u && (x & 0x80 != 0) == shift));
            out.push(c.map_or('?', char::from));
        }
        last = *r;
    }
    out
}

fn drain(t: &mut Typer) -> (Vec<NkroReport>, Vec<char>) {
    let (mut reports, mut uni) = (Vec::new(), Vec::new());
    for _ in 0..100_000 {
        match t.next_report() {
            Some((r, c)) => {
                reports.push(r);
                uni.extend(c);
            }
            None if t.idle() => break,
            None => {}
        }
    }
    (reports, uni)
}

#[test]
fn text_types_as_us_qwerty_keys_with_a_release_between_repeats() {
    let mut t = Typer::new(Unicode::Ascii);
    t.text("Hello, World! (aa) 42_{x}").unwrap();
    let (reports, _) = drain(&mut t);
    assert_eq!(typed(&reports), "Hello, World! (aa) 42_{x}");
    // Every key goes up before the next goes down: the "aa" is two taps
    assert!(
        reports
            .windows(2)
            .all(|w| w[0].usages().count() == 0 || w[1].usages().count() == 0)
    );
    assert_eq!(
        reports.last().unwrap().usages().count(),
        0,
        "ends with every key up"
    );
}

#[test]
fn backspaces_come_first_and_erase() {
    let mut t = Typer::new(Unicode::Ascii);
    t.text("cat").unwrap();
    t.backspaces(2).unwrap();
    t.text("ar").unwrap();
    let (reports, _) = drain(&mut t);
    assert_eq!(typed(&reports), "car");
}

#[test]
fn characters_without_a_key_go_by_the_unicode_policy() {
    let mut t = Typer::new(Unicode::Ascii);
    t.text("\u{201c}caf\u{e9}\u{201d}\u{2014}ok\u{2026}")
        .unwrap();
    assert_eq!(typed(&drain(&mut t).0), "\"cafe\"--ok...");

    let mut t = Typer::new(Unicode::Drop);
    t.text("na\u{ef}ve").unwrap();
    assert_eq!(typed(&drain(&mut t).0), "nave");

    // keymux types it: the typer stops at it and says which
    let mut t = Typer::new(Unicode::Keymux);
    t.text("a\u{1F600}b").unwrap();
    let (reports, uni) = drain(&mut t);
    assert_eq!(uni, ['\u{1F600}']);
    assert_eq!(typed(&reports), "ab");

    // Ctrl+Shift+U, the hex digits, Space
    let mut t = Typer::new(Unicode::CtrlShiftU);
    t.text("\u{e9}").unwrap();
    let (reports, _) = drain(&mut t);
    let first = reports[0];
    assert!(first.contains(k::LCTRL) && first.contains(k::LSHIFT) && first.contains(k::U));
    assert_eq!(typed(&reports[2..]), "e9 ");
}

/// The usages of each report, with the held Alt shown.
fn presses(reports: &[NkroReport]) -> Vec<(bool, u8)> {
    let mut out = Vec::new();
    let mut last = NkroReport::default();
    for r in reports {
        for u in r
            .usages()
            .filter(|&u| !k::is_modifier(u) && !last.contains(u))
        {
            out.push((r.contains(k::LALT), u));
        }
        last = *r;
    }
    out
}

#[test]
fn windows_and_mac_type_unicode_with_their_hex_entry() {
    // Keypad usages: 1-9 are 0x59-0x61, 0 is 0x62, + is 0x57
    let kp = |d: u8| (true, if d == 0 { 0x62 } else { 0x58 + d });
    // é is Windows-1252 0233: no registry setting needed
    let mut t = Typer::new(Unicode::WinAlt);
    t.text("\u{e9}\u{201c}").unwrap();
    assert_eq!(
        presses(&drain(&mut t).0),
        [kp(0), kp(2), kp(3), kp(3), kp(0), kp(1), kp(4), kp(7)]
    );
    // Outside it: Alt, keypad +, hex
    let mut t = Typer::new(Unicode::WinAlt);
    t.text("\u{12a}").unwrap();
    assert_eq!(
        presses(&drain(&mut t).0),
        [(true, 0x57), kp(1), kp(2), (true, k::A)]
    );
    // Num Lock off: on around the digits
    let mut t = Typer::new(Unicode::WinAlt);
    t.numlock_off = true;
    t.text("\u{e9}").unwrap();
    let got = presses(&drain(&mut t).0);
    assert_eq!(got.first(), Some(&(false, k::NUM_LOCK)));
    assert_eq!(got.last(), Some(&(false, k::NUM_LOCK)));
    // macOS: Option held, four hex digits per UTF-16 unit
    let mut t = Typer::new(Unicode::MacHex);
    t.text("\u{1F600}").unwrap();
    let digit = |c: u8| (true, ascii_key(c).unwrap() & 0x7F);
    let want: Vec<_> = b"d83dde00".iter().map(|&c| digit(c)).collect();
    assert_eq!(presses(&drain(&mut t).0), want);
    // One backspace takes the one character back
    let mut t = Typer::new(Unicode::MacHex);
    t.text("\u{1F600}").unwrap();
    drain(&mut t);
    t.backspaces(1).unwrap();
    assert_eq!(presses(&drain(&mut t).0), [(false, k::BACKSPACE)]);
}

#[test]
fn media_key_combinations_are_consumer_controls() {
    use steno_common::hid::consumer;
    let mut t = Typer::new(Unicode::Ascii);
    assert!(t.combo("XF86AudioPlay shift(AudioRaiseVolume)").unwrap());
    let mut seen = Vec::new();
    while let Some((r, _)) = t.next_report() {
        seen.push((r.contains(k::LSHIFT), t.media()));
    }
    assert_eq!(
        seen,
        [
            (false, consumer::PLAY_PAUSE),
            (false, 0),
            (true, 0),
            (true, consumer::VOLUME_UP),
            (true, 0),
            (false, 0)
        ]
    );
}

/// The scan loop and a host that polls every `every` scans and reads the latest report only (the app's `REPORTS`
/// is a latest-value signal): what the host sees. The typer is asked for the next report only when the last one it
/// gave has been taken, as `steno::typing` does.
fn through_a_slow_host(t: &mut Typer, every: usize) -> Vec<NkroReport> {
    let (mut slot, mut last, mut seen) = (None, NkroReport::default(), Vec::new());
    for scan in 0..200_000usize {
        let r = t
            .poll(slot.is_none())
            .map_or_else(NkroReport::default, |(r, _)| r);
        if r != last {
            slot = Some(r);
            last = r;
        }
        if scan % every == 0 {
            seen.extend(slot.take());
        }
        if t.idle() && slot.is_none() && scan % every == 0 {
            break;
        }
    }
    seen
}

#[test]
fn a_host_that_polls_slower_than_the_scan_still_gets_every_character() {
    let text = "the quick brown fox jumps over the lazy dog, aaa bbb 0011!";
    for every in [1, 2, 8, 9, 16, 40] {
        let mut t = Typer::new(Unicode::Ascii);
        t.text(text).unwrap();
        t.backspaces(3).unwrap();
        t.text("xyz").unwrap();
        let seen = through_a_slow_host(&mut t, every);
        assert_eq!(
            typed(&seen),
            format!("{}xyz", &text[..text.len() - 3]),
            "host polls every {every} scans"
        );
    }
}

#[test]
fn a_host_that_never_polls_does_not_stall_the_typer_for_good() {
    let mut t = Typer::new(Unicode::Ascii);
    t.text("ab").unwrap();
    // Nothing is ever taken: after a while the typer goes on (the text is lost, but the queue empties)
    for _ in 0..100_000 {
        let _ = t.poll(false);
    }
    assert!(t.idle());
}

#[test]
fn backspaces_count_what_the_typer_put_on_screen() {
    // Characters spelled out take several backspaces, dropped ones none (the brain counts characters)
    let mut t = Typer::new(Unicode::Ascii);
    t.text("a\u{2026}b\u{2014}c\u{a9}d").unwrap();
    t.backspaces(3).unwrap(); // d, (c), c
    t.text("!").unwrap();
    assert_eq!(typed(&drain(&mut t).0), "a...b--!");

    let mut t = Typer::new(Unicode::Ascii);
    t.text("x\u{20ac}y").unwrap(); // no spelling for the euro sign: nothing typed
    t.backspaces(2).unwrap(); // y and the euro sign
    assert_eq!(typed(&drain(&mut t).0), "x");

    let mut t = Typer::new(Unicode::Drop);
    t.text("na\u{ef}ve").unwrap();
    t.backspaces(3).unwrap(); // v, e, the dropped one
    assert_eq!(typed(&drain(&mut t).0), "na");

    // One character on screen each: keymux's and Ctrl+Shift+U's
    let mut t = Typer::new(Unicode::Keymux);
    t.text("a\u{e9}b").unwrap();
    t.backspaces(2).unwrap();
    let n = drain(&mut t)
        .0
        .iter()
        .filter(|r| r.contains(k::BACKSPACE))
        .count();
    assert_eq!(n, 2, "one backspace each");

    // Beyond what it remembers, one backspace each; a cleared typer forgets
    let mut t = Typer::new(Unicode::Ascii);
    t.backspaces(2).unwrap();
    assert_eq!(t.queued(), 2);
}

#[test]
fn a_full_queue_says_so() {
    let mut t = Typer::new(Unicode::Ascii);
    let long = "x".repeat(steno_hands::typing::QUEUE + 1);
    assert!(t.text(&long).is_err());
    t.clear();
    assert!(t.idle());
}

#[test]
fn key_combinations_hold_and_release_in_order() {
    let mut ev = [(0u8, false); combo::MAX_EVENTS];
    let n = combo::parse("Control_L(BackSpace)", &mut ev).unwrap();
    assert_eq!(
        &ev[..n],
        &[
            (k::LCTRL, true),
            (k::BACKSPACE, true),
            (k::BACKSPACE, false),
            (k::LCTRL, false)
        ]
    );
    let n = combo::parse("super(l) Return", &mut ev).unwrap();
    assert_eq!(
        &ev[..n],
        &[
            (k::LGUI, true),
            (k::L, true),
            (k::L, false),
            (k::LGUI, false),
            (k::ENTER, true),
            (k::ENTER, false)
        ]
    );
    let n = combo::parse("control(z shift(z))", &mut ev).unwrap();
    assert_eq!(n, 8);
    let n = combo::parse("plus", &mut ev).unwrap();
    assert_eq!(
        &ev[..n],
        &[
            (k::LSHIFT, true),
            (k::EQUAL, true),
            (k::EQUAL, false),
            (k::LSHIFT, false)
        ]
    );
    let n = combo::parse("CONTROL_L(A) F5", &mut ev).unwrap();
    assert_eq!(
        &ev[..n],
        &[
            (k::LCTRL, true),
            (k::A, true),
            (k::A, false),
            (k::LCTRL, false),
            (k::F1 + 4, true),
            (k::F1 + 4, false)
        ]
    );
    assert_eq!(combo::parse("Control_L(BackSpace", &mut ev), None);
    assert_eq!(combo::parse("Hyper_L(x)", &mut ev), None);
    assert_eq!(combo::parse("", &mut ev), Some(0));

    let mut t = Typer::new(Unicode::Ascii);
    assert!(t.combo("Control_L(BackSpace)").unwrap());
    assert!(!t.combo("nonsense_key").unwrap());
    let (reports, _) = drain(&mut t);
    assert!(
        reports
            .iter()
            .any(|r| r.contains(k::LCTRL) && r.contains(k::BACKSPACE))
    );
    assert_eq!(reports.last().unwrap().usages().count(), 0);
}

#[test]
fn the_mode_changes_only_with_every_key_up() {
    let mut m = ModeSwitch::new();
    assert_eq!(
        m.update(true, true, false),
        Mode::Plain,
        "not while a key is down"
    );
    assert_eq!(m.update(true, true, true), Mode::Steno);
    // The brain lost mid-stroke: steno until the keys are up
    assert_eq!(m.update(true, false, false), Mode::Steno);
    assert_eq!(m.update(true, false, true), Mode::Plain);
    assert_eq!(m.update(false, true, true), Mode::Plain);
}

/// A minimal brain for the F723's link alone: hello reply, acks.
fn reply(seq: u16, ack: u16, m: &Message<'_>) -> [u8; FRAME_LEN] {
    let mut f = [0u8; FRAME_LEN];
    m.encode(Header { seq, ack, flags: 0 }, &mut f).unwrap();
    f
}

#[test]
fn the_link_says_hello_then_sends_strokes_once_acknowledged() {
    let mut l = HandsLink::new(b"0.1.0+gtest", 0);
    let mut out = [0u8; FRAME_LEN];
    assert!(l.wants_transfer(0));
    l.next_frame(0, &mut out);
    let (h, m) = decode(&out).unwrap();
    assert!(matches!(m, Message::Hello { .. }));
    assert!(!l.alive(0));
    let r = reply(
        1,
        h.seq,
        &Message::HelloReply {
            caps: 3,
            slot: 0,
            blob_id: 7,
            dict_version: 2,
            fw: b"brain",
        },
    );
    assert!(matches!(
        l.on_frame(1, &r),
        Event::Up {
            caps: 3,
            fw: "brain",
            ..
        }
    ));
    assert!(l.alive(1));

    assert!(l.stroke(0x1234, 0, 5));
    l.next_frame(2, &mut out);
    let (h, m) = decode(&out).unwrap();
    assert_eq!(
        m,
        Message::Stroke {
            bits: 0x1234,
            repeat: 0,
            time_ms: 5
        }
    );
    let stroke_seq = h.seq;
    // Not acknowledged: the same frame again after RESEND_MS
    l.next_frame(3, &mut out);
    assert!(matches!(
        decode(&out).unwrap().1,
        Message::Heartbeat { .. } | Message::Idle
    ));
    l.next_frame(2 + RESEND_MS, &mut out);
    let (h2, m2) = decode(&out).unwrap();
    assert_eq!(
        (h2.seq, m2),
        (
            stroke_seq,
            Message::Stroke {
                bits: 0x1234,
                repeat: 0,
                time_ms: 5
            }
        )
    );
    // The ack arrives with an output; the output given once even when sent twice
    let r = reply(
        2,
        stroke_seq,
        &Message::Output {
            stroke_seq,
            backspaces: 0,
            text: b"cat",
        },
    );
    assert_eq!(
        l.on_frame(40, &r),
        Event::Output {
            backspaces: 0,
            text: "cat",
            more: false
        }
    );
    assert_eq!(
        l.on_frame(41, &r),
        Event::None,
        "a frame sent again is dropped"
    );
    assert_eq!(l.pending(), 0);
}

#[test]
fn a_silent_brain_is_lost_and_unsent_strokes_come_back() {
    let mut l = HandsLink::new(b"x", 0);
    let mut out = [0u8; FRAME_LEN];
    l.next_frame(0, &mut out);
    let h = decode(&out).unwrap().0;
    l.on_frame(
        0,
        &reply(
            1,
            h.seq,
            &Message::HelloReply {
                caps: 0,
                slot: 0,
                blob_id: 0,
                dict_version: 0,
                fw: b"",
            },
        ),
    );
    l.stroke(1, 0, 0);
    l.stroke(2, 0, 0);
    // The stroke goes out and is never acknowledged
    let mut t = 1;
    for _ in 0..TRIES + 1 {
        l.next_frame(t, &mut out);
        t += RESEND_MS;
    }
    assert!(!l.alive(t));
    assert_eq!(l.take_unsent(), Some(1));
    assert_eq!(l.take_unsent(), Some(2));
    assert_eq!(l.take_unsent(), None);
    // And with no answer at all it is lost by time too
    let mut l = HandsLink::new(b"x", 0);
    l.next_frame(0, &mut out);
    let h = decode(&out).unwrap().0;
    l.on_frame(
        0,
        &reply(
            1,
            h.seq,
            &Message::HelloReply {
                caps: 0,
                slot: 0,
                blob_id: 0,
                dict_version: 0,
                fw: b"",
            },
        ),
    );
    assert!(l.alive(LOST_MS - 1));
    assert!(!l.alive(LOST_MS));
}

#[test]
fn a_stroke_waits_behind_at_most_one_first_up_question() {
    let mut l = HandsLink::new(b"x", 0);
    let mut out = [0u8; FRAME_LEN];
    l.next_frame(0, &mut out);
    let h = decode(&out).unwrap().0;
    let hello = Message::HelloReply {
        caps: 0,
        slot: 0,
        blob_id: 0,
        dict_version: 0,
        fw: b"",
    };
    l.on_frame(0, &reply(1, h.seq, &hello));
    assert!(l.key_up(7, 1));
    assert!(l.key_up(7, 3));
    l.next_frame(1, &mut out);
    let (h, m) = decode(&out).unwrap();
    assert_eq!(
        m,
        Message::KeyUp {
            stroke: 7,
            released: 3
        }
    );
    // A question still waiting when the stroke is made is dropped
    assert!(l.key_up(9, 1));
    assert!(l.stroke(9, 0, 2));
    l.on_frame(2, &reply(2, h.seq, &Message::Heartbeat { uptime_ms: 2 }));
    l.next_frame(3, &mut out);
    assert!(matches!(
        decode(&out).unwrap().1,
        Message::Stroke { bits: 9, .. }
    ));
}
