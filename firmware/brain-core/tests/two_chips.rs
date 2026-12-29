//! Both chips on the host: keys pressed on the F723 side (`steno-hands`), strokes over the link to the brain
//! (`steno-brain-core`), keymux's translator there, the text back over the link, typed as US QWERTY keyboard
//! reports. What the reports type must be what the translator alone puts on screen, with frames lost or corrupted
//! both ways (every stroke and every piece of text exactly once).

#![allow(clippy::cast_possible_truncation, clippy::format_push_string)]

use steno_brain_core::link::{BrainLink, In, Out};
use steno_brain_core::steno::{Brain, Solver};
use steno_common::hid::{NkroReport, key as k};
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::formatter::Options;
use steno_engine::layout::Layout;
use steno_engine::translate::{NoReader, Translator};
use steno_hands::capture::{Capture, StenoMap};
use steno_hands::link::{Event, HandsLink};
use steno_hands::typing::{Typer, ascii_key};
use steno_protocol::link::{CommandKind, FRAME_LEN};

const DICT: &str = r#"{"KAT": "cat", "TKOG": "dog", "KAT/HROG": "catalog", "-G": "{^ing}", "*": "=undo",
    "TP-PL": "{.}", "KW-BG": "{,}", "HRAOEUBG": "like", "TPHRAEUT": "flight", "TK-LS": "{^^}",
    "PWAUL": "ball", "SKWR": "{#Control_L(a)}", "TEFT": "test\nline", "-T": "the", "A*": "{^}{#BackSpace}"}"#;

fn image() -> &'static [u8] {
    let (entries, bad) = steno_engine::dict::json::read(DICT, &Layout::lyk()).unwrap();
    assert_eq!(bad, 0);
    let mut b = Builder::new();
    b.add_table(entries);
    Box::leak(b.finish(1).into_boxed_slice())
}

/// One board key per stroke bit, from the map: what a hand presses for a stroke.
fn keys_for(stroke: u32, map: &StenoMap) -> Vec<usize> {
    let mut keys = Vec::new();
    for bit in 0..32 {
        if stroke & (1 << bit) != 0 {
            let key = (0..steno_common::keytable::NUM_KEYS)
                .find(|&k| map.bits(k) == 1 << bit)
                .expect("a key for the bit");
            keys.push(key);
        }
    }
    keys
}

/// Text typed by a stream of reports on a US QWERTY host (Backspace erases; a Ctrl chord is shown as `<C-x>`).
struct Screen {
    text: String,
    last: NkroReport,
}

impl Screen {
    fn feed(&mut self, r: &NkroReport) {
        let shift = r.contains(k::LSHIFT);
        for u in r
            .usages()
            .filter(|&u| !k::is_modifier(u) && !self.last.contains(u))
        {
            if u == k::BACKSPACE {
                if r.contains(k::LCTRL) {
                    self.text.push_str("<C-bs>");
                } else {
                    self.text.pop();
                }
            } else if r.contains(k::LCTRL) {
                self.text.push_str(&format!("<C-{u:02x}>"));
            } else {
                let c = (0u8..128).find(|&c| {
                    ascii_key(c).is_some_and(|x| x & 0x7F == u && (x & 0x80 != 0) == shift)
                });
                self.text.push(c.map_or('?', char::from));
            }
        }
        self.last = *r;
    }
}

#[allow(clippy::too_many_lines)]
/// Run `strokes` through both chips; about one frame in `drop_every` each way is corrupted, at random (0: none).
/// (Random, not periodic: a period that divides the resend interval would hit every resend of one frame.)
fn run(strokes: &[&str], drop_every: usize) -> (String, u32) {
    let layout = Layout::lyk();
    let map = StenoMap::PLOVER;
    let dict = PackedDict::open(image(), true).unwrap();
    let mut brain = Brain::new(dict, Solver::new(None));
    let mut blink = BrainLink::new();
    let mut hands = HandsLink::new(b"test", 0);
    let mut capture = Capture::new(map);
    let mut typer = Typer::new();
    let mut screen = Screen {
        text: String::new(),
        last: NkroReport::default(),
    };
    let mut brain_tx = [0u8; FRAME_LEN];
    let mut hands_tx = [0u8; FRAME_LEN];
    let mut todo: std::collections::VecDeque<u32> = strokes
        .iter()
        .map(|s| layout.parse_stroke(s).unwrap())
        .collect();
    let mut now = 0u32;
    let mut rng = 0x9E37_79B9_7F4A_7C15u64 ^ drop_every as u64;
    let mut coin = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        drop_every > 0 && rng.is_multiple_of(drop_every as u64)
    };
    for _ in 0..200_000 {
        now += 1;
        // The hand: the next stroke's keys down, then up, once the link is up and the last stroke is in
        if hands.alive(now)
            && hands.pending() == 0
            && let Some(s) = todo.pop_front()
        {
            {
                let keys = keys_for(s, &map);
                for &key in &keys {
                    assert!(capture.press(key));
                }
                let mut stroke = None;
                for &key in &keys {
                    stroke = capture.release(key).1.or(stroke);
                }
                assert!(hands.stroke(stroke.unwrap(), 0, now));
            }
        }
        // A transfer: the brain's frame was made before it, both clock at once
        blink.next_frame(now, &mut brain_tx);
        hands.next_frame(now, &mut hands_tx);
        if coin() {
            brain_tx[100] ^= 0x55;
        }
        if coin() {
            hands_tx[50] ^= 0x55;
        }
        match blink.on_frame(now, &hands_tx) {
            In::Hello { .. } => {
                brain.reset();
                blink.send(Out::HelloReply {
                    caps: steno_brain_core::caps(true, false),
                    slot: 0,
                    blob_id: 0,
                    dict_version: 1,
                    fw: "brain-test".into(),
                });
            }
            In::Stroke {
                seq, bits, repeat, ..
            } => brain.stroke(&mut blink, seq, bits, repeat, now),
            _ => {}
        }
        match hands.on_frame(now, &brain_tx) {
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
                assert!(typer.combo(text).unwrap(), "{text}");
            }
            _ => {}
        }
        while let Some((r, _)) = typer.next_report() {
            screen.feed(&r);
        }
        if todo.is_empty() && hands.pending() == 0 && !blink.wants_irq() && typer.idle() {
            break;
        }
    }
    assert!(
        todo.is_empty(),
        "every stroke sent: {} left, alive {}, hands pending {}, brain pending {}, typed {:?}",
        todo.len(),
        hands.alive(now),
        hands.pending(),
        blink.pending(),
        screen.text
    );
    (screen.text, hands.errors)
}

/// The translator alone, as keymux would type: the expected screen (combinations shown as `Screen` shows them).
fn expected(strokes: &[&str]) -> String {
    let layout = Layout::lyk();
    let dict = PackedDict::open(image(), true).unwrap();
    let mut t = Translator::with_reader(
        dict,
        NoReader,
        Options {
            start_attached: true,
            ..Options::default()
        },
    );
    t.set_layout(layout.clone());
    let mut text = String::new();
    for s in strokes {
        for op in t.stroke(layout.parse_stroke(s).unwrap()) {
            match op {
                steno_engine::translate::OutputOp::Backspaces(n) => {
                    for _ in 0..n {
                        text.pop();
                    }
                }
                steno_engine::translate::OutputOp::Text(s) => text.push_str(&s),
                steno_engine::translate::OutputOp::Combo(c) if c == "Control_L(a)" => {
                    text.push_str("<C-04>");
                }
                steno_engine::translate::OutputOp::Combo(c) if c == "BackSpace" => {
                    text.pop();
                }
                steno_engine::translate::OutputOp::Combo(c) if c == "Control_L(BackSpace)" => {
                    text.push_str("<C-bs>");
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }
    text
}

const SENTENCE: &[&str] = &[
    "KAT", "HROG", "TKOG", "-G", "TP-PL", "HRAOEUBG", "-T", "TPHRAEUT", "KW-BG", "KAT", "*",
    "PWAUL", "SKWR", "TEFT", "STKPW", "A*", "TKOG",
];

#[test]
fn both_chips_type_what_the_translator_types() {
    let want = expected(SENTENCE);
    assert_eq!(
        want,
        "catalog dogging. Like the flight, ball<C-04> test\nline STKPWdog"
    );
    let (got, errors) = run(SENTENCE, 0);
    assert_eq!(got, want);
    assert_eq!(errors, 0);
}

#[test]
fn lost_and_corrupted_frames_change_nothing() {
    let want = expected(SENTENCE);
    for every in [3, 5, 7, 11] {
        let (got, errors) = run(SENTENCE, every);
        assert_eq!(got, want, "every {every}th frame corrupted");
        assert!(errors > 0);
    }
}

#[test]
fn the_partition_tables_match_the_csv_files() {
    use steno_brain_core::partitions::{FLASH_64MB, FLASH_128MB, Partition, TABLE, find};
    let parse = |csv: &str| -> Vec<(String, String, String, u32, u32)> {
        csv.lines()
            .filter(|l| !l.trim_start().starts_with('#') && !l.trim().is_empty())
            .map(|l| {
                let f: Vec<&str> = l.split(',').map(str::trim).collect();
                let hex = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).unwrap();
                (f[0].into(), f[1].into(), f[2].into(), hex(f[3]), hex(f[4]))
            })
            .collect()
    };
    let same = |table: &[Partition], csv: &str| {
        let rows = parse(csv);
        assert_eq!(rows.len(), table.len());
        for (p, r) in table.iter().zip(rows) {
            assert_eq!(
                (p.name, p.kind, p.subtype, p.offset, p.size),
                (r.0.as_str(), r.1.as_str(), r.2.as_str(), r.3, r.4)
            );
        }
        // In order, without overlap, app slots 64 KB aligned
        for w in table.windows(2) {
            assert!(w[0].offset + w[0].size <= w[1].offset);
        }
        assert!(
            table
                .iter()
                .filter(|p| p.kind == "app")
                .all(|p| p.offset % 0x1_0000 == 0)
        );
    };
    same(FLASH_64MB, include_str!("../../brain/partitions-64mb.csv"));
    same(
        FLASH_128MB,
        include_str!("../../brain/partitions-128mb.csv"),
    );
    assert_eq!(TABLE, FLASH_128MB);
    let end = |t: &[Partition]| t.last().map(|p| p.offset + p.size).unwrap();
    // (table, chip size, smallest dict, smallest lexicon), in MB
    for (table, flash, dict, lexicon) in [(FLASH_64MB, 64, 9, 38), (FLASH_128MB, 128, 32, 64)] {
        assert_eq!(end(table), flash << 20);
        // Boot and app slots below 16 MB (ROM loader, 3-byte commands); dict starts there
        for p in table.iter().filter(|p| p.kind != "0x40") {
            assert!(p.offset + p.size <= 16 << 20, "{}", p.name);
        }
        let d = find(table, "dict").unwrap();
        assert!(d.size >= dict << 20 && d.offset + (9 << 20) <= 16 << 20);
        assert!(find(table, "lexicon").unwrap().size >= lexicon << 20);
    }
}

#[test]
fn partitions_are_cut_to_the_chip_and_to_what_can_be_written() {
    use steno_brain_core::partitions::{FLASH_128MB, find, fitted, writable_len};
    let dict = find(FLASH_128MB, "dict").unwrap();
    let lexicon = find(FLASH_128MB, "lexicon").unwrap();
    // The 128 MB table on a 64 MB chip: dict whole, the lexicon cut
    assert_eq!(fitted(dict.offset, dict.size, 64 << 20), dict.size);
    assert_eq!(fitted(lexicon.offset, lexicon.size, 64 << 20), 16 << 20);
    assert_eq!(fitted(lexicon.offset, lexicon.size, 32 << 20), 0);
    // Without 4-byte writes an update must end at 16 MB
    assert_eq!(writable_len(dict.offset, dict.size, false), 0xAE_0000);
    assert_eq!(writable_len(dict.offset, dict.size, true), dict.size);
    assert_eq!(writable_len(lexicon.offset, lexicon.size, false), 0);
}

#[test]
fn an_update_is_written_checked_and_only_then_made_live() {
    use steno_brain_core::update::{Flash, Updater};
    use steno_protocol::link::{Part, ack};
    struct Mem {
        data: Vec<u8>,
        live: Option<u32>,
        erased: Vec<u32>,
    }
    impl Flash for Mem {
        const SECTOR: u32 = 4096;
        fn capacity(&self, _: Part) -> u32 {
            self.data.len() as u32
        }
        fn erase(&mut self, _: Part, offset: u32) -> Result<(), ()> {
            self.erased.push(offset);
            self.data[offset as usize..offset as usize + 4096].fill(0xFF);
            Ok(())
        }
        fn write(&mut self, _: Part, offset: u32, data: &[u8]) -> Result<(), ()> {
            self.data[offset as usize..offset as usize + data.len()].copy_from_slice(data);
            Ok(())
        }
        fn read(&self, _: Part, offset: u32, out: &mut [u8]) -> Result<(), ()> {
            out.copy_from_slice(&self.data[offset as usize..offset as usize + out.len()]);
            Ok(())
        }
        fn activate(&mut self, _: Part, version: u32) -> Result<(), ()> {
            self.live = Some(version);
            Ok(())
        }
    }
    let image: Vec<u8> = (0..10_000u32).map(|i| (i * 7) as u8).collect();
    let crc = steno_protocol::crc::crc32(&image);
    let mut flash = Mem {
        data: vec![0; 16384],
        live: None,
        erased: Vec::new(),
    };
    let mut u = Updater::new();
    assert_eq!(u.begin(&flash, Part::Dict, 20_000, crc, 3), ack::TOO_BIG);
    assert_eq!(
        u.begin(&flash, Part::Dict, image.len() as u32, crc, 3),
        ack::OK
    );
    let mut at = 0;
    for piece in image.chunks(241) {
        assert_eq!(u.chunk(&mut flash, Part::Dict, at, piece), ack::OK);
        at += piece.len() as u32;
    }
    assert_eq!(flash.erased, [0, 4096, 8192]);
    assert_eq!(u.commit(&mut flash, Part::Dict), ack::OK);
    assert_eq!(flash.live, Some(3));
    assert!(!u.busy(), "a committed job is over");
    // A failed step ends the job (the F723 gives up on it): the brain is not left updating
    assert_eq!(
        u.begin(&flash, Part::Dict, image.len() as u32, crc, 3),
        ack::OK
    );
    assert!(u.busy());
    assert_eq!(u.chunk(&mut flash, Part::Dict, 5, &[1]), ack::OUT_OF_ORDER);
    assert!(!u.busy());
    assert_eq!(u.commit(&mut flash, Part::Dict), ack::OUT_OF_ORDER);
    // A bad CRC is never made live
    let mut flash = Mem {
        data: vec![0; 16384],
        live: None,
        erased: Vec::new(),
    };
    assert_eq!(
        u.begin(&flash, Part::Image, image.len() as u32, crc ^ 1, 4),
        ack::OK
    );
    assert_eq!(u.chunk(&mut flash, Part::Image, 0, &image), ack::OK);
    assert_eq!(u.commit(&mut flash, Part::Image), ack::BAD_CRC);
    assert_eq!(flash.live, None);
    // Commit before every piece is in
    assert_eq!(
        u.begin(&flash, Part::Image, image.len() as u32, crc, 4),
        ack::OK
    );
    assert_eq!(u.chunk(&mut flash, Part::Image, 0, &image[..100]), ack::OK);
    assert_eq!(u.commit(&mut flash, Part::Image), ack::OUT_OF_ORDER);
}
