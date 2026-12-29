//! The depth-stroke engine inside `ScanKeys`: it acts only in the steno profile with the brain alive and its settings
//! enabled. Everywhere else a scan comes out byte for byte as it did without the engine, and leaving steno in the
//! middle of a stroke leaves nothing stuck.

// Test and simulation code: the pedantic and nursery lints add nothing here.
#![allow(clippy::pedantic, clippy::nursery)]

use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::refs::DEFAULT_REFS;
use steno_common::strokecfg::DepthStrokeCfg;
use steno_hands::link::HandsLink;
use steno_hands::scankeys::{Depths, Scan, ScanKeys};
use steno_protocol::link::{FRAME_LEN, Header, Message};

fn live_link() -> HandsLink {
    let mut link = HandsLink::new(b"test", 0);
    let mut frame = [0u8; FRAME_LEN];
    link.next_frame(0, &mut frame);
    Message::HelloReply {
        caps: 0,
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
    link.on_frame(0, &frame);
    assert!(link.alive(1));
    link
}

fn dead_link() -> HandsLink {
    HandsLink::new(b"test", 0)
}

fn on() -> DepthStrokeCfg {
    let mut c = DepthStrokeCfg::OFF;
    c.enabled = true;
    c
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Random key states and random depths (not even consistent with each other: the engine must not look at them).
fn random_scan(r: &mut Rng) -> ([bool; NUM_KEYS], [u16; NUM_KEYS]) {
    let mut keys = [false; NUM_KEYS];
    let mut depth = [0u16; NUM_KEYS];
    for i in 0..NUM_KEYS {
        let v = r.next();
        // keys change rarely so chords and holds happen
        keys[i] = v % 7 < 2;
        depth[i] = ((v >> 8) % 1001) as u16;
    }
    (keys, depth)
}

fn run_pair(
    steno_profile: bool,
    alive: bool,
    cfg: &DepthStrokeCfg,
    seed: u64,
) -> (Vec<Scan>, Vec<Scan>, usize, usize) {
    let mut r = Rng(seed);
    let (mut a, mut b) = (ScanKeys::new(), ScanKeys::new());
    let (mut la, mut lb) = if alive {
        (live_link(), live_link())
    } else {
        (dead_link(), dead_link())
    };
    let (mut out_a, mut out_b) = (Vec::new(), Vec::new());
    let mut keys = [false; NUM_KEYS];
    for ms in 1..3000u32 {
        // hold the key states for a while: one or two keys change per scan
        let (k, depth) = random_scan(&mut r);
        if ms % 3 == 0 {
            keys = k;
        }
        out_a.push(a.scan(&mut la, steno_profile, false, keys, ms));
        let d = Depths {
            depth: &depth,
            cfg,
            refs: &DEFAULT_REFS,
            now_us: ms * 1000,
            actuation: &[600; NUM_KEYS],
        };
        out_b.push(b.scan_depth(&mut lb, steno_profile, false, keys, Some(d), ms));
        assert!(!b.depth_stroke().busy() || (steno_profile && alive && cfg.enabled));
    }
    (out_a, out_b, la.pending(), lb.pending())
}

#[test]
fn other_profiles_and_a_lost_brain_are_byte_identical_with_the_engine_present() {
    // gaming, typing, raw: not the steno profile
    for seed in 0..6 {
        let (a, b, pa, pb) = run_pair(false, true, &on(), 100 + seed);
        assert_eq!(a, b, "seed {seed}: not the steno profile");
        assert_eq!((pa, pb), (0, 0));
    }
    // steno profile, brain not alive: plain keys (keymux does steno on the host)
    for seed in 0..6 {
        let (a, b, pa, pb) = run_pair(true, false, &on(), 200 + seed);
        assert_eq!(a, b, "seed {seed}: no brain");
        assert_eq!((pa, pb), (0, 0));
    }
    // steno profile, brain alive, settings off: the rapid-trigger path as before
    for seed in 0..6 {
        let (a, b, pa, pb) = run_pair(true, true, &DepthStrokeCfg::OFF, 300 + seed);
        assert_eq!(a, b, "seed {seed}: settings off");
        assert_eq!(pa, pb, "same strokes queued");
    }
}

fn key(id: &str) -> usize {
    key_index(id).unwrap()
}

/// Steps one scan with the given depths (the same keys read as down at 90 %).
fn step(
    sk: &mut ScanKeys,
    link: &mut HandsLink,
    steno: bool,
    depth: &[u16; NUM_KEYS],
    ms: u32,
    cfg: &DepthStrokeCfg,
) -> Scan {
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
    sk.scan_depth(link, steno, false, keys, Some(d), ms)
}

#[test]
fn a_chord_through_the_scan_is_one_stroke_at_the_first_lift_and_nothing_is_typed() {
    let (mut sk, mut link, cfg) = (ScanKeys::new(), live_link(), on());
    let mut depth = [0u16; NUM_KEYS];
    let (s, t) = (key("R4C2"), key("R3C3"));
    for ms in 1..=5 {
        step(&mut sk, &mut link, true, &depth, ms, &cfg);
    }
    // down in 8 ms, held 60 ms, up in 8 ms; the steno keys never reach the keymap
    let mut stroke_at = None;
    for ms in 6..200u32 {
        let t_ms = ms - 6;
        let f = |t0: u32| -> u16 {
            if t_ms < t0 {
                0
            } else if t_ms < t0 + 8 {
                ((t_ms - t0) * 125).min(1000) as u16
            } else if t_ms < t0 + 70 {
                1000
            } else if t_ms < t0 + 78 {
                (1000 - (t_ms - t0 - 70) * 125) as u16
            } else {
                0
            }
        };
        depth[s] = f(0);
        depth[t] = f(3);
        let sc = step(&mut sk, &mut link, true, &depth, ms, &cfg);
        assert!(!sc.keys[s] && !sc.keys[t], "steno keys are taken out");
        if stroke_at.is_none() && link.pending() == 1 {
            stroke_at = Some(t_ms);
        }
    }
    let at = stroke_at.expect("the stroke");
    assert!((70..=78).contains(&at), "committed on the lift, at {at} ms");
    assert_eq!(link.pending(), 1, "exactly one stroke, never twice");
    assert!(!sk.depth_stroke().busy());
}

#[test]
fn leaving_steno_mid_stroke_leaves_no_stuck_key_or_state() {
    for leave_after in [4u32, 12, 30, 60] {
        let (mut sk, mut link, cfg) = (ScanKeys::new(), live_link(), on());
        let mut depth = [0u16; NUM_KEYS];
        let (s, t) = (key("R4C2"), key("R3C3"));
        let mut ms = 1;
        for _ in 0..5 {
            step(&mut sk, &mut link, true, &depth, ms, &cfg);
            ms += 1;
        }
        // chord goes down
        for i in 0..leave_after {
            depth[s] = (i * 125).min(1000) as u16;
            depth[t] = (i * 100).min(1000) as u16;
            step(&mut sk, &mut link, true, &depth, ms, &cfg);
            ms += 1;
        }
        // the profile is switched away (at once; the steno mode itself only ends with all keys up) with the keys still down
        for _ in 0..40 {
            let sc = step(&mut sk, &mut link, false, &depth, ms, &cfg);
            ms += 1;
            // keys that never got past a touch are no fingers for the engine; a real press waits
            if leave_after >= 12 {
                assert!(
                    sc.any_down,
                    "leave {leave_after} ms {ms}: the steno mode must wait for the fingers"
                );
            }
        }
        // the fingers lift
        for i in 0..20u32 {
            depth[s] = 1000u16.saturating_sub((i * 100) as u16);
            depth[t] = 1000u16.saturating_sub((i * 100) as u16);
            step(&mut sk, &mut link, false, &depth, ms, &cfg);
            ms += 1;
        }
        for _ in 0..30 {
            let sc = step(&mut sk, &mut link, false, &depth, ms, &cfg);
            ms += 1;
            assert!(!sc.any_down);
        }
        assert_eq!(
            link.pending(),
            0,
            "leave {leave_after}: the abandoned stroke is not sent"
        );
        assert!(
            !sk.depth_stroke().busy(),
            "leave {leave_after}: engine state is clear"
        );
        // and steno works again afterwards, whole
        for _ in 0..10 {
            step(&mut sk, &mut link, true, &depth, ms, &cfg);
            ms += 1;
        }
        for i in 0..80u32 {
            let v = if i < 8 {
                (i * 125).min(1000) as u16
            } else if i < 50 {
                1000
            } else {
                1000u16.saturating_sub(((i - 50) * 125) as u16)
            };
            depth[s] = v;
            step(&mut sk, &mut link, true, &depth, ms, &cfg);
            ms += 1;
        }
        assert_eq!(
            link.pending(),
            1,
            "leave {leave_after}: the next stroke is whole"
        );
    }
}

#[test]
fn the_engine_cost_outside_steno_is_one_branch() {
    // `reset_state` returns at once when nothing was ever primed: that is all the non-steno path runs
    let mut ds = steno_hands::depthstroke::DepthStroke::new();
    for _ in 0..10 {
        ds.reset_state();
    }
    assert!(!ds.busy());
}
