//! The F723's steno side on the host: capture, typing, key combinations, the link's state, the mode switch.

#![allow(clippy::format_push_string, clippy::range_plus_one)]

use steno_common::hid::{NkroReport, key as k};
use steno_common::keytable::key_index;
use steno_hands::capture::{Capture, StenoMap, bit};
use steno_hands::combo;
use steno_hands::link::{
    Event, HOLD_FOR_BRAIN_MS, HandsLink, LOST_MS, MAYBE_READ_MS, RESEND_MS, TRIES,
};
use steno_hands::mode::{Mode, ModeSwitch};
use steno_hands::typing::{Typer, ascii_key};
use steno_hands::unicode::{Env, Mode as UnicodeMode};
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
    let mut t = Typer::new();
    t.text("Hello, World! (aa) 42_{x}").unwrap();
    let (reports, _) = drain(&mut t);
    assert_eq!(typed(&reports), "Hello, World! (aa) 42_{x}");
    // Every key goes up before the next goes down: the "aa" is two taps
    let keys = |r: &NkroReport| r.usages().filter(|&u| !k::is_modifier(u)).count();
    assert!(
        reports
            .windows(2)
            .all(|w| keys(&w[0]) == 0 || keys(&w[1]) == 0)
    );
    // A shifted key comes up a report before its Shift, as a hand lets go
    for w in reports.windows(2) {
        if keys(&w[0]) > 0 && w[0].contains(k::LSHIFT) {
            assert!(keys(&w[1]) == 0 && w[1].contains(k::LSHIFT), "{w:?}");
        }
    }
    assert_eq!(
        reports.last().unwrap().usages().count(),
        0,
        "ends with every key up"
    );
}

/// What a host remapper with a mod-tap on `A` (keymux's `MT(KC_A, KC_LGUI)`, the owner's home-row mods) types
/// from the reports: it holds `A` back at its press and types it at its release, with the Shift the host has then.
/// The kernel reports a release of Shift and `A` together Shift first (the modifier byte leads the report).
fn through_mod_tap(reports: &[NkroReport]) -> String {
    let mut out = String::new();
    let mut last = NkroReport::default();
    for r in reports {
        let shift = r.contains(k::LSHIFT);
        for u in last
            .usages()
            .filter(|&u| !k::is_modifier(u) && !r.contains(u))
        {
            if u == k::A {
                out.push(if shift { 'A' } else { 'a' });
            }
        }
        for u in r
            .usages()
            .filter(|&u| !k::is_modifier(u) && !last.contains(u))
        {
            if u != k::A {
                let c = (0u8..128).find(|&c| {
                    ascii_key(c).is_some_and(|x| x & 0x7F == u && (x & 0x80 != 0) == shift)
                });
                out.push(c.map_or('?', char::from));
            }
        }
        last = *r;
    }
    out
}

#[test]
fn a_capital_survives_a_host_mod_tap_on_its_key() {
    let mut t = Typer::new();
    t.text(" A- AO-EU a").unwrap();
    let (reports, _) = drain(&mut t);
    assert_eq!(through_mod_tap(&reports), " A- AO-EU a");
}

/// `text` through the paced typer, eight scans a millisecond and every report taken at once: the scan each new
/// report came at, and the report.
fn paced(t: &mut Typer, text: &str) -> Vec<(u32, NkroReport)> {
    t.text(text).unwrap();
    let mut changes: Vec<(u32, NkroReport)> = Vec::new();
    for scan in 0..400_000u32 {
        match t.poll_paced(true, scan / 8) {
            Some((r, _)) => {
                if changes.last().map_or_else(NkroReport::default, |c| c.1) != r {
                    changes.push((scan, r));
                }
            }
            None if t.idle() => break,
            None => {}
        }
    }
    assert!(t.idle());
    changes
}

#[test]
fn paced_typing_gives_the_same_reports_in_the_same_order() {
    for text in [
        "AO- a",
        "the Quick brown fff ssss Jumps over lazzy dogs 00112 xX ",
    ] {
        let mut fast = Typer::new();
        fast.text(text).unwrap();
        let (mut want, _) = drain(&mut fast);
        want.dedup();
        let changes = paced(&mut Typer::new(), text);
        let got: Vec<NkroReport> = changes.iter().map(|&(_, r)| r).collect();
        assert_eq!(got, want);
        assert_eq!(typed(&got), text);
    }
}

#[test]
fn a_short_word_is_typed_at_the_scan_rate() {
    // Seven characters fit the host's budget: fourteen reports in fourteen scans, under 2 ms
    let changes = paced(&mut Typer::new(), " steno ");
    assert_eq!(changes.len(), 14);
    assert!(changes.last().unwrap().0 - changes[0].0 < 16, "{changes:?}");
}

#[test]
fn paced_typing_never_sends_more_than_the_host_keeps_unread() {
    use steno_hands::typing::{HOST_EVENTS, host_events};
    // Small letters, capitals (the dearest: two keys go down in one report), and both with runs
    let long = "the quick brown fox jumps over the lazy dog, aaa bbb 0011! ".repeat(4);
    let capitals = "ABCDEFGH IJKLMNOP QRSTUVWX YZ AAAA BBBB ".repeat(4);
    for text in [
        long.as_str(),
        capitals.as_str(),
        "aAaAaAaA bBbBbBbB cCcCcCcC dDdD ",
    ] {
        let changes = paced(&mut Typer::new(), text);
        let mut before = NkroReport::default();
        let cost: Vec<(u32, u16)> = changes
            .iter()
            .map(|&(scan, r)| {
                let e = host_events(&before, &r);
                before = r;
                (scan, e)
            })
            .collect();
        // Any 15 ms (120 scans), from every report on
        let worst = (0..cost.len())
            .map(|i| {
                cost[i..]
                    .iter()
                    .take_while(|c| c.0 < cost[i].0 + 120)
                    .map(|c| c.1)
                    .sum::<u16>()
            })
            .max()
            .unwrap();
        assert!(worst <= HOST_EVENTS, "{worst} events in 15 ms");
        // And no slower than it must be: at least 40 events in every full 16 ms of a long text
        let total: u32 = cost.iter().map(|c| u32::from(c.1)).sum();
        let ms = (cost.last().unwrap().0 - cost[0].0) / 8;
        assert!(total * 16 >= 40 * ms, "{total} events in {ms} ms");
    }
}

#[test]
fn a_wait_still_takes_a_millisecond_a_report() {
    // A character US QWERTY lacks, entered with Ctrl+Shift+U: the host needs its moments (`unicode::SETTLE`)
    let env = Env {
        mode: UnicodeMode::Linux,
        ..Typer::new().env
    };
    let mut fast = Typer::new();
    fast.env = env;
    fast.text("é").unwrap();
    let (reports, _) = drain(&mut fast);
    // Reports that change nothing are the waits
    let waits = u32::try_from(reports.windows(2).filter(|w| w[0] == w[1]).count()).unwrap();
    assert!(waits >= 10, "{waits}");
    let mut t = Typer::new();
    t.env = env;
    t.text("é").unwrap();
    let (mut first, mut last) = (None, 0);
    for scan in 0..80_000u32 {
        match t.poll_paced(true, scan / 8) {
            Some(_) => {
                first.get_or_insert(scan);
                last = scan;
            }
            None if t.idle() => break,
            None => {}
        }
    }
    let ms = (last - first.unwrap()) / 8;
    assert!(ms >= waits, "{ms} ms for {waits} reports of waiting");
    assert!(
        ms <= waits + 20,
        "{ms} ms: the keys between the waits go at the scan rate"
    );
}

#[test]
fn backspaces_come_first_and_erase() {
    let mut t = Typer::new();
    t.text("cat").unwrap();
    t.backspaces(2).unwrap();
    t.text("ar").unwrap();
    let (reports, _) = drain(&mut t);
    assert_eq!(typed(&reports), "car");
}

#[test]
fn media_key_combinations_are_consumer_controls() {
    use steno_common::hid::consumer;
    let mut t = Typer::new();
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
        let mut t = Typer::new();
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
    let mut t = Typer::new();
    t.text("ab").unwrap();
    // Nothing is ever taken: after a while the typer gives up (the text is dropped, the queue empty) ...
    for _ in 0..100_000 {
        let _ = t.poll(false);
    }
    assert_eq!(t.queued(), 0);
    assert!(t.take_dropped(), "the brain is told");
    // ... and once the host takes reports again, everything goes up and the typer is idle
    let mut last = None;
    while let Some((r, _)) = t.poll(true) {
        last = Some(r);
    }
    assert_eq!(last, Some(steno_common::hid::NkroReport::default()));
    assert!(t.idle());
}

#[test]
fn backspaces_count_what_the_typer_put_on_screen() {
    // Characters spelled out take several backspaces, dropped ones none (the brain counts characters)
    let mut t = Typer::new();
    t.text("a\u{2026}b\u{2014}c\u{a9}d").unwrap();
    t.backspaces(3).unwrap(); // d, (c), c
    t.text("!").unwrap();
    assert_eq!(typed(&drain(&mut t).0), "a...b--!");

    let mut t = Typer::new();
    t.text("x\u{20ac}y").unwrap(); // no spelling for the euro sign: nothing typed
    t.backspaces(2).unwrap(); // y and the euro sign
    assert_eq!(typed(&drain(&mut t).0), "x");

    // One character on screen each: keymux's and Ctrl+Shift+U's
    let mut t = Typer::new();
    t.env = Env {
        keymux: true,
        mode: UnicodeMode::Ascii,
        ..Env::default()
    };
    t.text("a\u{e9}b").unwrap();
    t.backspaces(2).unwrap();
    let n = drain(&mut t)
        .0
        .iter()
        .filter(|r| r.contains(k::BACKSPACE))
        .count();
    assert_eq!(n, 2, "one backspace each");

    // Beyond what it remembers, one backspace each; a cleared typer forgets
    let mut t = Typer::new();
    t.backspaces(2).unwrap();
    assert_eq!(t.queued(), 2);
}

#[test]
fn a_full_queue_says_so() {
    let mut t = Typer::new();
    let long = "x".repeat(steno_hands::typing::QUEUE + 1);
    assert!(t.text(&long).is_err());
    t.reset();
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

    let mut t = Typer::new();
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
    // The stroke goes out and is never acknowledged, and nothing at all comes back: a stalled brain is not lost for
    // want of an ack after a few tries, only by its silence
    let mut t = 1;
    for _ in 0..TRIES + 1 {
        l.next_frame(t, &mut out);
        t += RESEND_MS;
    }
    assert!(l.alive(t), "lost after {t} ms: a stall, not a lost brain");
    while l.alive(t) {
        l.next_frame(t, &mut out);
        t += RESEND_MS;
    }
    assert!(t >= LOST_MS, "lost at {t} ms");
    l.next_frame(t, &mut out);
    // The stroke that went out may have been read: never handed to keymux (it would be typed twice), only the one
    // that never left; it waits for the brain, and is dropped once it is old
    assert_eq!(l.take_unsent(t), Some(2));
    assert_eq!(l.take_unsent(t), None);
    assert_eq!(l.pending(), 1);
    assert_eq!(l.take_stale(t), None);
    // a brain lost for longer than any stall restarted: then the stroke goes to keymux too
    assert_eq!(l.take_unsent(t + MAYBE_READ_MS), Some(1));
    assert_eq!(l.pending(), 0);
    // (a brain that never comes back: the strokes it was kept for are dropped once old)
    l.stroke(3, 0, t);
    assert_eq!(l.take_stale(t + HOLD_FOR_BRAIN_MS), Some(3));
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
    // The board keeps clocking (a heartbeat every 100 ms) and hears nothing
    let mut t = 0;
    while t + 100 < LOST_MS {
        t += 100;
        l.next_frame(t, &mut out);
    }
    assert!(l.alive(LOST_MS - 1));
    assert!(!l.alive(LOST_MS));
    // A board that clocked nothing for a while (stalled itself) does not count that as the brain's silence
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
    assert!(l.alive(2_000), "stalled 2 s: not the brain's silence");
    l.next_frame(2_000, &mut out);
    assert!(l.alive(2_001));
    let mut t = 2_000;
    while t + 100 < 2_000 + LOST_MS {
        t += 100;
        l.next_frame(t, &mut out);
    }
    assert!(
        !l.alive(2_000 + LOST_MS),
        "clocked again and silent for LOST_MS: lost"
    );
}

#[test]
fn a_first_up_question_goes_before_what_waits_and_only_the_newest() {
    let mut l = HandsLink::new(b"x", 0);
    let mut out = [0u8; FRAME_LEN];
    l.next_frame(0, &mut out);
    let h = decode(&out).unwrap().0;
    let hello = Message::HelloReply {
        caps: steno_protocol::link::caps::ENGINE,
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
    l.on_frame(2, &reply(2, h.seq, &Message::Heartbeat { uptime_ms: 2 }));
    // It goes before a stroke that was made first (the answer does not depend on what the brain has read)
    assert!(l.stroke(5, 0, 2));
    assert!(l.key_up(9, 1));
    assert_eq!(l.asking(), Some((9, 1)));
    l.next_frame(3, &mut out);
    let (h, m) = decode(&out).unwrap();
    assert_eq!(
        m,
        Message::KeyUp {
            stroke: 9,
            released: 1
        }
    );
    l.on_frame(3, &reply(3, h.seq, &Message::Heartbeat { uptime_ms: 3 }));
    // A question still waiting when its chord is a stroke is dropped
    assert!(l.key_up(9, 2));
    assert!(l.stroke(9, 0, 4));
    assert_eq!(l.asking(), None);
    l.next_frame(4, &mut out);
    assert!(matches!(
        decode(&out).unwrap().1,
        Message::Stroke { bits: 5, .. }
    ));
}

#[test]
fn a_busy_brain_is_waited_for_and_its_silence_while_busy_does_not_count() {
    use steno_hands::link::{PATIENT_RESEND_MS, PATIENT_TRIES};
    use steno_protocol::link::flags;
    let busy = |seq: u16, ack: u16| {
        let mut f = [0u8; FRAME_LEN];
        Message::Heartbeat { uptime_ms: 1 }
            .encode(
                Header {
                    seq,
                    ack,
                    flags: flags::BUSY,
                },
                &mut f,
            )
            .unwrap();
        f
    };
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
    // A stroke the brain acknowledges with its busy flag: it reads it slowly
    assert!(l.stroke(1, 0, 0));
    l.next_frame(1, &mut out);
    let first = decode(&out).unwrap().0.seq;
    l.on_frame(2, &busy(1, first));
    assert!(l.brain_busy());
    // The next stroke goes out and the busy brain hears nothing for 1.5 s: resent at the patient pace, never lost
    assert!(l.stroke(2, 0, 3));
    let mut t = 3;
    let mut sends = 0;
    while t < 1_500 {
        if l.wants_transfer(t) {
            l.next_frame(t, &mut out);
            if matches!(decode(&out).unwrap().1, Message::Stroke { bits: 2, .. }) {
                sends += 1;
            }
        }
        assert!(l.alive(t), "lost at {t} ms");
        t += 1;
    }
    assert!(
        sends <= 1_500 / PATIENT_RESEND_MS as usize + 1,
        "{sends} sends"
    );
    assert!(
        sends > TRIES as usize,
        "more sends than a brain not busy is given"
    );
    // Done: a frame without the flag, the stroke not yet acknowledged. Those sends do not count: the stroke is sent
    // again at the usual pace, the brain is not lost
    l.on_frame(t, &reply(2, first, &Message::Heartbeat { uptime_ms: 2 }));
    assert!(!l.brain_busy());
    for _ in 0..2 {
        t += RESEND_MS;
        l.next_frame(t, &mut out);
        assert!(l.alive(t));
    }
    // And a busy brain that never answers again is lost once the patient tries are used up
    let mut l = HandsLink::new(b"x", 0);
    l.next_frame(0, &mut out);
    let h = decode(&out).unwrap().0;
    l.on_frame(0, &reply(1, h.seq, &hello));
    l.stroke(1, 0, 0);
    l.next_frame(1, &mut out);
    let first = decode(&out).unwrap().0.seq;
    l.on_frame(2, &busy(1, first));
    l.stroke(2, 0, 3);
    let mut t = 3;
    while l.alive(t) && t < 10_000 {
        l.next_frame(t, &mut out);
        t += 1;
    }
    assert!(!l.alive(t));
    assert!(
        t >= u32::from(PATIENT_TRIES) * PATIENT_RESEND_MS,
        "lost at {t} ms"
    );
}

#[test]
fn a_brain_that_answers_but_never_takes_a_stroke_is_lost_after_the_tries() {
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
    l.stroke(1, 0, 0);
    // Every send is answered by a heartbeat that does not acknowledge it: the sessions are out of step
    let mut t = 1;
    for up in 1..=u32::from(TRIES) + 1 {
        l.next_frame(t, &mut out);
        l.on_frame(
            t + 1,
            &reply(1, h.seq, &Message::Heartbeat { uptime_ms: up }),
        );
        t += RESEND_MS;
    }
    l.next_frame(t, &mut out);
    assert!(!l.alive(t), "out of tries while heard: start again");
    assert!(t < LOST_MS);
}

#[test]
fn a_brain_that_stalls_in_the_middle_of_an_answer_leaves_no_key_down() {
    // The first piece of an answer is typed, then the brain says nothing for 1.5 s (a slow solver reading) before
    // the rest: every key is up in the meantime, so the host has nothing to repeat
    let mut t = Typer::new();
    t.text("hel").unwrap();
    let mut last = None;
    let mut ms = 0u32;
    while ms < 1_500 {
        if let Some((r, _)) = t.poll_paced(true, ms) {
            last = Some(r);
        } else {
            assert!(t.idle());
        }
        ms += 1;
    }
    let last = last.expect("typed");
    assert_eq!(last.usages().count(), 0, "a key left down: {last:?}");
    assert_eq!(last.0[0], 0, "a modifier left down");
    t.text("lo").unwrap();
    let (reports, _) = drain(&mut t);
    assert_eq!(reports.last().map(|r| r.usages().count()), Some(0));
}
