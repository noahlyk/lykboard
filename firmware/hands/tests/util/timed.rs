//! The timer's consumer (`steno_common::sampler`, `app/src/main.rs` `scan_task`) against the loop it replaced, at
//! the host's end of the keyboard report.
//!
//! Two boards get the same fingers: home-row mod-taps tapped, rolled and held, the keys travelling as keys do, sampled
//! 8,000 times a second. One is scanned by the loop as it was (`1f61963`): a scan in a slot, the pass, then the wait
//! for the first slot still ahead, in which the USB task runs. The other by the timer: the scans land in the ring
//! whatever the task does, and the task takes what `Reader::plan` gives it (the ones that waited go through the
//! filter, the newest gets the pass). A pass costs what it costs on the board: a rest pass fits a period, a full pass
//! does not (182 us measured; tried from 60 to 800 here, so none to six scans wait). The keyboard report goes to the
//! USB task through one slot in which the latest wins (`REPORTS`), and the USB task runs only while the scan task
//! waits. What the host is shown must be the same from both.
//!
//! It was not (round five as flashed 2026-12-30, `e5e739b`): the consumer went straight to the next scan whenever one
//! was in the ring, so from a key edge to the first rest pass after it the USB task never ran, and every report but
//! the last of that stretch was replaced unseen. `Reader::must_wait` is the fix; the consumer without it is kept here
//! to show what it does.
//!
//! Since 2026-12-30 (`hid_exec` in `app/src/main.rs`) the keyboard report's task runs in an interrupt and takes a
//! report as the pass signals it, so the board is better off than this model, which still lets the USB side run
//! only while the scan task waits: what holds here holds there.

use super::*;
use steno_common::hid::key as k;
use steno_common::sampler::{Reader, WAKE_STEPS};

/// A scan period, and where in it the timer has a word for the consumer: steps enough to start on, the scan whole.
const PERIOD: u64 = 125;
const WAKE_AT: u64 = 36;
const WHOLE_AT: u64 = 48;
/// The loop's own scan (it polled the ADCs), and a rest pass.
const LOOP_SCAN_US: u64 = 50;
const REST_US: u64 = 20;
/// A full pass as measured on the board.
const FULL_US: u64 = 190;
/// A key's way down, and up again.
const TRAVEL_US: u64 = 3_000;

const S: &str = "R4C3";
const D: &str = "R4C4";
const J: &str = "R4C8";
const T: &str = "R3C6";
const U: &str = "R3C8";

/// A finger starts down on `key` at `down` and starts up again at `up` (microseconds).
#[derive(Clone, Copy)]
struct Press {
    key: &'static str,
    down: u64,
    up: u64,
}

const fn ms(key: &'static str, down: u64, up: u64) -> Press {
    Press {
        key,
        down: down * 1000,
        up: up * 1000,
    }
}

/// The readings of scan `scan`.
fn readings(script: &[Press], scan: u64) -> [u16; NUM_KEYS] {
    let t = scan * PERIOD;
    let mut raw = [REST; NUM_KEYS];
    for p in script {
        let depth = if t <= p.down || t >= p.up + TRAVEL_US {
            0
        } else if t < p.down + TRAVEL_US {
            (t - p.down) * 1000 / TRAVEL_US
        } else if t <= p.up {
            1000
        } else {
            1000 - (t - p.up) * 1000 / TRAVEL_US
        };
        let r = REST + (u64::from(SPAN) * depth / 1000) as u16;
        let at = &mut raw[key_index(p.key).unwrap()];
        *at = (*at).max(r);
    }
    raw
}

/// The host's end: the one slot the scan task puts keyboard reports in, and what the USB task took out of it.
#[derive(Default, Debug)]
struct Host {
    slot: Option<Vec<u8>>,
    /// Every report the host was shown, usages in ascending order.
    seen: Vec<Vec<u8>>,
    /// Reports replaced before the USB task ran (`diag::REPORT_DROPS`).
    drops: u32,
    /// The most scans one pass found waiting with its own.
    merged_max: u32,
}

impl Host {
    fn give(&mut self, r: Vec<u8>) {
        if self.slot.replace(r).is_some() {
            self.drops += 1;
        }
    }

    /// The scan task is out of the run queue: the USB task runs.
    fn usb_turn(&mut self) {
        if let Some(r) = self.slot.take() {
            self.seen.push(r);
        }
    }
}

/// A board in the typing profile, and the last report it gave.
struct Scanned {
    side: Side,
    last: Vec<u8>,
}

impl Scanned {
    fn new() -> Self {
        let mut side = Side::new(true, false);
        let _ = side.svc.handle(&Request::ActivateProfile {
            slot: 1,
            focus: false,
        });
        side.outside();
        Self {
            side,
            last: Vec::new(),
        }
    }

    /// The pass on `raw` at `at` (microseconds); returns what it cost.
    fn pass(&mut self, raw: &[u16; NUM_KEYS], at: u64, full_us: u64, host: &mut Host) -> u64 {
        let mut out = Out::default();
        let rested = self
            .side
            .pass(raw, (at / 1000) as u32 + 2, at as u32, &mut out);
        let sent: Vec<u8> = out.sent.keyboard.usages().collect();
        if sent != self.last {
            host.give(sent.clone());
            self.last = sent;
        }
        if rested { REST_US } else { full_us }
    }
}

/// The loop: a scan in a slot, its pass, the wait for the first slot still ahead.
fn the_loop(script: &[Press], full_us: u64, end_ms: u64) -> Host {
    let mut b = Scanned::new();
    let mut host = Host::default();
    let mut slot = 0;
    while slot < end_ms * 1000 {
        let at = slot + LOOP_SCAN_US;
        let cost = b.pass(&readings(script, slot / PERIOD), at, full_us, &mut host);
        host.usb_turn();
        slot = ((at + cost) / PERIOD + 1) * PERIOD;
    }
    host
}

/// The timer's counters at `t`: whole scans, and the steps of the next one in the ring.
fn progress(t: u64) -> (u32, u8) {
    let done = if t < WHOLE_AT {
        0
    } else {
        (t - WHOLE_AT) / PERIOD + 1
    };
    let far_enough = t >= done * PERIOD + WAKE_AT;
    (done as u32, if far_enough { WAKE_STEPS } else { 0 })
}

/// When the timer next has a word after `t`.
fn next_word(t: u64) -> u64 {
    let q = t / PERIOD;
    [
        q * PERIOD + WAKE_AT,
        q * PERIOD + WHOLE_AT,
        (q + 1) * PERIOD + WAKE_AT,
    ]
    .into_iter()
    .find(|&w| w > t)
    .unwrap()
}

/// The timer's consumer. `waits`: it does what `Reader::must_wait` says (false: as flashed on 2026-12-30).
fn the_timer(script: &[Press], full_us: u64, end_ms: u64, waits: bool) -> Host {
    let mut b = Scanned::new();
    let mut host = Host::default();
    let mut reader = Reader::new(0);
    let mut t = 0;
    while t < end_ms * 1000 {
        if reader.must_wait() && waits {
            t = next_word(t);
            host.usb_turn();
        }
        let (done, steps) = progress(t);
        let plan = reader.plan(done, steps);
        let Some(newest) = plan.newest else {
            // nothing new: the task waits for the timer (and the others run)
            t = next_word(t);
            host.usb_turn();
            continue;
        };
        assert_eq!(plan.lost, 0, "no scan is lost at these costs");
        host.merged_max = host.merged_max.max(plan.merge);
        // the scans that waited: the filter, the depth and the learner, and the learner's note
        for q in (0..plan.merge).map(|i| plan.first.wrapping_add(i)) {
            let raw = readings(script, u64::from(q));
            let side = &mut b.side;
            side.front.process(&raw, &mut side.distance);
            let engine = &side.svc.engine;
            side.front
                .note_visited(|i| (engine.actuated(i), engine.actuation(i)));
        }
        if newest.in_flight {
            t = t.max(u64::from(newest.seq) * PERIOD + WHOLE_AT);
        }
        t += b.pass(
            &readings(script, u64::from(newest.seq)),
            t,
            full_us,
            &mut host,
        );
    }
    host
}

/// What it is, the fingers, how long it runs (ms), the reports the host must be shown.
type Session = (&'static str, Vec<Press>, u64, Vec<Vec<u8>>);

/// What the fingers do in the tests, with what the host must be shown (the default typing profile: the owner's
/// mod-tap settings, `parity.rs`).
fn sessions() -> Vec<Session> {
    vec![
        (
            "S tapped for 30 ms",
            vec![ms(S, 5, 35)],
            120,
            vec![vec![k::S], vec![]],
        ),
        (
            "taps of 30, 60 and 120 ms",
            vec![ms(S, 5, 35), ms(J, 250, 310), ms(D, 500, 620)],
            700,
            vec![vec![k::S], vec![], vec![k::J], vec![], vec![k::D], vec![]],
        ),
        (
            "S held alone past the tapping term",
            vec![ms(S, 5, 405)],
            500,
            vec![vec![k::S], vec![]],
        ),
        (
            "S and D rolled within 50 ms (no roll detection: S is Alt under D, a mod-tap itself, typed when it is up)",
            vec![ms(S, 5, 35), ms(D, 20, 50)],
            150,
            vec![vec![k::LALT], vec![], vec![k::D], vec![]],
        ),
        (
            "S held, U tapped under it (permissive hold: Alt + U)",
            vec![ms(S, 5, 300), ms(U, 150, 200)],
            400,
            vec![vec![k::LALT, k::U], vec![k::LALT], vec![]],
        ),
        (
            "S tapped, then T and J typed right after it",
            vec![ms(S, 5, 45), ms(T, 60, 100), ms(J, 115, 160)],
            260,
            vec![vec![k::S], vec![], vec![k::T], vec![], vec![k::J], vec![]],
        ),
    ]
}

#[test]
fn the_host_sees_from_the_timer_what_it_saw_from_the_loop() {
    let mut merged = 0;
    let mut wrong = Vec::new();
    for (what, script, end_ms, expected) in sessions() {
        for full_us in [60, FULL_US, 400, 800] {
            let old = the_loop(&script, full_us, end_ms);
            let new = the_timer(&script, full_us, end_ms, true);
            if old.seen != expected {
                wrong.push(format!("{what}, the loop, {full_us} us: {:?}", old.seen));
            }
            if new.seen != old.seen {
                wrong.push(format!("{what}, the timer, {full_us} us: {:?}", new.seen));
            }
            assert_eq!((old.drops, new.drops), (0, 0), "{what}: no report replaced");
            merged = merged.max(new.merged_max);
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    assert!(merged >= 6, "passes found up to {merged} scans waiting");
}

/// The consumer of 2026-12-30: the next scan as soon as one is in the ring. A full pass is longer than a period, so
/// from the pass of a key edge to the first rest pass the scan task never waits and the USB task never runs.
#[test]
fn a_consumer_that_never_waits_loses_the_taps() {
    let (_, script, end_ms, expected) = sessions().swap_remove(0);
    let flashed = the_timer(&script, FULL_US, end_ms, false);
    assert!(
        !flashed.seen.iter().any(|r| r.contains(&k::S)),
        "the host was never shown the S: {:?}",
        flashed.seen
    );
    assert!(flashed.drops > 0);
    // with a pass that fits a period it had no trouble, which is why nothing but a board showed it
    assert_eq!(the_timer(&script, 60, end_ms, false).seen, expected);
    // a modifier and the key under it: the report with the key alone was never sent
    let (what, script, end_ms, expected) = sessions().swap_remove(3);
    let flashed = the_timer(&script, FULL_US, end_ms, false);
    assert_ne!(flashed.seen, expected, "{what}");
}
