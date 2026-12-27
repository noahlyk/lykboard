//! Every-key bench test logic on the host: fitted detection, press / release, typing, ghosts of empty sockets.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::needless_range_loop,
    clippy::suboptimal_flops
)]

use steno_common::keytable::{
    ADC_SEQ, ADC_SEQ_LEN, KEY_IDS, MUX_CHANNELS, NUM_KEYS, NUM_MUX, SCAN_MATRIX, key_index,
};
use steno_poc::{
    CONFIRM_SAMPLES, DEPTH_FULL, FITTED_REST, FULL_DROP_GUESS, GRADIENT_ENTER, KEY_REST_SAMPLES,
    KEY_SETTLE_SAMPLES, KeyBench, KeyDetect, KeyEdge, PREDECESSORS, PRESS_DROP, RELEASE_DROP,
    REPRESS_MS, SOCKET_FITTED, SOCKET_FLOATING, SOCKET_UNKNOWN, char_report, typed,
};

/// No edges.
const NONE: [KeyEdge; 0] = [];
const START: u16 = KEY_SETTLE_SAMPLES + KEY_REST_SAMPLES;

/// Feeds `v` `n` times; returns every edge seen.
fn feed(k: &mut KeyDetect, v: u16, n: u32) -> Vec<KeyEdge> {
    (0..n).filter_map(|_| k.update(v)).collect()
}

/// A key past its start with a still rest of `rest`.
fn started(rest: u16) -> KeyDetect {
    let mut k = KeyDetect::new();
    assert_eq!(feed(&mut k, rest, u32::from(START)), NONE);
    assert!(k.ready());
    k
}

#[test]
fn rest_is_the_mean_after_the_settle_samples() {
    let mut k = KeyDetect::new();
    // settle samples are ignored
    feed(&mut k, 0, u32::from(KEY_SETTLE_SAMPLES));
    assert!(!k.ready());
    for i in 0..KEY_REST_SAMPLES {
        k.update(if i % 2 == 0 { 1500 } else { 1600 });
    }
    assert!(k.ready());
    assert_eq!(k.rest(), 1550);
    assert!(k.fitted());
}

#[test]
fn fitted_threshold() {
    assert!(started(FITTED_REST).fitted());
    assert!(!started(FITTED_REST - 1).fitted());
    assert!(started(1750).fitted());
}

#[test]
fn gnd_tied_input_is_never_fitted_and_never_presses() {
    let mut k = started(0);
    assert_eq!(feed(&mut k, 0, 100_000), NONE);
    assert!(!k.fitted());
}

#[test]
fn empty_socket_wander_never_triggers() {
    // floats about 430-1100 and wanders: a slow sweep plus fast jitter over the whole range, for a minute
    for base in [430u16, 700, 1000] {
        let mut k = KeyDetect::new();
        let mut edges = 0;
        for t in 0..60_000u32 {
            let slow = ((t / 7) % 200) as i32 - 100; // -100..100 triangle-ish
            let fast = [0, 37, -41, 12, -8, 29][(t % 6) as usize];
            let v = (i32::from(base) + slow + fast).clamp(430, 1100) as u16;
            edges += usize::from(k.update(v).is_some());
        }
        assert_eq!(edges, 0, "base {base}");
        assert!(!k.fitted(), "base {base}");
    }
}

#[test]
fn press_and_release_with_hysteresis_one_press_while_held() {
    let rest = 1500;
    let mut k = started(rest);
    // just above the press level: nothing
    assert_eq!(feed(&mut k, rest - PRESS_DROP + 1, 100), NONE);
    // at the press level: one press after CONFIRM_SAMPLES, none while held
    let mut seen = Vec::new();
    for i in 0..1000 {
        if let Some(e) = k.update(350) {
            seen.push((i, e));
        }
    }
    assert_eq!(seen, vec![(u32::from(CONFIRM_SAMPLES) - 1, KeyEdge::Press)]);
    assert!(k.down());
    // between the release and press levels: still held
    assert_eq!(feed(&mut k, rest - RELEASE_DROP - 1, 1000), NONE);
    assert!(k.down());
    // back within RELEASE_DROP of rest: released
    assert_eq!(
        feed(&mut k, rest - RELEASE_DROP, 10),
        vec![KeyEdge::Release]
    );
    assert!(!k.down());
    // and again
    assert_eq!(feed(&mut k, 350, 10), vec![KeyEdge::Press]);
    assert_eq!(feed(&mut k, rest, 10), vec![KeyEdge::Release]);
}

#[test]
fn one_sample_spike_does_not_press_or_release() {
    let rest = 1500;
    let mut k = started(rest);
    for _ in 0..50 {
        assert_eq!(k.update(300), None);
        assert_eq!(k.update(rest), None);
    }
    assert_eq!(feed(&mut k, 300, 2), vec![KeyEdge::Press]);
    for _ in 0..50 {
        assert_eq!(k.update(rest), None);
        assert_eq!(k.update(300), None);
    }
    assert!(k.down());
}

#[test]
fn rest_follows_slow_drift_but_not_a_press() {
    let mut k = started(1500);
    // drifts up by 40 counts: within the band, rest follows
    feed(&mut k, 1540, 10_000);
    assert!(k.rest().abs_diff(1540) <= 2, "rest {}", k.rest());
    // a long press does not pull rest down
    feed(&mut k, 350, 20_000);
    assert!(k.rest().abs_diff(1540) <= 2, "rest {}", k.rest());
    // a half press held outside the band, not pressed: rest stays
    feed(&mut k, 1540, 10);
    feed(&mut k, 1300, 20_000);
    assert!(k.rest().abs_diff(1540) <= 2, "rest {}", k.rest());
}

#[test]
fn key_held_at_power_up_becomes_fitted_once_released() {
    let mut k = started(350);
    assert!(!k.fitted());
    assert_eq!(feed(&mut k, 1500, 1000), NONE);
    assert!(k.fitted());
    assert_eq!(feed(&mut k, 350, 10), vec![KeyEdge::Press]);
}

#[test]
fn every_key_name_types() {
    for id in KEY_IDS.iter().take(NUM_KEYS) {
        for c in typed(id) {
            assert!(char_report(c).is_some(), "{id}: {}", c as char);
        }
    }
    let s: Vec<u8> = typed("R6C13").collect();
    assert_eq!(s, b"R6C13 ");
}

#[test]
fn char_reports() {
    assert_eq!(char_report(b'R'), Some([0x02, 0, 0x15, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'C'), Some([0x02, 0, 0x06, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'T'), Some([0x02, 0, 0x17, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'r'), Some([0, 0, 0x15, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'1'), Some([0, 0, 0x1E, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'9'), Some([0, 0, 0x26, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'0'), Some([0, 0, 0x27, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b' '), Some([0, 0, 0x2C, 0, 0, 0, 0, 0]));
    assert_eq!(char_report(b'-'), None);
}

// ---- Ghosts of empty sockets (docs/poc-one-key.md 1a) -------------------------------------------------------------

/// A board model: fitted keys read their sensor; an empty socket floats and reads a mix of the mux output's previous
/// conversion (same mux, previous select step), the ADC's previous conversion (previous mux in the ADC's sequence)
/// and its own float level; a spare slot is tied to GND. Scanned in the scanner's order (steps 0..7, each converting
/// every ADC's sequence).
struct Board {
    sensor: [Option<f32>; NUM_KEYS],
    node: [f32; NUM_MUX],
    adc_last: [f32; 3],
    noise: u32,
}

/// Weight of the mux output's previous charge in a floating reading (bench guess; the first board's grid shows
/// about 0.65-0.8).
const A_MUX: f32 = 0.8;
/// Weight of the ADC sample capacitor's previous charge.
const A_ADC: f32 = 0.12;
/// Float level of an empty socket left alone.
const FLOAT: f32 = 700.0;
const BOTTOM: f32 = 350.0;

impl Board {
    /// The first board on the bench: these keys fitted (rest in counts), every other socket empty.
    fn bench() -> Self {
        let fitted = [
            ("R1C1", 1650.0),
            ("R6C1", 1750.0),
            ("R6C2", 1600.0),
            ("R6C3", 1900.0),
            ("T1", 1700.0),
            ("T2", 1550.0),
            ("T3", 1800.0),
            ("T4", 1750.0),
            ("R6C10", 1650.0),
            ("R6C11", 1700.0),
            ("R6C12", 1600.0),
            ("R6C13", 1850.0),
        ];
        let mut sensor = [None; NUM_KEYS];
        for (id, rest) in fitted {
            sensor[key_index(id).unwrap()] = Some(rest);
        }
        Self {
            sensor,
            node: [0.0; NUM_MUX],
            adc_last: [0.0; 3],
            noise: 1,
        }
    }

    fn jitter(&mut self) -> f32 {
        self.noise = self.noise.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        ((self.noise >> 16) % 13) as f32 - 6.0
    }

    /// One full scan: every key's reading.
    fn scan(&mut self) -> [u16; NUM_KEYS] {
        let mut out = [0u16; NUM_KEYS];
        for step in 0..MUX_CHANNELS {
            for adc in 0..3 {
                for &mux in &ADC_SEQ[adc][..ADC_SEQ_LEN[adc]] {
                    let mux = mux as usize;
                    let key = SCAN_MATRIX[mux][step].map(usize::from);
                    let v = match key {
                        None => 0.0,
                        Some(k) => match self.sensor[k] {
                            Some(s) => s + self.jitter(),
                            None => {
                                A_MUX * self.node[mux]
                                    + A_ADC * self.adc_last[adc]
                                    + (1.0 - A_MUX - A_ADC) * FLOAT
                            }
                        },
                    }
                    .clamp(0.0, 4095.0);
                    self.node[mux] = v;
                    self.adc_last[adc] = v;
                    if let Some(k) = key {
                        out[k] = v as u16;
                    }
                }
            }
        }
        out
    }
}

/// A board and the bench filter, past the start.
struct Bench {
    board: Board,
    rest: [Option<f32>; NUM_KEYS],
    keys: KeyBench,
    typed: Vec<&'static str>,
}

impl Bench {
    fn new() -> Self {
        let board = Board::bench();
        let rest = board.sensor;
        let mut b = Self {
            board,
            rest,
            keys: KeyBench::new(),
            typed: Vec::new(),
        };
        b.run(u32::from(START) + 100);
        assert_eq!(b.typed, [""; 0], "typed at start");
        b
    }

    /// One 1 ms sample.
    fn sample(&mut self) {
        let s = self.board.scan();
        let typed = &mut self.typed;
        self.keys.update(&s, |k| typed.push(KEY_IDS[k]));
    }

    fn run(&mut self, ms: u32) {
        for _ in 0..ms {
            self.sample();
        }
    }

    /// Sets key `id` to `depth` (0 = rest, 1 = bottomed out).
    fn set(&mut self, id: &str, depth: f32) {
        let k = key_index(id).unwrap();
        let rest = self.rest[k].expect("fitted");
        self.board.sensor[k] = Some(rest - (rest - BOTTOM) * depth.clamp(0.0, 1.0));
    }

    /// Moves the keys from `from` to `to` depth linearly over `ms`.
    fn ramp(&mut self, ids: &[&str], from: f32, to: f32, ms: u32) {
        for t in 1..=ms {
            for id in ids {
                self.set(id, from + (to - from) * t as f32 / ms as f32);
            }
            self.sample();
        }
    }

    /// A full press of `ids` together: down in `ramp_ms`, held, up in `ramp_ms`, rest. Returns what was typed.
    fn press(&mut self, ids: &[&str], ramp_ms: u32) -> Vec<&'static str> {
        self.typed.clear();
        self.ramp(ids, 0.0, 1.0, ramp_ms);
        self.run(80);
        self.ramp(ids, 1.0, 0.0, ramp_ms);
        self.run(300);
        std::mem::take(&mut self.typed)
    }
}

#[test]
fn predecessors_are_the_previous_conversion_on_the_mux_and_on_the_adc() {
    let p = |id: &str| PREDECESSORS[key_index(id).unwrap()].map(|o| o.map(|k| KEY_IDS[k as usize]));
    // U208 = mux 7: R6C3 (Y3) after R6C1 (Y2) on the mux, after mux 6 (T3, Y3) on ADC2
    assert_eq!(p("R6C3"), [Some("R6C1"), Some("T3")]);
    // Y0 follows Y7 of the previous scan; mux 6 is first on ADC2, after mux 9 (Y7) of the previous step
    assert_eq!(p("R5C6"), [Some("R4C5"), Some("R1C7")]);
    // mux 5 follows mux 4 on ADC1 (the R6C13 -> R3C8 ghost on the bench)
    assert_eq!(p("R3C8"), [Some("R4C8"), Some("R5C12")]);
    // a spare slot (mux 1 Y7, GND) is no key; mux 1 is first on ADC3, after mux 3 (Y7) of the previous step
    assert_eq!(p("R3C9"), [None, Some("R1C12")]);
}

/// The first board's bench run: one physical press per line typed these (real key and ghosts of the empty sockets
/// after the last fitted input of its mux). With the filter each press types exactly its own name.
#[test]
fn first_board_every_press_types_one_name() {
    let lines = [
        "R6C1", "R6C2", "R6C3", "T1", "T2", "T3", "T4", "R6C10", "R6C11", "R6C12", "R6C13", "R1C1",
    ];
    // the inputs whose following sockets are empty: these made the ghosts on the board
    let ghosting = ["R6C3", "T3", "T4", "R6C13", "R1C1"];
    for ramp_ms in [8, 60, 300] {
        let mut b = Bench::new();
        let socket = |b: &Bench, id: &str| b.keys.socket(key_index(id).unwrap());
        assert_eq!(socket(&b, "R6C1"), SOCKET_UNKNOWN);
        assert_eq!(
            socket(&b, "R2C9"),
            SOCKET_FLOATING,
            "a chain from a GND spare floats low"
        );
        for id in lines {
            let before = b.keys.ghosts();
            assert_eq!(b.press(&[id], ramp_ms), vec![id], "ramp {ramp_ms} ms");
            if ghosting.contains(&id) {
                assert!(
                    b.keys.ghosts() > before,
                    "{id}: the model made no ghost to suppress"
                );
            }
        }
        for k in 0..NUM_KEYS {
            let want = if lines.contains(&KEY_IDS[k]) {
                SOCKET_FITTED
            } else if b.keys.key(k).fitted() && b.keys.socket(k) == SOCKET_UNKNOWN {
                // rests like a fitted key but never moved enough to press
                SOCKET_UNKNOWN
            } else {
                SOCKET_FLOATING
            };
            assert_eq!(b.keys.socket(k), want, "{} ramp {ramp_ms}", KEY_IDS[k]);
        }
        // the empty sockets after T3 rest like fitted keys and were caught as ghosts
        assert!(b.keys.key(key_index("R5C4").unwrap()).fitted());
        assert_eq!(socket(&b, "R5C4"), SOCKET_FLOATING);
    }
}

#[test]
fn ghosts_are_suppressed_whichever_key_is_seen_first() {
    // T4 (key 75) is last in key order, its ghost R5C8 (key 59) is updated first in the same sample
    assert!(key_index("R5C8").unwrap() < key_index("T4").unwrap());
    let mut b = Bench::new();
    assert_eq!(b.press(&["T4"], 1), vec!["T4"]);
    assert_eq!(b.press(&["T4"], 2), vec!["T4"]);
}

#[test]
fn real_keys_after_each_other_both_type_when_the_later_goes_deeper() {
    // R6C3 (Y3) follows R6C1 (Y2); bottomed out R6C3 drops 1550, R6C1 1400. Pressed together, R6C3 first looks like
    // a copy (it crosses its press level while R6C1 has dropped nearly as far) and types once it is clearly deeper.
    for ramp_ms in [1, 8, 60] {
        let mut b = Bench::new();
        let mut t = b.press(&["R6C1", "R6C3"], ramp_ms);
        t.sort_unstable();
        assert_eq!(t, vec!["R6C1", "R6C3"], "ramp {ramp_ms} ms");
    }
    // R6C3 alone after R6C1 is held down
    let mut b = Bench::new();
    b.set("R6C1", 1.0);
    b.run(20);
    assert_eq!(b.typed, vec!["R6C1"]);
    assert_eq!(b.press(&["R6C3"], 8), vec!["R6C3"]);
}

#[test]
fn a_copy_hovering_at_its_threshold_never_types() {
    // the bench's R5C6: T3 held part way with a shaky finger, its chain of copies crosses their press and release
    // levels again and again
    let mut b = Bench::new();
    b.typed.clear();
    b.ramp(&["T3"], 0.0, 1.0, 8);
    for t in 0..5000u32 {
        let wobble = [0.0, 0.25, 0.5, 0.25, 0.0, -0.1][(t / 37 % 6) as usize];
        b.set("T3", 0.45 + wobble);
        b.sample();
    }
    b.ramp(&["T3"], 0.45, 0.0, 8);
    b.run(300);
    assert_eq!(b.typed, vec!["T3"]);
    assert!(b.keys.ghosts() > 1);
}

#[test]
fn a_typed_key_does_not_type_again_within_the_repress_time() {
    let mut b = Bench::new();
    b.typed.clear();
    let bounce = |b: &mut Bench| {
        b.set("R6C1", 1.0);
        b.run(3);
        b.set("R6C1", 0.0);
        b.run(3);
    };
    bounce(&mut b);
    bounce(&mut b);
    assert_eq!(b.typed, vec!["R6C1"]);
    b.run(REPRESS_MS);
    bounce(&mut b);
    assert_eq!(b.typed, vec!["R6C1", "R6C1"]);
}

#[test]
fn only_real_keys_get_a_depth_and_it_learns_each_keys_bottom() {
    let mut b = Bench::new();
    let k = |id: &str| key_index(id).unwrap();
    // at rest nothing has a depth: fitted keys, floating copies, GND-tied spares
    assert!(
        (0..NUM_KEYS).all(|i| b.keys.depth(i) == 0),
        "a depth at rest"
    );
    // T3 half way: its own depth against the guess, none for its copies (R5C4, R5C5 ... rest like fitted keys)
    b.set("T3", 0.5);
    b.run(5);
    let drop = (1800.0 - BOTTOM) * 0.5;
    let want = (drop / f32::from(FULL_DROP_GUESS) * f32::from(DEPTH_FULL)) as u16;
    assert!(
        b.keys.depth(k("T3")).abs_diff(want) <= 15,
        "{} vs {want}",
        b.keys.depth(k("T3"))
    );
    for i in (0..NUM_KEYS).filter(|&i| i != k("T3")) {
        assert!(
            b.keys.depth(i) < GRADIENT_ENTER,
            "{} {}",
            KEY_IDS[i],
            b.keys.depth(i)
        );
    }
    // bottomed out: past the guess, so the deepest drop is learned and is the full depth ...
    b.set("T3", 1.0);
    b.run(5);
    // (within the noise: the deepest sample is the full scale)
    assert!(
        b.keys.depth(k("T3")) >= DEPTH_FULL - 10,
        "{}",
        b.keys.depth(k("T3"))
    );
    // ... and the half press now reads half of the learned travel
    b.set("T3", 0.5);
    b.run(5);
    assert!(
        b.keys.depth(k("T3")).abs_diff(DEPTH_FULL / 2) <= 15,
        "{}",
        b.keys.depth(k("T3"))
    );
    b.set("T3", 0.0);
    b.run(5);
    assert_eq!(b.keys.depth(k("T3")), 0);
    // a key held at power-up (not fitted yet) has no depth
    let mut d = KeyBench::new();
    let mut s = [0u16; NUM_KEYS];
    s[k("R1C1")] = 400;
    for _ in 0..u32::from(START) + 50 {
        d.update(&s, |_| {});
    }
    assert_eq!(d.depth(k("R1C1")), 0);
}
