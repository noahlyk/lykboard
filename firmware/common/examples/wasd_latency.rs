//! From a movement key crossing its point to the host having the report: the ordinary scan, the newest reading
//! (`Frontend::set_lead`) and the WASD fast path with its switches, on the firmware's own code
//! (`cargo run --release -p steno-common --example wasd_latency`).
//!
//! **Simulated, with calculated times of the parts; nothing here was measured on a board.** The key moves at a constant
//! speed over a 1,500 LSB, 4 mm travel behind the board's RC (48.4 us, 11 % either way from key to key), with Gaussian
//! noise. The parts: a scan samples W's select state 29 us after its start; an ordinary key's report (one that goes
//! first) is in the FIFO 130 us after the scan's start, the bulk of round eight's estimate; the visit samples 48 us
//! after the start and its report is in the FIFO at 70; the host asks every 125 us, at a phase of its own for the
//! ordinary scan and 14 us after the fast path's report is in (the margin and the transfer), give or take the 1.5 us
//! the steered scan is off its place (`common/tests/sof.rs`: 0.2, and 1.4 when every frame starts behind a visit); a
//! transfer takes 3 us. "Not steered" is the fast path on the timer's own clock, any place in the host's frames: what it
//! was before the scan's own interrupt steered it, and what the lock on the frames is worth.
//!
//! The last column is what the board's own meter (`steno_common::wasd_meter`) makes of the same presses, to be held
//! against the first: what `lykboard-calib latency wasd` will print.

#![allow(clippy::pedantic, clippy::nursery)]

use steno_common::calib::{CalPage, Calibration, KeyCal};
use steno_common::extras::{DEFAULT_WASD_KEYS, W};
use steno_common::frontend::Frontend;
use steno_common::keymap::Keyboard;
use steno_common::keytable::NUM_KEYS;
use steno_common::protocol::Request;
use steno_common::service::ProfileService;
use steno_common::wasd::{Fast, KEYS, flag, plan};
use steno_common::wasd_meter::{Meter, Timed};

const REST: f64 = 2000.0;
const SPAN: f64 = 1500.0;
const PERIOD: f64 = 125.0;
const TAU: f64 = 48.4;
/// Gaming's points as LSB from rest: 12 % after the 3 % dead zone, and let go 4 % above the bottom's.
const PRESS_AT: f64 = (30.0 + 120.0 * 0.94) / 1000.0 * SPAN;
const RELEASE_AT: f64 = (970.0 - 40.0 * 0.94) / 1000.0 * SPAN;

struct Rng(u64);

impl Rng {
    fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 11) as f64 + 1.0) / (1u64 << 53) as f64
    }

    fn gauss(&mut self) -> f64 {
        (-2.0 * self.unit().ln()).sqrt() * (core::f64::consts::TAU * self.unit()).cos()
    }
}

/// The reading behind the RC at time `t` of a key that leaves `from` at `start` for `to` at `speed` LSB a us.
fn behind(from: f64, to: f64, speed: f64, start: f64, tau: f64, t: f64) -> f64 {
    let run = t - start;
    if run <= 0.0 {
        return from;
    }
    let dir = (to - from).signum();
    let whole = (to - from).abs() / speed;
    let lag = |r: f64| speed * tau * (1.0 - (-r / tau).exp());
    if run < whole {
        from + dir * (speed * run - lag(run))
    } else {
        to - dir * lag(whole) * (-(run - whole) / tau).exp()
    }
}

#[derive(Clone, Copy)]
enum How {
    Scan { lead: bool },
    Fast { flags: u8, held: bool },
}

#[derive(Default)]
struct Stat {
    n: f64,
    sum: f64,
    worst: f64,
}

impl Stat {
    fn add(&mut self, v: f64) {
        self.worst = if self.n == 0.0 { v } else { self.worst.max(v) };
        self.n += 1.0;
        self.sum += v;
    }
}

/// One stroke down or up; the time from the crossing to the host, and the meter's opinion added to `meter`.
fn stroke(how: How, noise: u16, speed: f64, press: bool, rng: &mut Rng, meter: &mut Timed) -> f64 {
    let sigma = f64::from(noise) / 6.0;
    let page = CalPage {
        keys: [KeyCal {
            rest: REST as u16,
            bottom: (REST + SPAN) as u16,
            noise,
            noise_bottom: noise,
        }; NUM_KEYS],
        radio: false,
    };
    let key = usize::from(DEFAULT_WASD_KEYS[W]);
    let mut front = Frontend::new(
        &Calibration::from_page(&page),
        Some(&[REST as u16; NUM_KEYS]),
    );
    let mut svc = ProfileService::from_pages(&[0xFF; 64], &[0xFF; 64]);
    let _ = svc.handle(&Request::ActivateProfile {
        slot: 0,
        focus: true,
    });
    let mut kb = Keyboard::new();
    kb.switch_to(svc.active_keymap());
    svc.sync_keyboard(&mut kb);
    let mut depth = [0u16; NUM_KEYS];
    let mut raw = [REST as u16; NUM_KEYS];
    for _ in 0..3 {
        front.process(&raw, &mut depth);
        svc.engine.process(&depth);
        svc.sync_rt(&kb, false);
    }
    let plan = plan(
        &svc.engine,
        &front,
        &kb,
        svc.keymap_for(false),
        svc.modes.raw(),
        svc.keymap_gen(),
    )
    .expect("the gaming profile's W A S D");
    let mut fast = Fast::new();
    if let How::Fast { flags, .. } = how {
        fast.arm(&plan, flags, Default::default(), Default::default());
    }
    let mut m = Meter::new(1000);
    m.set(plan);

    let tau = TAU * (1.0 + 0.11 * (2.0 * rng.unit() - 1.0));
    // arrive, and for a release first be pressed; the stroke that is timed starts anywhere in a period
    let settle = 40.0 * PERIOD;
    let down_speed = SPAN / (20.0 * PERIOD);
    let start = 2.0 * settle + rng.unit() * PERIOD;
    let (from, to, point) = if press {
        (0.0, SPAN, PRESS_AT)
    } else {
        (SPAN, 0.0, RELEASE_AT)
    };
    let cross = start + (point - from).abs() / speed;
    let at = |t: f64| {
        if !press && t < settle * 1.9 {
            behind(0.0, SPAN, down_speed, PERIOD, tau, t)
        } else {
            behind(from, to, speed, start, tau, t)
        }
    };
    let phase = rng.unit() * PERIOD;
    let ticks = |t: f64| (t * 1000.0) as u32;
    let mut host = None;
    let mut before = false;
    let mut n = 0;
    while host.is_none() || n < 400 {
        let scan = f64::from(n) * PERIOD;
        n += 1;
        let mut read = |t: f64| (REST + at(t) + sigma * rng.gauss()).round() as u16;
        raw[key] = read(scan + 29.0);
        front.process(&raw, &mut depth);
        let (down, token) = match how {
            How::Scan { lead } => {
                let mut fed = depth;
                let led = svc.engine.lead_begin(front.leads(), &mut fed);
                front.led(led);
                let down = svc.engine.process(&fed)[key];
                svc.engine.lead_end();
                front.note_down(
                    &core::array::from_fn(|i| svc.engine.actuated(i)),
                    &core::array::from_fn(|i| svc.engine.actuation(i)),
                );
                front.set_lead(lead, svc.engine.steps_stamp(), |i| svc.engine.least_step(i));
                // the next token after the report is in
                let ready = scan + 130.0;
                (down, phase + ((ready - phase) / PERIOD).ceil() * PERIOD)
            }
            How::Fast { held, .. } => {
                let mut x = [REST as u16; KEYS];
                x[W] = read(scan + 48.0);
                let busy = fast.still(&x);
                if busy != 0 {
                    let again = read(scan + 57.0);
                    fast.moving(&x, busy, |_, _| Some(again));
                }
                let ready = scan + 70.0;
                let token = if held {
                    ready + 14.0 + 3.0 * (phase / PERIOD - 0.5)
                } else {
                    phase + ((ready - phase) / PERIOD).ceil() * PERIOD
                };
                (fast.said().typed[W], token)
            }
        };
        let taken = token + 3.0;
        m.scan(&raw, &front, |_| ticks(scan + 29.0));
        if down != before {
            before = down;
            m.taken(u8::from(down), ticks(taken));
            if scan > settle * 1.9 && down == press && host.is_none() {
                host = Some(taken - cross);
            }
        }
        if n > 2000 {
            panic!("no edge");
        }
        // the meter's own count starts with the stroke that is timed
        if scan < settle * 1.9 {
            m.clear();
        }
    }
    let t = if press { m.press } else { m.release };
    meter.n += t.n;
    meter.sum += t.sum;
    host.unwrap()
}

fn main() {
    let ways = [
        ("as it ships", How::Scan { lead: false }),
        ("newest reading", How::Scan { lead: true }),
        (
            "fast, not steered",
            How::Fast {
                flags: flag::FAST,
                held: false,
            },
        ),
        (
            "fast path",
            How::Fast {
                flags: flag::FAST,
                held: true,
            },
        ),
        (
            "+ RC undone",
            How::Fast {
                flags: flag::FAST | flag::RC,
                held: true,
            },
        ),
        (
            "+ quick releases",
            How::Fast {
                flags: flag::FAST | flag::RC | flag::QUICK,
                held: true,
            },
        ),
        (
            "+ prediction",
            How::Fast {
                flags: flag::FAST | flag::RC | flag::QUICK | flag::PREDICT,
                held: true,
            },
        ),
    ];
    println!("us from the crossing to the host, mean / worst of 2,000 (simulated)");
    for noise in [9u16, 24] {
        for (name, mps) in [
            ("slow 0.1 m/s", 0.1),
            ("normal 0.3 m/s", 0.3),
            ("fast 0.8 m/s", 0.8),
        ] {
            println!("\nnoise {noise} LSB peak to peak, {name}");
            for (way, how) in ways {
                let mut rng = Rng(2027);
                let mut cells = String::new();
                for press in [true, false] {
                    let (mut s, mut m) = (Stat::default(), Timed::default());
                    for _ in 0..2000 {
                        s.add(stroke(how, noise, mps * 0.375, press, &mut rng, &mut m));
                    }
                    cells += &format!(
                        "   {} {:>5.0} / {:<5.0} (the board's meter {:>4})",
                        if press { "press" } else { "release" },
                        s.sum / s.n,
                        s.worst,
                        m.mean_us()
                    );
                }
                println!("  {way:<18}{cells}");
            }
        }
    }
}
