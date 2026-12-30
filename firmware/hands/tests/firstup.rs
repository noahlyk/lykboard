//! The capture's strokes against keymux's engine logic, whatever the brain's answers take.
//!
//! The reference is keymux's `StenoEngine` around its `ChordState` (`keymux/src/steno/engine.rs`: `press_bits`,
//! `release_bits`, `sent_early`, `repeat_tick`, with lyk's sticky `+` mod), written out here with the dictionary at
//! hand: it decides at once. The capture asks ([`Capture::take_question`]) and gets its answers a random while
//! later, with or without the entry's rule; the strokes, their kinds and their times must be the same.

#![allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]

use steno_common::keytable::NUM_KEYS;
use steno_hands::capture::{
    Capture, DOUBLE_TAP_MS, REPEAT_DELAY_MS, REPEAT_RATE_MS, StenoMap, bit,
};
use steno_hands::chord::ChordState;
use steno_protocol::link::{FirstUp, repeat};

struct Rng(u64);

impl Rng {
    const fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

/// A made-up dictionary: about a third of the strokes are sent early, half of those with exempt keys.
fn rule(stroke: u32) -> Option<u32> {
    let h = u64::from(stroke).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 40;
    match h % 6 {
        0 => Some(0),
        1 => Some(stroke & (h >> 3) as u32),
        _ => None,
    }
}

type Stroke = (u32, u8, u32);

/// keymux's engine, deciding at once.
#[derive(Default)]
struct Engine {
    chord: ChordState,
    down: Vec<usize>,
    last: Option<(u32, u32)>,
    arming: Option<(u32, u32)>,
    repeating: Option<(u32, u32)>,
    out: Vec<Stroke>,
}

impl Engine {
    fn tick_to(&mut self, ms: u32) {
        loop {
            if let Some((stroke, since)) = self.arming {
                let due = since + REPEAT_DELAY_MS;
                if due <= ms && self.chord.is_fresh() && self.chord.pending() == stroke {
                    self.arming = None;
                    self.chord.mark_sent();
                    self.repeating = Some((stroke, due + REPEAT_RATE_MS));
                    self.last = Some((stroke, due));
                    self.out.push((stroke, repeat::FIRST, due));
                    continue;
                }
            }
            match self.repeating {
                Some((stroke, due)) if due <= ms => {
                    self.repeating = Some((stroke, due + REPEAT_RATE_MS));
                    self.last = Some((stroke, due));
                    self.out.push((stroke, repeat::AGAIN, due));
                }
                _ => return,
            }
        }
    }

    fn key(&mut self, key: usize, down: bool, ms: u32) {
        self.tick_to(ms);
        let bits = StenoMap::LYK.bits(key);
        if down {
            if !self.down.contains(&key) {
                self.down.push(key);
            }
            let before = self.chord.held();
            self.chord.press(bits);
            if self.chord.held() != before {
                self.repeating = None;
                self.arming = self.last.and_then(|(stroke, at)| {
                    (self.chord.is_fresh()
                        && self.chord.pending() == stroke
                        && ms - at <= DOUBLE_TAP_MS)
                        .then_some((stroke, ms))
                });
            }
            return;
        }
        if !self.down.contains(&key) {
            return;
        }
        self.down.retain(|k| *k != key);
        let still = self
            .down
            .iter()
            .fold(0, |acc, k| acc | StenoMap::LYK.bits(*k));
        let released = bits & !still;
        self.arming = None;
        self.repeating = None;
        let finished = self.chord.release(released).or_else(|| {
            let (held, stroke) = (self.chord.held(), self.chord.pending());
            (released != 0
                && held != 0
                && self.chord.is_fresh()
                && (rule(stroke).is_some_and(|exempt| released & !exempt != 0)
                    || (held == bit::JOIN && stroke & !bit::JOIN != 0)))
                .then(|| self.chord.send_early())
                .flatten()
        });
        if let Some(stroke) = finished {
            self.last = Some((stroke, ms));
            self.out.push((stroke, repeat::NO, ms));
        }
    }
}

/// Keys down and up at their times (ms), a few fingers on a handful of steno keys: taps, rolls, holds.
fn timeline(rng: &mut Rng) -> Vec<(u32, usize, bool)> {
    let steno: Vec<usize> = (0..NUM_KEYS)
        .filter(|k| StenoMap::LYK.is_steno(*k))
        .collect();
    let mut pool: Vec<usize> = (0..6)
        .map(|_| steno[rng.below(steno.len() as u64) as usize])
        .collect();
    // lyk's join key now and then, for the sticky plus
    if rng.below(3) == 0 {
        pool.push(
            (0..NUM_KEYS)
                .find(|k| StenoMap::LYK.bits(*k) == bit::JOIN)
                .unwrap(),
        );
    }
    let mut down = [false; NUM_KEYS];
    let mut events = Vec::new();
    let mut ms = 10;
    for _ in 0..10 + rng.below(60) {
        let key = pool[rng.below(pool.len() as u64) as usize];
        // mostly up again soon: strokes get made
        let key = if rng.below(3) == 0 {
            pool.iter().copied().find(|k| down[*k]).unwrap_or(key)
        } else {
            key
        };
        down[key] = !down[key];
        events.push((ms, key, down[key]));
        ms += match rng.below(12) {
            0 => 0,
            1..7 => 1 + rng.below(6) as u32,
            7..10 => 8 + rng.below(60) as u32,
            10 => 250 + rng.below(120) as u32,
            _ => 320 + rng.below(200) as u32,
        };
    }
    for (key, held) in down.iter().enumerate() {
        if *held {
            events.push((ms, key, false));
            ms += rng.below(4) as u32;
        }
    }
    events
}

/// The capture on the same keys, its questions answered `delay(ms)` later; `rules`: the answers say the entry's rule.
fn captured(
    events: &[(u32, usize, bool)],
    rng: &mut Rng,
    max_delay: u64,
    rules: bool,
) -> (Vec<Stroke>, usize) {
    let mut capture = Capture::new(StenoMap::LYK);
    let mut out: Vec<Stroke> = Vec::new();
    let mut answer: Option<(u32, u32, u32)> = None;
    let mut asked = 0;
    let end = events.last().map_or(0, |e| e.0) + 1_000;
    let mut next = 0;
    for ms in 0..end {
        let mut push = |stroke, kind, at| out.push((stroke, kind, at));
        while next < events.len() && events[next].0 == ms {
            let (_, key, down) = events[next];
            assert!(capture.key(key, down, ms, &mut push));
            next += 1;
        }
        if let Some((due, stroke, released)) = answer
            && due <= ms
        {
            answer = None;
            let exempt = rule(stroke);
            let send = exempt.is_some_and(|exempt| released & !exempt != 0);
            let said = match exempt {
                _ if !rules => FirstUp::Unknown,
                None => FirstUp::No,
                Some(keys) => FirstUp::Except(keys),
            };
            if let Some((stroke, at)) = capture.answer(stroke, send, said) {
                push(stroke, repeat::NO, at);
            }
        }
        capture.pump(ms, true, &mut push);
        if let Some((stroke, released)) = capture.take_question() {
            assert!(answer.is_none(), "one question at a time");
            asked += 1;
            answer = Some((ms + rng.below(max_delay + 1) as u32, stroke, released));
        }
    }
    assert!(capture.idle() && capture.timers_idle());
    (out, asked)
}

#[test]
fn the_strokes_are_keymuxs_whatever_the_answers_take() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let (mut strokes, mut early, mut repeats) = (0, 0, 0);
    for round in 0..4_000 {
        let events = timeline(&mut rng);
        let mut engine = Engine::default();
        for &(ms, key, down) in &events {
            engine.key(key, down, ms);
        }
        engine.tick_to(events.last().unwrap().0 + 1_000);
        strokes += engine.out.len();
        repeats += engine.out.iter().filter(|s| s.1 != repeat::NO).count();
        early += usize::from(engine.out.iter().any(|s| rule(s.0).is_some()));
        // answers at once, a link round trip later, behind a slice of the brain's work, and far too late
        for (max_delay, rules) in [
            (0, true),
            (2, true),
            (2, false),
            (20, true),
            (20, false),
            (120, true),
        ] {
            let (got, _) = captured(&events, &mut rng, max_delay, rules);
            assert_eq!(
                got, engine.out,
                "round {round}, answers up to {max_delay} ms late, rules {rules}: {events:?}"
            );
        }
    }
    assert!(
        strokes > 20_000 && early > 1_000 && repeats > 500,
        "{strokes} {early} {repeats}"
    );
}

#[test]
fn a_chord_is_asked_about_once_when_the_answer_says_its_rule() {
    let mut rng = Rng(7);
    let (mut with, mut without) = (0, 0);
    for _ in 0..500 {
        let events = timeline(&mut rng);
        with += captured(&events, &mut rng, 1, true).1;
        without += captured(&events, &mut rng, 1, false).1;
    }
    assert!(
        with * 4 < without * 3,
        "{with} questions with the rule, {without} without"
    );
}

#[test]
fn an_answer_that_never_comes_is_no_and_nothing_is_asked_for_a_while() {
    use steno_hands::capture::{ANSWER_MS, SILENT_MS};
    let keys: Vec<usize> = [bit::S, bit::T, bit::K]
        .iter()
        .map(|b| {
            (0..NUM_KEYS)
                .find(|k| StenoMap::LYK.bits(*k) == *b)
                .unwrap()
        })
        .collect();
    let mut capture = Capture::new(StenoMap::LYK);
    let mut out = Vec::new();
    let mut asked = 0;
    let strike = |capture: &mut Capture, from: u32, out: &mut Vec<Stroke>, asked: &mut usize| {
        let mut push = |stroke, kind, at| out.push((stroke, kind, at));
        for (i, &key) in keys.iter().enumerate() {
            capture.key(key, true, from + i as u32, &mut push);
        }
        for (i, &key) in keys.iter().enumerate() {
            capture.key(key, false, from + 10 + i as u32, &mut push);
        }
        for ms in from..from + 400 {
            capture.pump(ms, true, &mut push);
            *asked += usize::from(capture.take_question().is_some());
        }
    };
    strike(&mut capture, 0, &mut out, &mut asked);
    assert_eq!((out.len(), asked), (1, 1), "one wait, then the stroke");
    assert!(out[0].2 == 12, "with the time of its last key: {out:?}");
    const { assert!(ANSWER_MS < 400) };
    strike(&mut capture, 400, &mut out, &mut asked);
    assert_eq!((out.len(), asked), (2, 1), "not asked again so soon");
    strike(
        &mut capture,
        400 + ANSWER_MS + SILENT_MS,
        &mut out,
        &mut asked,
    );
    assert_eq!((out.len(), asked), (3, 2), "asked again later");
}
