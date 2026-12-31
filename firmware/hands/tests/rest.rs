//! Rest passes (`steno_common::rest`) against passes that never rest.
//!
//! Two boards run the scan task's work after the ADC, stage for stage as `app/src/main.rs` has it (the
//! wired build: no radio keys), on the same readings, the same clock and the same things done to them from outside
//! (host commands, the brain coming and going, dry mode, the boot protocol, the typer's pacing). One never rests; the
//! other rests whenever `Rest` lets it. Every pass must hand on the same results, and the state of every stage
//! must be the same: after every pass for the stages a rest pass still runs, and after every pass that the resting
//! board ran in full for the stages it skips (a rest pass leaves those as they are; the board that never rests has
//! by then run them on the same keys, which must have changed nothing but the keymap's clock).

#![allow(clippy::pedantic, clippy::nursery)]

#[path = "util/timed.rs"]
mod timed;
mod util;

use steno_common::calib::{CalPage, Calibration, KeyCal};
use steno_common::early::{self, First, Gate};
use steno_common::engine::KeyTarget;
use steno_common::fnlight::{self, FnLight};
use steno_common::frontend::Frontend;
use steno_common::gamepad::GamepadReport;
use steno_common::hid::NkroReport;
use steno_common::keymap::{BoardEvent, Keyboard, Reports};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::knob::{self, KnobOut, KnobSettings, Knobs};
use steno_common::modes::Change;
use steno_common::mouse::{MouseInput, MouseKeys, MouseReport};
use steno_common::noisefloor::NoiseFloor;
use steno_common::profile::{KeyParams, field};
use steno_common::protocol::Request;
use steno_common::protocol_keymap as pk;
use steno_common::rawgesture::{self, Tap};
use steno_common::rest::{Kept, Probe, Rest};
use steno_common::service::ProfileService;
use steno_common::socd::{SocdMode, SocdPair};
use steno_hands::link::HandsLink;
use steno_hands::scankeys::{Depths, DepthsRead, KeymapLayers, Scan, ScanKeys};
use steno_protocol::link::{FRAME_LEN, Header, Message};

const STENO: usize = 2;
const REST: u16 = 2000;
const SPAN: u16 = 900;

/// Everything a pass hands on, and what it did that the outside sees.
#[derive(Clone, Debug, Default, PartialEq)]
struct Out {
    calibrating: bool,
    reports: Option<Reports>,
    unsettled: bool,
    gesture_keys: (bool, bool),
    sent: Reports,
    mouse: MouseReport,
    mouse_input: Option<MouseInput>,
    knob: KnobOut,
    pad: GamepadReport,
    taps: NkroReport,
    plover: Option<[u8; 9]>,
    rescue: bool,
    events: Vec<String>,
    pressed: Vec<bool>,
    frame: Option<Vec<u8>>,
    dropped: u32,
}

fn calibration() -> Calibration {
    Calibration::from_page(&CalPage {
        keys: [KeyCal {
            rest: REST,
            bottom: REST + SPAN,
            noise: 12,
            noise_bottom: 20,
        }; NUM_KEYS],
        radio: false,
    })
}

struct Side {
    rests: bool,
    /// A key edge's report first (`steno_common::early`), and the engine's outputs at the last pass in full.
    early: bool,
    lead: bool,
    prev_out: [bool; NUM_KEYS],
    last_sent: Reports,
    /// Passes whose keyboard report changed, and those of them handed over early.
    changed: u32,
    changed_early: u32,
    rest: Rest,
    front: Frontend,
    svc: ProfileService,
    kb: Keyboard,
    keys: ScanKeys,
    link: HandsLink,
    fn_light: FnLight,
    knobs: Knobs,
    knob_settings: KnobSettings,
    mouse: MouseKeys,
    refs: steno_common::refs::Refs,
    distance: [u16; NUM_KEYS],
    pressed: [bool; NUM_KEYS],
    held: Reports,
    was_busy: bool,
    rescue: bool,
    // what other tasks set
    epoch: u32,
    boot: bool,
    calibrating: bool,
    output_busy: bool,
    hold: bool,
    mirror: bool,
    leave: bool,
}

impl Side {
    fn new(rests: bool, brain: bool) -> Self {
        let cal = calibration();
        let svc = ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]);
        let mut kb = Keyboard::new();
        kb.switch_to(svc.active_keymap());
        Self {
            rests,
            early: false,
            lead: false,
            prev_out: [false; NUM_KEYS],
            last_sent: Reports::default(),
            changed: 0,
            changed_early: 0,
            rest: Rest::new(),
            front: Frontend::new(&cal, Some(&[REST; NUM_KEYS])),
            svc,
            kb,
            keys: ScanKeys::new(),
            link: util::link(brain),
            fn_light: FnLight::new(),
            knobs: Knobs::new(),
            knob_settings: KnobSettings::DEFAULT,
            mouse: MouseKeys::new(),
            refs: steno_common::refs::DEFAULT_REFS,
            distance: [0; NUM_KEYS],
            pressed: [false; NUM_KEYS],
            held: Reports::default(),
            was_busy: false,
            rescue: false,
            epoch: 0,
            boot: false,
            calibrating: false,
            output_busy: false,
            hold: false,
            mirror: false,
            leave: false,
        }
    }

    /// `with_shared` of another task.
    fn outside(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
    }

    /// One pass of the scan task after the ADC: `scan_task`'s closure and its output gate. Returns whether it rested.
    fn pass(&mut self, raw: &[u16; NUM_KEYS], ms: u32, us: u32, out: &mut Out) -> bool {
        let dry = self.svc.dry.quiet(ms);
        let mut edges;
        let mut mouse_input = None;
        let mut knob = KnobOut::default();
        let calibrating = self.calibrating;
        self.front.set_tracking(!calibrating);
        self.front.set_learning(!calibrating);
        self.front.process(raw, &mut self.distance);
        assert_eq!(
            self.front.deepest(),
            *self.distance.iter().max().unwrap(),
            "the deepest key, as the power plan asks for it"
        );
        while let Some((k, e)) = self.front.take_event() {
            out.events.push(format!("learn {k} {e:?}"));
        }
        let slot = self.svc.target_slot();
        let boot = self.boot;
        // (`led_rapid_trigger`)
        let mut fed = self.distance;
        let led = self.svc.engine.lead_begin(self.front.leads(), &mut fed);
        self.front.led(led);
        self.svc.engine.process(&fed);
        self.svc.engine.lead_end();
        // steno::before_scan
        self.keys.set_quiet(dry);
        self.keys.set_output_busy(self.output_busy);
        self.link.set_hold_strokes(self.hold);
        self.keys.set_keys_mirror(self.mirror);
        let brain = self.link.takes_strokes(ms) || self.link.diverting();
        let touched = self.keys.touched();
        let steno_slot = if boot { 1 } else { slot };
        let reads = self.keys.depths_read(
            steno_slot == STENO,
            self.svc.engine.slot(STENO).map(|p| &p.stroke),
        );
        let probe = Probe {
            epoch: self.epoch,
            slot: slot as u8,
            boot,
            dry,
            host_alive: self.svc.modes.host_alive(ms),
            brain,
            leave: self.leave,
        };
        let moved = calibrating
            || !self.rests
            || touched
            || self.svc.engine.moved()
            || match reads {
                DepthsRead::No => false,
                DepthsRead::Scaled => self.svc.engine.scaled_moved(),
                DepthsRead::Always => true,
            };
        let was_quiet = self.rest.quiet_at(&probe);
        let resting = self.rest.rests(&probe, moved);
        let mut early_report = None;
        let (reports, any_down, gesture_keys) = if let Some(kept) = resting {
            let engine = &self.svc.engine;
            self.front
                .note_visited(|i| (engine.actuated(i), engine.actuation(i)));
            self.knobs.rest(engine, ms);
            (None, kept.any_down, (kept.esc, kept.fn_held))
        } else {
            let engine = &self.svc.engine;
            self.front.set_lead(
                self.lead && steno_slot != STENO,
                engine.steps_stamp(),
                |i| engine.least_step(i),
            );
            // A key edge's report first: the firmware's own gate (`steno_common::early::Gate`), told what
            // `edge_first` tells it
            let mut pre = First::default();
            let gate = Gate {
                quiet: was_quiet,
                steno_rests: self.keys.passes_keys() && !self.leave,
                knobs_idle: self.knobs.idle(),
                radio_calm: true,
                calibrating,
                touched,
                boot,
                dry,
                steno: steno_slot == STENO,
                measuring: false,
                suspended: false,
                off: !self.early,
            };
            if gate.open() {
                let text = self.keys.text_mode();
                pre = early::first(
                    &mut self.svc,
                    &mut self.kb,
                    &self.prev_out,
                    text,
                    ms,
                    &self.held,
                );
                early_report = pre.report.map(|mut r| {
                    r.keyboard.merge(self.svc.engine.taps());
                    r
                });
            }
            edges = pre.edges;
            let mut happened = calibrating;
            let mut scanned = *self.svc.engine.outputs();
            let actuated: [bool; NUM_KEYS] = core::array::from_fn(|i| self.svc.engine.actuated(i));
            let actuation: [u16; NUM_KEYS] = core::array::from_fn(|i| self.svc.engine.actuation(i));
            self.front.note_down(&actuated, &actuation);
            let physical = scanned;
            let raw_tap = if boot || calibrating {
                Tap::None
            } else {
                self.svc.raw_scan(&scanned)
            };
            happened |= raw_tap != Tap::None;
            if raw_tap != Tap::None {
                out.events.push(format!("{raw_tap:?}"));
            }
            let stroke_keys: [bool; NUM_KEYS] = core::array::from_fn(|k| self.keys.in_stroke(k));
            if !stroke_keys[key_index(rawgesture::SPACE_ID).unwrap()] {
                rawgesture::without_fn_space(&mut scanned);
            }
            let fingers = scanned;
            let Scan {
                keys: mut down,
                any_down,
            } = {
                if self.svc.engine.take_stroke_reset() {
                    self.keys.reset_engine();
                }
                self.svc.sync_keyboard(&mut self.kb);
                let map = self.svc.keymap_for(boot);
                if !pre.ticked {
                    self.kb.tick(map, ms);
                }
                let mut layers = KeymapLayers {
                    kb: &mut self.kb,
                    map,
                    ms,
                };
                let stroke = self.svc.engine.slot(STENO).map(|p| &p.stroke);
                let plover_mode = stroke.map_or(steno_common::plover::Mode::Off, |cfg| cfg.plover);
                let scan = self.keys.scan_layers(
                    &mut self.link,
                    steno_slot == STENO,
                    calibrating,
                    scanned,
                    stroke.map(|cfg| Depths {
                        depth: self.svc.engine.scaled(),
                        cfg,
                        refs: &self.refs,
                        now_us: us,
                        actuation: &actuation,
                    }),
                    plover_mode,
                    &mut layers,
                    ms,
                );
                if let Some(r) = self.keys.take_plover() {
                    happened = true;
                    out.plover = Some(r);
                }
                scan
            };
            let map = self.svc.keymap_for(boot);
            let modes = map.modes;
            match self.svc.modes.update(&modes, ms, &fingers) {
                Change::RawOn => {
                    happened = true;
                    out.events.push("raw on".into());
                }
                Change::RawOff => {
                    happened = true;
                    out.events.push("raw off".into());
                }
                Change::None => {}
            }
            let rawm = *self.svc.modes.raw();
            let map = self.svc.keymap_for(boot);
            if calibrating {
                self.fn_light.reset();
            }
            let layers = if pre.ticked {
                pre.layers.get()
            } else {
                self.kb.layers()
            };
            self.rescue = !calibrating
                && self
                    .fn_light
                    .scan(&physical, |i| fnlight::is_fn(map, layers, i), ms);
            knob::keep_down(&mut down, &self.kb, &self.svc.engine);
            for (i, &d) in down.iter().enumerate() {
                let d = d && !rawm[i];
                if d != self.kb.is_pressed(i) {
                    edges = true;
                    if d {
                        self.kb.press_in(map, i);
                    } else {
                        self.kb.release_in(map, i);
                    }
                }
            }
            self.svc.sync_rt(&self.kb, boot);
            if core::mem::take(&mut self.leave) {
                happened = true;
                if self.svc.target_slot() == STENO {
                    self.svc.board_toggle(1);
                }
            }
            while let Some(e) = self.kb.take_event() {
                happened = true;
                match e {
                    BoardEvent::Cmd { id, down } => {
                        if self.svc.dry.command(id, down, ms) {
                            out.events.push(format!("cmd {id} {down}"));
                        }
                    }
                    e @ (BoardEvent::Profile(..) | BoardEvent::GameMode) => {
                        self.svc.board_event(e);
                    }
                    BoardEvent::Led(code) => out.events.push(format!("led {code}")),
                }
            }
            self.svc.on_scan();
            if let Some(e) = self.svc.take_profile_event() {
                happened = true;
                out.events.push(format!("{e:?}"));
            }
            let busy = self.kb.busy();
            let stepping = busy || self.was_busy || self.kb.next_deadline().is_some();
            let rebuild = edges || stepping;
            self.was_busy = busy;
            let reports = rebuild.then(|| self.kb.reports());
            self.pressed = fingers;
            if self.kb.mouse_active() {
                mouse_input = Some(self.kb.mouse_input(self.svc.engine.scaled()));
            }
            let input = self.kb.take_knobs(self.svc.engine.scaled());
            if calibrating {
                self.knobs.reset();
            } else {
                let modifiers = reports.as_ref().unwrap_or(&self.held).keyboard.modifiers();
                let shift = modifiers & 0x22 != 0;
                knob = self
                    .knobs
                    .step(&input, &self.svc.engine, &self.knob_settings, shift, ms);
            }
            if self.kb.take_toggle() {
                happened = true;
                self.svc.engine.cycle_wasd();
            }
            let gesture_keys = (physical[steno_common::dry::ESC_KEY], self.kb.fn_held());
            let quiet = !happened
                && !stepping
                && mouse_input.is_none()
                && knob == KnobOut::default()
                && self.knobs.idle()
                && self.kb.calm()
                && self.svc.settled()
                && self.keys.calm();
            let calm = quiet && !edges && !self.svc.engine.moved();
            self.rest.ran(
                calm,
                quiet,
                probe,
                Kept {
                    any_down,
                    esc: gesture_keys.0,
                    fn_held: gesture_keys.1,
                },
            );
            self.prev_out = *self.svc.engine.outputs();
            (reports, any_down, gesture_keys)
        };
        out.pad = self.svc.engine.gamepad();
        out.taps = *self.svc.engine.taps();
        let unsettled = any_down || self.kb.pending();
        // the output gate (without the typer)
        if let Some(r) = reports {
            self.held = r;
        }
        let quiet = {
            let (esc, func) = gesture_keys;
            self.svc.dry.watch(esc, func, &self.held.keyboard, ms);
            self.svc.dry.suppress(ms, unsettled)
        };
        let mut m = MouseReport::ZERO;
        let sent = if calibrating || quiet {
            self.mouse.reset();
            Reports::default()
        } else {
            match mouse_input {
                Some(input) => m = self.mouse.step(&input),
                None => self.mouse.reset(),
            }
            let mut r = self.held;
            r.keyboard.merge(&out.taps);
            if knob.key != 0 {
                r.keyboard.set(knob.key);
            }
            r
        };
        // the report handed over early is the report the pass ends with
        if let Some(e) = early_report {
            assert_eq!(
                e, sent,
                "the early report of the pass at {ms} ms (quiet {quiet}, knob {knob:?}, reports {reports:?})"
            );
        }
        // (counted outside steno and the boot protocol, where none goes early by design)
        if sent.keyboard != self.last_sent.keyboard
            && self.svc.engine.moved()
            && steno_slot != STENO
            && !boot
        {
            self.changed += 1;
            self.changed_early += u32::from(early_report.is_some());
        }
        self.last_sent = sent;
        out.calibrating = calibrating;
        out.reports = reports;
        out.unsettled = unsettled;
        out.gesture_keys = gesture_keys;
        out.sent = sent;
        out.mouse = m;
        out.mouse_input = mouse_input;
        out.knob = knob;
        out.rescue = self.rescue;
        out.pressed = self.pressed.to_vec();
        out.dropped = self.keys.dropped;
        resting.is_some()
    }

    /// The state of the stages every pass runs: the engine by what it shows (its slots are 100 KB of text), the knobs
    /// and the mouse whole. `whole`: the filter and the engine whole too.
    fn always(&self, whole: bool) -> String {
        let e = &self.svc.engine;
        let keys: Vec<_> = (0..NUM_KEYS)
            .map(|i| {
                (
                    e.outputs()[i],
                    e.scaled()[i],
                    e.actuated(i),
                    e.actuation(i),
                    e.rt_active(i),
                    e.held_over(i),
                    self.distance[i],
                    self.front.filtered(i),
                    self.front.rest(i),
                )
            })
            .collect();
        let mut s = format!(
            "{keys:?}\n{:?} {:?} {:?}\n{:?}\n{:?}",
            e.moved(),
            e.scaled_moved(),
            e.settled(),
            self.knobs,
            self.mouse
        );
        if whole {
            s.push_str(&format!("\n{:?}\n{:?}", self.front, e));
        }
        s
    }

    /// The state of the stages a rest pass skips. Less the keymap's clock (`Keyboard::now`, set by `tick`): the
    /// one thing a rest pass leaves behind, and the next full pass sets it before anything reads it. `whole`: with
    /// every slot's settings and keymap.
    fn skipped(&self, whole: bool) -> String {
        let kb = format!("{:?}", self.kb);
        let (at, end) = (
            kb.rfind(", now: ").expect("Keyboard's clock"),
            kb.rfind(", scan_div: ").expect("the field after it"),
        );
        assert!(at < end && kb[at + 7..end].bytes().all(|c| c.is_ascii_digit()));
        let mut s = format!(
            "{}{}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}\n{:?}",
            &kb[..at],
            &kb[end..],
            self.keys,
            self.fn_light,
            self.svc.modes,
            self.svc.dry,
            self.svc.switch,
            (
                self.svc.target_slot(),
                self.svc.keymap_gen(),
                self.svc.raw_taps(),
                self.svc.game_mode(),
                self.svc.settled()
            ),
        );
        if whole {
            s.push_str(&format!("\n{:?}", self.svc));
        }
        s
    }
}

/// The two texts are the same; if not, where they first differ (the states are tens of kilobytes of text).
#[track_caller]
fn same(a: &str, b: &str, what: &str) {
    if a == b {
        return;
    }
    let at = a
        .bytes()
        .zip(b.bytes())
        .position(|(x, y)| x != y)
        .unwrap_or_else(|| a.len().min(b.len()));
    let cut = |s: &str| {
        let from = (0..=at.saturating_sub(160))
            .rev()
            .find(|&i| s.is_char_boundary(i))
            .unwrap_or(0);
        let to = (at + 160).min(s.len());
        let to = (to..=s.len())
            .find(|&i| s.is_char_boundary(i))
            .unwrap_or(s.len());
        s[from..to].to_owned()
    };
    panic!(
        "{what}: the states differ at byte {at}\n  never rests: ...{}...\n  rests:       ...{}...",
        cut(a),
        cut(b)
    );
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }

    fn one_in(&mut self, n: u32) -> bool {
        self.below(n) == 0
    }
}

/// One key's finger: where it is going (thousandths of the travel), how fast, and how long it stays.
#[derive(Clone, Copy, Default)]
struct Finger {
    at: i32,
    target: i32,
    step: i32,
    stay: u32,
}

/// What a session does to the two boards.
#[derive(Clone, Copy)]
struct Plan {
    seed: u64,
    passes: u32,
    brain: bool,
    /// The slot it starts in.
    slot: usize,
    /// One in so many passes starts a key press (per pass, not per key).
    press_one_in: u32,
    /// One in so many passes something is done from outside.
    outside_one_in: u32,
    crack: bool,
    depth_strokes: bool,
    /// Some keys are raw keys (the host has them while its heartbeat lasts), and the heartbeat comes and goes.
    raw: bool,
    /// The fingers stay on Fn, the mouse layer's key and the knob and mouse keys.
    knobs: bool,
    /// The longest a key stays down, passes.
    stay_max: u32,
    /// The resting board hands a key edge's report over first (`steno_common::early`).
    early: bool,
    /// The newest reading decides outside steno (`Frontend::set_lead`), on both boards.
    lead: bool,
    /// Home-row mod-taps, tap dances, a one-shot, held, toggled and go-to layers, keymap SOCD, keys with modifiers,
    /// a command key and depth binds on the keys a session presses, in every profile but steno.
    rich: bool,
    /// The gaming keys are tuned to their noise (`gametune`), the session goes from its slot to gaming, and a finger
    /// rests on W A S D past the tuned point all along, but for a moment now and then.
    resting: bool,
}

/// What a session saw, to know that it was about what it says.
#[derive(Default, Debug)]
struct Seen {
    raw_events: u32,
    knob_steps: u32,
    mouse_passes: u32,
    plover: u32,
    reports: u32,
    /// Of the resting board: passes whose keyboard report changed, and those of them handed over early.
    changed: u32,
    changed_early: u32,
    /// Passes in gaming with a key of W A S D still waiting for its own thresholds, and those that rested.
    waiting: u32,
    waiting_rested: u32,
}

/// Runs the plan; returns (passes the resting board rested, passes).
fn run(plan: Plan) -> (u32, u32) {
    let (rested, passes, _) = run_seen(plan);
    (rested, passes)
}

fn run_seen(plan: Plan) -> (u32, u32, Seen) {
    let mut seen = Seen::default();
    let mut a = Side::new(false, plan.brain);
    let mut b = Side::new(true, plan.brain);
    b.early = plan.early;
    a.lead = plan.lead;
    b.lead = plan.lead;
    let mut rng = Rng(plan.seed);
    let mut fingers = [Finger::default(); NUM_KEYS];
    let mut feed_brain = plan.brain;
    let mut beat_until = 0u32;
    let mut calibrating_until = 0u32;
    let both = |a: &mut Side, b: &mut Side, f: &dyn Fn(&mut Side)| {
        f(a);
        f(b);
        a.outside();
        b.outside();
    };
    both(&mut a, &mut b, &|s| {
        let _ = s.svc.handle(&Request::ActivateProfile {
            slot: plan.slot as u8,
            focus: true,
        });
        if plan.crack || plan.depth_strokes {
            let mut cfg = s.svc.engine.slot(STENO).unwrap().stroke;
            cfg.enabled = plan.depth_strokes;
            if plan.crack {
                cfg.crack = [70; steno_common::crack::PAIRS];
            }
            s.svc.engine.set_stroke(STENO, cfg, false).unwrap();
        }
    });
    if plan.rich {
        use steno_common::extras::{DepthBind, bind_flag};
        use steno_common::keymap::Action as A;
        use steno_common::keymap::Sub;
        let base: &[(&str, A)] = &[
            ("R4C2", A::ModTap(0x04, 0xE0)),
            ("R4C3", A::ModTap(0x16, 0xE2)),
            ("R4C4", A::ModTap(0x07, 0xE3)),
            ("R4C5", A::ModTap(0x09, 0xE1)),
            ("R4C8", A::ModTap(0x0D, 0xE5)),
            ("R4C9", A::ModTap(0x0E, 0xE6)),
            ("R4C10", A::ModTap(0x0F, 0xE7)),
            ("T4", A::ModTap(0x2C, 0xE1)),
            ("R3C2", A::TapDance(Sub::Key(0x14), Sub::Key(0x29))),
            ("R3C3", A::TapDance(Sub::Mo(3), Sub::Tg(3))),
            ("R3C4", A::OneShot(0xE1)),
            ("R3C5", A::Mo(3)),
            ("T2", A::Tg(4)),
            ("T3", A::TapDance(Sub::OneShot(0xE0), Sub::To(0))),
            ("R3C8", A::Socd(0x04, 0x07)),
            ("R3C9", A::Socd(0x07, 0x04)),
            ("R3C10", A::KeyMods(0x06, 1)),
            ("R5C2", A::Cmd(7)),
            ("R2C2", A::To(3)),
        ];
        let above: &[(u8, &str, A)] = &[
            (3, "R4C2", A::Key(0x50)),
            (3, "R4C3", A::ModTap(0x51, 0xE1)),
            (3, "R3C8", A::To(0)),
            (3, "R4C8", A::KeyMods(0x4F, 2)),
            (4, "R4C2", A::Key(0x04)),
            (4, "R4C3", A::Key(0x16)),
            (4, "R4C4", A::Key(0x07)),
            (4, "R3C4", A::Mo(3)),
        ];
        both(&mut a, &mut b, &|s| {
            for slot in [0u8, 1, 3] {
                let sets = base
                    .iter()
                    .map(|&(k, a)| (0u8, k, a))
                    .chain(above.iter().copied());
                for (layer, key, action) in sets {
                    let mut actions = [A::NoOp; pk::ACTIONS_PER_REPORT];
                    actions[0] = action;
                    let r = s.svc.handle_keymap(
                        &pk::Request::SetKeymap {
                            slot,
                            layer,
                            first: key_index(key).unwrap() as u8,
                            count: 1,
                            actions,
                        },
                        &s.kb,
                        0,
                    );
                    assert!(format!("{r:?}").contains("Ok"), "{key} {action:?}: {r:?}");
                }
                let binds = [
                    (key_index("R4C4").unwrap(), 800, 0x1D, bind_flag::ENABLED),
                    (
                        key_index("R3C10").unwrap(),
                        600,
                        0xE1,
                        bind_flag::ENABLED | bind_flag::HOLD,
                    ),
                ];
                for (n, (key, depth, usage, flags)) in binds.into_iter().enumerate() {
                    s.svc
                        .engine
                        .set_bind(
                            slot as usize,
                            n,
                            DepthBind {
                                key: key as u8,
                                depth,
                                usage,
                                flags,
                            },
                        )
                        .unwrap();
                }
            }
        });
    }
    // the keys a session presses: every one now and then, the steno keys, the thumbs, Fn and the corners mostly
    let favourites: Vec<usize> = [
        "R3C2", "R3C3", "R4C3", "R3C4", "R4C4", "R3C5", "R4C5", "T1", "T2", "T3", "T4", "R3C8",
        "R4C8", "R3C9", "R4C9", "R3C10", "R4C10", "R6C11", "R1C1", "R1C13", "R4C1", "R4C2", "R3C1",
        "R6C3", "R5C12", "R1C10", "R5C13", "R2C2", "R5C2",
    ]
    .iter()
    .filter_map(|id| key_index(id))
    .collect();
    let favourites = if plan.knobs {
        // every key some layer gives a knob, a mouse action or a layer to
        use steno_common::keymap::Action;
        let map = a.svc.active_keymap();
        let mut keys: Vec<usize> = (0..NUM_KEYS)
            .filter(|&k| {
                map.layers.iter().any(|l| {
                    matches!(
                        l.get(k),
                        Some(Action::Knob(_) | Action::Mouse(_) | Action::Fn | Action::MouseLayer)
                    )
                })
            })
            .collect();
        assert!(keys.len() > 4, "the default keymap has knob and mouse keys");
        // Fn and the mouse layer's key often, so the others are what their layers make them
        let layer_keys: Vec<usize> = keys
            .iter()
            .copied()
            .filter(|&k| matches!(map.layers[0].get(k), Some(Action::Fn | Action::MouseLayer)))
            .collect();
        for _ in 0..6 {
            keys.extend(&layer_keys);
        }
        keys
    } else {
        favourites
    };
    if plan.raw {
        both(&mut a, &mut b, &|s| {
            for slot in 0..4 {
                let _ = s.svc.handle_keymap(
                    &pk::Request::SetKeyModes {
                        slot,
                        mode: steno_common::keymaps::KeyMode::Raw,
                        target: steno_common::protocol::Target::keys(&favourites[..8]),
                    },
                    &s.kb,
                    0,
                );
            }
        });
    }
    let wasd = ["R3C3", "R4C2", "R4C3", "R4C4"].map(|k| key_index(k).unwrap());
    if plan.resting {
        both(&mut a, &mut b, &|s| {
            let floor = NoiseFloor::from_calibration(&calibration());
            s.svc.engine.set_noise_floor(Some(floor));
            let p = KeyParams {
                tune: true,
                ..KeyParams::gaming()
            };
            s.svc
                .engine
                .set_key_params(0, field::TUNE, KeyTarget::All, &p)
                .unwrap();
        });
    }
    let mut rested = 0;
    let mut raw = [REST; NUM_KEYS];
    for pass in 0..plan.passes {
        let ms = pass / 8 + 2;
        let us = pass.wrapping_mul(125);
        // the brain's heartbeat, while it is there
        if feed_brain && pass % 800 == 0 {
            let mut frame = [0u8; FRAME_LEN];
            Message::Heartbeat { uptime_ms: ms }
                .encode(
                    Header {
                        seq: (pass / 800) as u16 + 1,
                        ack: 1,
                        flags: 0,
                    },
                    &mut frame,
                )
                .unwrap();
            a.link.on_frame(ms, &frame);
            b.link.on_frame(ms, &frame);
        }
        // keymux's heartbeat, while it is there
        if ms < beat_until && pass % 4000 == 0 {
            both(&mut a, &mut b, &|s| {
                let _ = s.svc.handle_keymap(&pk::Request::HostHeartbeat, &s.kb, ms);
            });
        }
        if a.calibrating && ms >= calibrating_until {
            both(&mut a, &mut b, &|s| s.calibrating = false);
        }
        if plan.raw && rng.one_in(40_000) {
            // keymux comes for a moment; its last beat is good for 3 s more, and then nothing says that it went
            beat_until = ms + 600;
        }
        if rng.one_in(plan.outside_one_in) {
            let what = rng.below(16);
            let n = rng.next();
            match what {
                0 | 1 => both(&mut a, &mut b, &|s| {
                    let _ = s.svc.handle(&Request::ActivateProfile {
                        slot: (n % 4) as u8,
                        focus: n & 16 != 0,
                    });
                }),
                2 => beat_until = ms + 500 + n % 6000,
                3 => both(&mut a, &mut b, &|s| s.svc.dry.set(n & 1 != 0, ms)),
                4 => {
                    // the USB task's flag, not the shared state
                    a.boot = !a.boot;
                    b.boot = a.boot;
                }
                5 => {
                    a.output_busy = !a.output_busy;
                    b.output_busy = a.output_busy;
                }
                6 => {
                    a.mirror = !a.mirror;
                    b.mirror = a.mirror;
                }
                7 => {
                    a.leave = true;
                    b.leave = true;
                }
                8 => {
                    both(&mut a, &mut b, &|s| s.calibrating = true);
                    calibrating_until = ms + 20 + n % 400;
                }
                9 => feed_brain = plan.brain && !feed_brain,
                10 => both(&mut a, &mut b, &|s| {
                    let p = KeyParams {
                        actuation: 200 + (n % 500) as u16,
                        release_point: 100 + (n % 90) as u16,
                        ..KeyParams::typing()
                    };
                    let slot = s.svc.engine.active_slot();
                    let _ = s.svc.engine.set_key_params(
                        slot,
                        field::ACTUATION | field::RELEASE_POINT,
                        if n & 1 == 0 {
                            KeyTarget::All
                        } else {
                            KeyTarget::One((n >> 8) as usize % NUM_KEYS)
                        },
                        &p,
                    );
                }),
                11 => both(&mut a, &mut b, &|s| {
                    let slot = s.svc.engine.active_slot();
                    let pair = SocdPair {
                        key_a: key_index("R4C2").unwrap() as u8,
                        key_b: key_index("R4C4").unwrap() as u8,
                        mode: if n & 1 == 0 {
                            SocdMode::Off
                        } else {
                            SocdMode::LastInputWins
                        },
                        hysteresis: 0,
                    };
                    let _ = s.svc.engine.set_socd(slot, 0, pair);
                }),
                12 => both(&mut a, &mut b, &|s| {
                    s.svc.engine.cycle_wasd();
                }),
                13 => {
                    a.hold = !a.hold;
                    b.hold = a.hold;
                }
                14 => {
                    a.keys.clear();
                    b.keys.clear();
                }
                _ => both(&mut a, &mut b, &|s| {
                    let k = (n >> 4) as usize % NUM_KEYS;
                    let _ = s.svc.handle_keymap(
                        &pk::Request::SetKeyModes {
                            slot: s.svc.engine.active_slot() as u8,
                            mode: if n & 1 == 0 {
                                steno_common::keymaps::KeyMode::Raw
                            } else {
                                steno_common::keymaps::KeyMode::Normal
                            },
                            target: steno_common::protocol::Target::keys(&[k, (k + 7) % NUM_KEYS]),
                        },
                        &s.kb,
                        ms,
                    );
                }),
            }
        }
        if plan.resting && pass == 1000 {
            both(&mut a, &mut b, &|s| {
                let _ = s.svc.handle(&Request::ActivateProfile {
                    slot: 0,
                    focus: true,
                });
            });
        }
        // the fingers
        if rng.one_in(plan.press_one_in) {
            // a chord of one to five keys, landing within a few milliseconds of each other
            for _ in 0..1 + rng.below(5) {
                let k = if rng.one_in(6) {
                    rng.below(NUM_KEYS as u32) as usize
                } else {
                    favourites[rng.below(favourites.len() as u32) as usize]
                };
                if fingers[k].target == 0 && fingers[k].at == 0 {
                    fingers[k] = Finger {
                        at: -(rng.below(40) as i32),
                        target: if rng.one_in(4) {
                            300 + rng.below(650) as i32
                        } else {
                            1040
                        },
                        step: 8 + rng.below(60) as i32,
                        stay: 40 + rng.below(plan.stay_max),
                    };
                }
            }
        }
        for (k, f) in fingers.iter_mut().enumerate() {
            if f.target > 0 {
                if f.at < f.target {
                    f.at = (f.at + f.step).min(f.target);
                } else if f.stay > 0 {
                    f.stay -= 1;
                    // a finger that is not at the bottom is never quite still
                    if f.target < 1000 && rng.one_in(3) {
                        f.at = f.target - rng.below(4) as i32;
                    }
                } else {
                    f.target = 0;
                }
            } else if f.at > 0 {
                f.at = (f.at - f.step.max(1)).max(0);
            } else if f.at < 0 {
                f.at += 1;
            }
            let mut depth = f.at.clamp(0, 1040);
            // lifted for 50 ms every 3 s, one key after the other
            if plan.resting && pass % 24_000 < 23_600 - 400 * (k as u32 % 4) && wasd.contains(&k) {
                depth = depth.max(90);
            }
            let noise = (rng.next() % 5) as i32 - 2;
            raw[k] = (i32::from(REST) + i32::from(SPAN) * depth / 1000 + noise) as u16;
        }
        let (mut oa, mut ob) = (Out::default(), Out::default());
        let ra = a.pass(&raw, ms, us, &mut oa);
        let rb = b.pass(&raw, ms, us, &mut ob);
        assert!(!ra);
        rested += u32::from(rb);
        // what the brain task would send, once a millisecond
        if pass % 8 == 0 {
            for (s, o) in [(&mut a, &mut oa), (&mut b, &mut ob)] {
                let mut frame = [0u8; FRAME_LEN];
                s.link.next_frame(ms, &mut frame);
                o.frame = Some(frame.to_vec());
            }
        }
        seen.raw_events += oa.events.iter().filter(|e| e.starts_with("raw o")).count() as u32;
        seen.knob_steps += u32::from(oa.knob != KnobOut::default());
        seen.mouse_passes += u32::from(oa.mouse_input.is_some());
        seen.plover += u32::from(oa.plover.is_some());
        seen.reports += u32::from(oa.reports.is_some());
        let waits =
            b.svc.engine.active_slot() == 0 && wasd.iter().any(|&k| b.svc.engine.held_over(k));
        seen.waiting += u32::from(waits);
        seen.waiting_rested += u32::from(waits && rb);
        let what = format!("pass {pass} of seed {} (rested: {rb})", plan.seed);
        same(&format!("{oa:?}"), &format!("{ob:?}"), &what);
        let whole = pass % 1024 == 0 || pass + 1 == plan.passes;
        same(&a.always(whole), &b.always(whole), &what);
        if !rb || whole {
            same(&a.skipped(whole), &b.skipped(whole), &what);
        }
    }
    seen.changed = b.changed;
    seen.changed_early = b.changed_early;
    (rested, plan.passes, seen)
}

const BASE: Plan = Plan {
    seed: 1,
    passes: 60_000,
    brain: true,
    slot: 1,
    press_one_in: 900,
    outside_one_in: 5_000,
    crack: false,
    depth_strokes: false,
    raw: false,
    knobs: false,
    stay_max: 1500,
    early: false,
    lead: false,
    rich: false,
    resting: false,
};

/// Every session above again with a key edge's report handed over first on the resting board
/// (`steno_common::early`): against the board that never rests and never does, every output and every state the
/// same, and (in `Side::pass`) every early report the report its pass ends with.
#[test]
fn a_key_edges_report_first_changes_nothing() {
    let mut plans = Vec::new();
    for seed in 1..=4 {
        plans.push(Plan { seed, ..BASE });
    }
    for seed in 11..=14 {
        plans.push(Plan {
            seed,
            slot: STENO,
            ..BASE
        });
    }
    for (seed, slot) in [(21, STENO), (22, 0), (23, 3)] {
        plans.push(Plan {
            seed,
            slot,
            brain: false,
            ..BASE
        });
    }
    for seed in 31..=33 {
        plans.push(Plan {
            seed,
            slot: STENO,
            crack: true,
            ..BASE
        });
    }
    for (seed, slot) in [(41, STENO), (42, 1), (43, STENO)] {
        plans.push(Plan {
            seed,
            slot,
            depth_strokes: true,
            passes: 40_000,
            ..BASE
        });
    }
    for seed in 61..=62 {
        plans.push(Plan {
            seed,
            raw: true,
            passes: 400_000,
            press_one_in: 2_500,
            outside_one_in: 60_000,
            ..BASE
        });
    }
    for seed in 71..=74 {
        plans.push(Plan {
            seed,
            knobs: true,
            press_one_in: 300,
            outside_one_in: 20_000,
            ..BASE
        });
    }
    for seed in 51..=56 {
        plans.push(Plan {
            seed,
            slot: (seed % 4) as usize,
            press_one_in: 150,
            outside_one_in: 400,
            passes: 40_000,
            crack: seed % 2 == 0,
            ..BASE
        });
    }
    // the owner's kind of keymap on the keys pressed, in typing, gaming and raw, with little and with much done
    // from outside
    for (seed, slot, outside_one_in, press_one_in) in [
        (81, 1, 60_000, 900),
        (82, 1, 5_000, 300),
        (83, 0, 60_000, 600),
        (84, 0, 3_000, 150),
        (85, 3, 20_000, 400),
        (86, 1, 400, 150),
    ] {
        plans.push(Plan {
            seed,
            slot,
            outside_one_in,
            press_one_in,
            rich: true,
            passes: 150_000,
            ..BASE
        });
    }
    let (mut changed, mut early) = (0, 0);
    for plan in plans {
        // (and on every other session the newest reading decides, on both boards)
        let (.., seen) = run_seen(Plan {
            early: true,
            lead: plan.seed % 2 == 1,
            ..plan
        });
        eprintln!(
            "seed {} slot {}: {} of {} reports early",
            plan.seed, plan.slot, seen.changed_early, seen.changed
        );
        changed += seen.changed;
        early += seen.changed_early;
    }
    assert!(early > 1000, "{early} of {changed} reports went early");
}

/// Typing and gaming with nothing done from outside: most key edges' reports go first. The rest are keys that land
/// within a pass or two of another, keys under Fn, and whatever a mod-tap or a tap dance has on the clock.
#[test]
fn most_key_edges_go_first_in_typing_and_gaming() {
    for (seed, slot, rich, least) in [
        (91, 1, false, 75),
        (92, 0, false, 70),
        (93, 1, true, 45),
        (94, 0, true, 45),
    ] {
        let (.., seen) = run_seen(Plan {
            seed,
            slot,
            rich,
            early: true,
            lead: true,
            outside_one_in: u32::MAX,
            press_one_in: 1500,
            passes: 400_000,
            ..BASE
        });
        eprintln!(
            "slot {slot} rich {rich}: {} of {} early",
            seen.changed_early, seen.changed
        );
        assert!(
            seen.changed > 300 && seen.changed_early * 100 >= seen.changed * least,
            "slot {slot} rich {rich}: {} of {} reports went early",
            seen.changed_early,
            seen.changed
        );
    }
}

#[test]
fn typing_rests_between_the_keys_and_nothing_differs() {
    let mut rested = 0;
    let mut passes = 0;
    for seed in 1..=4 {
        let (r, p) = run(Plan { seed, ..BASE });
        rested += r;
        passes += p;
    }
    // most passes of a typing session have nothing to do
    assert!(rested * 10 > passes * 6, "{rested} of {passes} rested");
}

#[test]
fn steno_with_the_brain() {
    let mut rested = 0;
    let mut passes = 0;
    for seed in 11..=14 {
        let (r, p) = run(Plan {
            seed,
            slot: STENO,
            ..BASE
        });
        rested += r;
        passes += p;
    }
    assert!(rested * 10 > passes * 6, "{rested} of {passes} rested");
}

#[test]
fn steno_without_a_brain_and_gaming() {
    for (seed, slot) in [(21, STENO), (22, 0), (23, 3)] {
        let (r, p) = run(Plan {
            seed,
            slot,
            brain: false,
            ..BASE
        });
        assert!(r * 10 > p * 5, "{r} of {p} rested");
    }
}

/// A finger that rests on a tuned key since gaming was entered does not keep the passes running in full.
#[test]
fn a_finger_resting_on_a_tuned_key_lets_the_passes_rest() {
    for (seed, early) in [(101, false), (102, true)] {
        let (rested, passes, seen) = run_seen(Plan {
            seed,
            early,
            resting: true,
            outside_one_in: u32::MAX,
            press_one_in: 1500,
            passes: 30_000,
            ..BASE
        });
        assert!(rested * 10 > passes * 6, "{rested} of {passes} rested");
        assert!(
            seen.waiting > 3000 && seen.waiting_rested * 10 > seen.waiting * 6,
            "{seen:?}"
        );
        assert!(!early || seen.changed_early * 2 > seen.changed, "{seen:?}");
    }
    // and with the settings changing under it
    run(Plan {
        seed: 103,
        resting: true,
        passes: 40_000,
        ..BASE
    });
}

#[test]
fn crack_assist_reads_the_depths() {
    for seed in 31..=33 {
        let (r, p) = run(Plan {
            seed,
            slot: STENO,
            crack: true,
            ..BASE
        });
        assert!(r * 10 > p * 3, "{r} of {p} rested");
    }
}

#[test]
fn depth_strokes_work_every_pass_in_steno_and_by_depth_elsewhere() {
    for (seed, slot) in [(41, STENO), (42, 1), (43, STENO)] {
        run(Plan {
            seed,
            slot,
            depth_strokes: true,
            passes: 40_000,
            ..BASE
        });
    }
}

#[test]
fn raw_keys_follow_the_heartbeat_through_the_rests() {
    for seed in 61..=63 {
        let (r, p, seen) = run_seen(Plan {
            seed,
            raw: true,
            passes: 400_000,
            press_one_in: 2_500,
            outside_one_in: 60_000,
            ..BASE
        });
        assert!(r * 10 > p * 5, "{r} of {p} rested");
        // the host's keys go to it and come back a few times
        assert!(seen.raw_events >= 2, "{seen:?}");
    }
}

#[test]
fn knob_and_mouse_keys() {
    for seed in 71..=74 {
        let (.., seen) = run_seen(Plan {
            seed,
            knobs: true,
            press_one_in: 300,
            outside_one_in: 20_000,
            ..BASE
        });
        assert!(seen.knob_steps > 20, "{seen:?}");
    }
    // taps with nothing else going on: what a knob step leaves to time (its pulse, the gap after it, a stab)
    for seed in 75..=78 {
        let (r, p, seen) = run_seen(Plan {
            seed,
            knobs: true,
            press_one_in: 2_000,
            stay_max: 120,
            outside_one_in: 60_000,
            passes: 150_000,
            ..BASE
        });
        assert!(seen.knob_steps > 20, "{seen:?}");
        assert!(r * 10 > p * 5, "{r} of {p} rested");
    }
}

#[test]
fn a_busy_session_with_much_done_from_outside() {
    for seed in 51..=56 {
        run(Plan {
            seed,
            slot: (seed % 4) as usize,
            press_one_in: 150,
            outside_one_in: 400,
            passes: 40_000,
            crack: seed % 2 == 0,
            ..BASE
        });
    }
}
