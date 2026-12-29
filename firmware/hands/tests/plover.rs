//! Plover HID through the scan as the scan task runs it: what is reported, when, and what typing and the brain see.
//!
//! Host-tested only: nothing here has run on a board or against a real Plover.

#![allow(
    clippy::pedantic,
    clippy::nursery,
    clippy::cast_possible_truncation,
    clippy::needless_range_loop
)]

mod util;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::plover::{Mode, encode};
use steno_common::refs::DEFAULT_REFS;
use steno_common::strokecfg::DepthStrokeCfg;
use steno_hands::link::HandsLink;
use steno_hands::scankeys::{Depths, ScanKeys};
use steno_protocol::link::FRAME_LEN;
use util::*;

const SL: &str = "R4C2"; // A: S1-
const W: &str = "R3C3"; // T-
const S: &str = "R4C3"; // K-
const Y: &str = "R3C7"; // *1
const NUM2: &str = "R2C3"; // #2
const JOIN: &str = "R3C6"; // X1

fn set_mode(b: &mut Board, mode: Mode) {
    let mut cfg = b.svc.engine.slot(STENO).unwrap().stroke;
    cfg.plover = mode;
    b.svc.engine.set_stroke(STENO, cfg, false).unwrap();
}

fn steno_board(brain: bool, mode: Mode) -> Board {
    let mut b = Board::in_slot(STENO, brain);
    set_mode(&mut b, mode);
    b.plover.clear();
    b
}

/// Everything the link would send next, as bytes.
fn drain(link: &mut HandsLink, from_ms: u32) -> Vec<[u8; FRAME_LEN]> {
    (0..6)
        .map(|i| {
            let mut f = [0u8; FRAME_LEN];
            link.next_frame(from_ms + i * 5, &mut f);
            f
        })
        .collect()
}

/// A hand's worth of strokes: a stroke, a star, a number, the join key, a held key with another tapped over it.
fn script(b: &mut Board) {
    b.chord(&[SL, W, S]);
    b.tap(Y);
    b.chord(&[NUM2, W]);
    b.tap(JOIN);
    b.set("T1", true);
    b.set("R3C11", true);
    b.set("R3C11", false);
    b.set("T1", false);
    b.chord(&["R4C2", "T2", "R4C12"]);
    b.wait(30);
}

#[test]
fn off_sends_nothing() {
    for brain in [true, false] {
        let mut b = steno_board(brain, Mode::Off);
        script(&mut b);
        assert!(b.plover.is_empty(), "brain {brain}");
        assert_eq!(b.keys.plover_bitmap(), 0);
    }
}

#[test]
fn reports_are_golden_bytes_for_a_stroke_a_star_a_number_and_the_join_keys() {
    // machine mode: nothing else is going on
    let mut b = steno_board(true, Mode::Machine);
    // S- T- K-, pressed in order and let go in reverse: keys 0, 1, 2 are the top bits of byte 1 (Plover reads the
    // 8 bytes as one big-endian number, key 0 the most significant bit)
    b.chord(&[SL, W, S]);
    assert_eq!(
        b.plover,
        [
            [0x50, 0x80, 0, 0, 0, 0, 0, 0, 0],
            [0x50, 0xC0, 0, 0, 0, 0, 0, 0, 0],
            [0x50, 0xE0, 0, 0, 0, 0, 0, 0, 0],
            [0x50, 0xC0, 0, 0, 0, 0, 0, 0, 0],
            [0x50, 0x80, 0, 0, 0, 0, 0, 0, 0],
            [0x50, 0, 0, 0, 0, 0, 0, 0, 0],
        ]
    );
    // the star on Y is *1 (key 9; Plover's big-endian order: byte 2, 0x40)
    b.plover.clear();
    b.tap(Y);
    assert_eq!(
        b.plover,
        [
            [0x50, 0, 0x40, 0, 0, 0, 0, 0, 0],
            [0x50, 0, 0, 0, 0, 0, 0, 0, 0]
        ]
    );
    // the number key 2 is #2 (key 27: byte 4, 0x10)
    b.plover.clear();
    b.tap(NUM2);
    assert_eq!(
        b.plover,
        [
            [0x50, 0, 0, 0, 0x10, 0, 0, 0, 0],
            [0x50, 0, 0, 0, 0, 0, 0, 0, 0]
        ]
    );
    // the join keys: T is X1 (key 38), G is X2 (key 39): byte 5, 0x02 and 0x01
    b.plover.clear();
    b.tap(JOIN);
    b.tap("R4C6");
    assert_eq!(
        b.plover,
        [
            [0x50, 0, 0, 0, 0, 0x02, 0, 0, 0],
            [0x50, 0, 0, 0, 0, 0, 0, 0, 0],
            [0x50, 0, 0, 0, 0, 0x01, 0, 0, 0],
            [0x50, 0, 0, 0, 0, 0, 0, 0, 0],
        ]
    );
}

#[test]
fn no_report_without_a_change() {
    let mut b = steno_board(true, Mode::Mirror);
    b.set(SL, true);
    assert_eq!(b.plover.len(), 1);
    b.wait(500);
    assert_eq!(
        b.plover.len(),
        1,
        "500 scans with the same key down: nothing"
    );
    // a key that is not a steno key changes nothing
    b.set("R6C11", true);
    b.set("R6C11", false);
    assert_eq!(b.plover.len(), 1);
    b.set(SL, false);
    assert_eq!(b.plover.len(), 2);
    b.wait(500);
    assert_eq!(b.plover.len(), 2);
}

#[test]
fn mirror_leaves_the_typing_and_the_brain_untouched() {
    for brain in [true, false] {
        let mut off = steno_board(brain, Mode::Off);
        let mut mirror = steno_board(brain, Mode::Mirror);
        script(&mut off);
        script(&mut mirror);
        assert_eq!(
            off.reports, mirror.reports,
            "brain {brain}: keyboard reports"
        );
        assert_eq!(off.seen, mirror.seen, "brain {brain}");
        assert_eq!(off.consumers, mirror.consumers);
        assert_eq!(off.cmds, mirror.cmds);
        assert_eq!(off.link.pending(), mirror.link.pending(), "brain {brain}");
        assert_eq!(off.keys.dropped, mirror.keys.dropped);
        assert_eq!(
            drain(&mut off.link, off.ms),
            drain(&mut mirror.link, mirror.ms)
        );
        assert!(off.plover.is_empty());
        assert!(!mirror.plover.is_empty(), "brain {brain}: and it reports");
        if brain {
            assert!(mirror.link.pending() > 0, "the brain got its strokes");
            assert!(mirror.seen.is_empty(), "steno keys type nothing");
        } else {
            assert!(
                !mirror.seen.is_empty(),
                "no brain: plain letters, as before"
            );
        }
    }
}

#[test]
fn machine_types_nothing_and_the_brain_gets_no_stroke() {
    for brain in [true, false] {
        let mut b = steno_board(brain, Mode::Machine);
        script(&mut b);
        assert!(b.reports.is_empty(), "brain {brain}: no keyboard report");
        assert!(b.seen.is_empty());
        assert_eq!(b.link.pending(), 0, "brain {brain}: no stroke");
        assert_eq!(b.keys.dropped, 0);
        assert!(!b.plover.is_empty());
        assert_eq!(b.keys.plover_bitmap(), 0, "and everything was let go");
    }
    // keys that are not steno keys still work (Tab: the one that types in the steno profile)
    let mut b = steno_board(true, Mode::Machine);
    b.tap("R3C1");
    assert!(!b.seen.is_empty());
}

#[test]
fn every_report_pairs_up_with_a_key_change_and_the_stream_ends_at_zero() {
    let mut b = steno_board(true, Mode::Mirror);
    script(&mut b);
    let mut last = 0u64;
    for r in &b.plover {
        let now = steno_common::plover::decode(r).unwrap();
        assert_ne!(now, last, "a report is sent only when the bitmap changed");
        last = now;
    }
    assert_eq!(last, 0);
}

#[test]
fn turning_the_mode_off_with_a_key_down_lets_it_go_once() {
    let mut b = steno_board(true, Mode::Mirror);
    b.set(SL, true);
    b.set(W, true);
    assert_eq!(b.plover.last(), Some(&encode(0b11)));
    b.plover.clear();
    set_mode(&mut b, Mode::Off);
    b.scan();
    assert_eq!(b.plover, [encode(0)], "one all-zero report");
    b.wait(20);
    b.set(W, false);
    b.set(SL, false);
    b.wait(20);
    assert_eq!(b.plover, [encode(0)], "and nothing after it");
}

#[test]
fn leaving_steno_with_a_key_down_lets_it_go_and_the_release_sends_nothing_more() {
    for mode in [Mode::Mirror, Mode::Machine] {
        let mut b = steno_board(false, mode);
        b.set(SL, true);
        b.set(W, true);
        assert_eq!(b.plover.last(), Some(&encode(0b11)));
        b.plover.clear();
        // the profile switches at once (a focus change from the host)
        b.focus(TYPING);
        assert_eq!(b.slot(), TYPING);
        assert_eq!(
            b.plover,
            [encode(0)],
            "{mode:?}: the host sees both keys up"
        );
        b.set(SL, false);
        b.set(W, false);
        b.wait(20);
        assert_eq!(b.plover, [encode(0)], "{mode:?}: the releases send nothing");
        // typing works again, and sends no reports
        b.plover.clear();
        b.tap(SL);
        assert!(b.plover.is_empty());
        assert!(!b.seen.is_empty());
    }
}

#[test]
fn a_key_held_when_steno_is_entered_is_reported_only_after_it_has_come_up() {
    let mut b = Board::in_slot(TYPING, false);
    set_mode(&mut b, Mode::Mirror);
    b.set(SL, true);
    b.host(STENO);
    assert_eq!(b.slot(), STENO);
    b.wait(20);
    assert!(
        b.plover.is_empty(),
        "held through the switch: no half stroke"
    );
    b.set(W, true);
    assert_eq!(b.plover, [encode(0b10)], "only the key pressed in steno");
    b.set(W, false);
    b.set(SL, false);
    b.plover.clear();
    b.set(SL, true);
    assert_eq!(b.plover, [encode(0b1)]);
}

#[test]
fn leaving_machine_mode_with_a_key_held_does_not_type_it() {
    let mut b = steno_board(false, Mode::Machine);
    b.set(SL, true);
    assert!(b.seen.is_empty());
    set_mode(&mut b, Mode::Off);
    b.wait(20);
    assert!(
        b.seen.is_empty(),
        "the held key stays out until it is let go"
    );
    b.set(SL, false);
    b.set(SL, true);
    b.set(SL, false);
    assert!(!b.seen.is_empty(), "then it types again");
}

#[test]
fn the_boot_protocol_and_calibration_report_nothing_and_let_go() {
    let mut b = steno_board(false, Mode::Mirror);
    b.set(SL, true);
    b.plover.clear();
    b.boot_protocol = true;
    b.scan();
    assert_eq!(b.plover, [encode(0)]);

    // calibration takes every key
    let mut link = util::link(true);
    let mut sk = ScanKeys::new();
    let mut keys = [false; NUM_KEYS];
    keys[key_index(SL).unwrap()] = true;
    sk.scan_plover(&mut link, true, false, keys, None, Mode::Mirror, 2);
    assert_eq!(sk.take_plover(), Some(encode(1)));
    sk.scan_plover(&mut link, true, true, keys, None, Mode::Mirror, 3);
    assert_eq!(sk.take_plover(), Some(encode(0)));
    sk.scan_plover(&mut link, true, true, keys, None, Mode::Mirror, 4);
    assert_eq!(sk.take_plover(), None);
}

fn on() -> DepthStrokeCfg {
    let mut c = DepthStrokeCfg::OFF;
    c.enabled = true;
    c
}

/// One scan with `depth` (the keys the rapid-trigger engine says are down: 90 % and deeper).
fn step(
    sk: &mut ScanKeys,
    link: &mut HandsLink,
    mode: Mode,
    cfg: &DepthStrokeCfg,
    depth: &[u16; NUM_KEYS],
    ms: u32,
) -> Option<u64> {
    let mut keys = [false; NUM_KEYS];
    for i in 0..NUM_KEYS {
        keys[i] = depth[i] >= 900;
    }
    let d = Depths {
        depth,
        cfg,
        refs: &DEFAULT_REFS,
        now_us: ms * 1000,
        actuation: &[600; NUM_KEYS],
    };
    sk.scan_plover(link, true, false, keys, Some(d), mode, ms);
    sk.take_plover()
        .map(|r| steno_common::plover::decode(&r).unwrap())
}

/// Two keys down together, S lifted at 70 ms and T held on to 160 ms: the depth-stroke engine commits the stroke at
/// the first lift and reads both keys as up; the 90 % state still has T down until 160 ms. Returns every bitmap
/// reported, with the time.
fn run_hand(mode: Mode, cfg: &DepthStrokeCfg, brain: bool) -> (Vec<(u32, u64)>, usize) {
    let mut link = util::link(brain);
    let mut sk = ScanKeys::new();
    let mut depth = [0u16; NUM_KEYS];
    let (s, t) = (key_index("R4C2").unwrap(), key_index("R3C3").unwrap());
    let mut out = Vec::new();
    for ms in 1..=5 {
        step(&mut sk, &mut link, mode, cfg, &depth, ms);
    }
    for ms in 6..300u32 {
        let t_ms = ms - 6;
        let ramp = |t0: u32, end: u32| -> u16 {
            if t_ms < t0 {
                0
            } else if t_ms < t0 + 8 {
                ((t_ms - t0) * 125).min(1000) as u16
            } else if t_ms < end {
                1000
            } else if t_ms < end + 8 {
                (1000 - (t_ms - end) * 125) as u16
            } else {
                0
            }
        };
        depth[s] = ramp(0, 70);
        depth[t] = ramp(3, 160);
        if let Some(b) = step(&mut sk, &mut link, mode, cfg, &depth, ms) {
            out.push((t_ms, b));
        }
    }
    (out, link.pending())
}

#[test]
fn the_key_state_is_the_depth_engines_when_depth_strokes_are_on_and_the_90_percent_state_when_off()
{
    // S (A) = S1- (bit 0), T = T- (bit 1)
    let (s2, t) = (1u64 << 0, 1u64 << 1);
    // depth strokes off: the 90 % keys, so T stays down after S lifts
    let (off, _) = run_hand(Mode::Mirror, &DepthStrokeCfg::OFF, true);
    let bitmaps: Vec<u64> = off.iter().map(|x| x.1).collect();
    assert_eq!(bitmaps, [s2, s2 | t, t, 0], "{off:?}");
    // depth strokes on: both keys arrive, the first lift commits the stroke and reads every key as up at once
    let (on_, pending) = run_hand(Mode::Mirror, &on(), true);
    let bitmaps: Vec<u64> = on_.iter().map(|x| x.1).collect();
    assert_eq!(bitmaps, [s2, s2 | t, 0], "{on_:?}");
    let commit = on_.last().unwrap().0;
    assert!((70..=78).contains(&commit), "at the lift, at {commit} ms");
    assert_eq!(pending, 1, "and the brain got the one stroke it always did");
    // the same in machine mode, and with no brain (the engine runs for the report alone)
    for (mode, brain) in [
        (Mode::Machine, true),
        (Mode::Machine, false),
        (Mode::Mirror, false),
    ] {
        let (r, pending) = run_hand(mode, &on(), brain);
        let bitmaps: Vec<u64> = r.iter().map(|x| x.1).collect();
        assert_eq!(bitmaps, [s2, s2 | t, 0], "{mode:?} brain {brain}: {r:?}");
        assert_eq!(pending, 0, "{mode:?} brain {brain}: no stroke to the brain");
        let (r, _) = run_hand(mode, &DepthStrokeCfg::OFF, brain);
        let bitmaps: Vec<u64> = r.iter().map(|x| x.1).collect();
        assert_eq!(
            bitmaps,
            [s2, s2 | t, t, 0],
            "{mode:?} brain {brain} depth off"
        );
    }
}

#[test]
fn depth_strokes_with_mirror_send_the_brain_what_they_always_did() {
    let (_, with_mirror) = run_hand(Mode::Mirror, &on(), true);
    let (_, without) = run_hand(Mode::Off, &on(), true);
    assert_eq!(with_mirror, without);
    assert_eq!(without, 1);
}

/// The capture's stroke map (what the brain gets) and the Plover HID table name the same keys, and the same steno key
/// on each.
#[test]
fn the_table_agrees_with_the_capture_map() {
    use steno_common::plover::{BIT_NAMES, bit_of, is_key};
    use steno_hands::capture::{StenoMap, bit};
    for i in 0..NUM_KEYS {
        assert_eq!(StenoMap::LYK.is_steno(i), is_key(i), "{}", id(i));
        let (Some(b), stroke) = (bit_of(i), StenoMap::LYK.bits(i)) else {
            continue;
        };
        let name = BIT_NAMES[usize::from(b)];
        let want = match name {
            "S1-" | "S2-" => bit::S,
            "*1" | "*2" => bit::STAR,
            "X1" | "X2" => bit::JOIN,
            "X3" => bit::SCHWA,
            n if n.starts_with('#') => bit::NUM,
            "T-" => bit::T,
            "K-" => bit::K,
            "P-" => bit::P,
            "W-" => bit::W,
            "H-" => bit::H,
            "R-" => bit::R,
            "A-" => bit::A,
            "O-" => bit::O,
            "-E" => bit::E,
            "-U" => bit::U,
            "-F" => bit::RF,
            "-R" => bit::RR,
            "-P" => bit::RP,
            "-B" => bit::RB,
            "-L" => bit::RL,
            "-G" => bit::RG,
            "-T" => bit::RT,
            "-S" => bit::RS,
            "-D" => bit::RD,
            "-Z" => bit::RZ,
            n => panic!("{n}"),
        };
        assert_eq!(stroke, want, "{} is {name}", id(i));
    }
}
