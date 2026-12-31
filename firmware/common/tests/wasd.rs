//! The WASD fast path (`steno_common::wasd`): the visit against a model of the mux and the ADCs' injected sequences, the
//! four keys against the real engine, keymap and front end, pass by pass, and rebounds, noise and hand-backs.
//!
//! `Board` runs a period as the firmware does: the scan through the front end, the pass's engine, its keymap and its
//! report, and the visit that ends the scan, which may fall anywhere between those (the pass runs beside the
//! interrupt). The glue is the firmware's own functions (`plan`, `Fast`, `feed`); what is modelled is
//! `app/src/wasd.rs`, which only orders them.

#![allow(clippy::pedantic, clippy::nursery)]

use steno_common::calib::{CalPage, Calibration, KeyCal};
use steno_common::engine::KeyTarget;
use steno_common::extras::{A, D, DEFAULT_WASD_KEYS, S, W, WasdMap, WasdMode};
use steno_common::frontend::Frontend;
use steno_common::gamepad::GamepadReport;
use steno_common::hid::{NkroReport, key};
use steno_common::keymap::Keyboard;
use steno_common::keytable::{KEY_SLOTS, MUX_INPUTS, NUM_KEYS, SCAN_MATRIX, key_index};
use steno_common::noisefloor::NoiseFloor;
use steno_common::profile::{KeyParams, field};
use steno_common::protocol::Request;
use steno_common::service::ProfileService;
use steno_common::socd::{SocdMode, SocdPair};
use steno_common::wasd::{self, Bound, Fast, Hw, KEYS, Read, Stop, Visit, flag, plan};
use steno_common::wasd_meter::{Completion, Meter};

const REST: u16 = 2000;
const SPAN: u16 = 1500;
const USAGE: [u8; 4] = [key::W, key::A, key::S, key::D];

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

    fn unit(&mut self) -> f64 {
        (f64::from(self.next()) + 1.0) / 2_147_483_649.0
    }

    fn gauss(&mut self) -> f64 {
        (-2.0 * self.unit().ln()).sqrt() * (core::f64::consts::TAU * self.unit()).cos()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The visit

/// What key `k` reads.
fn truth(k: usize) -> u16 {
    (k as u16 * 53 + 7) & 0x0FFF
}

/// The mux and the ADCs: an injected sequence converts, in the order its register says, what the selected state shows on
/// its channels.
#[derive(Default)]
struct Adcs {
    jdr: [[u16; 4]; 3],
    running: u8,
    stops: Vec<u8>,
    conversions: u32,
    stuck: Option<usize>,
}

impl Hw for Adcs {
    fn convert(&mut self, stop: &Stop) {
        assert_eq!(self.running, 0, "the selects moved while an ADC converted");
        self.stops.push(stop.step);
        for adc in 0..3 {
            if stop.adcs & (1 << adc) == 0 {
                continue;
            }
            self.running |= 1 << adc;
            // RM0431 ADC_JSQR: JL + 1 conversions, the last of JSQ1..4
            let r = stop.jsqr[adc];
            let n = (r >> 20 & 3) as usize + 1;
            for i in 0..n {
                let channel = (r >> (5 * (4 - n + i)) & 31) as u8;
                let mux = MUX_INPUTS
                    .iter()
                    .position(|m| usize::from(m.adc) == adc + 1 && m.channel == channel)
                    .expect("a channel that is a mux input of this ADC");
                self.jdr[adc][i] =
                    SCAN_MATRIX[mux][usize::from(stop.step)].map_or(0xAAA, |k| truth(k.into()));
                self.conversions += 1;
            }
        }
    }

    fn wait(&mut self, stop: &Stop) -> Result<(), usize> {
        assert_eq!(self.running, stop.adcs);
        if let Some(a) = self.stuck
            && stop.adcs & (1 << a) != 0
        {
            return Err(a);
        }
        self.running = 0;
        Ok(())
    }

    fn reading(&self, read: Read) -> u16 {
        assert_eq!(self.running, 0);
        self.jdr[usize::from(read.adc)][usize::from(read.rank)]
    }
}

/// The board's wiring for the default keys, and for any four keys the visit reads exactly those, each once, with
/// each select state once.
#[test]
fn a_visit_reads_the_four_keys_and_nothing_else() {
    let v = Visit::of(&DEFAULT_WASD_KEYS);
    // W and S share a state: three stops, four conversions (the generated key table)
    assert_eq!(v.stops().len(), 3);
    let mut hw = Adcs::default();
    let x = wasd::sample(&v, &mut hw).unwrap();
    assert_eq!(x, DEFAULT_WASD_KEYS.map(|k| truth(k.into())));
    assert_eq!((hw.stops.len(), hw.conversions), (3, 4));

    let mut rng = Rng(4);
    for _ in 0..20_000 {
        let mut keys = [0u8; KEYS];
        for n in 0..KEYS {
            keys[n] = loop {
                let k = rng.below(NUM_KEYS as u32) as u8;
                if !keys[..n].contains(&k) {
                    break k;
                }
            };
        }
        let v = Visit::of(&keys);
        let mut hw = Adcs::default();
        assert_eq!(
            wasd::sample(&v, &mut hw),
            Ok(keys.map(|k| truth(k.into()))),
            "{keys:?}"
        );
        assert_eq!(hw.conversions, 4);
        let mut states: Vec<u8> = keys
            .iter()
            .map(|&k| KEY_SLOTS[usize::from(k)].channel)
            .collect();
        states.sort_unstable();
        states.dedup();
        assert_eq!(hw.stops, states, "each state once, in the scan's order");
        for (slot, &k) in keys.iter().enumerate() {
            assert_eq!(
                wasd::sample_one(&v, slot as u8, &mut hw),
                Some(truth(k.into()))
            );
        }
        // an ADC that never finishes: no readings
        let adc = usize::from(v.stops()[0].reads[0].adc);
        hw = Adcs {
            stuck: Some(adc),
            ..Adcs::default()
        };
        assert_eq!(wasd::sample(&v, &mut hw), Err(adc));
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The board

struct Board {
    front: Frontend,
    svc: ProfileService,
    kb: Keyboard,
    fast: Fast,
    bound: Option<Bound>,
    /// The switches; the fast path is wanted at all.
    flags: u8,
    closing: bool,
    distance: [u16; NUM_KEYS],
    last: NkroReport,
    last_pad: GamepadReport,
    /// What the host was sent, with the period.
    sent: Vec<(u32, NkroReport)>,
    pads: Vec<(u32, GamepadReport)>,
    period: u32,
    armed_periods: u32,
    /// Something keeps it from being used (no lock, no high speed ...).
    unusable: bool,
}

impl Board {
    fn new(flags: u8, noise: u16) -> Self {
        Self::tuned(flags, noise, false)
    }

    /// ... with W A S D tuned to their noise (`gametune`), if `tune`.
    fn tuned(flags: u8, noise: u16, tune: bool) -> Self {
        let page = CalPage {
            keys: core::array::from_fn(|i| KeyCal {
                rest: REST,
                // (both ways round)
                bottom: if i % 2 == 0 { REST + SPAN } else { REST - SPAN },
                noise,
                noise_bottom: noise / 2,
            }),
            radio: false,
        };
        let cal = Calibration::from_page(&page);
        let mut svc = ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]);
        let _ = svc.handle(&Request::ActivateProfile {
            slot: 0,
            focus: true,
        });
        if tune {
            let e = &mut svc.engine;
            e.set_noise_floor(Some(NoiseFloor::from_calibration(&cal)));
            let params = KeyParams {
                tune: true,
                ..KeyParams::gaming()
            };
            let keys = DEFAULT_WASD_KEYS.map(usize::from);
            e.set_key_params(0, field::TUNE, KeyTarget::List(&keys), &params)
                .unwrap();
        }
        let mut kb = Keyboard::new();
        kb.switch_to(svc.active_keymap());
        Self {
            front: Frontend::new(&cal, Some(&[REST; NUM_KEYS])),
            svc,
            kb,
            fast: Fast::new(),
            bound: None,
            flags,
            closing: false,
            distance: [0; NUM_KEYS],
            last: NkroReport::default(),
            last_pad: GamepadReport::ZERO,
            sent: Vec::new(),
            pads: Vec::new(),
            period: 0,
            armed_periods: 0,
            unusable: false,
        }
    }

    fn send(&mut self, r: NkroReport) {
        if let Some((_, before)) = self.sent.last() {
            assert_ne!(*before, r, "a report sent twice at {}", self.period);
        }
        self.sent.push((self.period, r));
    }

    fn release(&mut self) {
        if let Some(back) = self.fast.disarm() {
            back.hand_back(&mut self.svc.engine);
            self.last = back.keyboard;
            if let Some(p) = back.pad {
                self.last_pad = p;
            }
        }
    }

    /// The visit at the end of the scan.
    fn visit(&mut self, readings: [u16; KEYS], again: [u16; KEYS]) {
        if !self.fast.armed() {
            return;
        }
        let busy = self.fast.still(&readings);
        if busy == 0 {
            return;
        }
        let out = self
            .fast
            .moving(&readings, busy, |_, slot| Some(again[usize::from(slot)]));
        if let Some(r) = out.keyboard {
            self.send(r);
        }
        if let Some(p) = out.pad {
            self.pads.push((self.period, p));
        }
    }

    /// One period: the scan's readings, the visit's (twice), and where in the pass the visit falls (0 to 3; 4: right
    /// after the pass has handed its report over).
    fn period(&mut self, raw: &[u16; NUM_KEYS], x: [u16; KEYS], again: [u16; KEYS], place: u32) {
        let ms = self.period / 8;
        self.armed_periods += u32::from(self.fast.armed());
        if place == 0 {
            self.visit(x, again);
        }
        self.front.process(raw, &mut self.distance);
        // `app/src/wasd.rs` `rapid_trigger`
        let mut said = None;
        if self.fast.armed() {
            if !self.unusable
                && !self.closing
                && self.svc.engine.settled()
                && self.fast.follow(&self.svc.engine, &self.front)
            {
                said = Some((self.fast.lanes(), self.fast.tell()));
            } else if let Some(last) = self.fast.last_word() {
                said = Some((self.fast.lanes(), last));
            } else {
                self.release();
            }
        }
        if let Some((lanes, said)) = said {
            wasd::feed(
                &mut self.svc.engine,
                &lanes,
                &said,
                self.front.leads(),
                &self.distance,
                |e, d| {
                    e.process(d);
                },
            );
        } else {
            let mut fed = self.distance;
            let led = self.svc.engine.lead_begin(self.front.leads(), &mut fed);
            self.front.led(led);
            self.svc.engine.process(&fed);
            self.svc.engine.lead_end();
        }
        if place == 1 {
            self.visit(x, again);
        }
        // the keymap's part of a pass
        self.svc.sync_keyboard(&mut self.kb);
        let map = self.svc.keymap_for(false);
        self.kb.tick(map, ms);
        let out = *self.svc.engine.outputs();
        for (i, &on) in out.iter().enumerate() {
            if on != self.kb.is_pressed(i) {
                if on {
                    self.kb.press_in(map, i);
                } else {
                    self.kb.release_in(map, i);
                }
            }
        }
        self.svc.sync_rt(&self.kb, false);
        if self.kb.take_toggle() {
            self.svc.engine.cycle_wasd();
        }
        if self.fast.armed()
            && !self.bound.unwrap().holds(
                &self.kb,
                self.svc.keymap_for(false),
                self.svc.modes.raw(),
                self.svc.keymap_gen(),
            )
        {
            self.closing = true;
        }
        let r = self.kb.reports().keyboard;
        let mut visited = place != 4;
        if place == 2 {
            self.visit(x, again);
        }
        if r != self.last {
            self.last = r;
            if self.fast.armed() {
                let mut slot = None;
                self.fast.give(&r, |r| slot = Some(r));
                if let Some(r) = slot {
                    self.send(r);
                }
                if place == 4 {
                    self.visit(x, again);
                    visited = true;
                }
            } else {
                self.send(r);
            }
        }
        if !visited {
            self.visit(x, again);
        }
        let pad = self.svc.engine.gamepad();
        if pad != self.last_pad {
            if !self.fast.has_pad() {
                self.pads.push((self.period, pad));
            }
            self.last_pad = pad;
        }
        if self.flags & flag::FAST != 0
            && !self.unusable
            && !self.fast.armed()
            && let Some(p) = plan(
                &self.svc.engine,
                &self.front,
                &self.kb,
                self.svc.keymap_for(false),
                self.svc.modes.raw(),
                self.svc.keymap_gen(),
            )
        {
            self.closing = false;
            self.bound = Some(p.bound());
            self.fast.arm(&p, self.flags, self.last, self.last_pad);
        }
        if place == 3 {
            self.visit(x, again);
        }
        self.period += 1;
    }

    /// The four usages in the report the host has.
    fn held(&self) -> [bool; KEYS] {
        self.sent
            .last()
            .map_or([false; KEYS], |(_, r)| USAGE.map(|u| r.contains(u)))
    }

    /// (period, key, down) of every edge the host saw on the four usages.
    fn edges(&self) -> Vec<(u32, usize, bool)> {
        let mut was = [false; KEYS];
        let mut all = Vec::new();
        for (t, r) in &self.sent {
            for (n, u) in USAGE.into_iter().enumerate() {
                if r.contains(u) != was[n] {
                    was[n] = !was[n];
                    all.push((*t, n, was[n]));
                }
            }
        }
        all
    }
}

/// A finger on a key: LSB of travel, on its way to `target` at `speed` a period.
#[derive(Clone, Copy, Default)]
struct Finger {
    at: f64,
    target: f64,
    speed: f64,
}

impl Finger {
    fn step(&mut self) {
        let d = self.target - self.at;
        self.at += d.clamp(-self.speed, self.speed);
    }
}

fn reading(i: usize, travel: f64) -> u16 {
    let t = travel.round();
    (f64::from(REST) + if i.is_multiple_of(2) { t } else { -t }).clamp(0.0, 4095.0) as u16
}

/// One period of `boards` with the fingers `f` (by key), noise of `sigma`. The visit reads the keys 50 us after the
/// scan; its second conversion has its own noise.
fn run_period(boards: &mut [Board], f: &mut [Finger; NUM_KEYS], sigma: f64, rng: &mut Rng) {
    let mut raw = [REST; NUM_KEYS];
    for i in 0..NUM_KEYS {
        raw[i] = reading(i, f[i].at + sigma * rng.gauss());
    }
    let mut later = *f;
    for g in &mut later {
        let step = g.speed * 0.4;
        g.at += (g.target - g.at).clamp(-step, step);
    }
    let take = |rng: &mut Rng| {
        DEFAULT_WASD_KEYS.map(|k| reading(k.into(), later[usize::from(k)].at + sigma * rng.gauss()))
    };
    let (x, again) = (take(rng), take(rng));
    let place = rng.below(5);
    for b in boards {
        b.period(&raw, x, again, place);
    }
    for g in f {
        g.step();
    }
}

fn bind(b: &mut Board, first: u8, action: steno_common::keymap::Action) {
    use steno_common::protocol_keymap as pk;
    let mut actions = [steno_common::keymap::Action::NoOp; pk::ACTIONS_PER_REPORT];
    actions[0] = action;
    let r = b.svc.handle_keymap(
        &pk::Request::SetKeymap {
            slot: 0,
            layer: 0,
            first,
            count: 1,
            actions,
        },
        &b.kb,
        0,
    );
    assert!(format!("{r:?}").contains("Ok"), "{r:?}");
}

fn pairs(b: &mut Board, mode: SocdMode) {
    for (n, (a, d)) in [(A, D), (W, S)].into_iter().enumerate() {
        b.svc
            .engine
            .set_socd(
                0,
                n,
                SocdPair {
                    key_a: DEFAULT_WASD_KEYS[a],
                    key_b: DEFAULT_WASD_KEYS[d],
                    mode,
                    hysteresis: 30,
                },
            )
            .unwrap();
    }
}

/// Random play on W A S D and other keys: the host sees the same edges of the four keys, in the same order, from the
/// fast path as from the ordinary scan, never later than two periods after it and mostly before; everything else in
/// the reports is untouched; no edge is ever taken back.
#[test]
fn the_host_sees_the_same_keys_and_sooner() {
    let others: Vec<usize> = ["R3C4", "R4C5", "R5C1", "T1", "R2C2"]
        .iter()
        .filter_map(|id| key_index(id))
        .collect();
    for (seed, mode) in [
        (1, SocdMode::Off),
        (2, SocdMode::LastInputWins),
        (3, SocdMode::FirstInputWins),
        (4, SocdMode::Neutral),
    ] {
        for flags in [
            flag::FAST,
            flag::FAST | flag::RC,
            flag::FAST | flag::RC | flag::QUICK,
        ] {
            let mut rng = Rng(seed * 100 + u64::from(flags));
            let mut boards = [Board::new(0, 12), Board::new(flags, 12)];
            for b in &mut boards {
                pairs(b, mode);
            }
            let mut f = [Finger::default(); NUM_KEYS];
            for t in 0..400_000u32 {
                // whole strokes, so that both see the same ones; a new one only when the last is over
                if t % 160 == 0 {
                    let keys: Vec<usize> = DEFAULT_WASD_KEYS
                        .iter()
                        .map(|&k| k.into())
                        .chain(others.iter().copied())
                        .collect();
                    let i = keys[rng.below(keys.len() as u32) as usize];
                    let down = f[i].target > 0.0;
                    f[i].target = if down {
                        0.0
                    } else {
                        f64::from(SPAN) * (0.4 + 0.6 * rng.unit())
                    };
                    f[i].speed = 12.0 + 150.0 * rng.unit();
                }
                run_period(&mut boards, &mut f, 0.0, &mut rng);
            }
            let [slow, fast] = &boards;
            assert!(
                fast.armed_periods > 200_000,
                "armed {} of 400,000 periods",
                fast.armed_periods
            );
            let (a, b) = (slow.edges(), fast.edges());
            assert!(a.len() > 400, "{} edges", a.len());
            for n in 0..KEYS {
                let of = |e: &[(u32, usize, bool)]| -> Vec<(u32, bool)> {
                    e.iter().filter(|x| x.1 == n).map(|x| (x.0, x.2)).collect()
                };
                let (a, b) = (of(&a), of(&b));
                assert_eq!(a.len(), b.len(), "key {n}, {mode:?}, flags {flags}");
                let mut gain = 0i64;
                for (x, y) in a.iter().zip(&b) {
                    assert_eq!(x.1, y.1);
                    assert!(
                        y.0 <= x.0 + 2,
                        "key {n} {mode:?} flags {flags}: at {} from the scan, {} from the fast path",
                        x.0,
                        y.0
                    );
                    gain += i64::from(x.0) - i64::from(y.0);
                }
                assert!(gain > 0);
            }
            // the other keys' part: the same sequence of states
            let rest = |b: &Board| -> Vec<NkroReport> {
                let mut all: Vec<NkroReport> = b
                    .sent
                    .iter()
                    .map(|(_, r)| {
                        let mut r = *r;
                        for u in USAGE {
                            r.clear(u);
                        }
                        r
                    })
                    .collect();
                all.dedup();
                all
            };
            assert_eq!(rest(slow), rest(fast));
        }
    }
}

/// Under last input wins a change of direction is one report: the new key down and the old one up together.
#[test]
fn a_change_of_direction_is_one_report() {
    let mut b = [Board::new(flag::FAST, 12)];
    pairs(&mut b[0], SocdMode::LastInputWins);
    let mut f = [Finger::default(); NUM_KEYS];
    let mut rng = Rng(8);
    let (a, d) = (
        usize::from(DEFAULT_WASD_KEYS[A]),
        usize::from(DEFAULT_WASD_KEYS[D]),
    );
    let mut go = |b: &mut [Board; 1], i: usize, to: f64, f: &mut [Finger; NUM_KEYS]| {
        f[i].target = to;
        f[i].speed = 60.0;
        let n = b[0].sent.len();
        for _ in 0..100 {
            run_period(b, f, 1.0, &mut rng);
        }
        b[0].sent.len() - n
    };
    go(&mut b, a, 0.0, &mut f);
    assert!(b[0].fast.armed());
    assert_eq!(go(&mut b, a, 1400.0, &mut f), 1);
    assert_eq!(b[0].held(), [false, true, false, false]);
    assert_eq!(go(&mut b, d, 1400.0, &mut f), 1, "D down and A up together");
    assert_eq!(b[0].held(), [false, false, false, true]);
    assert_eq!(go(&mut b, d, 0.0, &mut f), 1, "and back");
    assert_eq!(b[0].held(), [false, true, false, false]);
    assert_eq!(go(&mut b, a, 0.0, &mut f), 1);
    assert_eq!(b[0].held(), [false; 4]);
}

/// Everything that ends the fast path, at any moment of a stroke: a layer key, a profile switch, an edit, the WASD mode,
/// the lock lost. A held key never leaves the report because of it, and the keys work on.
#[test]
fn a_held_key_stays_held_when_the_fast_path_ends() {
    let mut rng = Rng(12);
    let w = usize::from(DEFAULT_WASD_KEYS[W]);
    let fn_key = steno_common::rawgesture::FN_KEY;
    for round in 0..3_000u32 {
        let what = round % 5;
        let mut b = [Board::new(flag::FAST | flag::RC, 24)];
        let mut f = [Finger::default(); NUM_KEYS];
        for _ in 0..80 {
            run_period(&mut b, &mut f, 3.0, &mut rng);
        }
        assert!(b[0].fast.armed(), "round {round}");
        f[w].target = f64::from(SPAN) * (0.5 + 0.5 * rng.unit());
        f[w].speed = 20.0 + 180.0 * rng.unit();
        // until some time after the press
        let mut after = 1 + rng.below(12);
        while after != 0 {
            run_period(&mut b, &mut f, 3.0, &mut rng);
            after -= u32::from(b[0].held()[W]);
        }
        let n = b[0].edges().len();
        assert_eq!(
            n,
            1,
            "round {round}: {:?} finger {:?}",
            b[0].edges(),
            f[w].speed
        );
        match what {
            0 => {
                f[fn_key].target = 1400.0;
                f[fn_key].speed = 100.0;
            }
            1 => {
                let _ = b[0].svc.handle(&Request::ActivateProfile {
                    slot: 1,
                    focus: true,
                });
            }
            2 => pairs(&mut b[0], SocdMode::LastInputWins),
            3 => b[0].unusable = true,
            _ => {
                // a new calibration: another rest level and span
                f[fn_key].target = 0.0;
                b[0].closing = true;
            }
        }
        for _ in 0..60 {
            run_period(&mut b, &mut f, 3.0, &mut rng);
        }
        assert!(!b[0].fast.armed(), "round {round}");
        assert_eq!(
            b[0].edges().len(),
            1,
            "round {round}, case {what}: {:?}",
            b[0].edges()
        );
        assert!(b[0].held()[W]);
        f[w].target = 0.0;
        for _ in 0..200 {
            run_period(&mut b, &mut f, 3.0, &mut rng);
        }
        assert_eq!(b[0].edges().len(), 2, "round {round}, case {what}");
        assert!(!b[0].held()[W]);
    }
}

/// The stick and the triggers: the fast path's gamepad report ends where the engine's own does, in analog and Rocket
/// League modes; W and S type in the latter and nothing in the former.
#[test]
fn the_pad_is_the_engines_a_little_sooner() {
    for (seed, map, types) in [
        (1u64, WasdMap::STICK, false),
        (2, WasdMap::RACING, false),
        (3, WasdMap::ROCKET, true),
    ] {
        let mut boards = [Board::new(0, 12), Board::new(flag::FAST, 12)];
        for b in &mut boards {
            b.svc
                .engine
                .set_extras(0, WasdMode::Analog, DEFAULT_WASD_KEYS, map, 64)
                .unwrap();
        }
        let mut rng = Rng(seed);
        let mut f = [Finger::default(); NUM_KEYS];
        let mut compared = 0;
        for t in 0..200_000u32 {
            if t % 400 == 0 {
                let i = usize::from(DEFAULT_WASD_KEYS[rng.below(4) as usize]);
                f[i].target = if rng.below(3) == 0 {
                    0.0
                } else {
                    f64::from(SPAN) * rng.unit()
                };
                f[i].speed = 5.0 + 100.0 * rng.unit();
            }
            run_period(&mut boards, &mut f, 0.0, &mut rng);
            if t % 400 == 399 {
                // everything has stood still for a while: the same pad to within the filter's last LSB
                let pad = |b: &Board| b.pads.last().map_or(GamepadReport::ZERO, |p| p.1);
                let (a, b) = (pad(&boards[0]), pad(&boards[1]));
                let near = |x: i32, y: i32| (x - y).abs() <= 80;
                assert!(
                    near(a.x.into(), b.x.into())
                        && near(a.y.into(), b.y.into())
                        && near(a.lt.into(), b.lt.into())
                        && near(a.rt.into(), b.rt.into()),
                    "{map:?} at {t}: {a:?} {b:?}"
                );
                compared += u32::from(!a.is_neutral());
                assert_eq!(boards[0].held(), boards[1].held(), "{map:?} at {t}");
            }
        }
        assert!(compared > 100, "{map:?}: {compared}");
        assert!(boards[1].armed_periods > 50_000 && boards[1].fast.lanes().pad.contains(&true));
        assert_eq!(boards[1].edges().is_empty(), !types);
    }
}

/// What it does not stand in for: another profile, a depth bind or an SOCD partner outside the four, SOCD by depth,
/// two keys that type the same letter, a layer that is on.
#[test]
fn it_leaves_alone_what_it_cannot_do() {
    use steno_common::extras::{DepthBind, bind_flag};
    let armed = |change: &dyn Fn(&mut Board)| {
        let mut b = [Board::new(flag::FAST, 12)];
        change(&mut b[0]);
        let mut f = [Finger::default(); NUM_KEYS];
        let mut rng = Rng(1);
        for _ in 0..20 {
            run_period(&mut b, &mut f, 0.0, &mut rng);
        }
        b[0].fast.armed()
    };
    assert!(armed(&|_| {}));
    assert!(armed(&|b| pairs(b, SocdMode::Neutral)));
    assert!(!armed(&|b| pairs(b, SocdMode::DepthWins)));
    assert!(!armed(&|b| {
        let _ = b.svc.handle(&Request::ActivateProfile {
            slot: 1,
            focus: true,
        });
    }));
    assert!(!armed(&|b| {
        b.svc
            .engine
            .set_socd(
                0,
                0,
                SocdPair {
                    key_a: DEFAULT_WASD_KEYS[W],
                    key_b: key_index("R5C2").unwrap() as u8,
                    mode: SocdMode::LastInputWins,
                    hysteresis: 0,
                },
            )
            .unwrap();
    }));
    assert!(!armed(&|b| {
        b.svc
            .engine
            .set_bind(
                0,
                0,
                DepthBind {
                    key: DEFAULT_WASD_KEYS[W],
                    depth: 900,
                    usage: key::LSHIFT,
                    flags: bind_flag::ENABLED | bind_flag::HOLD,
                },
            )
            .unwrap();
    }));
    let bind = |b: &mut Board, id: &str, action| bind(b, key_index(id).unwrap() as u8, action);
    use steno_common::keymap::Action;
    assert!(!armed(&|b| bind(b, "R5C2", Action::Key(key::W))));
    assert!(!armed(&|b| bind(
        b,
        "R3C3",
        Action::ModTap(key::W, key::LSHIFT)
    )));
    assert!(armed(&|b| bind(b, "R3C3", Action::Key(0x87))), "remapped");
}

/// Held anywhere, at the calibrated noise and at one and a half times that, with a bad conversion now and then: a held
/// key is never let go and a key at rest never pressed, whatever the switches.
#[test]
fn noise_and_bad_conversions_make_no_edge() {
    for flags in [
        flag::FAST,
        flag::FAST | flag::RC | flag::PREDICT,
        flag::FAST | flag::RC | flag::QUICK,
    ] {
        for times in [1.0, 1.5] {
            let sigma = times * 24.0 / 6.0;
            let mut b = [Board::new(flags, 24)];
            let mut rng = Rng(33);
            let mut f = [Finger::default(); NUM_KEYS];
            for _ in 0..20 {
                run_period(&mut b, &mut f, sigma, &mut rng);
            }
            // W held at the bottom or in mid travel, A just past its point, S and D at rest
            for (n, at) in [(W, if times > 1.0 { 750.0 } else { 1500.0 }), (A, 260.0)] {
                let i = usize::from(DEFAULT_WASD_KEYS[n]);
                f[i].target = at;
                f[i].speed = 20.0;
            }
            for _ in 0..200 {
                run_period(&mut b, &mut f, sigma, &mut rng);
            }
            assert_eq!(b[0].held(), [true, true, false, false]);
            let edges = b[0].edges().len();
            let mut wrong = 0u32;
            for _ in 0..3_000_000 {
                let mut x = DEFAULT_WASD_KEYS
                    .map(|k| reading(k.into(), f[usize::from(k)].at + sigma * rng.gauss()));
                let again = DEFAULT_WASD_KEYS
                    .map(|k| reading(k.into(), f[usize::from(k)].at + sigma * rng.gauss()));
                if rng.below(500) == 0 {
                    // a conversion that is off by anything
                    x[rng.below(4) as usize] = rng.below(4096) as u16;
                    wrong += 1;
                }
                b[0].visit(x, again);
            }
            assert_eq!(b[0].edges().len(), edges, "flags {flags} noise {times}");
            assert!(wrong > 1000);
        }
    }
}

/// Rebounds as in `lead.rs`, one key, random: strokes that end at `stops` (from, to; LSB from rest) and spring back.
/// `alike`: a second conversion reads what the first did, so that both sides see the very same readings; otherwise it
/// has noise of its own. `flags`: the fast path's; it is held against the ordinary engine on the filter of the same readings. Returns the
/// hits, those with more presses than one stroke has by the filter, those with more by the fast path than by the
/// filter or the stroke, those after which the key is up in one and down in the other, and those with more by the
/// filter than by the fast path.
fn rebounds(
    flags: u8,
    (noise, tuned): (u16, bool),
    alike: bool,
    stops: &[(f64, f64)],
    hits: u32,
) -> [u32; 5] {
    let i = usize::from(DEFAULT_WASD_KEYS[W]);
    let sigma = f64::from(noise) / 6.0;
    let mut rng = Rng(7);
    let mut count = [hits, 0, 0, 0, 0];
    for _ in 0..hits {
        let (from, to) = stops[rng.below(stops.len() as u32) as usize];
        let speed = 15.0 + 235.0 * rng.unit();
        let len = 2 + rng.below(18);
        let decay = if rng.below(2) == 0 { 0.0 } else { 0.5 };
        let mut size = 140.0 * rng.unit();
        let dir = f64::signum(to - from);
        let phase = rng.unit();
        let mut path = vec![];
        for t in 0..(((to - from).abs() / speed).ceil() as u32 + 1) {
            path.push(from + dir * (speed * (f64::from(t) + phase)).min((to - from).abs()));
        }
        while size >= 4.0 {
            for t in 0..len {
                let s = core::f64::consts::PI * (f64::from(t) + phase) / f64::from(len);
                path.push(to - dir * size * s.sin());
            }
            size *= decay;
        }
        path.extend([to; 90]);
        let mut b = Board::tuned(flags, noise, tuned);
        let raw = [REST; NUM_KEYS];
        for _ in 0..60 {
            b.period(&raw, [REST; KEYS], [REST; KEYS], 3);
        }
        assert!(b.fast.armed());
        let mut slow = Board::tuned(0, noise, tuned);
        slow.period(&raw, [REST; KEYS], [REST; KEYS], 3);
        let keep = (-125.0f64 / 48.4).exp();
        let mut y = 0.0;
        let arrive = (0..80).map(|t| from * f64::from(t + 1) / 80.0);
        let (mut presses, mut was) = ([0u32; 2], [false; 2]);
        for (t, x) in arrive.chain([from; 20]).chain(path).enumerate() {
            y = x + (y - x) * keep;
            let mut one = || {
                let mut r = [REST; KEYS];
                r[W] = reading(i, y + sigma * rng.gauss());
                r
            };
            let (x0, second) = (one(), one());
            let x1 = if alike { x0 } else { second };
            b.visit(x0, x1);
            let mut raw = [REST; NUM_KEYS];
            raw[i] = x0[W];
            slow.period(&raw, x0, x1, 3);
            for (n, board) in [&b, &slow].into_iter().enumerate() {
                let on = board.held()[W];
                presses[n] += u32::from(t >= 100 && on && !was[n]);
                was[n] = on;
            }
        }
        let stroke = u32::from(dir > 0.0);
        count[1] += u32::from(presses[1] > stroke);
        count[2] += u32::from(presses[0] > presses[1].max(stroke));
        count[3] += u32::from(was[0] != was[1]);
        count[4] += u32::from(presses[1] > presses[0].max(stroke));
    }
    count
}

/// Noise, LSB peak to peak, and whether the keys are tuned to it.
const KINDS: [(u16, bool); 4] = [(9, false), (24, false), (9, true), (14, true)];

/// Both ways of the second conversion. On the very same readings the fast path without `QUICK` doubles no key that the
/// filter does not (one in thousands with the RC undone). With noise of its own on the second conversion the two see different readings, and a rebound that
/// is right at the step may go either way: then the fast path doubles no more of them in all than the filter does.
/// Returns the keys that ended the other way.
fn compare(name: &str, flags: u8, kind: (u16, bool), stops: &[(f64, f64)], hits: u32) -> u32 {
    let mut ended = 0;
    for alike in [true, false] {
        let [_, filter, extra, ends, fewer] = rebounds(flags, kind, alike, stops, hits);
        eprintln!(
            "{name}: noise {} tuned {} flags {flags:#04x} second conversion {}: {hits} hits, doubled by the filter {filter}, by the fast path alone {extra}, by the filter alone {fewer}",
            kind.0,
            kind.1,
            if alike { "alike" } else { "its own" }
        );
        if flags & flag::QUICK == 0 {
            // (a press that the undone RC or the prediction made for a key that stopped just short is let go when its
            // trial ends; one that is still springing after those 6 ms and then settles past the point is pressed again)
            let short = u32::from(flags & (flag::RC | flag::PREDICT) != 0);
            let most = if alike { short } else { fewer };
            assert!(
                extra <= most,
                "{name} {kind:?} flags {flags:#x} alike {alike}: {extra} against {fewer}"
            );
        }
        ended += ends;
    }
    ended
}

const FLAGS: [u8; 6] = [
    flag::FAST,
    flag::FAST | flag::RC,
    flag::FAST | flag::RC | flag::PREDICT,
    flag::FAST | flag::QUICK,
    flag::FAST | flag::QUICK | flag::RC,
    flag::FAST | flag::QUICK | flag::RC | flag::PREDICT,
];

/// The bottom, the top and stops in mid travel: without `QUICK` the fast path doubles no key that the filter does not.
/// With it, it does; how often is printed.
#[test]
fn a_rebound_doubles_no_key_the_filter_does_not() {
    let stops = [
        (0.0, 1.0),
        (0.0, 0.97),
        (0.0, 0.7),
        (0.0, 0.45),
        (0.0, 0.25),
        (1.0, 0.0),
        (0.7, 0.0),
        (1.0, 0.3),
        (1.0, 0.15),
    ]
    .map(|(a, b)| (a * f64::from(SPAN), b * f64::from(SPAN)));
    for kind in KINDS {
        for flags in FLAGS {
            let ends = compare("anywhere", flags, kind, &stops, 5_000);
            assert_eq!(ends, 0, "{kind:?} flags {flags:#x}: it ends the other way");
        }
    }
}

/// Stops and turn-rounds near the actuation point itself, 8 % of the travel above it to 5 % below, down and up: the
/// press that the newest reading (or the undone RC, or the prediction) made before the filter was there is not let go
/// and made again by the rebound, whatever the switches; and no key sticks.
#[test]
fn a_stop_near_the_actuation_point_is_one_press() {
    let span = f64::from(SPAN);
    for (noise, tuned) in KINDS {
        // the key's own points, LSB from rest
        let mut b = Board::tuned(0, noise, tuned);
        b.period(&[REST; NUM_KEYS], [REST; KEYS], [REST; KEYS], 3);
        let c = *b
            .svc
            .engine
            .running_config(DEFAULT_WASD_KEYS[W].into())
            .unwrap();
        assert_eq!(tuned, c.actuation < 100, "{c:?}");
        let usable = f64::from(1000 - c.top_deadzone - c.bottom_deadzone);
        let at =
            |d: u16| (f64::from(c.top_deadzone) + f64::from(d) * usable / 1000.0) / 1000.0 * span;
        let (act, up) = (at(c.actuation), at(c.reset_point()));
        let stops: Vec<(f64, f64)> = (-32..=20)
            .map(|n| act + f64::from(n) * 0.0025 * span)
            .filter(|to| *to >= 0.0)
            .flat_map(|to| [(0.0, to), (span, to)])
            .collect();
        // ending the other way is a key inside the hysteresis or on the point; clear of both it is stuck
        let near = f64::from(noise);
        let clear: Vec<(f64, f64)> = stops
            .iter()
            .copied()
            .filter(|s| s.1 < up - near || s.1 > act + near && s.0 == 0.0)
            .collect();
        for flags in FLAGS {
            compare("near the point", flags, (noise, tuned), &stops, 6_000);
            let [_, _, _, stuck, _] = rebounds(flags, (noise, tuned), false, &clear, 3_000);
            assert_eq!(stuck, 0, "noise {noise} tuned {tuned} flags {flags:#x}");
        }
    }
}

/// A visit while the pass hands a report over: whichever is later, the host ends with what the fast path says. (Read
/// back from the keys as they are held, so a report that overtook another shows.)
#[test]
fn a_visit_during_the_hand_over_is_not_overtaken() {
    let mut rng = Rng(41);
    let e = key_index("R3C4").unwrap();
    let w = usize::from(DEFAULT_WASD_KEYS[W]);
    for round in 0..400u32 {
        let mut b = Board::new(flag::FAST, 12);
        let mut f = [Finger::default(); NUM_KEYS];
        for t in 0..240u32 {
            if t == 90 {
                // E and W within a scan or so of each other: E's report is on its way when W's visit comes
                f[e] = Finger {
                    at: 0.0,
                    target: 1400.0,
                    speed: 100.0,
                };
            }
            if t == 90 + round % 4 {
                f[w] = Finger {
                    at: 0.0,
                    target: 1400.0,
                    speed: 60.0 + f64::from(rng.below(100)),
                };
            }
            let mut raw = [REST; NUM_KEYS];
            for i in 0..NUM_KEYS {
                raw[i] = reading(i, f[i].at);
            }
            let x = DEFAULT_WASD_KEYS.map(|k| {
                let g = f[usize::from(k)];
                reading(k.into(), (g.at + 0.4 * g.speed).min(g.target))
            });
            b.period(&raw, x, x, 4);
            for g in &mut f {
                g.step();
            }
        }
        assert!(b.fast.armed(), "round {round}");
        assert_eq!(
            b.held(),
            b.fast.said().typed,
            "round {round}: {:?}",
            b.edges()
        );
        assert!(b.held()[W], "round {round}");
    }
}

/// A report that never reaches the endpoint, the fast path's or the pass's: the state notices and sends it again.
#[test]
fn a_lost_report_is_sent_again() {
    let mut rng = Rng(51);
    let mut b = Board::new(flag::FAST, 12);
    let mut f = [Finger::default(); NUM_KEYS];
    let (mut host, mut seen, mut lost) = (NkroReport::default(), 0, 0);
    let e = key_index("R3C4").unwrap();
    for t in 0..100_000u32 {
        if t % 90 == 0 {
            let i = [usize::from(DEFAULT_WASD_KEYS[rng.below(4) as usize]), e]
                [usize::from(rng.below(3) == 0)];
            f[i].target = if f[i].target > 0.0 { 0.0 } else { 1400.0 };
            f[i].speed = 80.0;
        }
        run_period(core::slice::from_mut(&mut b), &mut f, 0.0, &mut rng);
        while seen < b.sent.len() {
            // one in four is lost
            if rng.below(4) == 0 {
                lost += 1;
            } else {
                host = b.sent[seen].1;
            }
            seen += 1;
        }
        if t % 8 == 0
            && let Some(r) = b.fast.heal(&host)
        {
            host = r;
        }
        if t % 90 == 80 && b.fast.armed() {
            assert_eq!(USAGE.map(|u| host.contains(u)), b.fast.said().typed, "{t}");
            assert_eq!(host, b.sent.last().map_or(host, |x| x.1), "{t}");
        }
    }
    assert!(lost > 100, "{lost}");
}
/// A finger that rested on a tuned W since before the gaming profile came on: the key waits for it to lift, on the
/// plain thresholds. The fast path must not take W over meanwhile (its engine would be told W is all the way up, and
/// give it the low tuned point under the finger), and nothing presses W until the finger does.
#[test]
fn a_finger_resting_on_a_tuned_key_types_nothing() {
    let w = usize::from(DEFAULT_WASD_KEYS[W]);
    for rest_at in [70.0, 100.0, 130.0, 160.0, 200.0] {
        let mut b = [Board::tuned(flag::FAST, 9, true)];
        let _ = b[0].svc.handle(&Request::ActivateProfile {
            slot: 1,
            focus: true,
        });
        let mut f = [Finger::default(); NUM_KEYS];
        let mut rng = Rng(3);
        f[w] = Finger {
            at: 0.0,
            target: rest_at,
            speed: 10.0,
        };
        for _ in 0..200 {
            run_period(&mut b, &mut f, 0.5, &mut rng);
        }
        let _ = b[0].svc.handle(&Request::ActivateProfile {
            slot: 0,
            focus: true,
        });
        for t in 0..4_000 {
            b[0].unusable = t % 700 > 650;
            run_period(&mut b, &mut f, 0.5, &mut rng);
            assert!(!b[0].held()[W], "a finger at {rest_at} LSB, period {t}");
        }
        // it lifts: then the key is tuned, and the fast path has it
        f[w].target = 0.0;
        b[0].unusable = false;
        for _ in 0..200 {
            run_period(&mut b, &mut f, 0.5, &mut rng);
        }
        assert!(b[0].fast.armed(), "{rest_at}");
        f[w].target = 1400.0;
        for _ in 0..200 {
            run_period(&mut b, &mut f, 0.5, &mut rng);
        }
        assert!(b[0].held()[W]);
    }
}

/// Another key whose depth bind types one of the four letters: the report's bit would not be the fast path's alone.
#[test]
fn a_bind_elsewhere_that_types_w_keeps_it_off() {
    use steno_common::extras::{DepthBind, bind_flag};
    let mut b = [Board::new(flag::FAST, 12)];
    b[0].svc
        .engine
        .set_bind(
            0,
            0,
            DepthBind {
                key: key_index("R5C2").unwrap() as u8,
                depth: 900,
                usage: key::W,
                flags: bind_flag::ENABLED | bind_flag::HOLD,
            },
        )
        .unwrap();
    let mut f = [Finger::default(); NUM_KEYS];
    let mut rng = Rng(1);
    for _ in 0..20 {
        run_period(&mut b, &mut f, 0.0, &mut rng);
    }
    assert!(!b[0].fast.armed());
}

/// ... or whose knob does: the arrow knobs step in arrow usages.
#[test]
fn an_arrow_knob_types_its_arrow() {
    use steno_common::knob;
    let code = |name| knob::by_name(name).unwrap();
    assert_eq!(knob::usage(code("up")), Some(key::UP));
    assert_eq!(knob::usage(code("left")), Some(key::LEFT));
    let keyed = (0..=u8::MAX).filter_map(knob::usage).count();
    assert_eq!(keyed, 4, "the four arrows and no other end");
}
/// Two opposing keys that go down between two passes: the keymap ends with the winner the fast path reported, so a
/// hand-back right after does not change the direction.
#[test]
fn both_keys_within_one_pass_have_the_same_winner_everywhere() {
    for (mode, first, second) in [
        (SocdMode::Off, D, A),
        (SocdMode::Off, A, D),
        (SocdMode::LastInputWins, D, A),
        (SocdMode::LastInputWins, A, D),
        (SocdMode::FirstInputWins, D, A),
        (SocdMode::FirstInputWins, A, D),
    ] {
        let mut b = Board::new(flag::FAST, 12);
        pairs(&mut b, mode);
        let mut raw = [REST; NUM_KEYS];
        let mut x = [REST; KEYS];
        for _ in 0..60 {
            b.period(&raw, x, x, 3);
        }
        assert!(b.fast.armed());
        let down = |n: usize| (usize::from(DEFAULT_WASD_KEYS[n]), 1400.0);
        // the first after this period's engine, the second before the next one's
        x[first] = reading(down(first).0, 1400.0);
        b.period(&raw, x, x, 3);
        x[second] = reading(down(second).0, 1400.0);
        for n in [first, second] {
            raw[down(n).0] = reading(down(n).0, 1400.0);
        }
        b.period(&raw, x, x, 0);
        let won = b.held();
        for _ in 0..4 {
            b.period(&raw, x, x, 3);
        }
        assert_eq!(b.held(), won);
        b.unusable = true;
        for _ in 0..40 {
            b.period(&raw, x, x, 3);
        }
        assert_eq!(
            b.held(),
            won,
            "{mode:?} {first} then {second}: {:?}",
            b.edges()
        );
    }
}
/// A and D over each other, as in a strafe: the edges that SOCD makes, not the finger, are not timed.
#[test]
fn the_meter_leaves_out_what_socd_did() {
    let mut b = Board::new(flag::FAST | flag::RC, 9);
    let mut rng = Rng(9);
    let mut f = [Finger::default(); NUM_KEYS];
    let mut m = Meter::new(1000);
    let us = |t: f64| (t * 1000.0) as u32;
    let mut taken = 0;
    for t in 0..160_000u32 {
        // each key down for 370 periods of 700, D 350 after A: they overlap by 20 periods (2.5 ms) both ways
        for (n, from) in [(A, 0), (D, 350)] {
            let i = usize::from(DEFAULT_WASD_KEYS[n]);
            let at = (t + 700 - from) % 700;
            // (every other time A alone: a release of its own)
            let there = n == A || (t + 700 - from) / 700 % 2 == 0;
            f[i].target = if t > 200 && at < 370 && there {
                1400.0
            } else {
                0.0
            };
            f[i].speed = 45.0;
        }
        let mut raw = [REST; NUM_KEYS];
        for i in 0..NUM_KEYS {
            raw[i] = reading(i, f[i].at + 1.5 * rng.gauss());
        }
        let x = DEFAULT_WASD_KEYS.map(|k| {
            let g = f[usize::from(k)];
            let step = (g.target - g.at).clamp(-0.2 * g.speed, 0.2 * g.speed);
            reading(k.into(), g.at + step + 1.5 * rng.gauss())
        });
        b.period(&raw, x, x, 3);
        let start = f64::from(t) * 125.0;
        if !m.fits(b.svc.engine.steps_stamp(), b.svc.keymap_gen())
            && let Some(p) = plan(
                &b.svc.engine,
                &b.front,
                &b.kb,
                b.svc.keymap_for(false),
                b.svc.modes.raw(),
                b.svc.keymap_gen(),
            )
        {
            m.set(p);
        }
        m.scan(&raw, &b.front, |_| us(start));
        while taken < b.sent.len() {
            let r = b.sent[taken].1;
            let bits = USAGE
                .iter()
                .enumerate()
                .fold(0, |x, (n, &u)| x | u8::from(r.contains(u)) << n);
            m.taken(bits, us(start + 60.0));
            taken += 1;
        }
        for g in &mut f {
            g.step();
        }
    }
    eprintln!(
        "{:?}\n{:?}\nalone {} socd {}",
        m.press, m.release, m.alone, m.socd
    );
    assert!(
        m.socd > 300 && m.alone < 10,
        "alone {} socd {}",
        m.alone,
        m.socd
    );
    for t in [m.press, m.release] {
        assert!(t.n > 90, "{t:?}");
        assert!(t.min > -100 && t.max < 700, "{t:?}");
    }
}

/// A and D go down between two passes, read in one visit or in two, under every order-bound rule of the profile with and
/// without the keymap's own `Socd`: the host is told once, the keymap behind the fast path ends where the host is, and a
/// fallback at any pass from that very one on changes nothing.
#[test]
fn a_fallback_right_after_two_opposing_presses_keeps_the_direction() {
    use steno_common::keymap::Action;
    let modes = [
        SocdMode::Off,
        SocdMode::LastInputWins,
        SocdMode::FirstInputWins,
        SocdMode::Neutral,
    ];
    let mut bad = Vec::new();
    for mode in modes {
        for keymap_socd in [true, false] {
            for (first, second) in [(A, D), (D, A)] {
                for one_visit in [true, false] {
                    for fallback in [0, 1, 2, 3, 9, 100] {
                        let mut b = Board::new(flag::FAST, 12);
                        pairs(&mut b, mode);
                        if !keymap_socd {
                            for n in 0..KEYS {
                                bind(&mut b, DEFAULT_WASD_KEYS[n], Action::Key(USAGE[n]));
                            }
                        }
                        let mut raw = [REST; NUM_KEYS];
                        let mut x = [REST; KEYS];
                        for _ in 0..60 {
                            b.period(&raw, x, x, 3);
                        }
                        assert!(b.fast.armed());
                        let at = |n: usize| usize::from(DEFAULT_WASD_KEYS[n]);
                        x[first] = reading(at(first), 1400.0);
                        if !one_visit {
                            // after this period's engine; the second before the next one's
                            b.period(&raw, x, x, 3);
                        }
                        x[second] = reading(at(second), 1400.0);
                        for n in [first, second] {
                            raw[at(n)] = reading(at(n), 1400.0);
                        }
                        let told = b.sent.len();
                        for t in 0..60 {
                            b.unusable = t >= fallback;
                            b.period(&raw, x, x, 0);
                            // (what the visit itself reported: one report at most)
                            let mut won = [false; KEYS];
                            if let Some(n) = (told + 1).min(b.sent.len()).checked_sub(1) {
                                won = USAGE.map(|u| b.sent[n].1.contains(u));
                            }
                            let held = b.held();
                            let extra = b.sent.len() > told + 1;
                            let r = b.kb.reports().keyboard;
                            let keymap = USAGE.map(|u| r.contains(u));
                            if extra || held != won || (t > 3 && keymap != won) {
                                bad.push(format!(
                                    "{mode:?}, keymap {keymap_socd}, {first} then {second}, one visit {one_visit}, \
                                     fallback {fallback}: at {t} host {held:?}, keymap {keymap:?}, was {won:?}"
                                ));
                                break;
                            }
                        }
                        if fallback == 100 {
                            let down = |n: usize| b.held()[n];
                            let ok = match mode {
                                SocdMode::Off if !keymap_socd => down(A) && down(D),
                                SocdMode::Neutral => !down(A) && !down(D),
                                _ if one_visit => down(A) != down(D),
                                SocdMode::FirstInputWins => down(first) && !down(second),
                                _ => down(second) && !down(first),
                            };
                            assert!(ok, "{mode:?} {keymap_socd} {first} {second} {one_visit}");
                        }
                    }
                }
            }
        }
    }
    assert!(bad.is_empty(), "{} of 192:\n{}", bad.len(), bad.join("\n"));
}

/// Shift and W within one microframe: W's report waits in the write until the host has taken Shift's, whose completion is
/// not W's.
#[test]
fn a_report_is_not_timed_by_the_one_before_it() {
    // Shift's: asked for and written with 7 taken, nothing before it in the endpoint
    assert_eq!(Completion::of(7, 7, 7), Completion::Waiting);
    assert_eq!(Completion::of(7, 7, 8), Completion::Last);
    // W's: asked for with Shift's still there, written when that was taken. Never timed, also not by the count's
    // next step, which may have come before the write was seen to be done
    for count in 8..11 {
        assert_eq!(Completion::of(7, 8, count), Completion::Unknown);
    }
    // looked at too late, another one after it was taken; and the count's wrap
    assert_eq!(Completion::of(7, 7, 9), Completion::Unknown);
    assert_eq!(Completion::of(u32::MAX, u32::MAX, 0), Completion::Last);
}
