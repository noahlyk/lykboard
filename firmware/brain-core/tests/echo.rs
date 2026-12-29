//! A stroke's answer is one echo for keymux: the F723 passes each answer frame to keymux (tag-team `STROKE_ECHO`)
//! until one without `flags::MORE`, and keymux strikes the stroke once on its own translator for its tape and preview.
//! So every frame of an answer but the last says more follows, and an answer that types nothing still sends one frame.

use steno_brain_core::link::BrainLink;
use steno_brain_core::steno::{Brain, Solver};
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::layout::Layout;
use steno_protocol::link::{self as wire, FRAME_LEN, Header, Message, flags};

const DICT: &str = r#"{"KAT": "cat", "KP-PL": "{-|}", "A*": "a{#BackSpace}b", "SKWR": "{#Control_L(a)}",
    "PHO*ED": "{:outline:next}", "HROPBG": "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty twenty-one twenty-two twenty-three twenty-four twenty-five twenty-six twenty-seven twenty-eight twenty-nine thirty"}"#;

fn brain() -> Brain<'static> {
    let (entries, bad) = steno_engine::dict::json::read(DICT, &Layout::lyk()).unwrap();
    assert_eq!(bad, 0);
    let mut b = Builder::new();
    b.add_table(entries);
    let image: &'static [u8] = Box::leak(b.finish(1).into_boxed_slice());
    Brain::new(PackedDict::open(image, true).unwrap(), Solver::new(None))
}

/// The frames one stroke's answer went out in: (kind, more), every frame acknowledged as the F723 does.
fn frames(
    brain: &mut Brain<'static>,
    link: &mut BrainLink,
    seq: u16,
    stroke: &str,
) -> Vec<(&'static str, bool)> {
    let bits = Layout::lyk().parse_stroke(stroke).unwrap();
    brain.stroke(link, seq, bits, 0, 0);
    let mut out = Vec::new();
    while link.pending() > 0 {
        let mut frame = [0u8; FRAME_LEN];
        link.next_frame(0, &mut frame);
        let (header, message) = wire::decode(&frame).unwrap();
        let kind = match message {
            Message::Output { text: [], .. } => "empty",
            Message::Output { .. } => "output",
            Message::Command { .. } => "command",
            _ => "other",
        };
        out.push((kind, header.flags & flags::MORE != 0));
        let mut ack = [0u8; FRAME_LEN];
        Message::Heartbeat { uptime_ms: 0 }
            .encode(
                Header {
                    seq: 0,
                    ack: header.seq,
                    flags: 0,
                },
                &mut ack,
            )
            .unwrap();
        let _ = link.on_frame(0, &ack);
    }
    out
}

#[test]
fn every_answer_ends_once() {
    let mut b = brain();
    let mut link = BrainLink::new();
    // Text: one frame
    assert_eq!(frames(&mut b, &mut link, 1, "KAT"), [("output", false)]);
    // Nothing typed (the next word's capital): still one frame, empty
    assert_eq!(frames(&mut b, &mut link, 2, "KP-PL"), [("empty", false)]);
    // Text, a key, text: three frames, the first two with more to come
    assert_eq!(
        frames(&mut b, &mut link, 3, "A*"),
        [("output", true), ("command", true), ("output", false)]
    );
    // A key combination alone: its frame ends it
    assert_eq!(frames(&mut b, &mut link, 4, "SKWR"), [("command", false)]);
    // Text longer than a frame: pieces, all but the last with more
    let long = frames(&mut b, &mut link, 5, "HROPBG");
    assert!(long.len() >= 2);
    assert!(
        long[..long.len() - 1]
            .iter()
            .all(|&(k, more)| k == "output" && more)
    );
    assert_eq!(long.last(), Some(&("output", false)));
}
