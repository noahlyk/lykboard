//! Host cost of the scan task's per-scan work, phase by phase (`cargo run --release -p steno-hands --example scan_cost`).
//!
//! Runs the same library calls `app/src/main.rs` `scan_task` makes after the ADC scan, in the same order, on a
//! synthetic steno session (chords pressed and released, the brain up, the steno profile), and prints the mean time of
//! each phase on this machine. The numbers are the host's: they rank the phases (what to make faster first) and show
//! a change's effect; the board's own per-phase times are `lykboard-calib diag`'s scan and passes lines.
//!
//! The scan's rest passes (`steno_common::rest`) are on as on the board; `REST=0` in the environment runs every pass
//! in full, as before them. `perf stat -e instructions:u` on either gives the instructions a pass (the F723 spends
//! about two cycles on each of them: 2026-12-29, `docs/CHANGELOG.md`); `SCANS=n` sets the number of passes.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::too_many_lines
)]

use std::hint::black_box;
use std::time::Instant;

use steno_common::calib::{CalPage, Calibration, Calibrator, KeyCal};
use steno_common::fnlight::{self, FnLight};
use steno_common::frontend::Frontend;
use steno_common::keymap::{Keyboard, Reports};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::knob::{self, KnobSettings, Knobs};
use steno_common::mouse::MouseKeys;
use steno_common::rest::{Kept, Probe, Rest};
use steno_common::service::ProfileService;
use steno_hands::scankeys::{Depths, DepthsRead, KeymapLayers, ScanKeys};
use steno_hands::typing::Typer;
use steno_hands::typist::Typist;
use steno_protocol::link::{FRAME_LEN, Header, Message};

const STENO: usize = 2;
const PHASES: [&str; 10] = [
    "front (calibrator, filter, depth)",
    "engine (rapid trigger, SOCD)",
    "gate (steno prelude, probe)        + rest pass: learner's note, knob history",
    "raw gesture + stroke keys          (full passes only, as the four below)",
    "steno capture (scan_layers)",
    "keyboard (modes, fn light, press/release, rt sync)",
    "reports + knobs + mouse",
    "typer + typist",
    "led snapshot (every 32nd scan)",
    "total",
];

fn link_alive() -> steno_hands::link::HandsLink {
    let mut link = steno_hands::link::HandsLink::new(b"bench", 0);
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
    link
}

fn main() {
    let scans: u32 = std::env::var("SCANS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(400_000);
    let resting = std::env::var("REST").map_or(true, |v| v != "0");
    // the profile the session is typed in: the steno slot (2), or `SLOT=1` for typing, `SLOT=0` for gaming
    let slot: usize = std::env::var("SLOT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(STENO);
    let mut gate = Rest::new();
    let rest = 2000u16;
    let span = 900u16;
    let keys_cal = [KeyCal {
        rest,
        bottom: rest + span,
        noise: 12,
        noise_bottom: 20,
    }; NUM_KEYS];
    let page = CalPage {
        keys: keys_cal,
        radio: false,
    };
    let boot_rest = [rest; NUM_KEYS];
    let cal = Calibration::from_page(&page);
    let mut front = Frontend::new(&cal, Some(&boot_rest));
    let mut calibrator = Calibrator::new();
    let mut profiles = ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]);
    if slot != profiles.target_slot() {
        profiles.board_toggle(slot as u8);
    }
    let mut kb = Keyboard::new();
    kb.switch_to(profiles.active_keymap());
    let mut keys_engine = ScanKeys::new();
    let mut link = link_alive();
    let mut typer = Typer::new();
    let mut typist = Typist::new();
    let mut fn_light = FnLight::new();
    let mut knobs = Knobs::new();
    let knob_settings = KnobSettings::DEFAULT;
    let mut mouse = MouseKeys::new();
    let refs = steno_common::refs::DEFAULT_REFS;
    let mut distance = [0u16; NUM_KEYS];
    let mut held = Reports::default();
    let mut was_busy = false;
    // chords: a few steno keys pressed over 4 ms, held 15 ms, released over 4 ms, 10 ms apart
    let chords: [&[&str]; 4] = [
        &["R3C2", "R3C3", "R4C3", "T1"],
        &["R3C8", "R3C9", "R4C9", "R4C10", "T3"],
        &["R3C4", "R4C4", "R3C5", "T2"],
        &["R3C10", "R3C11", "R4C11", "T4"],
    ];
    let chords: Vec<Vec<usize>> = chords
        .iter()
        .map(|c| c.iter().filter_map(|id| key_index(id)).collect())
        .collect();
    let mut t = [0u128; PHASES.len()];
    let (mut rest_ns, mut full_ns) = (0u128, 0u128);
    let mut rng = 0x1234_5678u32;
    let total_start = Instant::now();
    for scan in 0..scans {
        let ms = scan / 8 + 1;
        let us = scan * 125;
        // the depth of each key this scan
        let phase = scan % 264;
        let chord = &chords[(scan / 264) as usize % chords.len()];
        let depth_permille: u32 = match phase {
            0..32 => phase * 1000 / 32,
            32..152 => 1000,
            152..184 => 1000 - (phase - 152) * 1000 / 32,
            _ => 0,
        };
        let mut raw = [rest; NUM_KEYS];
        for (i, r) in raw.iter_mut().enumerate() {
            rng = rng.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (rng >> 29) as u16;
            let d = if chord.contains(&i) {
                depth_permille
            } else {
                0
            };
            *r = rest + (u32::from(span) * d / 1000) as u16 + noise;
        }
        let p0 = Instant::now();
        // front
        calibrator.feed(&raw);
        front.set_tracking(true);
        front.set_learning(true);
        front.process(&raw, &mut distance);
        let p1 = Instant::now();
        profiles.engine.process(&distance);
        let p2 = Instant::now();
        // the steno side as it is now, and whether the pass rests (`steno::before_scan`, the gate)
        keys_engine.set_quiet(false);
        keys_engine.set_output_busy(!typer.idle() || link.pending() > 0);
        link.set_hold_strokes(typer.backlogged());
        keys_engine.set_keys_mirror(false);
        let stroke_cfg = profiles.engine.slot(STENO).map(|p| &p.stroke);
        let probe = Probe {
            epoch: 0,
            slot: profiles.target_slot() as u8,
            boot: false,
            dry: profiles.dry.quiet(ms),
            host_alive: profiles.modes.host_alive(ms),
            brain: link.takes_strokes(ms) || link.diverting(),
            leave: false,
        };
        let moved = !resting
            || keys_engine.touched()
            || profiles.engine.moved()
            || match keys_engine.depths_read(slot == STENO, stroke_cfg) {
                DepthsRead::No => false,
                DepthsRead::Scaled => profiles.engine.scaled_moved(),
                DepthsRead::Always => true,
            };
        if gate.rests(&probe, moved).is_some() {
            let engine = &profiles.engine;
            front.note_visited(|i| (engine.actuated(i), engine.actuation(i)));
            knobs.rest(engine, ms);
            let p3 = Instant::now();
            let mut r = held;
            typist.observe(&r.keyboard, 0, None, ms, |c| {
                let _ = link.key(c);
            });
            typer.env.mods = r.keyboard.0[0];
            if let Some((rep, _)) = typer.poll_paced(true, ms) {
                r.keyboard = rep;
            }
            black_box(r);
            let p4 = Instant::now();
            if scan % 8 == 0 {
                let mut frame = [0u8; FRAME_LEN];
                link.next_frame(ms, &mut frame);
                black_box(&frame);
            }
            t[0] += p1.duration_since(p0).as_nanos();
            t[1] += p2.duration_since(p1).as_nanos();
            t[2] += p3.duration_since(p2).as_nanos();
            t[7] += p4.duration_since(p3).as_nanos();
            rest_ns += p4.duration_since(p0).as_nanos();
            t[9] += p4.duration_since(p0).as_nanos();
            continue;
        }
        let mut happened = profiles.engine.moved();
        let mut scanned = *profiles.engine.outputs();
        let actuated: [bool; NUM_KEYS] = core::array::from_fn(|i| profiles.engine.actuated(i));
        let actuation: [u16; NUM_KEYS] = core::array::from_fn(|i| profiles.engine.actuation(i));
        front.note_down(&actuated, &actuation);
        let physical = scanned;
        let p2b = Instant::now();
        let _tap = profiles.raw_scan(&scanned);
        let stroke_keys: [bool; NUM_KEYS] = core::array::from_fn(|k| keys_engine.in_stroke(k));
        black_box(&stroke_keys);
        steno_common::rawgesture::without_fn_space(&mut scanned);
        let fingers = scanned;
        let p3 = Instant::now();
        let s = {
            profiles.sync_keyboard(&mut kb);
            let map = profiles.keymap_for(false);
            kb.tick(map, ms);
            let mut layers = KeymapLayers {
                kb: &mut kb,
                map,
                ms,
            };
            let stroke = profiles.engine.slot(STENO).map(|p| &p.stroke);
            let plover_mode = stroke.map_or(steno_common::plover::Mode::Off, |cfg| cfg.plover);
            let r = keys_engine.scan_layers(
                &mut link,
                slot == STENO,
                false,
                scanned,
                stroke.map(|cfg| Depths {
                    depth: profiles.engine.scaled(),
                    cfg,
                    refs: &refs,
                    now_us: us,
                    actuation: &actuation,
                }),
                plover_mode,
                &mut layers,
                ms,
            );
            happened |= keys_engine.take_plover().is_some();
            r
        };
        let p4 = Instant::now();
        // the brain task's exchange, once a millisecond (not the scan's time)
        if scan % 8 == 0 {
            let mut frame = [0u8; FRAME_LEN];
            link.next_frame(ms, &mut frame);
            black_box(&frame);
        }
        let p4 = p4 + p4.elapsed();
        let mut down = s.keys;
        let map = profiles.keymap_for(false);
        let modes = map.modes;
        let _ = profiles.modes.update(&modes, ms, &fingers);
        let rawm = *profiles.modes.raw();
        let map = profiles.keymap_for(false);
        let layers = kb.layers();
        black_box(fn_light.scan(&physical, |i| fnlight::is_fn(map, layers, i), ms));
        knob::keep_down(&mut down, &kb, &profiles.engine);
        let mut edges = false;
        for (i, &d) in down.iter().enumerate() {
            let d = d && !rawm[i];
            if d != kb.is_pressed(i) {
                edges = true;
                if d {
                    kb.press_in(map, i);
                } else {
                    kb.release_in(map, i);
                }
            }
        }
        profiles.sync_rt(&kb, false);
        while let Some(e) = kb.take_event() {
            happened = true;
            black_box(e);
        }
        profiles.on_scan();
        happened |= profiles.take_profile_event().is_some();
        let p5 = Instant::now();
        let busy = kb.busy();
        let rebuild = edges || busy || was_busy || kb.next_deadline().is_some();
        was_busy = busy;
        if rebuild {
            held = kb.reports();
        }
        if kb.mouse_active() {
            let input = kb.mouse_input(profiles.engine.scaled());
            black_box(mouse.step(&input));
        } else {
            mouse.reset();
        }
        let input = kb.take_knobs(profiles.engine.scaled());
        let modifiers = held.keyboard.modifiers();
        let out = knobs.step(
            &input,
            &profiles.engine,
            &knob_settings,
            modifiers & 0x22 != 0,
            ms,
        );
        black_box(out);
        black_box(*profiles.engine.taps());
        black_box(profiles.engine.gamepad());
        let calm = !happened
            && !rebuild
            && !kb.mouse_active()
            && out == knob::KnobOut::default()
            && knobs.idle()
            && kb.calm()
            && profiles.settled()
            && keys_engine.calm();
        gate.ran(
            calm,
            calm,
            probe,
            Kept {
                any_down: s.any_down,
                esc: physical[steno_common::dry::ESC_KEY],
                fn_held: kb.fn_held(),
            },
        );
        let p6 = Instant::now();
        let mut r = held;
        typist.observe(&r.keyboard, 0, None, ms, |c| {
            let _ = link.key(c);
        });
        typer.env.mods = r.keyboard.0[0];
        if let Some((rep, _)) = typer.poll_paced(true, ms) {
            r.keyboard = rep;
        }
        black_box(r);
        let p7 = Instant::now();
        if scan % 32 == 0 {
            // the LED task's tick: a copy of the depths and two key masks
            let pressed = steno_common::ledmap::mask_by_led(|k| physical[k]);
            let has = steno_common::ledmap::mask_by_led(|k| distance[k] > 0);
            black_box((distance, pressed, has));
        }
        let p8 = Instant::now();
        let ps = [p0, p1, p2, p2b, p3, p4, p5, p6, p7, p8];
        for i in 0..9 {
            t[i] += ps[i + 1].duration_since(ps[i]).as_nanos();
        }
        t[9] += p8.duration_since(p0).as_nanos();
        full_ns += p8.duration_since(p0).as_nanos();
    }
    let wall = total_start.elapsed();
    println!("{scans} scans in {:.2} s (host)", wall.as_secs_f64());
    for (name, ns) in PHASES.iter().zip(t) {
        println!("{:>9.1} ns/scan  {name}", ns as f64 / f64::from(scans));
    }
    println!(
        "{} passes rested ({:.1} ns each), {} ran in full ({:.1} ns each)",
        gate.rested,
        rest_ns as f64 / f64::from(gate.rested.max(1)),
        gate.full,
        full_ns as f64 / f64::from(gate.full.max(1)),
    );
}
