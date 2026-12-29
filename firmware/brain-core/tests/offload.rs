//! Both chips and keymux's side of the vendor reports on the host: solver misses offloaded to keymux and raced
//! against a deadline, engine commands and Unicode passed to keymux, and all of it without keymux.

#![allow(clippy::cast_possible_truncation, clippy::too_many_lines)]

use steno_brain_core::link::{BrainLink, In, Out};
use steno_brain_core::steno::{Brain, OFFLOAD_WAIT_MS, Solver};
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::layout::Layout;
use steno_hands::link::{Event, HandsLink};
use steno_hands::tagteam::TagTeam;
use steno_hands::typing::Typer;
use steno_protocol::link::{CommandKind, FRAME_LEN};
use steno_protocol::tagteam::{self, Hello, Offload, StenoCommand, UnicodeRequest, caps, cmd};

const DICT: &str = r#"{"KAT": "cat", "TKOG": "dog", "PWROUZ": "{:run:browser}", "KAFR": "café"}"#;

fn image() -> &'static [u8] {
    let (entries, bad) = steno_engine::dict::json::read(DICT, &Layout::lyk()).unwrap();
    assert_eq!(bad, 0);
    let mut b = Builder::new();
    b.add_table(entries);
    Box::leak(b.finish(1).into_boxed_slice())
}

/// What keymux does with the board's reports.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Keymux {
    /// Not there: no hello, no heartbeat
    Absent,
    /// There, answers every offload question with this
    Answers(&'static str),
    /// There, never answers
    Silent,
}

struct Run {
    typed: String,
    questions: Vec<(String, String, bool)>,
    commands: Vec<String>,
    unicode: Vec<String>,
    /// Time from the last stroke to the last character typed
    settle_ms: u32,
    brain_won: u32,
    late: u32,
    dropped_commands: u32,
}

fn run(strokes: &[&str], keymux: Keymux, corrupt_every: u64) -> Run {
    let layout = Layout::lyk();
    let dict = PackedDict::open(image(), true).unwrap();
    let mut brain = Brain::new(dict, Solver::new(None));
    let mut blink = BrainLink::new();
    let mut hands = HandsLink::new(b"test", 0);
    let mut tt = TagTeam::new(true);
    let mut typer = Typer::new();
    let mut out = Run {
        typed: String::new(),
        questions: Vec::new(),
        commands: Vec::new(),
        unicode: Vec::new(),
        settle_ms: 0,
        brain_won: 0,
        late: 0,
        dropped_commands: 0,
    };
    let mut todo: std::collections::VecDeque<u32> = strokes
        .iter()
        .map(|s| layout.parse_stroke(s).unwrap())
        .collect();
    let (mut btx, mut htx) = ([0u8; FRAME_LEN], [0u8; FRAME_LEN]);
    let mut rng = 0x9E37_79B9_7F4A_7C15u64 ^ corrupt_every;
    let mut coin = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        corrupt_every > 0 && rng.is_multiple_of(corrupt_every)
    };
    let (mut last_stroke, mut last_typed) = (0u32, 0u32);
    for now in 1..20_000u32 {
        // keymux: hello once, then a heartbeat (any request) every 500 ms
        if keymux != Keymux::Absent && (now == 1 || now.is_multiple_of(500)) {
            let hello = Hello {
                version: tagteam::TAGTEAM_VERSION,
                caps: caps::UNICODE | caps::SOLVER_OFFLOAD | caps::STENO_ON_BOARD | caps::CMD_KEYS,
                blob_id: 0,
                dict_version: 0,
                board_fw: b"keymux",
                brain_fw: &[],
            };
            let a = tt.request(&mut hands, &hello.encode(), b"board", 0, now);
            assert!(a.is_some());
        }
        // A stroke every 40 ms once the brain is up
        if hands.alive(now)
            && now.is_multiple_of(40)
            && let Some(s) = todo.pop_front()
        {
            assert!(hands.stroke(s, 0, now));
            last_stroke = now;
        }
        blink.next_frame(now, &mut btx);
        hands.next_frame(now, &mut htx);
        if coin() {
            btx[60] ^= 0x20;
        }
        if coin() {
            htx[20] ^= 0x20;
        }
        match blink.on_frame(now, &htx) {
            In::Hello { .. } => {
                brain.reset();
                blink.send(Out::HelloReply {
                    caps: steno_brain_core::caps(true, false),
                    slot: 0,
                    blob_id: 0,
                    dict_version: 1,
                    fw: "brain".into(),
                });
            }
            In::Host { caps } => brain.set_host(&mut blink, caps, now),
            In::Stroke {
                seq, bits, repeat, ..
            } => brain.stroke(&mut blink, seq, bits, repeat, now),
            In::OffloadAnswer { for_seq, text } => {
                brain.offload_answer(&mut blink, for_seq, std::str::from_utf8(text).unwrap(), now);
            }
            _ => {}
        }
        brain.poll(&mut blink, now);
        let ev = hands.on_frame(now, &btx);
        match ev {
            Event::Output {
                backspaces, text, ..
            } => {
                typer.backspaces(backspaces as usize).unwrap();
                typer.text(text).unwrap();
            }
            Event::Command {
                kind: CommandKind::KeyCombo,
                text,
                ..
            } => {
                typer.combo(text).unwrap();
            }
            _ => {}
        }
        tt.on_event(&mut hands, &ev, now);
        tt.poll(&mut hands, now);
        typer.env = tt.unicode_env(false, None, now);
        while let Some((r, c)) = typer.next_report() {
            if let Some(c) = c {
                tt.unicode_char(c, now);
            }
            // Count characters typed: a key in a report (not a release)
            if r != steno_common::hid::NkroReport::default() {
                last_typed = now;
            }
        }
        // keymux reads the board's reports
        while let Some(r) = tt.take_report() {
            match r[0] {
                cmd::SOLVER_OFFLOAD => {
                    let Ok(Offload::Question {
                        id,
                        lane,
                        outline,
                        context,
                    }) = Offload::decode(&r)
                    else {
                        panic!("a question")
                    };
                    out.questions.push((
                        String::from_utf8(outline.to_vec()).unwrap(),
                        String::from_utf8(context.to_vec()).unwrap(),
                        lane,
                    ));
                    if let Keymux::Answers(word) = keymux {
                        let answer = Offload::Answer {
                            id,
                            text: word.as_bytes(),
                        }
                        .encode()
                        .unwrap();
                        assert_eq!(tt.request(&mut hands, &answer, b"board", 0, now), None);
                    }
                }
                cmd::STENO_COMMAND => {
                    let c = StenoCommand::decode(&r).unwrap();
                    out.commands
                        .push(String::from_utf8(c.text.to_vec()).unwrap());
                }
                cmd::UNICODE => {
                    let u = UnicodeRequest::decode(&r).unwrap();
                    out.unicode
                        .push(String::from_utf8(u.text.to_vec()).unwrap());
                }
                other => panic!("unexpected report {other:#x}"),
            }
        }
        if todo.is_empty() && now > last_stroke + 300 && typer.idle() && !brain.waiting() {
            break;
        }
    }
    assert!(todo.is_empty(), "every stroke sent");
    out.typed = brain.engine.translator.text().to_string();
    out.settle_ms = last_typed.saturating_sub(last_stroke);
    out.brain_won = brain.keymux_won;
    out.late = brain.offload_late;
    out.dropped_commands = tt.commands_dropped;
    out
}

#[test]
fn keymux_reads_a_miss_and_its_answer_is_typed() {
    for corrupt in [0, 7] {
        let r = run(
            &["KAT", "STKPW", "TKOG"],
            Keymux::Answers("computer"),
            corrupt,
        );
        assert_eq!(r.typed, "cat computer dog", "corrupt every {corrupt}");
        assert_eq!(r.brain_won, 1);
        assert_eq!(r.questions.len(), 1);
        let (outline, context, lane) = &r.questions[0];
        assert_eq!(outline, "STKPW");
        assert_eq!(context, "cat");
        assert!(!lane);
    }
}

#[test]
fn a_silent_keymux_costs_the_deadline_and_the_brain_types_its_own() {
    let r = run(&["KAT", "STKPW", "TKOG"], Keymux::Silent, 0);
    // No model on this brain: its own reading of the miss is the keys
    assert_eq!(r.typed, "cat STKPW- dog");
    assert_eq!(r.late, 1);
    assert_eq!(r.questions.len(), 1);
}

#[test]
fn without_keymux_nothing_waits() {
    let r = run(&["KAT", "STKPW", "TKOG"], Keymux::Absent, 0);
    assert_eq!(r.typed, "cat STKPW- dog");
    assert_eq!(r.questions, []);
    assert_eq!(r.late, 0);
    // The last stroke types within a few link frames, not after the offload deadline
    assert!(r.settle_ms < OFFLOAD_WAIT_MS, "{} ms", r.settle_ms);
}

#[test]
fn keymux_without_a_reading_changes_nothing() {
    let r = run(&["KAT", "STKPW"], Keymux::Answers(""), 0);
    assert_eq!(r.typed, "cat STKPW-");
    assert_eq!(r.late, 0);
    assert_eq!(r.brain_won, 0);
}

#[test]
fn engine_commands_go_to_keymux_or_are_dropped() {
    let r = run(&["PWROUZ"], Keymux::Silent, 0);
    assert_eq!(r.commands, ["run:browser"]);
    let r = run(&["PWROUZ"], Keymux::Absent, 0);
    assert_eq!(r.commands, Vec::<String>::new());
    assert_eq!(r.dropped_commands, 1);
}

#[test]
fn unicode_goes_to_keymux_when_it_agreed() {
    let r = run(&["KAFR"], Keymux::Silent, 0);
    assert_eq!(r.unicode, ["é"]);
    let r = run(&["KAFR"], Keymux::Absent, 0);
    assert_eq!(r.unicode, Vec::<String>::new());
}

#[test]
fn strokes_that_waited_behind_one_are_read_one_a_call_in_order() {
    // Each stroke's first go at the solver may take the brain's loop its whole budget: read in one call, a handful that
    // had waited kept the loop from its link for all their budgets on end
    let layout = Layout::lyk();
    let dict = PackedDict::open(image(), true).unwrap();
    let mut brain = Brain::new(dict, Solver::new(None));
    let mut link = BrainLink::new();
    brain.set_host(&mut link, caps::SOLVER_OFFLOAD, 0);
    let stroke = |s: &str| layout.parse_stroke(s).unwrap();
    // A stroke no dictionary has: its question goes to keymux and it waits
    brain.stroke(&mut link, 1, stroke("STPH"), 0, 0);
    assert!(brain.waiting());
    let _ = link.take_queued();
    // Three strokes and a key typed by hand come meanwhile
    brain.stroke(&mut link, 2, stroke("KAT"), 0, 1);
    brain.keys(&mut link, "x");
    brain.stroke(&mut link, 3, stroke("TKOG"), 0, 2);
    brain.stroke(&mut link, 4, stroke("KAT"), 0, 3);
    assert_eq!(link.take_queued(), Vec::new(), "they wait behind the first");
    assert!(
        !brain.reading_slow(),
        "nothing to do until keymux answers or its time is up"
    );
    let seqs = |link: &mut BrainLink| -> Vec<u16> {
        link.take_queued()
            .into_iter()
            .filter_map(|out| match out {
                Out::Output { stroke_seq, .. } => Some(stroke_seq),
                _ => None,
            })
            .collect()
    };
    // keymux's time is up: the first stroke is typed, and the next one with it, no more
    brain.poll(&mut link, OFFLOAD_WAIT_MS);
    assert_eq!(seqs(&mut link), [1, 2]);
    assert!(brain.reading_slow(), "two more wait");
    // A stroke that comes now goes behind them
    brain.stroke(&mut link, 5, stroke("TKOG"), 0, OFFLOAD_WAIT_MS);
    assert_eq!(link.take_queued(), Vec::new());
    // One stroke a call (the key typed by hand goes with the stroke after it), in the order they came
    assert!(brain.read_slow(&mut link, OFFLOAD_WAIT_MS));
    assert_eq!(seqs(&mut link), [3]);
    assert!(brain.read_slow(&mut link, OFFLOAD_WAIT_MS));
    assert_eq!(seqs(&mut link), [4]);
    assert!(brain.read_slow(&mut link, OFFLOAD_WAIT_MS));
    assert_eq!(seqs(&mut link), [5]);
    assert!(!brain.reading_slow());
    assert!(!brain.read_slow(&mut link, OFFLOAD_WAIT_MS));
}
