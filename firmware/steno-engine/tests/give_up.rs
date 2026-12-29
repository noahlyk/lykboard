//! A reader may give a stroke up ([`Reader::gave_up`]: on the board a reading that ran out of its time, to be read
//! again with more): the translator then leaves everything as it was before the stroke, so the caller keeps no copy
//! of the history to put back, and the stroke struck again types what it would have typed the first time.

use std::cell::Cell;
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::formatter::Options;
use steno_engine::layout::{Layout, UNDO_STROKE};
use steno_engine::translate::{OutputOp, Reader, Translator};

const JOIN: u32 = 1 << 23;

/// Reads a one-word run as its outline upper-cased, and gives the stroke up at its `give_up_at`-th question.
#[derive(Default)]
struct Shy {
    give_up_at: Cell<Option<usize>>,
    asked: Cell<usize>,
    gave_up: Cell<bool>,
    /// The stroke is only read ahead
    ahead: Cell<bool>,
}

impl Shy {
    fn begin(&self, give_up_at: Option<usize>) {
        self.give_up_at.set(give_up_at);
        self.asked.set(0);
        self.gave_up.set(false);
    }
}

impl Reader for Shy {
    fn joins(&self, stroke: u32) -> bool {
        stroke & JOIN != 0
    }
    fn read(&self, strokes: &[u32], _: &str, _: Option<u32>) -> Option<String> {
        if self.gave_up.get() {
            return None;
        }
        let n = self.asked.get();
        self.asked.set(n + 1);
        if self.give_up_at.get() == Some(n) {
            self.gave_up.set(true);
            return None;
        }
        Some(plus().render_strokes(strokes).to_uppercase())
    }
    fn plain(&self) -> bool {
        true
    }
    fn may_give_up(&self) -> bool {
        self.give_up_at.get().is_some()
    }
    fn gave_up(&self) -> bool {
        self.gave_up.get()
    }
    fn ahead(&self) -> bool {
        self.ahead.get()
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

fn translator() -> Translator<PackedDict<'static>, Shy> {
    let entries = vec![
        (vec![stroke("KAT")], "cat".to_string()),
        (vec![stroke("TKOG")], "dog".to_string()),
        (vec![stroke("-G")], "{^ing}".to_string()),
        (vec![stroke("R-R")], "{*+}".to_string()),
        (vec![stroke("STA*R")], "{*}".to_string()),
    ];
    let mut b = Builder::new();
    b.add_table(entries);
    let image: &'static [u8] = Box::leak(b.finish(0).into_boxed_slice());
    let mut t = Translator::with_reader(
        PackedDict::open(image, true).unwrap(),
        Shy::default(),
        Options {
            start_attached: true,
            ..Options::default()
        },
    );
    t.set_layout(plus());
    t
}

#[test]
fn a_stroke_given_up_changes_nothing_and_struck_again_types_the_same() {
    // Dictionary words, solver words of one and several joined strokes, a suffix folded on, undo, the last stroke
    // again, the star toggled on the last translation
    let strokes = [
        "KAT", "PHOR", "+TPHEUG", "+-S", "TKOG", "SKWRAEU", "*", "KAT", "TPAOG", "+KW", "R-R",
        "STPH", "STA*R", "-G", "*", "*", "PHEU", "+TPHEU",
    ];
    let mut reference = translator();
    let mut shy = translator();
    let (mut gave_up, mut questions, mut ahead_questions) = (0usize, 0usize, 0usize);
    for s in strokes {
        let bits = stroke(s);
        reference.reader().begin(None);
        let want: Vec<OutputOp> = reference.stroke(bits);
        // Read ahead (its keys still coming up): every question asked, nothing typed, nothing changed
        let (text, len) = (shy.text().to_string(), shy.history_len());
        shy.reader().begin(None);
        shy.reader().ahead.set(true);
        let ops = shy.stroke(bits);
        shy.reader().ahead.set(false);
        assert_eq!(ops, Vec::new(), "{s} read ahead");
        assert!(shy.gave_up(), "{s} read ahead");
        assert_eq!(
            (shy.text(), shy.history_len()),
            (text.as_str(), len),
            "{s} read ahead"
        );
        ahead_questions += shy.reader().asked.get();
        // Given up at its first question, its second, ... until it has fewer questions than that
        for at in 0..8 {
            let (text, len) = (shy.text().to_string(), shy.history_len());
            shy.reader().begin(Some(at));
            let ops = shy.stroke(bits);
            if !shy.reader().gave_up() {
                // It had no such question: this was the stroke itself
                assert!(!shy.gave_up(), "{s}");
                assert_eq!(ops, want, "{s} read with {at} questions");
                questions += at;
                break;
            }
            gave_up += 1;
            assert!(shy.gave_up(), "{s} given up at question {at}");
            assert_eq!(ops, Vec::new(), "{s} given up at question {at}");
            assert_eq!(shy.text(), text, "{s} given up at question {at}");
            assert_eq!(shy.history_len(), len, "{s} given up at question {at}");
        }
        assert_eq!(shy.text(), reference.text(), "after {s}");
        assert_eq!(shy.history_len(), reference.history_len(), "after {s}");
    }
    // The strokes did ask, and were given up, often enough to mean something
    assert!(gave_up >= 12, "{gave_up} given up");
    assert!(questions >= 12, "{questions} questions");
    // A stroke read ahead asks what the stroke itself asks (but a macro's or a transparent stroke's, not gone into)
    assert!(
        ahead_questions >= 12 && ahead_questions <= questions,
        "{ahead_questions} questions ahead of {questions}"
    );
}
