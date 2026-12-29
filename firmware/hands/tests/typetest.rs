//! The typer's self-test (tag-team 0x93, `lykboard-calib typetest`) and the keyboard report's way from the typer to
//! the host as the app runs it: the scan's hand-over (a latest-value slot), the USB task that takes it when the
//! endpoint is free, a host that polls. Long bursts, runs of one letter, capitals, back to back, at every poll rate:
//! every character reaches the host, in order, and no report is lost on the way.

use steno_common::hid::{NkroReport, key as k};
use steno_hands::typing::{Typer, ascii_key, radio_takes_reports};
use steno_protocol::tagteam::{REPORT_LEN, TYPE_TEST_KEY, TYPE_TEST_TEXT, TypeTest, cmd, status};

#[test]
fn the_wire_layout_round_trips() {
    let t = TypeTest {
        busy: true,
        queued: 0x0102,
        given: 0x0A0B_0C0D,
        sent: 7,
        write_errors: 1,
        overwritten: 2,
        radio: 3,
    };
    let r = t.encode(status::BUSY);
    assert_eq!(
        &r[..13],
        &[
            cmd::TYPE_TEST,
            status::BUSY,
            1,
            2,
            1,
            0x0D,
            0x0C,
            0x0B,
            0x0A,
            7,
            0,
            0,
            0
        ]
    );
    assert_eq!(TypeTest::decode(&r), Some(t));
    let mut other = r;
    other[0] = cmd::HOST_LEVELS;
    assert_eq!(TypeTest::decode(&other), None);
    // 0x0A0B0C0D handed over, 13 accounted for
    assert_eq!(t.unaccounted(), 0x0A0B_0C0D - 13);
    let whole = TypeTest { given: 13, ..t };
    assert_eq!(whole.unaccounted(), 0);
}

#[test]
fn the_board_types_only_when_asked_with_the_key() {
    assert_eq!(TypeTest::asks(&TypeTest::request(false)), Some(false));
    let typing = TypeTest::request(true);
    assert_eq!(&typing[..6], &[cmd::TYPE_TEST, 1, b'T', b'Y', b'P', b'E']);
    assert_eq!(TypeTest::asks(&typing), Some(true));
    // A request to type without the key, with a wrong one, or an unknown operation: nothing
    let mut bare = [0u8; REPORT_LEN];
    bare[0] = cmd::TYPE_TEST;
    bare[1] = 1;
    assert_eq!(TypeTest::asks(&bare), None);
    let mut wrong = typing;
    wrong[5] ^= 1;
    assert_eq!(TypeTest::asks(&wrong), None);
    let mut op = typing;
    op[1] = 2;
    assert_eq!(TypeTest::asks(&op), None);
    assert_eq!(TYPE_TEST_KEY.len(), 4);
}

#[test]
fn the_test_text_is_plain_us_qwerty_with_runs_capitals_and_no_enter() {
    assert!(TYPE_TEST_TEXT.bytes().all(|c| ascii_key(c).is_some()));
    assert!(!TYPE_TEST_TEXT.contains(['\n', '\t']));
    assert!(TYPE_TEST_TEXT.ends_with(' '));
    assert!(TYPE_TEST_TEXT.contains("fff") && TYPE_TEST_TEXT.contains("ssss"));
    assert!(TYPE_TEST_TEXT.bytes().any(|c| c.is_ascii_uppercase()));
    assert!(TYPE_TEST_TEXT.len() <= 64);
}

/// What a stream of reports types on a US QWERTY host: each usage newly down, shifted or not.
fn typed(reports: &[NkroReport]) -> String {
    let mut out = String::new();
    let mut last = NkroReport::default();
    for r in reports {
        let shift = r.contains(k::LSHIFT) || r.contains(k::RSHIFT);
        for u in r
            .usages()
            .filter(|&u| !k::is_modifier(u) && !last.contains(u))
        {
            let c = (0u8..128)
                .find(|&c| ascii_key(c).is_some_and(|x| x & 0x7F == u && (x & 0x80 != 0) == shift));
            out.push(c.map_or('?', char::from));
        }
        last = *r;
    }
    out
}

/// The kernel's input events for the step from `a` to `b`: a scan code and a key event for every usage that
/// changed, and the report's end.
fn events(a: &NkroReport, b: &NkroReport) -> usize {
    let changed: u32 =
        a.0.iter()
            .zip(b.0.iter())
            .map(|(x, y)| (x ^ y).count_ones())
            .sum();
    if changed == 0 {
        0
    } else {
        2 * changed as usize + 1
    }
}

/// What came of a run through [`path`].
struct Seen {
    /// The reports the host took, with the scan it took each at
    host: Vec<(usize, NkroReport)>,
    /// Reports the scan handed over, and the ones written over or taken by the radio task on the way
    given: usize,
    overwritten: usize,
    radio: usize,
}

/// The app's report path with `text` typed `times` over, each queued the moment the typer is idle: eight scans a
/// millisecond; the host polls every `poll` scans and now and then not at all for `stall` scans; the radio task runs
/// before the USB task at one scan in `radio` (0: never) and takes the report if `takes` says so.
fn path(text: &str, times: usize, poll: usize, stall: usize, radio: usize, takes: bool) -> Seen {
    let mut t = Typer::new();
    let (mut slot, mut endpoint): (Option<NkroReport>, Option<NkroReport>) = (None, None);
    let mut last = NkroReport::default();
    let mut seen = Seen {
        host: Vec::new(),
        given: 0,
        overwritten: 0,
        radio: 0,
    };
    let (mut queued, mut stalled_until, mut rng) = (0, 0usize, 0x2545_F491_4F6C_DD1Du64);
    let mut coin = |every: usize| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        every > 0 && rng.is_multiple_of(every as u64)
    };
    for scan in 0..4_000_000usize {
        if t.idle() && queued < times {
            t.text(text).unwrap();
            queued += 1;
        }
        // The scan task
        let ms = u32::try_from(scan / 8).unwrap();
        let r = t
            .poll_paced(slot.is_none(), ms)
            .map_or_else(NkroReport::default, |(r, _)| r);
        if r != last {
            seen.overwritten += usize::from(slot.is_some());
            seen.given += 1;
            slot = Some(r);
            last = r;
        }
        // The radio task, when it runs first
        if coin(radio) && takes && slot.take().is_some() {
            seen.radio += 1;
        }
        // The USB task: the next report goes into the endpoint once the host took the last
        if endpoint.is_none() {
            endpoint = slot.take();
        }
        if scan % poll == 0 {
            if scan >= stalled_until && coin(if stall > 0 { 200 } else { 0 }) {
                stalled_until = scan + stall;
            }
            if scan >= stalled_until
                && let Some(r) = endpoint.take()
            {
                seen.host.push((scan, r));
                endpoint = slot.take();
            }
        }
        if queued == times && t.idle() && slot.is_none() && endpoint.is_none() {
            break;
        }
    }
    seen
}

fn reports(seen: &Seen) -> Vec<NkroReport> {
    seen.host.iter().map(|&(_, r)| r).collect()
}

#[test]
fn long_bursts_back_to_back_reach_the_host_whole_at_every_poll_rate() {
    let want = TYPE_TEST_TEXT.repeat(25);
    // The board's high-speed endpoint (a poll a scan), full speed (a millisecond), odd and slow hosts
    for poll in [1, 2, 8, 9, 16, 80] {
        for stall in [0, 300] {
            // The radio task waking at one scan in three: on a cable it takes nothing
            let seen = path(
                TYPE_TEST_TEXT,
                25,
                poll,
                stall,
                3,
                radio_takes_reports(false),
            );
            let got = typed(&reports(&seen));
            assert_eq!(
                got.len(),
                want.len(),
                "poll {poll} stall {stall}: characters"
            );
            assert_eq!(got, want, "poll {poll} stall {stall}");
            assert_eq!(
                (seen.given, seen.overwritten, seen.radio),
                (seen.host.len(), 0, 0),
                "poll {poll} stall {stall}: every report handed over reached the host"
            );
            assert_eq!(*reports(&seen).last().unwrap(), NkroReport::default());
        }
    }
}

#[test]
fn every_key_comes_up_before_the_next_goes_down() {
    let seen = path(TYPE_TEST_TEXT, 5, 1, 0, 0, false);
    let r = reports(&seen);
    let keys = |r: &NkroReport| r.usages().filter(|&u| !k::is_modifier(u)).count();
    assert!(r.iter().all(|r| keys(r) <= 1), "one key at a time");
    assert!(
        r.windows(2).all(|w| keys(&w[0]) == 0 || keys(&w[1]) == 0),
        "a release between two presses, the same letter twice included"
    );
    // Shift goes down with its key and comes up a report after it
    for w in r.windows(2) {
        if keys(&w[0]) == 1 && w[0].contains(k::LSHIFT) {
            assert!(keys(&w[1]) == 0 && w[1].contains(k::LSHIFT), "{w:?}");
        }
    }
}

#[test]
fn the_host_is_never_sent_more_than_its_queue_takes() {
    // Capitals cost the most events a character; the kernel keeps 63 events per reader of the keyboard and keymux
    // counts on 48 in 15 ms
    for text in [TYPE_TEST_TEXT, "AAAA BBBB CCCC DDDD EEEE FFFF GGGG "] {
        let seen = path(text, 12, 1, 0, 0, false);
        let mut prev = NkroReport::default();
        let stamped: Vec<(usize, usize)> = seen
            .host
            .iter()
            .map(|&(scan, r)| {
                let e = events(&prev, &r);
                prev = r;
                (scan, e)
            })
            .collect();
        let mut worst = 0;
        for (i, &(start, _)) in stamped.iter().enumerate() {
            let within: usize = stamped[i..]
                .iter()
                .take_while(|&&(scan, _)| scan < start + 15 * 8)
                .map(|&(_, e)| e)
                .sum();
            worst = worst.max(within);
        }
        assert!(
            worst <= usize::from(steno_hands::typing::HOST_EVENTS),
            "{worst} events in 15 ms: the kernel's queue is 63, keymux counts on 48"
        );
        eprintln!(
            "{} characters: at most {worst} events in 15 ms",
            text.len() * 12
        );
    }
}

/// The radio task as it was: with it taking the report on a cable, letters go missing and nothing was written over.
#[test]
fn a_second_taker_of_the_hand_over_loses_letters_unseen() {
    let want = TYPE_TEST_TEXT.repeat(25);
    let seen = path(TYPE_TEST_TEXT, 25, 1, 0, 40, true);
    let got = typed(&reports(&seen));
    assert!(seen.radio > 0);
    assert_eq!(seen.overwritten, 0, "no report was written over");
    assert_eq!(seen.given, seen.host.len() + seen.radio);
    assert!(got.len() < want.len(), "characters are missing");
    assert!(
        want.len() - got.len() <= seen.radio,
        "a letter for a report at most"
    );
}
