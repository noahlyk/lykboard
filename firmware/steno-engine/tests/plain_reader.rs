//! A reader whose answers are all plain text ([`Reader::plain`]) is asked about a joined stroke alone only when no
//! longer outline matched (the board's solver takes tens of milliseconds a question; keymux's plugin asks first and
//! mostly throws the answer away). What is typed is what asking first types.

use std::cell::RefCell;
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::formatter::Options;
use steno_engine::layout::{Layout, UNDO_STROKE};
use steno_engine::translate::{OutputOp, Reader, Translator};

const JOIN: u32 = 1 << 23;

/// Reads a one-word run as its outline upper-cased (keymux's test plugin), but nothing for a run of `mute` strokes;
/// keeps what it was asked.
struct Loud {
    plain: bool,
    mute: usize,
    asked: RefCell<Vec<Vec<u32>>>,
}

impl Reader for Loud {
    fn joins(&self, stroke: u32) -> bool {
        stroke & JOIN != 0
    }
    fn read(&self, strokes: &[u32], _: &str, _: Option<u32>) -> Option<String> {
        self.asked.borrow_mut().push(strokes.to_vec());
        (strokes.len() != self.mute).then(|| plus().render_strokes(strokes).to_uppercase())
    }
    fn plain(&self) -> bool {
        self.plain
    }
}

fn plus() -> Layout {
    Layout { extra: vec!['+'] }
}

fn stroke(text: &str) -> u32 {
    if text == "*" {
        return UNDO_STROKE;
    }
    plus().parse_stroke(text).unwrap()
}

fn translator(plain: bool, mute: usize) -> Translator<PackedDict<'static>, Loud> {
    let entries = vec![
        (vec![stroke("KAT")], "cat".to_string()),
        (vec![stroke("TKOG")], "dog".to_string()),
        (vec![stroke("-G")], "{^ing}".to_string()),
    ];
    let mut b = Builder::new();
    b.add_table(entries);
    let image: &'static [u8] = Box::leak(b.finish(0).into_boxed_slice());
    let mut t = Translator::with_reader(
        PackedDict::open(image, true).unwrap(),
        Loud {
            plain,
            mute,
            asked: RefCell::new(Vec::new()),
        },
        Options {
            start_attached: true,
            ..Options::default()
        },
    );
    t.set_layout(plus());
    t
}

/// What the strokes type, stroke by stroke, and what the reader was asked.
fn typed(plain: bool, mute: usize, strokes: &[&str]) -> (Vec<Vec<OutputOp>>, Vec<Vec<u32>>) {
    let mut t = translator(plain, mute);
    let ops = strokes.iter().map(|s| t.stroke(stroke(s))).collect();
    let asked = t.reader().asked.borrow().clone();
    (ops, asked)
}

#[test]
fn a_joined_stroke_alone_is_not_asked_about_when_its_run_is_read() {
    let run = ["KAT", "+HROG", "+-G"];
    let (eager, eager_asked) = typed(false, 0, &run);
    let (lazy, lazy_asked) = typed(true, 0, &run);
    assert_eq!(lazy, eager);
    let (kat, log, g) = (stroke("KAT"), stroke("+HROG"), stroke("+-G"));
    // keymux's order: each joined stroke alone, then the run
    assert_eq!(
        eager_asked,
        [vec![log], vec![kat, log], vec![g], vec![kat, log, g]]
    );
    assert_eq!(lazy_asked, [vec![kat, log], vec![kat, log, g]]);
}

#[test]
fn a_joined_stroke_alone_is_asked_about_when_nothing_longer_matched() {
    // The reader has nothing for a run of two strokes: the joined stroke alone is its answer, asked for after
    for strokes in [
        &["KAT", "+HROG"][..],
        &["KAT", "+HROG", "+-G"],
        &["TKOG", "KAT", "+HROG", "*", "+-G"],
        &["+HROG"],
        &["KAT", "*", "+HROG", "TKOG"],
    ] {
        let (eager, eager_asked) = typed(false, 2, strokes);
        let (lazy, lazy_asked) = typed(true, 2, strokes);
        assert_eq!(lazy, eager, "{strokes:?}");
        assert!(lazy_asked.len() <= eager_asked.len(), "{strokes:?}");
        // Every run asked either way; only single joined strokes are left out
        for run in &eager_asked {
            assert!(
                lazy_asked.contains(run) || (run.len() == 1 && run[0] & JOIN != 0),
                "{strokes:?}: {run:?} not asked"
            );
        }
    }
    let (_, asked) = typed(true, 2, &["KAT", "+HROG"]);
    let (kat, log) = (stroke("KAT"), stroke("+HROG"));
    assert_eq!(asked, [vec![kat, log], vec![log]]);
}
