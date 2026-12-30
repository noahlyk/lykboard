//! First-up with time: keys down and up at their own times on the whole chain (`sim`: the F723's scan and capture, the
//! link, the brain, the typer, a host), as keymux's engine makes strokes of them (`keymux/src/steno/engine.rs`,
//! `send_early_tests.rs`): a stroke whose entry carries `{:firstup}` goes when its first key comes up, with
//! `except=KEYS` when the first key outside KEYS does, the keys still down stay in the chord, and none of it depends on
//! how long the brain took to answer. `tools/steno-diff` (`firstup`) holds the same chain to keymux's own engine with
//! the owner's dictionaries.

#![allow(clippy::cast_possible_truncation)]

mod sim;

use sim::{Inject, Sim, Timing};
use steno_brain_core::session::Identity;
use steno_brain_core::steno::{Brain, Solver};
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::layout::Layout;

/// Glued letters with the star exempt, arrows on a held right hand, a plain first-up stroke and plain words.
const DICT: &str = r#"{"A*": "{:firstup:except=*}{&a}", "PW*": "{:firstup:except=*}{&b}", "KR*": "{:firstup:except=*}{&c}",
    "K-LGTS": "{:firstup:except=-LGTS}{#Left}", "W-LGTS": "{:firstup:except=-LGTS}{#Right}",
    "KW-LGTS": "{:firstup:except=-LGTS}{#Up}", "PW-FP": "x{:firstup}", "KAT": "cat", "TKOG": "dog"}"#;

fn brain() -> Brain<'static> {
    let (entries, bad) = steno_engine::dict::json::read(DICT, &Layout::lyk()).unwrap();
    assert_eq!(bad, 0);
    let mut b = Builder::new();
    b.add_table(entries);
    let image: &'static [u8] = Box::leak(b.finish(1).into_boxed_slice());
    Brain::new(PackedDict::open(image, true).unwrap(), Solver::new(None))
}

const ID: Identity<'static> = Identity {
    caps: steno_brain_core::caps(true, false) | steno_protocol::link::caps::READY_LINE,
    slot: 0,
    blob_id: 0,
    dict_version: 1,
    fw: "t",
    have_dict: true,
};

fn bits(stroke: &str) -> u32 {
    Layout::lyk().parse_stroke(stroke).unwrap()
}

fn keys(stroke: &str) -> Vec<usize> {
    Sim::keys_of(bits(stroke)).unwrap()
}

/// A timeline being written: `(us, key, down)`.
#[derive(Default)]
struct Line {
    us: u64,
    events: Vec<(u64, usize, bool)>,
}

impl Line {
    /// The keys of `stroke` down or up, `gap_us` after each.
    fn set(&mut self, stroke: &str, down: bool, gap_us: u64) -> &mut Self {
        for key in keys(stroke) {
            self.events.push((self.us, key, down));
            self.us += gap_us;
        }
        self
    }

    const fn wait(&mut self, us: u64) -> &mut Self {
        self.us += us;
        self
    }

    /// Down, held, up.
    fn tap(&mut self, stroke: &str, held_us: u64) -> &mut Self {
        self.set(stroke, true, 2_000)
            .wait(held_us)
            .set(stroke, false, 2_000)
    }
}

fn board(timing: Timing) -> Sim<'static> {
    let mut sim = Sim::new(brain(), ID, timing, Inject::default());
    sim.trace = Some(Vec::new());
    sim
}

/// The strokes the F723 sent, as bits.
fn sent(sim: &Sim<'_>) -> Vec<u32> {
    sim.sent.iter().map(|s| s.1).collect()
}

/// First-up questions the brain got.
fn questions(sim: &Sim<'_>) -> usize {
    sim.trace
        .as_ref()
        .unwrap()
        .iter()
        .filter(|line| line.contains("brain in") && line.contains("KeyUp"))
        .count()
}

#[test]
fn letters_go_one_a_tap_while_the_star_is_held() {
    let mut sim = board(Timing::default());
    let mut line = Line::default();
    line.set("*", true, 0).wait(30_000);
    line.tap("A", 30_000).wait(40_000);
    line.tap("PW", 30_000).wait(40_000);
    line.tap("KR", 30_000).wait(40_000);
    sim.play(&line.events);
    sim.run_for(30_000);
    assert_eq!(sim.host.text(), "abc", "typed with the star still down");
    assert_eq!(sent(&sim), [bits("A*"), bits("PW*"), bits("KR*")]);
    // Letting go of the star alone sends nothing
    let mut up = Line::default();
    up.set("*", false, 0);
    sim.play(&up.events);
    assert!(sim.settle(1_000_000));
    assert_eq!(sim.host.text(), "abc");
    assert_eq!(sim.sent.len(), 3);
    assert!(sim.check().clean());
}

#[test]
fn a_letter_goes_at_its_first_key_up_and_the_star_coming_up_first_sends_nothing() {
    let mut sim = board(Timing::default());
    let mut line = Line::default();
    // The star first: nothing, the chord keeps waiting; then one letter key: the stroke, at once
    line.set("PW*", true, 2_000).wait(40_000);
    line.set("*", false, 0).wait(40_000);
    sim.play(&line.events);
    sim.run_for(30_000);
    assert_eq!(sim.sent.len(), 0, "an exempt key coming up sends nothing");
    let mut rest = Line::default();
    rest.set("P", false, 0);
    sim.play(&rest.events);
    let at = sim.us;
    sim.run_for(30_000);
    assert_eq!(sent(&sim), [bits("PW*")]);
    assert!(
        sim.made[0] - at < 4_000,
        "sent when the key came up (a link round trip later): {} us",
        sim.made[0] - at
    );
    assert_eq!(sim.host.text(), "b");
    // The key still down makes no stroke of its own when it comes up
    let mut last = Line::default();
    last.set("W", false, 0);
    sim.play(&last.events);
    assert!(sim.settle(1_000_000));
    assert_eq!(sim.sent.len(), 1);
}

#[test]
fn a_held_base_and_the_same_key_tapped_again_is_asked_about_once() {
    let mut sim = board(Timing::default());
    let mut line = Line::default();
    line.set("-LGTS", true, 3_000).wait(40_000);
    for _ in 0..4 {
        line.tap("K", 25_000).wait(350_000);
    }
    line.tap("W", 25_000).wait(60_000);
    line.set("-LGTS", false, 3_000);
    sim.play(&line.events);
    assert!(sim.settle(1_000_000));
    let (left, right) = (bits("K-LGTS"), bits("W-LGTS"));
    assert_eq!(sent(&sim), [left, left, left, left, right]);
    // Once for each chord: the answer says which keys send it, and the F723 goes by that while it is the chord held
    assert_eq!(questions(&sim), 2);
    let taps = &sim.host.taps;
    assert_eq!(taps.len(), 5, "{taps:?}");
    assert!(sim.check().clean());
}

#[test]
fn a_stroke_without_the_marker_is_asked_about_once_and_goes_when_every_key_is_up() {
    let mut sim = board(Timing::default());
    let mut line = Line::default();
    line.set("KAT", true, 2_000).wait(40_000);
    line.set("K", false, 0).wait(20_000);
    sim.play(&line.events);
    sim.run_for(20_000);
    assert_eq!(sim.sent.len(), 0);
    let mut rest = Line::default();
    rest.set("A", false, 300).set("-T", false, 0);
    sim.play(&rest.events);
    let at = sim.us;
    assert!(sim.settle(1_000_000));
    assert_eq!(sent(&sim), [bits("KAT")]);
    assert!(
        sim.made[0] - at < 1_000,
        "no answer to wait for at the last key"
    );
    assert_eq!(questions(&sim), 1);
    assert_eq!(sim.host.text(), "cat");
}

/// Rolled: the next keys go down while the last come up, a key tapped twice, a base key lifted and pressed again.
fn rolled() -> Vec<(u64, usize, bool)> {
    let mut line = Line::default();
    line.set("-LGTS", true, 1_500).wait(20_000);
    line.set("K", true, 0).wait(15_000);
    // K up and W down half a millisecond apart, then W up and K down again
    line.set("K", false, 0).wait(500);
    line.set("W", true, 0).wait(9_000);
    line.set("W", false, 0).wait(700);
    line.set("K", true, 0).wait(4_000);
    line.set("W", true, 0).wait(6_000);
    line.set("K", false, 0).wait(900);
    line.set("W", false, 0).wait(3_000);
    // A base key lets go and comes back between two taps
    line.set("-S", false, 0).wait(2_000);
    line.set("K", true, 0).wait(1_000);
    line.set("-S", true, 0).wait(5_000);
    line.set("K", false, 0).wait(400);
    line.set("K", true, 0).wait(3_000);
    line.set("K", false, 0).wait(8_000);
    line.set("-LGTS", false, 600).wait(30_000);
    // And a plain first-up stroke right after, its keys rolled into a word's
    line.set("PW-FP", true, 800).wait(10_000);
    line.set("-P", false, 0).wait(300);
    line.set("KAT", true, 700).wait(5_000);
    line.set("PW-F", false, 400).wait(9_000);
    line.set("KAT", false, 500);
    line.events
}

#[test]
fn the_strokes_do_not_depend_on_how_long_the_brain_takes_to_answer() {
    let run = |frame_us: u64| {
        let mut sim = board(Timing::default());
        sim.timing.frame_us = frame_us;
        sim.play(&rolled());
        assert!(sim.settle(5_000_000));
        assert!(sim.check().clean(), "{:?}", sim.check());
        (sent(&sim), sim.host.taps.clone())
    };
    let fast = run(Timing::default().frame_us);
    assert!(fast.0.len() >= 6, "{:x?}", fast.0);
    // Every frame holds the brain's loop for 3, 12 and 25 ms: the answers come after the next keys
    for frame_us in [3_000, 12_000, 25_000] {
        let slow = run(frame_us);
        assert_eq!(slow.0, fast.0, "{frame_us} us a frame");
        assert_eq!(slow.1, fast.1, "{frame_us} us a frame");
    }
}

#[test]
fn a_brain_that_does_not_answer_holds_the_strokes_up_once() {
    let mut sim = board(Timing::default());
    sim.restart_brain(1_500_000);
    let mut line = Line::default();
    for _ in 0..3 {
        line.tap("KAT", 30_000).wait(100_000);
    }
    sim.play(&line.events);
    assert!(sim.settle(10_000_000));
    assert_eq!(sent(&sim), [bits("KAT"); 3]);
    assert_eq!(sim.check().strokes_dropped, 0);
}
