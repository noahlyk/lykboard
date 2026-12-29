//! Typed-output parity: strokes struck on the board's keys, through the whole chain with time (`sim`: scan, capture,
//! the SPI link with resends, the brain's `Session` and `Brain`, the typer's paced reports, a USB endpoint the host
//! polls), must put on a US QWERTY Linux host exactly the keys and the text the brain's engine alone asks for: every
//! backspace, every character (`Ctrl+Shift+U` for what US QWERTY lacks, or keymux typing it), every key combination,
//! in order, and no key left down or held long enough to repeat. Also with frames corrupted on the link, a host that
//! stops polling for a while, strokes faster than the typing, long translations and keymux typing Unicode.
//!
//! The reference is the same engine as the brain's (the translator, formatter, orthography and undo, struck directly),
//! so this holds the link, the brain's loop and the typer to it; `tools/steno-diff` (`TYPED=1`) holds the same chain
//! to keymux's own translator with the owner's dictionaries and lyk's solver.

#![allow(clippy::cast_possible_truncation)]

mod sim;

use sim::{Expected, Inject, Sim, Strike, Tap, Timing, first_difference};
use steno_brain_core::session::Identity;
use steno_brain_core::steno::{Brain, Solver};
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::engine::Repeat;
use steno_engine::layout::Layout;
use steno_engine::translate::OutputOp;

const DICT: &str = r#"{"KAT": "cat", "TKOG": "dog", "KAT/HROG": "catalog", "-G": "{^ing}", "-S": "{^s}", "-D": "{^ed}",
    "*": "=undo", "TP-PL": "{.}", "KW-BG": "{,}", "HRAOEUBG": "like", "TPHRAEUT": "flight", "PWAUL": "ball",
    "R-RB": "remember", "RE": "re", "RE/PHEPL/PWER": "remember", "TPHRAOEU": "fly", "PHAEUBG": "make",
    "HAP": "hap", "HAP/PEU": "happy", "-PBS": "{^ness}", "KP-PL": "{-|}", "KWR": "{^}", "-T": "the",
    "SKWR": "{#Control_L(a)}", "A*": "{^}{#BackSpace}", "TEFT": "test\nline", "STKPW": "{^ ^}",
    "SKHA": "ə", "SKHA/TPH": "ən", "KAEF": "café", "TKAERB": "—", "KWOET": "“quoted”",
    "SPHOEUL": "…", "TPAOEUF": "five", "T-FS": "{^s}{-|}",
    "TKPWHR": "xavlegbmaofffassssitimiwoamndutroabcwapwaeiippohfffx",
    "HROPBG": "a long translation that does not fit in one frame of the link between the two chips, so it is sent in pieces, and every piece must be typed once, in order, with nothing lost and nothing twice, however the frames go: one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty"}"#;

fn image() -> &'static [u8] {
    let (entries, bad) = steno_engine::dict::json::read(DICT, &Layout::lyk()).unwrap();
    assert_eq!(bad, 0);
    let mut b = Builder::new();
    b.add_table(entries);
    Box::leak(b.finish(1).into_boxed_slice())
}

fn brain() -> Brain<'static> {
    Brain::new(PackedDict::open(image(), true).unwrap(), Solver::new(None))
}

const ID: Identity<'static> = Identity {
    caps: steno_brain_core::caps(true, false),
    slot: 0,
    blob_id: 0,
    dict_version: 1,
    fw: "t",
    have_dict: true,
};

fn strokes(text: &str) -> Vec<u32> {
    text.split_whitespace()
        .map(|s| {
            Layout::lyk()
                .parse_stroke(s)
                .unwrap_or_else(|| panic!("{s}"))
        })
        .collect()
}

/// What the engine alone asks for, struck directly.
fn expected(seq: &[u32]) -> Expected {
    let mut b = brain();
    let mut e = Expected::default();
    for &s in seq {
        for op in b.engine.stroke(s, Repeat::No) {
            match op {
                OutputOp::Backspaces(n) => e.backspaces(n),
                OutputOp::Text(t) => e.text(&t),
                OutputOp::Combo(c) => {
                    let mut ev = [(0u8, false); steno_hands::combo::MAX_EVENTS];
                    let n = steno_hands::combo::parse(&c, &mut ev).expect("a known combination");
                    e.events(&ev[..n]);
                }
                OutputOp::Command(_) => {}
            }
        }
    }
    e
}

/// Strike `seq` on the simulated board and compare everything with [`expected`].
fn check(name: &str, seq: &[u32], how: Strike, inject: Inject, keymux_unicode: bool) {
    check_with(name, seq, how, inject, keymux_unicode, false);
}

/// [`check`]; `lost_ok`: the F723 may lose the brain on the way (frames corrupted in a row), the output must be the
/// same all the same.
fn check_with(
    name: &str,
    seq: &[u32],
    how: Strike,
    inject: Inject,
    keymux_unicode: bool,
    lost_ok: bool,
) {
    let want = expected(seq);
    let mut sim = Sim::new(brain(), ID, Timing::default(), inject);
    if std::env::var("SIM_TRACE").is_ok_and(|v| v == name) {
        sim.trace = Some(Vec::new());
    }
    sim.env.keymux = keymux_unicode;
    sim.strike(seq, how);
    let settled = sim.settle(30_000_000);
    let faults = sim.check();
    let got = sim.host.text();
    if let Some(t) = &sim.trace {
        for line in t {
            eprintln!("{line}");
        }
    }
    if let Some(at) = first_difference(want.taps(), &sim.host.taps) {
        let from = at.saturating_sub(5);
        panic!(
            "{name}: the keys part at tap {at}: want {:?}, got {:?}\nwant {:?}\ngot  {got:?}\nsettled {settled}, {faults:?}, link errors {}",
            &want.taps()[from.min(want.taps().len())..(at + 5).min(want.taps().len())],
            &sim.host.taps[from.min(sim.host.taps.len())..(at + 5).min(sim.host.taps.len())],
            want.text_now(),
            sim.link.errors
        );
    }
    assert_eq!(got, want.text_now(), "{name}: the screen");
    assert!(settled, "{name}: everything typed");
    let faults = sim::Faults {
        brain_lost: if lost_ok { 0 } else { faults.brain_lost },
        ..faults
    };
    assert!(faults.clean(), "{name}: {faults:?}");
}

const SENTENCE: &str = "KAT HROG TKOG -G TP-PL HRAOEUBG -T TPHRAEUT KW-BG KAT * PWAUL SKWR TEFT STKPW A* TKOG \
    TPHRAOEU -S PHAEUBG -G HAP PEU -PBS KP-PL TPAOEUF RE PHEPL PWER TP-PL";
const UNICODE: &str = "SKHA TPH KAEF TKAERB KWOET SPHOEUL KAT * * SKHA TKOG";

fn scenarios() -> Vec<(&'static str, Vec<u32>)> {
    let mut repeated = Vec::new();
    for _ in 0..20 {
        repeated.extend(strokes("R-RB"));
    }
    let mut undo = strokes("KAT TKOG PWAUL HRAOEUBG TPHRAEUT -G -S");
    undo.extend(std::iter::repeat_n(strokes("*")[0], 12));
    undo.extend(strokes("TKOG"));
    let mut corrections = Vec::new();
    for _ in 0..6 {
        corrections.extend(strokes("RE PHEPL PWER KAT HROG HAP PEU"));
    }
    vec![
        ("sentence", strokes(SENTENCE)),
        ("unicode", strokes(UNICODE)),
        ("repeated", repeated),
        ("undo chain", undo),
        ("corrections", corrections),
        ("long", strokes("KAT HROPBG TKOG * * HROPBG")),
    ]
}

const FAST: Strike = Strike {
    every_us: 40_000,
    hold_us: 20_000,
    stagger_us: 1_000,
};

#[test]
fn the_host_gets_what_the_engine_types() {
    for (name, seq) in scenarios() {
        check(name, &seq, Strike::default(), Inject::default(), false);
    }
}

#[test]
fn strokes_faster_than_the_typing() {
    for (name, seq) in scenarios() {
        check(name, &seq, FAST, Inject::default(), false);
    }
}

#[test]
fn corrupted_frames_change_nothing() {
    // One frame in three corrupted each way loses the brain now and then (four sends of a frame fail): it comes back
    // with its text (`link::hello::RESUME`), strokes struck meanwhile wait for it, none is read twice
    for every in [3, 7] {
        let inject = Inject {
            corrupt_every: every,
            ..Inject::default()
        };
        for (name, seq) in scenarios() {
            check_with(name, &seq, FAST, inject, false, true);
        }
    }
}

#[test]
fn a_brain_that_restarts_while_typing_loses_no_stroke() {
    // A brown-out or the watchdog: the brain is gone for 0.8 s and comes back with no text. The strokes struck
    // meanwhile wait for it (none dropped, none typed as plain keys), nothing is left held, and what is typed after it
    // is the engine's from a fresh start
    let seq = strokes(SENTENCE);
    let (before, after) = seq.split_at(12);
    let mut sim = Sim::new(brain(), ID, Timing::default(), Inject::default());
    sim.strike(before, Strike::default());
    sim.restart_brain(800_000);
    sim.strike(after, Strike::default());
    assert!(sim.settle(30_000_000));
    let faults = sim.check();
    assert_eq!(faults.brain_lost, 1);
    assert_eq!(
        sim::Faults {
            brain_lost: 0,
            ..faults.clone()
        },
        sim::Faults::default(),
        "{faults:?}"
    );
    // The strokes after the restart, from a fresh start, end the text
    let fresh = expected(after).text_now();
    let got = sim.host.text();
    assert!(
        got.ends_with(fresh.trim_start()),
        "{got:?} ends with {fresh:?}"
    );
}

#[test]
fn a_host_that_stops_polling_for_a_while() {
    // 50 ms without a poll now and then (a busy host controller, a hub): nothing changes
    let inject = Inject {
        stall_us: 50_000,
        stall_every: 150,
        ..Inject::default()
    };
    for (name, seq) in scenarios() {
        check(name, &seq, Strike::default(), inject, false);
    }
}

#[test]
fn a_host_that_stops_polling_longer_than_the_typer_waits() {
    // 300 ms (a host that went to sleep without suspending the bus): the typer drops its text rather than write over
    // reports, nothing is left held, and the brain is told the text before the caret is not known
    let inject = Inject {
        stall_us: 300_000,
        stall_every: 150,
        ..Inject::default()
    };
    for (name, seq) in scenarios() {
        let mut sim = Sim::new(brain(), ID, Timing::default(), inject);
        sim.strike(&seq, Strike::default());
        assert!(sim.settle(30_000_000), "{name}: settles");
        let faults = sim.check();
        // A press the host took just before it stopped polling is held for it until it polls again: it may repeat
        // it, which no keyboard can prevent
        assert_eq!(faults.overwritten, 0, "{name}: {faults:?}");
        assert_eq!(faults.still_down, 0, "{name}: {faults:?}");
        assert_eq!(faults.strokes_dropped, 0, "{name}: {faults:?}");
    }
}

#[test]
fn keymux_typing_unicode() {
    let inject = Inject {
        keymux_us: 8_000,
        ..Inject::default()
    };
    for (name, seq) in scenarios() {
        check(name, &seq, FAST, inject, true);
    }
}

#[test]
fn taps_are_compared_key_by_key() {
    // The reference itself: a backspace per character, Shift with capitals, Unicode entered whole
    let e = expected(&strokes("KAT KP-PL TKOG SKHA *"));
    assert_eq!(e.text_now(), "cat Dog");
    assert!(e.taps().contains(&Tap::Unicode('\u{259}')));
}

#[test]
fn a_focus_change_keymux_reports_starts_the_text_afresh() {
    // keymux saw focus move (or a click): the board's brain forgets the text before the caret, as keymux's history
    // does, so the next suffix and undo do not reach into text that is not there any more
    use steno_protocol::link::keys::FENCE;
    let before = strokes("KAT TKOG");
    let after = strokes("-G * * KAT");
    let mut sim = Sim::new(brain(), ID, Timing::default(), Inject::default());
    sim.strike(&before, Strike::default());
    assert!(sim.settle(5_000_000));
    assert_eq!(
        sim.host_keys(&FENCE.to_string()),
        steno_protocol::tagteam::status::OK
    );
    sim.strike(&after, Strike::default());
    assert!(sim.settle(5_000_000));
    assert!(sim.check().clean());
    // The reference: the engine told the same
    let mut b = brain();
    let mut e = Expected::default();
    let run = |b: &mut Brain<'static>, e: &mut Expected, seq: &[u32]| {
        for &s in seq {
            for op in b.engine.stroke(s, Repeat::No) {
                match op {
                    OutputOp::Backspaces(n) => e.backspaces(n),
                    OutputOp::Text(t) => e.text(&t),
                    _ => {}
                }
            }
        }
    };
    run(&mut b, &mut e, &before);
    b.keys(
        &mut steno_brain_core::link::BrainLink::new(),
        &FENCE.to_string(),
    );
    run(&mut b, &mut e, &after);
    assert_eq!(sim.host.text(), e.text_now());
    // Without it the suffix would have gone onto the word before
    assert_ne!(expected(&[before, after].concat()).text_now(), e.text_now());
}

/// The owner's report (2026-12-29): a held stroke whose translation is a 52-character word with runs of the same
/// letter, repeated for 5 s. Every repeat the board sends must reach the screen whole: no character lost.
#[test]
fn a_long_word_held_to_repeat_loses_no_character() {
    const WORD: &str = "xavlegbmaofffassssitimiwoamndutroabcwapwaeiippohfffx";
    // A full-speed host (1 ms polls) and the board's high-speed one (125 us)
    for poll_us in [1_000, 125] {
        held_word(WORD, poll_us);
    }
}

/// The cause of the owner's report: the radio task took the keyboard report from the hand-over on a cable too,
/// whenever it ran before the USB task. With it running that way at one scan in three, every repeat is still whole.
#[test]
fn the_radio_task_takes_no_report_on_a_cable() {
    const WORD: &str = "xavlegbmaofffassssitimiwoamndutroabcwapwaeiippohfffx";
    for poll_us in [1_000, 125] {
        let inject = Inject {
            radio_every: 3,
            ..Inject::default()
        };
        held_word_with(WORD, poll_us, inject);
    }
}

/// The same hold with the radio task as it was: letters go missing one at a time, in the middle of a word and
/// inside runs of one letter (a press taken: the letter is gone; a release taken: the second of two same letters is),
/// and nothing the board counted then shows it (no report was written over). This is what the harness must catch.
#[test]
fn a_report_taken_by_the_radio_task_is_a_letter_missing_on_screen() {
    const WORD: &str = "xavlegbmaofffassssitimiwoamndutroabcwapwaeiippohfffx";
    let inject = Inject {
        radio_every: 150,
        radio_unguarded: true,
        ..Inject::default()
    };
    // The board's own endpoint: a poll every 125 us
    let timing = Timing {
        poll_us: 125,
        ..Timing::default()
    };
    let mut sim = Sim::new(brain(), ID, timing, inject);
    sim.hold(strokes("TKPWHR")[0], 5_000_000);
    assert!(sim.settle(60_000_000));
    let faults = sim.check();
    let got = sim.host.text();
    let words: Vec<&str> = got.split_whitespace().collect();
    let short: Vec<usize> = words
        .iter()
        .filter(|w| **w != WORD)
        .map(|w| WORD.len().saturating_sub(w.len()))
        .collect();
    eprintln!(
        "unguarded: words {}, short {}, taken {}, overwritten {}",
        words.len(),
        short.len(),
        faults.taken_by_radio,
        faults.overwritten
    );
    assert!(faults.taken_by_radio > 0, "{faults:?}");
    assert_eq!(faults.overwritten, 0, "the old counter saw nothing");
    assert!(!short.is_empty(), "letters are missing");
    // A letter for a report taken at most (a release taken between two different letters costs none), one or two
    // in a word, never a cut word
    assert!(
        short.iter().sum::<usize>() <= faults.taken_by_radio,
        "{short:?}"
    );
    assert!(short.iter().any(|&n| n == 1 || n == 2), "{short:?}");
    assert!(short.iter().all(|&n| n < WORD.len() / 2), "{short:?}");
}

fn held_word(word: &str, poll_us: u64) {
    held_word_with(word, poll_us, Inject::default());
}

fn held_word_with(word: &str, poll_us: u64, inject: Inject) {
    let timing = Timing {
        poll_us,
        ..Timing::default()
    };
    let mut sim = Sim::new(brain(), ID, timing, inject);
    sim.hold(strokes("TKPWHR")[0], 5_000_000);
    let settled = sim.settle(60_000_000);
    let faults = sim.check();
    let got = sim.host.text();
    let words: Vec<&str> = got.split_whitespace().collect();
    let bad: Vec<(usize, &&str)> = words
        .iter()
        .enumerate()
        .filter(|(_, w)| **w != word)
        .collect();
    eprintln!(
        "poll {poll_us} us: strokes {}, words {}, bad {}, {faults:?}, settled {settled}, chars {}",
        sim.strokes,
        words.len(),
        bad.len(),
        got.len()
    );
    assert!(bad.is_empty(), "words cut: {:?}", &bad[..bad.len().min(3)]);
    // About 110 ms a word (53 characters at the host's event budget): the repeats follow the typing
    assert!(
        words.len() >= 40,
        "the repeats keep up with the typing: {}",
        words.len()
    );
    assert_eq!(words.len(), sim.strokes, "a word for every stroke");
    assert!(settled, "everything typed");
    assert!(faults.clean(), "{faults:?}");
}

/// Long translations struck faster than they are typed: the strokes wait for the typer's backlog
/// (`HandsLink::set_hold_strokes`) instead of its queue filling and cutting the text.
#[test]
fn long_translations_faster_than_the_typing_are_not_cut() {
    let seq = strokes("HROPBG TKPWHR HROPBG TKPWHR HROPBG HROPBG TKPWHR HROPBG HROPBG");
    check("long burst", &seq, FAST, Inject::default(), false);
}
