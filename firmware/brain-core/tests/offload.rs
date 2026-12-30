//! Both chips and keymux's side of the vendor reports on the host: the solver race's questions and answers relayed
//! by the F723 (and declined for a keymux that is not there), engine commands and Unicode passed to keymux, and all
//! of it without keymux. The race itself, on the real lexicon, is `slow_solver.rs`'s.

#![allow(clippy::cast_possible_truncation, clippy::too_many_lines)]

use steno_brain_core::link::{BrainLink, In, Out};
use steno_brain_core::steno::{Brain, RaceStats, Solver};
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
    /// There, races: answers every question with this reading, from blob 7
    Answers(&'static str),
    /// There, races, never answers
    Silent,
}

/// The id of the blob the test's keymux reads with.
const BLOB: u64 = 7;

struct Run {
    typed: String,
    questions: Vec<(u16, String, String, bool)>,
    /// What reached the brain for its race questions: id, blob, reading
    answers: Vec<(u16, u64, Option<String>)>,
    commands: Vec<String>,
    unicode: Vec<String>,
    /// Time from the last stroke to the last character typed
    settle_ms: u32,
    dropped_commands: u32,
}

/// The chips and keymux for a while: `strokes` struck 40 ms apart once the brain is up, and `ask` (id, outline,
/// context) sent by the brain as a race question at 200 ms, as a brain with a lexicon would. `brain_caps`: what the
/// brain says it has.
fn run(
    strokes: &[&str],
    keymux: Keymux,
    corrupt_every: u64,
    brain_caps: u32,
    ask: Option<(u16, &str, &str)>,
) -> Run {
    let layout = Layout::lyk();
    let dict = PackedDict::open(image(), true).unwrap();
    let mut brain = Brain::new(dict, Solver::new(None));
    brain.blob_id = BLOB;
    let mut blink = BrainLink::new();
    let mut hands = HandsLink::new(b"test", 0);
    let mut tt = TagTeam::new(true);
    let mut typer = Typer::new();
    let mut out = Run {
        typed: String::new(),
        questions: Vec::new(),
        answers: Vec::new(),
        commands: Vec::new(),
        unicode: Vec::new(),
        settle_ms: 0,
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
                caps: caps::UNICODE | caps::SOLVER_RACE | caps::STENO_ON_BOARD | caps::CMD_KEYS,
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
        if now == 200
            && let Some((id, outline, context)) = ask
        {
            blink.send(Out::SolverOffload {
                stroke_seq: id,
                lane: false,
                outline: outline.into(),
                context: context.into(),
            });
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
                    caps: brain_caps,
                    slot: 0,
                    blob_id: BLOB,
                    dict_version: 1,
                    fw: "brain".into(),
                });
            }
            In::Host { caps } => brain.set_host(&mut blink, caps, now),
            In::Stroke {
                seq, bits, repeat, ..
            } => brain.stroke(&mut blink, seq, bits, repeat, now),
            In::RaceAnswer {
                id,
                blob_id,
                reading,
            } => {
                out.answers.push((
                    id,
                    blob_id,
                    reading.map(|r| String::from_utf8(r.to_vec()).unwrap()),
                ));
                brain.race_answer(&mut blink, id, blob_id, reading, now);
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
                        id,
                        String::from_utf8(outline.to_vec()).unwrap(),
                        String::from_utf8(context.to_vec()).unwrap(),
                        lane,
                    ));
                    if let Keymux::Answers(word) = keymux {
                        let answer = Offload::Verified {
                            id,
                            blob_id: BLOB,
                            reading: Some(word.as_bytes()),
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
        if todo.is_empty()
            && now > last_stroke + 300
            && now > 400
            && typer.idle()
            && !brain.reading_slow()
        {
            break;
        }
    }
    assert!(todo.is_empty(), "every stroke sent");
    out.typed = brain.engine.translator.text().to_string();
    out.settle_ms = last_typed.saturating_sub(last_stroke);
    out.dropped_commands = tt.commands_dropped;
    out
}

/// A brain with a lexicon: it races.
const RACING: u32 = steno_brain_core::caps(true, true);
/// A brain without one: it never asks.
const ALONE: u32 = steno_brain_core::caps(true, false);

#[test]
fn a_race_question_reaches_keymux_and_its_answer_the_brain() {
    for corrupt in [0, 7] {
        let r = run(
            &["KAT"],
            Keymux::Answers("computer"),
            corrupt,
            RACING,
            Some((9, "STKPW", "cat")),
        );
        assert_eq!(
            r.questions,
            [(9, "STKPW".into(), "cat".into(), false)],
            "corrupt every {corrupt}"
        );
        assert_eq!(r.answers, [(9, BLOB, Some("computer".into()))]);
        assert_eq!(r.typed, "cat");
    }
}

#[test]
fn without_keymux_the_f723_declines_the_question_at_once() {
    let r = run(&["KAT"], Keymux::Absent, 0, RACING, Some((3, "STKPW", "")));
    assert_eq!(r.questions, []);
    // Declined: blob 0, no reading (the brain stops waiting for keymux)
    assert_eq!(r.answers, [(3, 0, None)]);
}

#[test]
fn a_brain_without_a_lexicon_never_races() {
    // The F723 does not offer the race for it, and the brain asks nothing: its misses are typed as their keys
    let r = run(
        &["KAT", "STKPW", "TKOG"],
        Keymux::Answers("computer"),
        0,
        ALONE,
        None,
    );
    assert_eq!(r.typed, "cat STKPW- dog");
    assert_eq!(r.questions, []);
    assert_eq!(r.answers, []);
}

#[test]
fn without_keymux_nothing_waits() {
    let r = run(&["KAT", "STKPW", "TKOG"], Keymux::Absent, 0, RACING, None);
    assert_eq!(r.typed, "cat STKPW- dog");
    assert_eq!(r.questions, []);
    // The last stroke types within a few link frames
    assert!(r.settle_ms < 30, "{} ms", r.settle_ms);
}

#[test]
fn a_silent_keymux_delays_nothing() {
    let r = run(&["KAT", "STKPW", "TKOG"], Keymux::Silent, 0, RACING, None);
    assert_eq!(r.typed, "cat STKPW- dog");
    assert!(r.settle_ms < 30, "{} ms", r.settle_ms);
}

#[test]
fn race_answers_the_brain_did_not_ask_for_or_from_another_blob_are_not_used() {
    let layout = Layout::lyk();
    let dict = PackedDict::open(image(), true).unwrap();
    let mut brain = Brain::new(dict, Solver::new(None));
    brain.blob_id = BLOB;
    let mut link = BrainLink::new();
    brain.set_host(&mut link, caps::SOLVER_RACE, 0);
    assert!(brain.racing());
    // Never asked: nothing changes, nothing is counted
    brain.race_answer(&mut link, 5, BLOB, Some(b"computer"), 1);
    brain.race_answer(&mut link, 6, BLOB + 1, Some(b"computer"), 1);
    assert_eq!(brain.race_stats, RaceStats::default());
    brain.stroke(&mut link, 1, layout.parse_stroke("STKPW").unwrap(), 0, 2);
    assert_eq!(brain.engine.translator.text(), "STKPW-");
    // keymux gone: no race
    brain.set_host(&mut link, 0, 3);
    assert!(!brain.racing());
    // No blob known (no lexicon): no race either
    brain.set_host(&mut link, caps::SOLVER_RACE, 4);
    brain.blob_id = 0;
    assert!(!brain.racing());
}

#[test]
fn engine_commands_go_to_keymux_or_are_dropped() {
    let r = run(&["PWROUZ"], Keymux::Silent, 0, RACING, None);
    assert_eq!(r.commands, ["run:browser"]);
    let r = run(&["PWROUZ"], Keymux::Absent, 0, RACING, None);
    assert_eq!(r.commands, Vec::<String>::new());
    assert_eq!(r.dropped_commands, 1);
}

#[test]
fn unicode_goes_to_keymux_when_it_agreed() {
    let r = run(&["KAFR"], Keymux::Silent, 0, RACING, None);
    assert_eq!(r.unicode, ["é"]);
    let r = run(&["KAFR"], Keymux::Absent, 0, RACING, None);
    assert_eq!(r.unicode, Vec::<String>::new());
}
