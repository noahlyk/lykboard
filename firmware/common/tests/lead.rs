//! The newest reading decides (`Frontend::set_lead`) against the filtered travel: no key edge from noise, the same
//! presses and releases, earlier.
//!
//! Two front ends get the same readings, one leading, one not, each with its own rapid-trigger engine in the gaming
//! and the typing profile's default settings (gaming is the tighter one: rapid trigger steps of 4 % of the travel,
//! 60 LSB on a 1,500 LSB key). The noise is Gaussian; the owner's board reads 9 to 24 LSB peak to peak at rest
//! (`lykboard-calib status`, 2026-12-30), which is a sigma of 1.5 to 4. The rebounds' shapes are **assumed** (half
//! sines over a grid of sizes and lengths): none has been recorded on the board yet.

#![allow(clippy::pedantic, clippy::nursery)]

use steno_common::calib::{CalPage, Calibration, KeyCal};
use steno_common::engine::KeyTarget;
use steno_common::frontend::Frontend;
use steno_common::keytable::NUM_KEYS;
use steno_common::noisefloor::NoiseFloor;
use steno_common::profile::{KeyParams, field};
use steno_common::protocol::Request;
use steno_common::service::ProfileService;

const REST: u16 = 2000;
const SPAN: u16 = 1500;
/// The worst key's noise at rest on the owner's board, peak to peak, and what the tests hold the keys against.
const NOISE_PP: u16 = 24;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn unit(&mut self) -> f64 {
        (f64::from(self.next()) + 1.0) / 2_147_483_649.0
    }

    /// Gaussian, sigma 1.
    fn gauss(&mut self) -> f64 {
        (-2.0 * self.unit().ln()).sqrt() * (core::f64::consts::TAU * self.unit()).cos()
    }
}

struct Board {
    lead: bool,
    front: Frontend,
    svc: ProfileService,
    depth: [u16; NUM_KEYS],
    out: [bool; NUM_KEYS],
    edges: [u32; NUM_KEYS],
}

impl Board {
    fn new(lead: bool, slot: u8) -> Self {
        Self::with(lead, slot, NOISE_PP, NOISE_PP)
    }

    /// ... and marked for tuning to that noise (`gametune`), if `tune`.
    fn tuned(lead: bool, slot: u8, noise: u16, noise_bottom: u16, tune: bool) -> Self {
        let mut b = Self::with(lead, slot, noise, noise_bottom);
        if tune {
            let page = CalPage {
                keys: [KeyCal {
                    rest: REST,
                    bottom: REST + SPAN,
                    noise,
                    noise_bottom,
                }; NUM_KEYS],
                radio: false,
            };
            let cal = Calibration::from_page(&page);
            let e = &mut b.svc.engine;
            e.set_noise_floor(Some(NoiseFloor::from_calibration(&cal)));
            let params = KeyParams {
                tune: true,
                ..KeyParams::gaming()
            };
            e.set_key_params(slot.into(), field::TUNE, KeyTarget::All, &params)
                .unwrap();
        }
        b
    }

    /// Keys calibrated with a noise band of `noise` LSB peak to peak at rest and `noise_bottom` held down.
    fn with(lead: bool, slot: u8, noise: u16, noise_bottom: u16) -> Self {
        let page = CalPage {
            keys: [KeyCal {
                rest: REST,
                bottom: REST + SPAN,
                noise,
                noise_bottom,
            }; NUM_KEYS],
            radio: false,
        };
        let cal = Calibration::from_page(&page);
        let front = Frontend::new(&cal, Some(&[REST; NUM_KEYS]));
        let mut svc = ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]);
        let _ = svc.handle(&Request::ActivateProfile { slot, focus: true });
        Self {
            lead,
            front,
            svc,
            depth: [0; NUM_KEYS],
            out: [false; NUM_KEYS],
            edges: [0; NUM_KEYS],
        }
    }

    fn scan(&mut self, raw: &[u16; NUM_KEYS]) {
        // as `scan_pass` has it (`led_rapid_trigger`)
        self.front.process(raw, &mut self.depth);
        let engine = &mut self.svc.engine;
        let leads = self.front.leads();
        assert!(self.lead || leads.is_empty());
        let mut fed = self.depth;
        let led = engine.lead_begin(leads, &mut fed);
        self.front.led(led);
        engine.process(&fed);
        engine.lead_end();
        let out = *engine.outputs();
        self.front.note_down(
            &core::array::from_fn(|i| engine.actuated(i)),
            &core::array::from_fn(|i| engine.actuation(i)),
        );
        self.front
            .set_lead(self.lead, engine.steps_stamp(), |i| engine.least_step(i));
        for k in 0..NUM_KEYS {
            self.edges[k] += u32::from(out[k] != self.out[k]);
        }
        self.out = out;
    }
}

/// Every key held where `at(key)` says (thousandths of the travel) under noise of `sigma` LSB for `scans` scans:
/// the edges each board saw, leading and filtered, and the scans on which their travels or outputs differed.
fn held(slot: u8, sigma: f64, scans: u32, seed: u64, at: impl Fn(usize) -> u32) -> (u32, u32, u32) {
    let mut rng = Rng(seed);
    let (mut lead, mut filt) = (Board::new(true, slot), Board::new(false, slot));
    let mut raw = [REST; NUM_KEYS];
    let level: Vec<f64> = (0..NUM_KEYS)
        .map(|k| f64::from(REST) + f64::from(SPAN) * f64::from(at(k)) / 1000.0)
        .collect();
    let settle = 64;
    // the fingers arrive first, without noise, slowly
    for n in 0..settle {
        for k in 0..NUM_KEYS {
            raw[k] = (f64::from(REST)
                + (level[k] - f64::from(REST)) * f64::from(n + 1) / f64::from(settle))
                as u16;
        }
        lead.scan(&raw);
        filt.scan(&raw);
    }
    lead.edges = [0; NUM_KEYS];
    filt.edges = [0; NUM_KEYS];
    let mut differed = 0;
    for _ in 0..scans {
        for k in 0..NUM_KEYS {
            raw[k] = (level[k] + sigma * rng.gauss()).round() as u16;
        }
        lead.scan(&raw);
        filt.scan(&raw);
        differed += u32::from(
            lead.depth != filt.depth || lead.out != filt.out || !lead.front.leads().is_empty(),
        );
    }
    // A key held within the noise of its actuation point is pressed by the noise once, with any filter: that is not
    // chatter. A second edge of the same key is.
    (lead.edges.iter().sum(), filt.edges.iter().sum(), differed)
}

/// Keys at rest, at the bottom and held everywhere in between (every key at another depth, 0 to 100 % of the travel,
/// so some sit right on an actuation point) under the noise of the board's worst key, and under one and a half
/// times that: in 400,000 scans of 76 keys (50 s of the board, 30 million readings) the leading board's travels and
/// outputs are the filtered board's on every scan. A key that is still does not lead, so whatever noise does to a
/// key held on a threshold, it does the same to both.
#[test]
fn a_still_key_is_the_filtered_key_reading_for_reading() {
    for slot in [0u8, 1] {
        for times in [1.0, 1.5] {
            let sigma = times * f64::from(NOISE_PP) / 6.0;
            for (name, at) in [
                ("rest", Box::new(|_| 0u32) as Box<dyn Fn(usize) -> u32>),
                ("bottom", Box::new(|_| 1000u32)),
                (
                    "in between",
                    Box::new(|k| (k as u32 * 1000) / (NUM_KEYS as u32 - 1)),
                ),
            ] {
                let (lead, filt, differed) = held(slot, sigma, 400_000, 7 + u64::from(slot), at);
                assert_eq!(
                    (differed, lead),
                    (0, filt),
                    "slot {slot}, {name}, sigma {sigma}: scans that differed, edges leading (filtered: {filt})"
                );
            }
        }
    }
}

/// Presses and releases at every speed, 3 to 120 LSB a scan (a key's travel in 60 ms down to 1.5 ms), under the
/// key's own noise: both boards see exactly one press and one release each time, and the leading one sees them
/// never later, and most of a scan earlier once the key moves faster than 1.7 times its noise band a scan (the
/// noisiest key's 24 LSB: a travel in under 5 ms; the quietest's 9: in under 13 ms).
#[test]
fn the_same_edges_and_earlier() {
    for (slot, band) in [(0u8, NOISE_PP), (1, NOISE_PP), (0, 9), (1, 9)] {
        // (the board's noisiest key and its quietest)
        let sigma = f64::from(band) / 6.0;
        let mut rng = Rng(5 + u64::from(slot));
        for speed in [3u32, 6, 10, 15, 25, 40, 80, 120] {
            let (mut lead, mut filt) = (
                Board::with(true, slot, band, band),
                Board::with(false, slot, band, band),
            );
            let mut raw = [REST; NUM_KEYS];
            // press and release
            let (mut gain, mut n, mut later) = ([0i64; 2], 0i64, 0u32);
            let key = 10;
            for press in 0..400 {
                // down, hold, up, rest: the ramp starts anywhere within a scan
                let phase = f64::from(rng.next() % 1000) / 1000.0;
                let total = u32::from(SPAN) / speed + 2;
                let mut at = [None::<u32>; 4];
                for (dir, base) in [(1.0, 0.0), (-1.0, f64::from(SPAN))] {
                    for t in 0..total + 200 {
                        let moved = (f64::from(t) + phase) * f64::from(speed);
                        let level = (base + dir * moved).clamp(0.0, f64::from(SPAN));
                        raw[key] = (f64::from(REST) + level + sigma * rng.gauss()).round() as u16;
                        let before = (lead.out[key], filt.out[key]);
                        lead.scan(&raw);
                        filt.scan(&raw);
                        let i = usize::from(dir < 0.0) * 2;
                        if lead.out[key] != before.0 && at[i].is_none() {
                            at[i] = Some(t);
                        }
                        if filt.out[key] != before.1 && at[i + 1].is_none() {
                            at[i + 1] = Some(t);
                        }
                    }
                }
                assert_eq!(
                    (lead.edges[key], filt.edges[key]),
                    (2 * (press + 1), 2 * (press + 1)),
                    "slot {slot} speed {speed} press {press}: one press and one release each"
                );
                for i in [0, 1] {
                    let (l, f) = (at[2 * i].unwrap(), at[2 * i + 1].unwrap());
                    gain[i] += i64::from(f) - i64::from(l);
                    later += u32::from(l > f);
                }
                n += 1;
            }
            let [press, release] = gain.map(|g| g as f64 / n as f64);
            eprintln!(
                "slot {slot} band {band} speed {speed} LSB/scan: the press {press:.2} and the release {release:.2} scans earlier on average, later {later} of {} times",
                2 * n
            );
            // a release is the filter's own, scan for scan
            assert!(press >= 0.0 && release == 0.0, "slot {slot} speed {speed}");
            // (a reading leads from the second one beyond the band: a key that crosses its point within its first
            // two such readings, a travel in under 3 ms, gains less)
            if speed >= u32::from(band) * 5 / 3 {
                let least = if speed <= 40 { 0.6 } else { 0.3 };
                assert!(
                    press >= least,
                    "slot {slot} speed {speed}: the press only {press:.2} scans earlier"
                );
            }
            assert_eq!(later, 0, "slot {slot} speed {speed}");
        }
    }
}

/// One reading that is off: the smallest single-reading glitch that lets go of a key held in mid travel under rapid
/// trigger is the same leading as filtered (a reading leads only after another beyond the band on the same side).
#[test]
fn a_single_reading_glitch() {
    for slot in [0u8, 1] {
        let smallest = |lead_side: bool| {
            (1..400u16)
                .find(|&g| {
                    let mut b = Board::new(lead_side, slot);
                    let mut raw = [REST; NUM_KEYS];
                    let level = REST + SPAN / 2;
                    for n in 0..200u16 {
                        raw[10] =
                            REST + (u32::from(SPAN / 2) * u32::from((n + 1).min(100)) / 100) as u16;
                        b.scan(&raw);
                    }
                    assert!(b.out[10]);
                    let before = b.edges[10];
                    raw[10] = level - g;
                    b.scan(&raw);
                    raw[10] = level;
                    for _ in 0..8 {
                        b.scan(&raw);
                    }
                    b.edges[10] != before
                })
                .unwrap_or(400)
        };
        let (lead, filt) = (smallest(true), smallest(false));
        eprintln!(
            "slot {slot}: a glitch lets go of a held key from {lead} LSB leading, {filt} filtered"
        );
        // one reading that is off never leads: the margin is the filter's own
        assert_eq!(lead, filt, "slot {slot}");
        assert!(lead >= 100, "slot {slot}: {lead}");
    }
}

/// The filter itself, rest tracking and the learner do not see the difference: the filtered readings and the rest
/// levels of the two front ends stay the same through presses under noise.
#[test]
fn the_filter_and_the_rest_levels_are_untouched() {
    let (mut lead, mut filt) = (Board::new(true, 1), Board::new(false, 1));
    let mut rng = Rng(3);
    let mut raw = [REST; NUM_KEYS];
    let mut differed = 0u32;
    for n in 0..200_000u32 {
        for (k, r) in raw.iter_mut().enumerate() {
            let t = (n + 977 * k as u32) % 6000;
            let level = match t {
                0..=29 => t * u32::from(SPAN) / 30,
                30..=1999 => u32::from(SPAN),
                2000..=2199 => (2200 - t) * u32::from(SPAN) / 200,
                _ => 0,
            };
            *r = (f64::from(REST) + f64::from(level) + 4.0 * rng.gauss()).round() as u16;
        }
        lead.scan(&raw);
        filt.scan(&raw);
        differed += u32::from(!lead.front.leads().is_empty());
        assert_eq!(lead.depth, filt.depth, "scan {n}");
        for k in 0..NUM_KEYS {
            assert_eq!(
                lead.front.filtered(k),
                filt.front.filtered(k),
                "scan {n} key {k}"
            );
            assert_eq!(lead.front.rest(k), filt.front.rest(k), "scan {n} key {k}");
            assert_eq!(lead.front.drift(k), filt.front.drift(k), "scan {n} key {k}");
        }
        assert_eq!(lead.front.keys_in_press(), filt.front.keys_in_press());
    }
    assert!(differed > 1000, "readings did lead: {differed} scans");
}

/// One key's readings scan by scan: from `from` to `to` at `speed` LSB a scan, then rebounds of `size` LSB back
/// towards `from` over `len` scans (half a sine), each `decay` of the one before, behind the key's RC filter.
fn hit(from: f64, to: f64, speed: f64, size: f64, len: u32, decay: f64, phase: f64) -> Vec<f64> {
    let dir = (to - from).signum();
    let travel = ((to - from).abs() / speed).ceil() as u32 + 1;
    let mut at = Vec::new();
    for t in 0..travel {
        at.push(from + dir * (speed * (f64::from(t) + phase)).min((to - from).abs()));
    }
    let mut size = size;
    while size >= 4.0 {
        for t in 0..len {
            let s = (core::f64::consts::PI * (f64::from(t) + phase) / f64::from(len)).sin();
            at.push(to - dir * size * s);
        }
        size *= decay;
        if decay == 0.0 {
            break;
        }
    }
    at.extend([to; 90]);
    // 2.2 k x 22 nF, 48.4 us, a scan 125 us
    let keep = (-125.0f64 / 48.4).exp();
    let mut y = from;
    for x in &mut at {
        y = *x + (y - *x) * keep;
        *x = y;
    }
    at
}

/// A key that hits its end and rebounds, at the bottom, at the top and stopping anywhere in between, for rebounds of
/// 40 to 120 LSB over 2 to 16 scans, arriving at 15 to 200 LSB a scan, with the two noises unequal either way round:
/// leading never makes an edge that the filter alone does not. (The filter's own doubled keys, for rebounds larger
/// than the profile's step, are printed: they are the profile's to fix, not the lead's.)
#[test]
fn a_rebound_makes_no_edge_the_filter_does_not() {
    let key = 10;
    let span = f64::from(SPAN);
    for (slot, noise, bottom) in [(0u8, 9u16, 24u16), (0, 24, 9), (0, 14, 60), (1, 9, 24)] {
        let sigma = f64::from(noise.min(bottom)) / 6.0;
        let mut rng = Rng(77 + u64::from(noise));
        let (mut traces, mut filter_doubled, mut lead_only, mut led) = (0u32, 0u32, 0u32, 0u32);
        for (from, to) in [
            // the bottom, stops in mid travel, then the top and stops on the way up
            (0.0, span),
            (0.0, 0.97 * span),
            (0.0, 0.7 * span),
            (0.0, 0.45 * span),
            (0.0, 0.25 * span),
            (span, 0.0),
            (0.7 * span, 0.0),
            (span, 0.3 * span),
            (span, 0.15 * span),
        ] {
            for speed in [15.0, 25.0, 40.0, 60.0, 90.0, 130.0, 200.0] {
                for base in [40.0, 50.0, 60.0, 70.0, 80.0, 95.0, 108.0, 120.0] {
                    for len in [2u32, 3, 4, 6, 8, 12, 16] {
                        for decay in [0.0, 0.5] {
                            // (sizes in between too: what matters is a rebound a little past the step)
                            let size = base + f64::from(rng.next() % 100) / 10.0;
                            let mut boards = [
                                Board::with(true, slot, noise, bottom),
                                Board::with(false, slot, noise, bottom),
                            ];
                            // the key arrives where it starts from, slowly, on both
                            let mut raw = [REST; NUM_KEYS];
                            for t in 0..120 {
                                raw[key] = REST + (from * f64::from((t + 1).min(80)) / 80.0) as u16;
                                for b in &mut boards {
                                    b.scan(&raw);
                                }
                            }
                            for b in &mut boards {
                                b.edges = [0; NUM_KEYS];
                            }
                            let phase = f64::from(rng.next() % 1000) / 1000.0;
                            for x in hit(from, to, speed, size, len, decay, phase) {
                                let r = f64::from(REST) + x + sigma * rng.gauss();
                                raw[key] = r.round().max(0.0) as u16;
                                for b in &mut boards {
                                    b.scan(&raw);
                                }
                                led += u32::from(!boards[0].front.leads().is_empty());
                            }
                            let [l, f] = [boards[0].edges[key], boards[1].edges[key]];
                            traces += 1;
                            filter_doubled += u32::from(f > 1);
                            if l > f {
                                lead_only += 1;
                                if lead_only <= 5 {
                                    eprintln!(
                                        "slot {slot} noise {noise}/{bottom}: {from} to {to} at {speed}, rebound {size} over {len}, decay {decay}: {l} edges leading, {f} filtered"
                                    );
                                }
                            }
                            assert_eq!(boards[0].out[key], boards[1].out[key], "where it ends");
                        }
                    }
                }
            }
        }
        eprintln!(
            "slot {slot} noise {noise}/{bottom}: {traces} hits, more than one edge by the filter {filter_doubled}, by leading alone {lead_only}; readings that led {led}"
        );
        assert_eq!(lead_only, 0, "slot {slot} noise {noise}/{bottom}");
        assert!(led > 0 || bottom == 60, "nothing led");
    }
}

/// Stops and turn-rounds near the actuation point itself, from 8 % of the travel above it to 5 % below, on the way
/// down and (from the bottom) on the way up: a press that only a leading reading made, which the filtered travel has
/// not confirmed, must not become a release and a second press when the key rebounds. Never more presses than the
/// filter alone makes, or the one of a stroke down; and it never sticks: a key that ends above its release point is up.
#[test]
fn a_stop_near_the_actuation_point_is_one_press() {
    let key = 10;
    let span = f64::from(SPAN);
    let mut failed = String::new();
    for (slot, noise, bottom, tuned) in [
        (0u8, 9u16, 24u16, false),
        (0, 24, 9, false),
        (1, 9, 24, false),
        (1, 24, 9, false),
        // (gaming keys tuned to their noise: the point is about 90 LSB from rest, the top dead zone ends at 45)
        (0, 9, 9, true),
        (0, 9, 24, true),
        (0, 14, 9, true),
    ] {
        let sigma = f64::from(noise.min(bottom)) / 6.0;
        let mut rng = Rng(177 + u64::from(noise));
        let (mut hits, mut doubled, mut filter_doubled, mut stuck) = (0u32, 0u32, 0u32, 0u32);
        // the profile's own points, LSB from rest
        let (act, up_at) = {
            let mut b = Board::tuned(false, slot, noise, bottom, tuned);
            b.scan(&[REST; NUM_KEYS]);
            let c = *b.svc.engine.running_config(key).unwrap();
            let lsb = |d: u16| {
                let usable = 1000 - c.top_deadzone - c.bottom_deadzone;
                (f64::from(c.top_deadzone) + f64::from(d) * f64::from(usable) / 1000.0) / 1000.0
                    * span
            };
            assert_eq!(tuned, c.actuation < 100 && slot == 0, "{c:?}");
            (lsb(c.actuation), lsb(c.reset_point()))
        };
        for down in [true, false] {
            for off in [
                -8.0, -7.0, -6.0, -5.0, -4.0, -3.0, -2.0, -1.0, -0.5, 0.0, 0.5, 1.0, 2.0, 3.0, 5.0,
            ] {
                let to = act + off / 100.0 * span;
                let from = if down { 0.0 } else { span };
                for speed in [15.0, 25.0, 40.0, 60.0, 90.0, 130.0, 200.0, 300.0] {
                    for base in [40.0, 50.0, 60.0, 70.0, 80.0, 95.0, 108.0, 120.0] {
                        for len in [2u32, 4, 6, 8, 12, 16] {
                            let decay = if rng.next().is_multiple_of(2) {
                                0.0
                            } else {
                                0.5
                            };
                            let size = base + f64::from(rng.next() % 100) / 10.0;
                            let mut boards = [
                                Board::tuned(true, slot, noise, bottom, tuned),
                                Board::tuned(false, slot, noise, bottom, tuned),
                            ];
                            let mut raw = [REST; NUM_KEYS];
                            for t in 0..120 {
                                raw[key] = REST + (from * f64::from((t + 1).min(80)) / 80.0) as u16;
                                for b in &mut boards {
                                    b.scan(&raw);
                                }
                            }
                            let phase = f64::from(rng.next() % 1000) / 1000.0;
                            let mut presses = [0u32; 2];
                            for x in hit(from, to, speed, size, len, decay, phase) {
                                let r = f64::from(REST) + x + sigma * rng.gauss();
                                raw[key] = r.round().max(0.0) as u16;
                                for (b, n) in boards.iter_mut().zip(&mut presses) {
                                    let was = b.out[key];
                                    b.scan(&raw);
                                    *n += u32::from(b.out[key] && !was);
                                }
                            }
                            hits += 1;
                            let [l, f] = presses;
                            filter_doubled += u32::from(f > u32::from(down));
                            if l > f.max(u32::from(down)) {
                                doubled += 1;
                                if doubled <= 3 {
                                    failed += &format!(
                                        "\nslot {slot} noise {noise}/{bottom} tuned {tuned}: {} to {off} % of the point at {speed}, rebound {size} over {len}, decay {decay}: {l} presses leading, {f} filtered",
                                        if down { "down" } else { "up" }
                                    );
                                }
                            }
                            // (three sigma of the filtered noise either side of the points)
                            let near = 6.0 * sigma;
                            stuck += u32::from(
                                to < up_at - near && boards[0].out[key]
                                    || to > act + near && down && !boards[0].out[key],
                            );
                        }
                    }
                }
            }
        }
        eprintln!(
            "slot {slot} noise {noise}/{bottom} tuned {tuned}: {hits} stops near the point, doubled leading {doubled}, by the filter {filter_doubled}, ending wrong {stuck}"
        );
        if doubled + stuck != 0 {
            failed += &format!(
                "\nslot {slot} noise {noise}/{bottom} tuned {tuned}: {doubled} doubled, {stuck} ending wrong"
            );
        }
    }
    assert!(failed.is_empty(), "{failed}");
}

/// What reads depths (depth binds, SOCD by depth, the analog stick) gets the filtered ones while a reading leads: the
/// same as on the board that does not lead, scan for scan.
#[test]
fn only_rapid_trigger_sees_a_leading_reading() {
    use steno_common::extras::{DepthBind, WasdMap, WasdMode, bind_flag};
    use steno_common::socd::{SocdMode, SocdPair};
    let key = 10;
    for case in 0..2 {
        let mut boards = [Board::with(true, 0, 9, 9), Board::with(false, 0, 9, 9)];
        for b in &mut boards {
            let e = &mut b.svc.engine;
            let other = 11u8;
            if case == 0 {
                e.set_bind(
                    0,
                    0,
                    DepthBind {
                        key: key as u8,
                        depth: 500,
                        usage: 0x1D,
                        flags: bind_flag::ENABLED | bind_flag::HOLD,
                    },
                )
                .unwrap();
            } else {
                e.set_extras(
                    0,
                    WasdMode::Analog,
                    [key as u8, 12, other, 13],
                    WasdMap::STICK,
                    64,
                )
                .unwrap();
                e.set_socd(
                    0,
                    0,
                    SocdPair {
                        key_a: key as u8,
                        key_b: other,
                        mode: SocdMode::DepthWins,
                        hysteresis: 30,
                    },
                )
                .unwrap();
            }
        }
        let mut raw = [REST; NUM_KEYS];
        let mut led = 0;
        for t in 0..20_000u32 {
            let level = |t: u32| -> u16 {
                match t % 600 {
                    n @ 0..=19 => n as u16 * 75,
                    20..=99 => SPAN,
                    n @ 100..=119 => (120 - n as u16) * 75,
                    _ => 0,
                }
            };
            raw[key] = REST + level(t);
            raw[11] = REST + level(t + 137);
            for b in &mut boards {
                b.scan(&raw);
            }
            let [a, b] = &boards;
            led += u32::from(!a.front.leads().is_empty());
            let (a, b) = (&a.svc.engine, &b.svc.engine);
            assert_eq!(a.scaled(), b.scaled(), "case {case} scan {t}");
            assert_eq!(a.taps(), b.taps(), "case {case} scan {t}");
            if case == 1 {
                // the stick's size is the depth's; which way it points may change with the press, a scan sooner
                let size = |e: &steno_common::engine::Engine| e.gamepad().y.unsigned_abs();
                assert!(size(a) == size(b) || a.gamepad() != b.gamepad(), "scan {t}");
            }
        }
        assert!(led > 100);
    }
}

/// Double taps as fast as a finger can, and faster: the second press comes after 1 to 40 ms at the top. Both boards see
/// both presses, the leading one never later; it leads the second one too once the key has rested for up to two
/// visits (19 ms), before that the second press is the filter's own.
#[test]
fn a_fast_double_tap_is_two_presses_and_never_later() {
    let key = 10;
    for tuned in [false, true] {
        let mut rng = Rng(5);
        for gap_ms in [1u32, 2, 5, 10, 15, 20, 30, 40] {
            let (mut first, mut sooner) = (0, 0);
            for _ in 0..200 {
                let mut boards = [
                    Board::tuned(true, 0, 9, 9, tuned),
                    Board::tuned(false, 0, 9, 9, tuned),
                ];
                let mut raw = [REST; NUM_KEYS];
                let mut at = [[0u32; 4]; 2];
                let speed = 40.0 + f64::from(rng.next() % 80);
                let stroke = (f64::from(SPAN) / speed).ceil() as u32 + 1;
                let one = 2 * stroke + 40;
                let wait = 160 + rng.next() % 80;
                for t in 0..wait + 2 * (one + gap_ms * 8) + 100 {
                    let into = t
                        .checked_sub(wait)
                        .map(|t| (t / (one + gap_ms * 8), t % (one + gap_ms * 8)));
                    let level = match into {
                        Some((0 | 1, n)) if n < stroke => speed * f64::from(n),
                        Some((0 | 1, n)) if n < stroke + 40 => f64::from(SPAN),
                        Some((0 | 1, n)) if n < one => {
                            f64::from(SPAN) - speed * f64::from(n - stroke - 40)
                        }
                        _ => 0.0,
                    }
                    .clamp(0.0, f64::from(SPAN));
                    raw[key] = (f64::from(REST) + level + 1.5 * rng.gauss()).round() as u16;
                    for (b, at) in boards.iter_mut().zip(&mut at) {
                        let n = b.edges[key] as usize;
                        b.scan(&raw);
                        if b.edges[key] as usize > n {
                            assert!(n < 4, "tuned {tuned} gap {gap_ms} ms: a fifth edge");
                            at[n] = t;
                        }
                    }
                }
                assert_eq!([boards[0].edges[key], boards[1].edges[key]], [4, 4]);
                for (l, f) in at[0].iter().zip(&at[1]) {
                    assert!(l <= f, "tuned {tuned} gap {gap_ms} ms: {at:?}");
                }
                first += u32::from(at[0][0] < at[1][0]);
                sooner += u32::from(at[0][2] < at[1][2]);
            }
            eprintln!(
                "tuned {tuned}: {gap_ms} ms at the top: the first press came sooner {first} and the second {sooner} of 200 times"
            );
            // (a tuned key's point is so near its rest that a fast key is there within two readings, half the time)
            let least = if tuned { 60 } else { 140 };
            assert!(first > least && (gap_ms < 20 || sooner > least));
        }
    }
}
