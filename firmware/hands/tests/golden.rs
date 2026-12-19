//! Canned finger traces through the depth-stroke engine, written to `tests/golden/depthstroke.json`.
//!
//! The explainer page (`docs/steno-depth-explainer.html`) runs a JavaScript port of `DepthStroke::step` on the same
//! traces; `firmware/tools/check-explainer.js` checks that the port gives exactly the key edges and the strokes
//! (with their release scores) recorded here, so a change to the engine fails this test until the file is regenerated
//! (`UPDATE_GOLDEN=1 cargo test -p steno-hands --test golden`) and then fails the page check until the port follows.
//! The traces are drawn by hand to show the rules, not measured.

// Test and simulation code: the pedantic and nursery lints add nothing here.
#![allow(clippy::pedantic, clippy::nursery)]

use std::fmt::Write as _;
use steno_common::keytable::{KEY_IDS, NUM_KEYS, key_index};
use steno_common::refs::{DEFAULT_REFS, KeyRefs};
use steno_common::strokecfg::DepthStrokeCfg;
use steno_hands::capture::StenoMap;
use steno_hands::depthstroke::DepthStroke;

const STEP_US: u32 = 125;

struct Key {
    id: &'static str,
    reach: Option<u8>,
    points: Vec<(f64, f64)>,
}

struct Scenario {
    name: &'static str,
    title: &'static str,
    story: &'static str,
    noise: bool,
    duration_ms: u32,
    /// Held-down noise of every key (rest noise is a third of it), thousandths of travel.
    held: u16,
    settle: u16,
    keys: Vec<Key>,
}

/// Press at `t0`: down at `v` per ms to `peak`, hold `hold`, up at `vl` per ms.
fn press(t0: f64, v: f64, peak: f64, hold: f64, vl: f64) -> Vec<(f64, f64)> {
    let a = t0 + peak / v;
    vec![
        (0.0, 0.0),
        (t0, 0.0),
        (a, peak),
        (a + hold, peak),
        (a + hold + peak / vl, 0.0),
    ]
}

fn k(id: &'static str, points: Vec<(f64, f64)>) -> Key {
    Key {
        id,
        reach: None,
        points,
    }
}

fn scenarios() -> Vec<Scenario> {
    let mut stretch = k("R3C3", press(12.0, 10.0, 700.0, 100.0, 100.0));
    stretch.reach = Some(70);
    let base = |name, title, story, duration_ms, keys| Scenario {
        name,
        title,
        story,
        noise: false,
        duration_ms,
        held: 0,
        settle: 60,
        keys,
    };
    vec![
        base(
            "fast-chord",
            "Fast chord",
            "Three keys land within 6 ms, are held 60 ms and let go together. Every key arrived before any let go, so they are one stroke; it is sent when the weight of the hand has gone up.",
            220,
            vec![
                k("R4C2", press(10.0, 40.0, 1000.0, 60.0, 100.0)),
                k("R3C3", press(13.0, 40.0, 1000.0, 60.0, 100.0)),
                k("R4C3", press(16.0, 40.0, 1000.0, 60.0, 100.0)),
            ],
        ),
        base(
            "slow-chord",
            "Slow chord, a finger 300 ms late",
            "The second key lands 300 ms after the first, while it is still held: one stroke, however slowly. There is no window.",
            1100,
            vec![
                k("R4C2", press(10.0, 40.0, 1000.0, 700.0, 100.0)),
                k("R3C3", press(310.0, 40.0, 1000.0, 200.0, 100.0)),
            ],
        ),
        base(
            "very-slow-press",
            "A very slow press",
            "One key goes down at a twentieth of the usual speed and reaches its regular depth: it is a stroke. Nothing is turned away for being slow.",
            2400,
            vec![k("R4C2", press(10.0, 2.0, 1000.0, 400.0, 100.0))],
        ),
        base(
            "stretch-key",
            "Stretch key at its own reach",
            "T is a stretch key: this finger reaches 70 % of the travel, slowly, and its reach is measured at 70. It has reached its regular depth, so it is in. At a reach of 100 it would be short of it.",
            800,
            vec![k("R4C2", press(10.0, 40.0, 1000.0, 500.0, 100.0)), stretch],
        ),
        base(
            "graze",
            "Graze next to a chord",
            "H is brushed (35 % deep, slowly) while S and T make a stroke. H never gets the depth the chord asks of it: it is out, and the explanation says what was asked.",
            420,
            vec![
                k("R4C2", press(10.0, 40.0, 1000.0, 200.0, 100.0)),
                k("R3C3", press(12.0, 40.0, 1000.0, 200.0, 100.0)),
                k(
                    "R3C5",
                    vec![
                        (0.0, 0.0),
                        (20.0, 0.0),
                        (50.0, 350.0),
                        (60.0, 350.0),
                        (80.0, 0.0),
                    ],
                ),
            ],
        ),
        base(
            "gentle-chord",
            "A gentle chord, and a lone touch beside it",
            "S, T and K all go to 65 % and are held: together they are more than one regular press, so the whole chord is coherent, though no key alone reached its regular depth. H is touched to 45 %: lighter than the chord, it is out.",
            520,
            vec![
                k(
                    "R4C2",
                    vec![
                        (0.0, 0.0),
                        (10.0, 0.0),
                        (35.0, 650.0),
                        (210.0, 650.0),
                        (230.0, 0.0),
                    ],
                ),
                k(
                    "R3C3",
                    vec![
                        (0.0, 0.0),
                        (12.0, 0.0),
                        (37.0, 650.0),
                        (212.0, 650.0),
                        (232.0, 0.0),
                    ],
                ),
                k(
                    "R4C3",
                    vec![
                        (0.0, 0.0),
                        (15.0, 0.0),
                        (40.0, 650.0),
                        (215.0, 650.0),
                        (235.0, 0.0),
                    ],
                ),
                k(
                    "R3C5",
                    vec![
                        (0.0, 0.0),
                        (20.0, 0.0),
                        (45.0, 450.0),
                        (300.0, 450.0),
                        (320.0, 0.0),
                    ],
                ),
            ],
        ),
        base(
            "fast-roll",
            "Fast roll",
            "S lets go before T lands: two strokes, S then T. The order decides, not a clock.",
            200,
            vec![
                k("R4C2", press(10.0, 40.0, 1000.0, 20.0, 100.0)),
                k("R3C3", press(60.0, 40.0, 1000.0, 20.0, 100.0)),
            ],
        ),
        base(
            "slow-roll",
            "The same roll, ten times slower",
            "The same two presses at a tenth of the speed give the same two strokes in the same order.",
            2200,
            vec![
                k("R4C2", press(100.0, 4.0, 1000.0, 200.0, 10.0)),
                k("R3C3", press(1100.0, 4.0, 1000.0, 200.0, 10.0)),
            ],
        ),
        base(
            "early-finger",
            "One finger lets go early",
            "K is tapped and let go while S and T stay down: a third of the hand's weight has gone up, not half, so the stroke is not sent. S, T and K are one stroke, sent when S and T let go.",
            520,
            vec![
                k("R4C2", press(10.0, 40.0, 1000.0, 300.0, 100.0)),
                k("R3C3", press(10.0, 40.0, 1000.0, 300.0, 100.0)),
                k("R4C3", press(12.0, 40.0, 1000.0, 15.0, 100.0)),
            ],
        ),
        base(
            "lingering-finger",
            "A finger lingers while the next keys roll in",
            "S, T and K let go; P stays down for a second and a half. Three quarters of the weight has left: the stroke is sent then, P in it, and P is a ghost that can join nothing later. W and H make their own strokes.",
            1900,
            vec![
                k("R4C2", press(10.0, 40.0, 1000.0, 50.0, 100.0)),
                k("R3C3", press(11.0, 40.0, 1000.0, 49.0, 100.0)),
                k("R4C3", press(12.0, 40.0, 1000.0, 48.0, 100.0)),
                k("R3C4", press(13.0, 40.0, 1000.0, 1500.0, 100.0)),
                k("R4C4", press(150.0, 40.0, 1000.0, 40.0, 100.0)),
                k("R3C5", press(260.0, 40.0, 1000.0, 40.0, 100.0)),
            ],
        ),
        Scenario {
            noise: true,
            held: 8,
            ..base(
                "bounce-and-noise",
                "Bounce and noise",
                "S bottoms out and rebounds 5.5 % for 1 ms; both keys carry sensor noise inside their measured bands. Neither is a release: S is let go once.",
                420,
                vec![
                    k(
                        "R4C2",
                        vec![
                            (0.0, 0.0),
                            (10.0, 0.0),
                            (35.0, 1000.0),
                            (50.0, 1000.0),
                            (50.5, 945.0),
                            (51.0, 1000.0),
                            (200.0, 1000.0),
                            (210.0, 0.0),
                            (420.0, 0.0),
                        ],
                    ),
                    k("R3C3", press(100.0, 40.0, 980.0, 60.0, 100.0)),
                ],
            )
        },
    ]
}

fn depth_at(points: &[(f64, f64)], t_ms: f64) -> f64 {
    if t_ms <= points[0].0 {
        return points[0].1;
    }
    for w in points.windows(2) {
        if t_ms <= w[1].0 {
            let u = (t_ms - w[0].0) / (w[1].0 - w[0].0);
            return w[0].1 + (w[1].1 - w[0].1) * u;
        }
    }
    points[points.len() - 1].1
}

struct Run {
    edges: Vec<(u32, usize, bool)>,
    /// (scan, z, keys with how, peak, ask, release; touches that left)
    strokes: Vec<(u32, u16, Vec<[u16; 5]>, Vec<[u16; 5]>)>,
}

fn setup(sc: &Scenario) -> (DepthStrokeCfg, steno_common::refs::Refs) {
    let mut cfg = DepthStrokeCfg::OFF;
    cfg.enabled = true;
    cfg.settle = sc.settle;
    for key in &sc.keys {
        if let Some(r) = key.reach {
            cfg.reach[key_index(key.id).unwrap()] = r;
        }
    }
    let mut refs = DEFAULT_REFS;
    for r in &mut refs {
        *r = KeyRefs {
            noise: sc.held / 3,
            held: sc.held,
            spring: 100,
            flags: 1,
        };
    }
    (cfg, refs)
}

fn run(sc: &Scenario) -> Run {
    let (cfg, refs) = setup(sc);
    let map = StenoMap::LYK;
    let mut ds = DepthStroke::new();
    let mut prev = [false; NUM_KEYS];
    let mut out = Run {
        edges: Vec::new(),
        strokes: Vec::new(),
    };
    let mut x: u32 = 12345;
    let steps = sc.duration_ms * 1000 / STEP_US;
    for s in 0..steps {
        let mut depth = [0u16; NUM_KEYS];
        for key in &sc.keys {
            let mut d = depth_at(&key.points, f64::from(s * STEP_US) / 1000.0).round() as i32;
            if sc.noise {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345) & 0x7fff_ffff;
                d += ((x >> 16) % 7) as i32 - 3;
            }
            depth[key_index(key.id).unwrap()] = d.clamp(0, 1000) as u16;
        }
        let o = *ds.step(&cfg, &refs, &map, &depth, s * STEP_US);
        for i in 0..NUM_KEYS {
            if o[i] != prev[i] {
                out.edges.push((s, i, o[i]));
                prev[i] = o[i];
            }
        }
        while let Some(tr) = ds.take_trace() {
            let row = |e: &steno_hands::depthstroke::TraceKey| {
                [e.key as u16, e.how as u16, e.peak, e.ask, e.release]
            };
            let keys = tr.keys[..tr.n as usize].iter().map(row).collect();
            let left = tr.keys[tr.n as usize..(tr.n + tr.left) as usize]
                .iter()
                .map(row)
                .collect();
            out.strokes.push((s, tr.z, keys, left));
        }
    }
    out
}

fn rows(v: &[[u16; 5]]) -> String {
    let r: Vec<String> = v
        .iter()
        .map(|e| format!("[{},{},{},{},{}]", e[0], e[1], e[2], e[3], e[4]))
        .collect();
    format!("[{}]", r.join(","))
}

fn render() -> String {
    let mut j = String::from("{\n  \"step_us\": 125,\n  \"scenarios\": [\n");
    let all = scenarios();
    for (n, sc) in all.iter().enumerate() {
        let (cfg, _) = setup(sc);
        let _ = writeln!(
            j,
            "    {{\"name\": \"{}\", \"title\": \"{}\", \"story\": \"{}\", \"noise\": {}, \"duration_ms\": {}, \"held\": {}, \"settle\": {}, \"stop\": {}, \"keys\": [",
            sc.name, sc.title, sc.story, sc.noise, sc.duration_ms, sc.held, sc.settle, cfg.stop
        );
        for (m, key) in sc.keys.iter().enumerate() {
            let idx = key_index(key.id).unwrap();
            let reach = key.reach.unwrap_or(DepthStrokeCfg::OFF.reach[idx]);
            let pts: Vec<String> = key
                .points
                .iter()
                .map(|(t, d)| format!("[{t},{d}]"))
                .collect();
            let _ = writeln!(
                j,
                "      {{\"id\": \"{}\", \"idx\": {idx}, \"reach\": {reach}, \"points\": [{}]}}{}",
                key.id,
                pts.join(","),
                if m + 1 < sc.keys.len() { "," } else { "" }
            );
        }
        let r = run(sc);
        let e: Vec<String> = r
            .edges
            .iter()
            .map(|(s, k, up)| format!("[{s},{k},{}]", u8::from(*up)))
            .collect();
        let st: Vec<String> = r
            .strokes
            .iter()
            .map(|(s, z, keys, left)| format!("[{s},{z},{},{}]", rows(keys), rows(left)))
            .collect();
        let _ = writeln!(
            j,
            "    ],\n      \"edges\": [{}],\n      \"strokes\": [{}]}}{}",
            e.join(","),
            st.join(","),
            if n + 1 < all.len() { "," } else { "" }
        );
    }
    j.push_str("  ],\n  \"key_ids\": [");
    let ids: Vec<String> = KEY_IDS.iter().map(|i| format!("\"{i}\"")).collect();
    j.push_str(&ids.join(","));
    j.push_str("]\n}\n");
    j
}

#[test]
fn the_golden_traces_match_the_engine() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/depthstroke.json");
    let now = render();
    if std::env::var("UPDATE_GOLDEN").is_ok() {
        std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden")).unwrap();
        std::fs::write(path, &now).unwrap();
    }
    let stored = std::fs::read_to_string(path).expect("run once with UPDATE_GOLDEN=1");
    assert_eq!(
        stored, now,
        "the engine changed: regenerate with UPDATE_GOLDEN=1 and update the explainer port"
    );
}

#[test]
fn the_scenarios_tell_the_story_they_claim() {
    let idx = |id: &str| key_index(id).unwrap();
    let find = |name: &str| run(scenarios().iter().find(|s| s.name == name).unwrap());
    let sets = |r: &Run| -> Vec<Vec<usize>> {
        r.strokes
            .iter()
            .map(|s| {
                let mut v: Vec<usize> = s.2.iter().map(|e| e[0] as usize).collect();
                v.sort_unstable();
                v
            })
            .collect()
    };
    let s = |ids: &[&str]| {
        let mut v: Vec<usize> = ids.iter().map(|i| idx(i)).collect();
        v.sort_unstable();
        v
    };
    assert_eq!(
        sets(&find("fast-chord")),
        vec![s(&["R4C2", "R3C3", "R4C3"])]
    );
    assert_eq!(sets(&find("slow-chord")), vec![s(&["R4C2", "R3C3"])]);
    assert_eq!(sets(&find("very-slow-press")), vec![s(&["R4C2"])]);
    assert_eq!(sets(&find("stretch-key")), vec![s(&["R4C2", "R3C3"])]);
    let g = find("graze");
    assert_eq!(sets(&g), vec![s(&["R4C2", "R3C3"])]);
    assert!(
        g.strokes[0].3.iter().any(|e| e[0] as usize == idx("R3C5")),
        "the touch is explained"
    );
    assert_eq!(
        sets(&find("gentle-chord")),
        vec![s(&["R4C2", "R3C3", "R4C3"])]
    );
    assert_eq!(sets(&find("fast-roll")), vec![s(&["R4C2"]), s(&["R3C3"])]);
    assert_eq!(sets(&find("slow-roll")), vec![s(&["R4C2"]), s(&["R3C3"])]);
    assert_eq!(
        sets(&find("early-finger")),
        vec![s(&["R4C2", "R3C3", "R4C3"])]
    );
    let l = find("lingering-finger");
    assert_eq!(
        sets(&l),
        vec![
            s(&["R4C2", "R3C3", "R4C3", "R3C4"]),
            s(&["R4C4"]),
            s(&["R3C5"])
        ]
    );
    assert!(
        l.strokes[0].0 < 1000,
        "the first stroke is sent at {} (scans), long before the laggard lets go",
        l.strokes[0].0
    );
    let b = find("bounce-and-noise");
    assert_eq!(sets(&b), vec![s(&["R4C2", "R3C3"])]);
    // every stroke was sealed at one half or more
    for sc in scenarios() {
        for st in run(&sc).strokes {
            assert!(st.1 >= 500, "{}: sealed at {}", sc.name, st.1);
        }
    }
}
