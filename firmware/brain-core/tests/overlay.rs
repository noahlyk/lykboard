//! The dictionary overlay (`steno_brain_core::overlay`, `docs/board-sync.md`): records on a NOR flash in RAM,
//! replay, compaction, power cuts and torn writes, CRCs, lookup precedence through the translator (multi-stroke,
//! longest match, deletes) and the tag-team requests.

#![allow(
    clippy::cast_possible_truncation,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines
)]

use std::cell::Cell;
use steno_brain_core::overlay::{BANK, HEADER, Hit, Layered, Overlay, REGION_LEN, Region, SECTOR};
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::layout::Layout;
use steno_engine::translate::{Dictionary, Translator};
use steno_protocol::dict::{
    self as wire, Item, ListEntry, Outline, Request, Status, WriteReply, code, filter, op, origin,
    place, write_flags,
};
use steno_protocol::tagteam::status;

/// The overlay region on NOR rules (programming only clears bits), with a power cut after N more programmed bytes.
struct Nor {
    bytes: Vec<u8>,
    cut_after: Cell<Option<usize>>,
    /// Set by a cut: every later write and erase fails (the power is off)
    dead: Cell<bool>,
    erases: u32,
    programmed: usize,
}

impl Nor {
    fn new() -> Self {
        Self {
            bytes: vec![0xFF; REGION_LEN as usize],
            cut_after: Cell::new(None),
            dead: Cell::new(false),
            erases: 0,
            programmed: 0,
        }
    }

    /// Power back on: the flash keeps what it has.
    fn power_on(&self) {
        self.cut_after.set(None);
        self.dead.set(false);
    }
}

impl Region for Nor {
    fn len(&self) -> u32 {
        self.bytes.len() as u32
    }
    fn read(&self, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        out.copy_from_slice(&self.bytes[offset as usize..offset as usize + out.len()]);
        Ok(())
    }
    fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), ()> {
        assert_eq!(offset % 4, 0);
        assert_eq!(data.len() % 4, 0);
        if self.dead.get() {
            return Err(());
        }
        for (i, &b) in data.iter().enumerate() {
            if let Some(n) = self.cut_after.get() {
                if n == 0 {
                    self.dead.set(true);
                    return Err(());
                }
                self.cut_after.set(Some(n - 1));
            }
            self.bytes[offset as usize + i] &= b;
            self.programmed += 1;
        }
        Ok(())
    }
    fn erase(&mut self, offset: u32) -> Result<(), ()> {
        assert_eq!(offset % SECTOR, 0);
        if self.dead.get() {
            return Err(());
        }
        self.bytes[offset as usize..(offset + SECTOR) as usize].fill(0xFF);
        self.erases += 1;
        Ok(())
    }
}

fn s(outline: &str) -> Vec<u32> {
    Layout::lyk().parse_strokes(outline).unwrap()
}

fn item<'a>(o: u8, outline: &[u32], text: &'a str) -> Item<'a> {
    Item {
        op: o,
        origin: origin::HOST,
        outline: Outline::new(outline).unwrap(),
        text: text.as_bytes(),
    }
}

fn put(ov: &mut Overlay, f: &mut Nor, outline: &str, text: &str) -> u32 {
    ov.apply(f, [item(op::PUT, &s(outline), text)], 1000, 0)
        .unwrap()
        .0
}

fn text(ov: &Overlay, outline: &str) -> Option<String> {
    match ov.get(&s(outline)) {
        Some(Hit::Put(t)) => Some(t.to_string()),
        Some(Hit::Deleted) => Some("<deleted>".into()),
        None => None,
    }
}

#[test]
fn a_fresh_region_is_set_up_and_changes_survive_a_restart() {
    let mut f = Nor::new();
    let mut ov = Overlay::open(&mut f);
    assert!(ov.present());
    assert_eq!((ov.seq(), ov.len(), ov.generation()), (0, 0, 1));
    assert_eq!(put(&mut ov, &mut f, "KAT", "kit"), 1);
    assert_eq!(put(&mut ov, &mut f, "KAT/HROG", "catalogue"), 2);
    let (seq, n) = ov
        .apply(
            &mut f,
            [
                item(op::DELETE, &s("TKOG"), ""),
                item(op::PUT, &s("KAT"), "cat!"),
                // Nothing there: changes nothing, takes no seq
                item(op::REVERT, &s("PWAUL"), ""),
            ],
            1000,
            0,
        )
        .unwrap();
    assert_eq!((seq, n), (4, 2));
    let again = Overlay::open(&mut f);
    assert_eq!(again.seq(), 4);
    assert_eq!(text(&again, "KAT").as_deref(), Some("cat!"));
    assert_eq!(text(&again, "KAT/HROG").as_deref(), Some("catalogue"));
    assert_eq!(text(&again, "TKOG").as_deref(), Some("<deleted>"));
    assert_eq!(again.longest(), 2);
    assert!(!again.repaired());
    // Revert: gone from the overlay, the seq still rises
    let mut ov = again;
    let (seq, _) = ov
        .apply(&mut f, [item(op::REVERT, &s("TKOG"), "")], 0, 0)
        .unwrap();
    assert_eq!(seq, 5);
    assert_eq!(text(&Overlay::open(&mut f), "TKOG"), None);
    // A region too small, or none: absent, writes refused
    let mut none = steno_brain_core::overlay::NoRegion;
    let mut ov = Overlay::open(&mut none);
    assert!(!ov.present());
    assert_eq!(
        ov.apply(&mut none, [item(op::PUT, &s("KAT"), "x")], 0, 0),
        Err(code::NO_REGION)
    );
}

#[test]
fn a_full_bank_is_compacted_into_the_other_and_a_real_overflow_is_refused() {
    let mut f = Nor::new();
    let mut ov = Overlay::open(&mut f);
    let long = "x".repeat(200);
    // The same few outlines rewritten many times: the log fills, the live set stays small
    for i in 0..400u32 {
        let o = ["KAT", "TKOG", "PWAUL", "HRAOEUBG"][i as usize % 4];
        put(&mut ov, &mut f, o, &format!("{long}{i}"));
    }
    assert!(ov.generation() > 1, "compacted");
    assert_eq!(ov.seq(), 400);
    assert_eq!(ov.len(), 4);
    let back = Overlay::open(&mut f);
    assert_eq!(back.seq(), 400);
    assert_eq!(back.generation(), ov.generation());
    assert_eq!(text(&back, "HRAOEUBG"), Some(format!("{long}399")));
    // Distinct outlines until even a compacted bank cannot hold them
    let mut ov = back;
    let mut n = 0u32;
    let full = loop {
        let o = vec![1 + n, 2];
        match ov.apply(&mut f, [item(op::PUT, &o, &long)], 0, 0) {
            Ok(_) => n += 1,
            Err(c) => break c,
        }
        assert!(n < 1000);
    };
    assert_eq!(full, code::FULL);
    // Nothing of the refused batch, everything before it
    let before = ov.len();
    let back = Overlay::open(&mut f);
    assert_eq!(back.len(), before);
    assert!(n > 100, "{n} entries of 200 bytes fit");
    const { assert!(BANK - HEADER >= 28_000) };
}

#[test]
fn a_power_cut_in_a_batch_drops_the_whole_batch_and_the_tail_is_repaired() {
    // The batch is two records of 28 bytes
    for cut in [0, 3, 17, 28, 40, 55] {
        let mut f = Nor::new();
        let mut ov = Overlay::open(&mut f);
        put(&mut ov, &mut f, "KAT", "cat");
        f.cut_after.set(Some(cut));
        let r = ov.apply(
            &mut f,
            [
                item(op::PUT, &s("TKOG"), "dog"),
                item(op::PUT, &s("PWAUL"), "ball"),
            ],
            0,
            0,
        );
        assert!(r.is_err(), "cut {cut}");
        f.power_on();
        let mut back = Overlay::open(&mut f);
        assert_eq!(back.seq(), 1, "cut {cut}");
        assert_eq!(text(&back, "KAT").as_deref(), Some("cat"));
        assert_eq!(text(&back, "TKOG"), None, "cut {cut}");
        assert_eq!(text(&back, "PWAUL"), None, "cut {cut}");
        // Something was programmed after the last good record: compacted away at boot
        assert_eq!(back.repaired(), cut > 0, "cut {cut}");
        // Writes go on after it, and survive another restart
        put(&mut back, &mut f, "TKOG", "dog");
        let again = Overlay::open(&mut f);
        assert_eq!(text(&again, "TKOG").as_deref(), Some("dog"));
        assert_eq!(text(&again, "KAT").as_deref(), Some("cat"));
        assert!(!again.repaired());
    }
}

#[test]
fn a_power_cut_in_a_compaction_keeps_the_old_bank() {
    let mut f = Nor::new();
    let mut ov = Overlay::open(&mut f);
    let long = "y".repeat(300);
    let mut i = 0;
    // Up to just before the bank is full
    while ov.free() > 400 {
        put(
            &mut ov,
            &mut f,
            ["KAT", "TKOG"][i % 2],
            &format!("{long}{i}"),
        );
        i += 1;
    }
    let generation = ov.generation();
    let seq = ov.seq();
    // The next put compacts: cut it while it writes the other bank (records written, header not yet)
    f.cut_after.set(Some(100));
    assert!(
        ov.apply(&mut f, [item(op::PUT, &s("PWAUL"), &long)], 0, 0)
            .is_err()
    );
    f.power_on();
    let back = Overlay::open(&mut f);
    assert_eq!((back.generation(), back.seq()), (generation, seq));
    assert_eq!(text(&back, "PWAUL"), None);
    assert_eq!(
        text(&back, "KAT"),
        Some(format!("{long}{}", i - 2 + (i % 2)))
    );
}

#[test]
fn a_corrupted_record_ends_the_log_there() {
    let mut f = Nor::new();
    let mut ov = Overlay::open(&mut f);
    put(&mut ov, &mut f, "KAT", "cat");
    put(&mut ov, &mut f, "TKOG", "dog");
    // Flip a bit inside the second record's text (bank 0, after the header and the first record: 16 + 4 + 3
    // bytes padded to 24, and its CRC)
    let at = (HEADER + 28) as usize + 20;
    f.bytes[at] ^= 0x04;
    let back = Overlay::open(&mut f);
    assert_eq!(text(&back, "KAT").as_deref(), Some("cat"));
    assert_eq!(text(&back, "TKOG"), None);
    assert!(back.repaired());
    assert_eq!(back.seq(), 1);
    // A bad bank header: the other bank (the compacted one) is live
    let mut f2 = Nor::new();
    let mut ov = Overlay::open(&mut f2);
    put(&mut ov, &mut f2, "KAT", "cat");
    f2.bytes[5] ^= 1;
    let fresh = Overlay::open(&mut f2);
    assert_eq!(fresh.len(), 0, "no valid bank: starts empty");
}

fn main_dict() -> PackedDict<'static> {
    let json =
        r#"{"KAT": "cat", "TKOG": "dog", "KAT/HROG": "catalog", "-G": "{^ing}", "PWAUL": "ball"}"#;
    let (entries, bad) = steno_engine::dict::json::read(json, &Layout::lyk()).unwrap();
    assert_eq!(bad, 0);
    let mut b = Builder::new();
    b.add_table(entries);
    PackedDict::open(Box::leak(b.finish(7).into_boxed_slice()), true).unwrap()
}

fn typed(t: &mut Translator<Layered<'static>>, strokes: &[&str]) -> String {
    for st in strokes {
        for stroke in s(st) {
            let _ = t.stroke(stroke);
        }
    }
    t.text().to_string()
}

#[test]
fn the_overlay_comes_first_in_every_lookup_the_translator_makes() {
    let mut f = Nor::new();
    let mut ov = Overlay::open(&mut f);
    ov.apply(
        &mut f,
        [
            item(op::PUT, &s("KAT"), "kitten"),
            item(op::DELETE, &s("TKOG"), ""),
            // Longer than any main outline: the translator's longest match must try three strokes
            item(op::PUT, &s("KAT/HROG/-G"), "cataloguing"),
            item(op::PUT, &s("PWAUL/PWAUL"), "ballball"),
        ],
        0,
        0,
    )
    .unwrap();
    let layered = Layered::new(main_dict(), ov);
    assert_eq!(layered.longest_key(), 3);
    assert_eq!(layered.lookup(&s("KAT")).as_deref(), Some("kitten"));
    assert_eq!(layered.lookup(&s("TKOG")).as_deref(), None);
    assert_eq!(layered.lookup(&s("KAT/HROG")).as_deref(), Some("catalog"));
    let mut t = Translator::new(layered);
    assert_eq!(typed(&mut t, &["KAT"]), "kitten");
    let mut t2 = Translator::new(Layered::new(main_dict(), Overlay::none()));
    assert_eq!(typed(&mut t2, &["KAT"]), "cat");
    // A deleted outline is untranslated (its keys), the main one shows through a revert
    let mut t = Translator::new(Layered::new(main_dict(), Overlay::open(&mut f)));
    let out = typed(&mut t, &["TKOG"]);
    assert!(!out.contains("dog"), "{out}");
    let mut t = Translator::new(Layered::new(main_dict(), Overlay::open(&mut f)));
    assert_eq!(typed(&mut t, &["KAT", "HROG", "-G"]), "cataloguing");
    let mut t = Translator::new(Layered::new(main_dict(), Overlay::open(&mut f)));
    assert_eq!(typed(&mut t, &["PWAUL", "PWAUL"]), "ballball");
    // A change made while typing applies from the next stroke on
    let layered = Layered::new(main_dict(), Overlay::open(&mut f));
    let mut t = Translator::new(layered);
    assert_eq!(typed(&mut t, &["KAT"]), "kitten");
    t.dictionary()
        .overlay_mut()
        .apply(&mut f, [item(op::PUT, &s("KAT"), "kit")], 0, 0)
        .unwrap();
    assert_eq!(typed(&mut t, &["KAT"]), "kitten kit");
    t.dictionary()
        .overlay_mut()
        .apply(&mut f, [item(op::REVERT, &s("TKOG"), "")], 0, 0)
        .unwrap();
    assert_eq!(typed(&mut t, &["TKOG"]), "kitten kit dog");
}

fn ask(ov: &mut Overlay, f: &mut Nor, main: &PackedDict<'_>, req: Request<'_>) -> [u8; 64] {
    ov.request(f, Some(main), &req.encode().unwrap(), 5000)
}

fn batch(time: u32, items: &[Item<'_>]) -> Vec<u8> {
    let mut b = time.to_le_bytes().to_vec();
    for i in items {
        let mut buf = vec![0u8; i.len()];
        i.encode(&mut buf).unwrap();
        b.extend_from_slice(&buf);
    }
    b
}

#[test]
fn requests_write_in_pieces_get_list_and_clear() {
    let main = main_dict();
    let mut f = Nor::new();
    let mut ov = Overlay::open(&mut f);
    let st = Status::decode(&ask(
        &mut ov,
        &mut f,
        &main,
        Request::Status {
            id: 1,
            time: 1_700_000_000,
        },
    ))
    .unwrap();
    assert_eq!(
        (st.seq, st.puts, st.main_version, st.main_entries),
        (0, 0, 7, 5)
    );
    assert_eq!(st.main_crc, main.crc());
    assert_eq!(
        st.flags & wire::status_flags::REGION,
        wire::status_flags::REGION
    );
    // A batch of three items over several pieces, one of them long
    let long = "é".repeat(100);
    let b = batch(
        1_700_000_100,
        &[
            item(op::PUT, &s("KAT"), "kitten"),
            item(op::PUT, &s("TPHAOU/WORD"), &long),
            Item {
                origin: origin::BOARD,
                ..item(op::DELETE, &s("TKOG"), "")
            },
        ],
    );
    let pieces: Vec<&[u8]> = b.chunks(wire::WRITE_PIECE).collect();
    assert!(pieces.len() >= 4);
    let mut last = [0u8; 64];
    for (i, p) in pieces.iter().enumerate() {
        let mut flags = 0;
        if i == 0 {
            flags |= write_flags::FIRST;
        }
        if i + 1 == pieces.len() {
            flags |= write_flags::LAST;
        }
        last = ask(
            &mut ov,
            &mut f,
            &main,
            Request::Write {
                id: 9,
                flags,
                piece: p,
            },
        );
        assert_eq!(wire::head(&last), (status::OK, code::OK, 9));
        if i + 1 < pieces.len() {
            // Not applied before the last piece
            assert_eq!(ov.seq(), 0);
        }
    }
    let w = WriteReply::decode(&last).unwrap();
    assert_eq!((w.seq, w.applied, w.taken as usize), (3, 3, b.len()));
    // Get: the long text in pieces; a main entry; nothing
    let mut got = Vec::new();
    loop {
        let a = ask(
            &mut ov,
            &mut f,
            &main,
            Request::Get {
                id: 2,
                offset: got.len() as u16,
                outline: Outline::new(&s("TPHAOU/WORD")).unwrap(),
            },
        );
        let g = wire::GetReply::decode(&a).unwrap();
        assert_eq!(g.place, place::OVERLAY_PUT);
        got.extend_from_slice(g.piece);
        if got.len() >= g.total as usize {
            break;
        }
    }
    assert_eq!(String::from_utf8(got).unwrap(), long);
    let get = |ov: &mut Overlay, f: &mut Nor, o: &str| {
        let a = ask(
            ov,
            f,
            &main,
            Request::Get {
                id: 3,
                offset: 0,
                outline: Outline::new(&s(o)).unwrap(),
            },
        );
        let g = wire::GetReply::decode(&a).unwrap();
        (g.place, String::from_utf8(g.piece.to_vec()).unwrap())
    };
    assert_eq!(
        get(&mut ov, &mut f, "KAT/HROG"),
        (place::MAIN, "catalog".into())
    );
    assert_eq!(
        get(&mut ov, &mut f, "TKOG"),
        (place::OVERLAY_DELETE, String::new())
    );
    assert_eq!(
        get(&mut ov, &mut f, "STKPW"),
        (place::NOWHERE, String::new())
    );
    // List: in seq order, from a seq on, by origin
    let list = |ov: &mut Overlay, f: &mut Nor, after: u32, which: u8| {
        let mut seqs = Vec::new();
        let mut at = after;
        loop {
            let a = ask(
                ov,
                f,
                &main,
                Request::List {
                    id: 4,
                    after: at,
                    filter: which,
                },
            );
            match ListEntry::decode(&a).unwrap() {
                Some(e) => {
                    seqs.push((e.seq, e.op, e.origin));
                    at = e.seq;
                }
                None => return seqs,
            }
        }
    };
    assert_eq!(
        list(&mut ov, &mut f, 0, filter::ALL),
        vec![
            (1, op::PUT, origin::HOST),
            (2, op::PUT, origin::HOST),
            (3, op::DELETE, origin::BOARD)
        ]
    );
    assert_eq!(list(&mut ov, &mut f, 1, filter::ALL).len(), 2);
    assert_eq!(
        list(&mut ov, &mut f, 0, filter::BOARD),
        vec![(3, op::DELETE, origin::BOARD)]
    );
    let st = Status::decode(&ask(
        &mut ov,
        &mut f,
        &main,
        Request::Status { id: 1, time: 0 },
    ))
    .unwrap();
    assert_eq!((st.seq, st.puts, st.deletes, st.board_high), (3, 2, 1, 3));
    // Out of order: a piece without a first one; an item that is not one
    let a = ask(
        &mut ov,
        &mut f,
        &main,
        Request::Write {
            id: 5,
            flags: write_flags::LAST,
            piece: b"1234",
        },
    );
    assert_eq!(wire::head(&a), (status::BRAIN, code::BATCH, 5));
    let bad = batch(0, &[item(op::PUT, &[wire::META], "x")]);
    let a = ask(
        &mut ov,
        &mut f,
        &main,
        Request::Write {
            id: 6,
            flags: write_flags::FIRST | write_flags::LAST,
            piece: &bad,
        },
    );
    assert_eq!(wire::head(&a), (status::BRAIN, code::BAD_REQUEST, 6));
    // Clear: only with the right seq
    let a = ask(&mut ov, &mut f, &main, Request::Clear { id: 7, if_seq: 2 });
    assert_eq!(wire::head(&a).1, code::CONFLICT);
    let a = ask(&mut ov, &mut f, &main, Request::Clear { id: 7, if_seq: 3 });
    assert_eq!((wire::head(&a).1, wire::clear_seq(&a)), (code::OK, 4));
    let back = Overlay::open(&mut f);
    assert_eq!((back.len(), back.seq()), (0, 4));
    // Times: the host's, and the brain's estimate after it for board-origin items
    let mut ov = back;
    ov.set_clock(1_700_000_000, 1000);
    ov.apply(
        &mut f,
        [Item {
            origin: origin::BOARD,
            ..item(op::PUT, &s("KAT"), "x")
        }],
        0,
        61_000,
    )
    .unwrap();
    assert_eq!(ov.entry(&s("KAT")).unwrap().time, 1_700_000_060);
}

#[test]
fn a_status_answer_carries_the_solvers_timing() {
    use steno_brain_core::steno::{Brain, Solver};
    use steno_protocol::dict::{SolverStats, solver_flags};
    let mut f = Nor::new();
    let overlay = Overlay::open(&mut f);
    let mut brain = Brain::with_overlay(main_dict(), overlay, Solver::new(None));
    let request = Request::Status { id: 9, time: 0 }.encode().unwrap();
    // Nothing timed yet: the layout byte is there, the numbers 0
    let answer = brain.dict_request(&mut f, &request, 5);
    assert_eq!(SolverStats::read(&answer), Some(SolverStats::default()));
    brain.probe = (195, 75, solver_flags::TRIE_IN_RAM | solver_flags::LEXICON);
    for us in [4_000, 3_500, 4_000, 38_000, 900_000] {
        brain.timing.record(us);
    }
    let answer = brain.dict_request(&mut f, &request, 6);
    assert_eq!(
        SolverStats::read(&answer),
        Some(SolverStats {
            strokes: 5,
            p50_ms: 4,
            p95_ms: 900,
            p99_ms: 900,
            max_ms: 900,
            sliced: 0,
            flash_fetch: 195,
            trie_fetch: 75,
            flags: solver_flags::TRIE_IN_RAM | solver_flags::LEXICON,
        })
    );
    // The overlay's own answer is whole, and other answers are left alone
    assert_eq!(Status::decode(&answer).unwrap().format, wire::FORMAT);
    let list = Request::List {
        id: 1,
        after: 0,
        filter: filter::ALL,
    }
    .encode()
    .unwrap();
    assert_eq!(
        SolverStats::read(&brain.dict_request(&mut f, &list, 7)),
        None
    );
}

/// A bank's seven sectors erased on end when a compaction came held the brain's loop for all seven (195 ms seen on
/// the board): the bank that is not live is erased a sector a call ahead of time ([`Overlay::tidy`]), its old header
/// first, and the compaction then only writes. A power cut anywhere in that loses nothing.
#[test]
fn the_spare_bank_is_erased_a_sector_at_a_time_ahead_of_the_compaction() {
    let mut f = Nor::new();
    let mut ov = Overlay::open(&mut f);
    // A region never used: bank 0 made, bank 1 reads erased, nothing to tidy
    assert!(!ov.untidy());
    assert!(!ov.tidy(&mut f));
    // Fill bank 0 with changes of one entry until a put compacts it into bank 1 (erased already: no erase)
    let long = "x".repeat(200);
    let before = f.erases;
    let mut n = 0u32;
    while !ov.untidy() {
        n += 1;
        put(&mut ov, &mut f, "KAT", &format!("{long}{n}"));
        assert!(n < 1000, "a compaction comes");
    }
    assert_eq!(f.erases, before, "the compaction erased nothing");
    assert_eq!(text(&ov, "KAT"), Some(format!("{long}{n}")));
    // Now bank 0 is the spare, with the old log in it: seven calls erase it, the header's sector first
    let mut calls = 0;
    while ov.tidy(&mut f) {
        calls += 1;
        if calls == 1 {
            assert!(
                f.bytes[..SECTOR as usize].iter().all(|&b| b == 0xFF),
                "the old header goes first: a restart never takes the old bank for the live one"
            );
            // A restart here (the power cut between two sectors): the new bank is the live one, the entry there
            let again = Overlay::open(&mut f);
            assert_eq!(text(&again, "KAT"), Some(format!("{long}{n}")));
            assert!(
                again.untidy(),
                "what is left of the old log is still to erase"
            );
        }
    }
    assert_eq!((calls, f.erases - before), (7, 7));
    assert!(f.bytes[..BANK as usize].iter().all(|&b| b == 0xFF));
    // The next compaction (back into bank 0) erases nothing again, and a restart reads the same
    let before = f.erases;
    while !ov.untidy() {
        n += 1;
        put(&mut ov, &mut f, "KAT", &format!("{long}{n}"));
        assert!(n < 2000, "a compaction comes");
    }
    assert_eq!(f.erases, before);
    let again = Overlay::open(&mut f);
    assert_eq!(text(&again, "KAT"), Some(format!("{long}{n}")));
    // Half tidied when the next compaction comes: it erases the rest itself
    assert!(ov.tidy(&mut f) && ov.tidy(&mut f));
    let before = f.erases;
    loop {
        n += 1;
        let erased = f.erases;
        put(&mut ov, &mut f, "KAT", &format!("{long}{n}"));
        if f.erases != erased {
            break;
        }
        assert!(n < 3000, "a compaction comes");
    }
    assert_eq!(f.erases - before, 5, "the five sectors not erased yet");
    assert_eq!(
        text(&Overlay::open(&mut f), "KAT"),
        Some(format!("{long}{n}"))
    );
}
