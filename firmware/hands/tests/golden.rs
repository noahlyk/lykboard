//! Canned finger traces through the depth-stroke engine, written to `tests/golden/depthstroke.json`.
//!
//! The explainer page (`docs/steno-depth-explainer.html`) runs a JavaScript port of `DepthStroke::step` on the same
//! traces; `firmware/tools/check-explainer.js` checks that the port gives exactly the edges recorded here, so a change
//! to the engine fails this test until the file is regenerated (`UPDATE_GOLDEN=1 cargo test -p steno-hands --test golden`)
//! and then fails the page check until the port follows. The traces are *simulated*, not measured.

// Test and simulation code: the pedantic and nursery lints add nothing here.
#![allow(clippy::pedantic, clippy::nursery)]

use std::fmt::Write as _;
use steno_common::keytable::{KEY_IDS, NUM_KEYS, key_index};
use steno_common::strokecfg::DepthStrokeCfg;
use steno_hands::capture::StenoMap;
use steno_hands::depthstroke::DepthStroke;

const STEP_US: u32 = 125;
const DIALS: [u8; 3] = [20, 50, 80];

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
    keys: Vec<Key>,
}

/// Press at `t0`: rise to `peak` in `td`, hold `hold`, fall in `tu`.
fn press(t0: f64, td: f64, peak: f64, hold: f64, tu: f64) -> Vec<(f64, f64)> {
    vec![
        (0.0, 0.0),
        (t0, 0.0),
        (t0 + td, peak),
        (t0 + td + hold, peak),
        (t0 + td + hold + tu, 0.0),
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
    let mut stretch = k("R3C3", press(12.0, 12.0, 650.0, 60.0, 10.0));
    stretch.reach = Some(70);
    vec![
        Scenario {
            name: "fast-chord",
            title: "Fast chord",
            story: "Three keys land within 4 ms, held 50 ms, let go together. The stroke ends when the first finger lifts.",
            noise: false,
            duration_ms: 140,
            keys: vec![
                k("R4C2", press(10.0, 8.0, 1000.0, 50.0, 8.0)),
                k("R3C3", press(12.0, 8.0, 1000.0, 50.0, 8.0)),
                k("R4C3", press(14.0, 8.0, 1000.0, 50.0, 8.0)),
            ],
        },
        Scenario {
            name: "stretch-key",
            title: "Stretch key not floored",
            story: "T is a stretch key: this finger reaches 65 % of the travel (its reach is set to 70). The key is in the stroke by its own reach; a fixed 90 % line would drop it.",
            noise: false,
            duration_ms: 140,
            keys: vec![k("R4C2", press(10.0, 8.0, 1000.0, 60.0, 8.0)), stretch],
        },
        Scenario {
            name: "large-chord",
            title: "Large chord",
            story: "Six keys, the last five only get to about 60 %. One firm key (S) makes the line fall for the others as the chord grows.",
            noise: false,
            duration_ms: 160,
            keys: vec![
                k("R4C2", press(10.0, 6.0, 1000.0, 70.0, 8.0)),
                k("R3C3", press(11.0, 14.0, 600.0, 60.0, 8.0)),
                k("R4C3", press(12.0, 14.0, 600.0, 60.0, 8.0)),
                k("R3C4", press(13.0, 14.0, 600.0, 60.0, 8.0)),
                k("R4C4", press(14.0, 14.0, 600.0, 60.0, 8.0)),
                k("R3C5", press(15.0, 14.0, 600.0, 60.0, 8.0)),
            ],
        },
        Scenario {
            name: "graze",
            title: "Graze next to a chord",
            story: "H is brushed (35 % deep, slow) while S and T make a stroke. H leaves evidence that never reaches the line: it is out, and says why.",
            noise: false,
            duration_ms: 140,
            keys: vec![
                k("R4C2", press(10.0, 8.0, 1000.0, 50.0, 8.0)),
                k("R3C3", press(11.0, 8.0, 1000.0, 50.0, 8.0)),
                k("R3C5", press(12.0, 20.0, 350.0, 20.0, 15.0)),
            ],
        },
        Scenario {
            name: "same-chord-spread",
            title: "Same chord, spread presses",
            story: "K lands 14 ms after S: inside the window, so it is the same stroke. P lands 30 ms after: past the window, so it starts the next stroke.",
            noise: false,
            duration_ms: 190,
            keys: vec![
                k("R4C2", press(10.0, 8.0, 1000.0, 60.0, 8.0)),
                k("R4C3", press(24.0, 8.0, 1000.0, 46.0, 8.0)),
                k("R3C4", press(40.0, 8.0, 1000.0, 50.0, 8.0)),
            ],
        },
        Scenario {
            name: "overlapped-roll",
            title: "Overlapped roll",
            story: "S is on its way up when T lands. S goes with the first stroke, T starts the next: rollover.",
            noise: false,
            duration_ms: 160,
            keys: vec![
                k("R4C2", press(10.0, 8.0, 1000.0, 40.0, 14.0)),
                k("R3C3", press(52.0, 8.0, 1000.0, 40.0, 10.0)),
            ],
        },
        Scenario {
            name: "bounce-and-noise",
            title: "Bounce and noise",
            story: "S bottoms out and rebounds 6 % for 1 ms; both keys carry sensor noise. The rebound is not a release.",
            noise: true,
            duration_ms: 140,
            keys: vec![
                k(
                    "R4C2",
                    vec![
                        (0.0, 0.0),
                        (10.0, 0.0),
                        (18.0, 1000.0),
                        (30.0, 1000.0),
                        (30.5, 940.0),
                        (31.5, 1000.0),
                        (60.0, 1000.0),
                        (68.0, 0.0),
                        (140.0, 0.0),
                    ],
                ),
                k("R3C3", press(12.0, 8.0, 980.0, 48.0, 8.0)),
            ],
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

fn run(sc: &Scenario, dial: u8) -> Vec<(u32, usize, bool)> {
    let mut cfg = DepthStrokeCfg::with_dial(dial);
    cfg.enabled = true;
    for key in &sc.keys {
        if let Some(r) = key.reach {
            cfg.reach[key_index(key.id).unwrap()] = r;
        }
    }
    let map = StenoMap::LYK;
    let mut ds = DepthStroke::new();
    let mut prev = [false; NUM_KEYS];
    let mut edges = Vec::new();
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
        let out = *ds.step(&cfg, &map, &depth, s * STEP_US);
        for i in 0..NUM_KEYS {
            if out[i] != prev[i] {
                edges.push((s, i, out[i]));
                prev[i] = out[i];
            }
        }
    }
    edges
}

fn render() -> String {
    let mut j =
        String::from("{\n  \"step_us\": 125,\n  \"dials\": [20, 50, 80],\n  \"scenarios\": [\n");
    let all = scenarios();
    for (n, sc) in all.iter().enumerate() {
        let _ = writeln!(
            j,
            "    {{\"name\": \"{}\", \"title\": \"{}\", \"story\": \"{}\", \"noise\": {}, \"duration_ms\": {}, \"keys\": [",
            sc.name, sc.title, sc.story, sc.noise, sc.duration_ms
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
        j.push_str("    ],\n      \"edges\": {");
        for (d, dial) in DIALS.iter().enumerate() {
            let e: Vec<String> = run(sc, *dial)
                .iter()
                .map(|(s, k, up)| format!("[{s},{k},{}]", u8::from(*up)))
                .collect();
            let _ = write!(
                j,
                "\"{dial}\": [{}]{}",
                e.join(","),
                if d + 1 < DIALS.len() { ", " } else { "" }
            );
        }
        let _ = writeln!(j, "}}}}{}", if n + 1 < all.len() { "," } else { "" });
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
    let ups = |name: &str, dial: u8| -> Vec<(u32, usize, bool)> {
        run(scenarios().iter().find(|s| s.name == name).unwrap(), dial)
    };
    // the fast chord: three keys down, all up together once
    let e = ups("fast-chord", 50);
    assert_eq!(e.iter().filter(|x| x.2).count(), 3);
    assert_eq!(e.iter().filter(|x| !x.2).count(), 3);
    // the stretch key is in, by its reach
    assert!(
        ups("stretch-key", 50)
            .iter()
            .any(|x| x.1 == idx("R3C3") && x.2)
    );
    // the graze never is
    assert!(!ups("graze", 50).iter().any(|x| x.1 == idx("R3C5")));
    // the late key is not in the first stroke: P goes down only after the first stroke's keys went up
    let e = ups("same-chord-spread", 50);
    let p_down = e.iter().find(|x| x.1 == idx("R3C4") && x.2).unwrap().0;
    let s_up = e.iter().find(|x| x.1 == idx("R4C2") && !x.2).unwrap().0;
    assert!(s_up <= p_down);
    assert!(
        e.iter().any(|x| x.1 == idx("R4C3") && x.2 && x.0 < s_up),
        "K joined the first stroke"
    );
    // the roll: T goes down only after S is up
    let e = ups("overlapped-roll", 50);
    let t_down = e.iter().find(|x| x.1 == idx("R3C3") && x.2).unwrap().0;
    let s_up = e.iter().find(|x| x.1 == idx("R4C2") && !x.2).unwrap().0;
    assert!(s_up <= t_down);
    // the rebound is not a release: S is released once
    let e = ups("bounce-and-noise", 50);
    assert_eq!(e.iter().filter(|x| x.1 == idx("R4C2") && !x.2).count(), 1);
    let e = ups("large-chord", 50);
    assert_eq!(
        e.iter().filter(|x| x.2).count(),
        6,
        "all six keys of the large chord are in"
    );
}
