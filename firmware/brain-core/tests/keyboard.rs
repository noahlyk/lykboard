//! The keyboard as a whole, on the host: keys down and up on the board (`steno_hands`: scan, capture, link,
//! typist, typer, the commands the F723 runs itself) and the brain behind the link, keymux's behaviours as a typist
//! would meet them. The oracle for the timings and rules is keymux's engine (`steno/engine.rs`,
//! `send_early_tests.rs`, `steno/typing.rs`).

#![allow(
    clippy::cast_possible_truncation,
    clippy::literal_string_with_formatting_args
)]

use steno_brain_core::session::{Identity, Session};
use steno_brain_core::steno::{Brain, Solver};
use steno_brain_core::update::Flash;
use steno_common::hid::{NkroReport, key as k};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::layout::Layout;
use steno_hands::capture::StenoMap;
use steno_hands::link::{Event, HandsLink};
use steno_hands::scankeys::ScanKeys;
use steno_hands::tagteam::TagTeam;
use steno_hands::typing::{Typer, ascii_key};
use steno_hands::typist::Typist;
use steno_hands::unicode::Mode;
use steno_protocol::link::{CommandKind, FRAME_LEN, Part};
use steno_protocol::tagteam::unicode_mode;

const DICT: &str = r#"{"KAT": "cat", "TKOG": "dog", "-G": "{^ing}", "*": "=undo", "-T": "the",
    "+TKOG": "{^dog}", "+KAT": "{^cat}",
    "TPHRUP": "pup{:firstup}", "SPWR-T": "{:firstup:except=-T}sprat",
    "SKWR-R": "{:transparent}{:engine:toggle}", "SKWR-P": "{:transparent}{:board:unicode:mac}",
    "PHRO*PBT": "{:transparent}{:outline:next}", "SP-LS": "{:retro_join}",
    "TKR*": "{:transparent}{:surround:each:`}", "R-R": "{:transparent}{:run:screenshot}",
    "R-RB": "{:transparent}{:shell:rm -rf x}"}"#;

struct NoFlash;
impl Flash for NoFlash {
    const SECTOR: u32 = 4096;
    fn capacity(&self, _: Part) -> u32 {
        0
    }
    fn erase(&mut self, _: Part, _: u32) -> Result<(), ()> {
        Err(())
    }
    fn write(&mut self, _: Part, _: u32, _: &[u8]) -> Result<(), ()> {
        Err(())
    }
    fn read(&self, _: Part, _: u32, _: &mut [u8]) -> Result<(), ()> {
        Err(())
    }
    fn activate(&mut self, _: Part, _: u32) -> Result<(), ()> {
        Err(())
    }
}

const ID: Identity<'static> = Identity {
    caps: steno_brain_core::caps(true, false),
    slot: 0,
    blob_id: 0,
    dict_version: 1,
    fw: "t",
    have_dict: true,
};

struct Board {
    keys: ScanKeys,
    link: HandsLink,
    typer: Typer,
    typist: Typist,
    tagteam: TagTeam,
    session: Session,
    brain: Brain<'static>,
    held: [bool; NUM_KEYS],
    ms: u32,
    /// What a US QWERTY host shows
    screen: String,
    last: NkroReport,
    /// The steno profile is on
    steno: bool,
}

impl Board {
    fn new() -> Self {
        Self::with_dict(DICT)
    }

    fn with_dict(dict: &str) -> Self {
        let (entries, bad) = steno_engine::dict::json::read(dict, &Layout::lyk()).unwrap();
        assert_eq!(bad, 0);
        let mut b = Builder::new();
        b.add_table(entries);
        let image: &'static [u8] = Box::leak(b.finish(1).into_boxed_slice());
        let mut board = Self {
            keys: ScanKeys::new(),
            link: HandsLink::new(b"t", 0),
            typer: Typer::new(),
            typist: Typist::new(),
            tagteam: TagTeam::new(true),
            session: Session::new(),
            brain: Brain::new(PackedDict::open(image, true).unwrap(), Solver::new(None)),
            held: [false; NUM_KEYS],
            ms: 0,
            screen: String::new(),
            last: NkroReport::default(),
            steno: true,
        };
        board.wait(20);
        assert!(board.link.alive(board.ms));
        board
    }

    /// One millisecond: a scan, a link transfer, the typer.
    fn step(&mut self) {
        self.ms += 1;
        self.keys
            .scan(&mut self.link, self.steno, false, self.held, self.ms);
        let mut brain_tx = [0u8; FRAME_LEN];
        let mut hands_tx = [0u8; FRAME_LEN];
        self.session.link.next_frame(self.ms, &mut brain_tx);
        self.link.next_frame(self.ms, &mut hands_tx);
        self.session
            .on_frame(&mut self.brain, &mut NoFlash, &ID, self.ms, &hands_tx);
        let event = self.link.on_frame(self.ms, &brain_tx);
        match event {
            Event::Output {
                backspaces, text, ..
            } => {
                self.typer.backspaces(usize::from(backspaces)).unwrap();
                self.typer.text(text).unwrap();
            }
            Event::Command {
                kind: CommandKind::KeyCombo,
                text,
                ..
            } => {
                self.typer.combo(text).unwrap();
            }
            Event::SendEarly { stroke, send } => {
                self.keys.send_early(&mut self.link, stroke, send, self.ms);
            }
            _ => {}
        }
        self.tagteam.on_event(&mut self.link, &event, self.ms);
        if self.tagteam.take_leave() {
            self.steno = false;
        }
        self.typer.env = self.tagteam.unicode_env(false, None, self.ms);
        while let Some((r, _)) = self.typer.next_report() {
            self.feed(&r);
        }
    }

    fn feed(&mut self, r: &NkroReport) {
        let shift = r.contains(k::LSHIFT);
        for u in r
            .usages()
            .filter(|&u| !k::is_modifier(u) && !self.last.contains(u))
        {
            if u == k::BACKSPACE {
                self.screen.pop();
            } else {
                let c = (0u8..128).find(|&c| {
                    ascii_key(c).is_some_and(|x| x & 0x7F == u && (x & 0x80 != 0) == shift)
                });
                self.screen.push(c.map_or('?', char::from));
            }
        }
        self.last = *r;
    }

    fn wait(&mut self, ms: u32) {
        for _ in 0..ms {
            self.step();
        }
    }

    /// Board keys that make `stroke`, one a bit, in stroke order.
    fn keys_of(stroke: &str) -> Vec<usize> {
        let bits = Layout::lyk().parse_stroke(stroke).unwrap();
        (0..32)
            .filter(|b| bits & (1 << b) != 0)
            .map(|b| {
                (0..NUM_KEYS)
                    .find(|&key| StenoMap::LYK.bits(key) == 1 << b)
                    .expect("a key for the bit")
            })
            .collect()
    }

    fn set(&mut self, keys: &[usize], down: bool) {
        for &key in keys {
            self.held[key] = down;
            self.wait(10);
        }
    }

    /// Strike each stroke: keys down, then up, then time for the answer to be typed.
    fn strike(&mut self, strokes: &str) -> &str {
        for stroke in strokes.split_whitespace() {
            let keys = Self::keys_of(stroke);
            self.set(&keys, true);
            self.set(&keys, false);
            self.wait(40);
        }
        &self.screen
    }

    /// A plain key tapped, as the keymap would report it (the typing profile).
    fn tap_plain(&mut self, usage: u8) {
        for down in [true, false] {
            self.ms += 1;
            let mut report = NkroReport::default();
            if down {
                report.set(usage);
            }
            let link = &mut self.link;
            self.typist.observe(&report, 0, None, self.ms, |c| {
                link.key(c);
            });
            self.feed(&report);
            self.wait(5);
        }
    }
}

#[test]
fn strokes_type_words() {
    let mut b = Board::new();
    assert_eq!(b.strike("KAT TKOG -G"), "cat dogging");
}

#[test]
fn number_strokes_type_digits_and_glue() {
    let mut b = Board::new();
    assert_eq!(b.strike("KAT #STPH #-FP"), "cat 123467");
    assert_eq!(b.strike("*"), "cat 1234");
}

#[test]
fn a_firstup_stroke_goes_when_its_first_key_comes_up() {
    let mut b = Board::new();
    let keys = Board::keys_of("TPHRUP");
    b.set(&keys, true);
    b.set(&keys[..1], false);
    b.wait(30);
    assert_eq!(b.screen, "pup", "sent with keys still down");
    // Tapping the key again with the rest held is the same stroke again
    b.set(&keys[..1], true);
    b.set(&keys[..1], false);
    b.wait(30);
    assert_eq!(b.screen, "pup pup");
    // Letting go of the rest sends nothing
    b.set(&keys[1..], false);
    b.wait(30);
    assert_eq!(b.screen, "pup pup");
}

#[test]
fn an_exempt_key_coming_up_first_sends_nothing() {
    let mut b = Board::new();
    let keys = Board::keys_of("SPWR-T");
    let t = *keys.last().unwrap();
    b.set(&keys, true);
    b.set(&[t], false);
    b.wait(30);
    assert_eq!(b.screen, "");
    b.set(&keys[..1], false);
    b.wait(30);
    assert_eq!(b.screen, "sprat");
}

#[test]
fn an_unmarked_stroke_waits_for_its_last_key() {
    let mut b = Board::new();
    let keys = Board::keys_of("KAT");
    b.set(&keys, true);
    b.set(&keys[..2], false);
    b.wait(30);
    assert_eq!(b.screen, "");
    b.set(&keys[2..], false);
    b.wait(30);
    assert_eq!(b.screen, "cat");
}

#[test]
fn a_held_plus_sends_each_stroke_as_its_other_keys_come_up() {
    let mut b = Board::new();
    b.strike("TKOG");
    let plus: Vec<usize> = (0..NUM_KEYS)
        .filter(|&key| StenoMap::LYK.bits(key) == 1 << 23)
        .take(1)
        .collect();
    b.set(&plus, true);
    for (stroke, want) in [("KAT", "dogcat"), ("TKOG", "dogcatdog")] {
        let keys = Board::keys_of(stroke);
        b.set(&keys, true);
        b.set(&keys, false);
        b.wait(30);
        assert_eq!(b.screen, want);
    }
    b.set(&plus, false);
    b.wait(30);
    assert_eq!(b.screen, "dogcatdog", "letting go of + alone sends nothing");
}

#[test]
fn tap_then_hold_repeats_and_one_undo_takes_the_run_back() {
    let mut b = Board::new();
    b.strike("TKOG KAT");
    let keys = Board::keys_of("KAT");
    b.set(&keys, true);
    b.wait(250);
    assert_eq!(b.screen, "dog cat", "not before the repeat delay");
    b.wait(150);
    let held = b.screen.clone();
    assert!(held.matches("cat").count() >= 3, "{held}");
    b.set(&keys, false);
    let after = b.screen.clone();
    b.wait(200);
    assert_eq!(
        b.screen, after,
        "letting go ends the repeat and sends nothing"
    );
    assert_eq!(b.strike("*"), "dog");
}

#[test]
fn a_second_press_after_the_window_is_not_a_repeat() {
    let mut b = Board::new();
    b.strike("KAT");
    b.wait(300);
    let keys = Board::keys_of("KAT");
    b.set(&keys, true);
    b.wait(500);
    assert_eq!(b.screen, "cat");
    b.set(&keys, false);
    b.wait(40);
    assert_eq!(b.screen, "cat cat");
}

#[test]
fn text_typed_by_hand_is_carried_on_from_and_undone() {
    let mut b = Board::new();
    b.steno = false;
    b.wait(20);
    for usage in [k::A + 7, k::A + 8, k::SPACE] {
        b.tap_plain(usage);
    }
    b.steno = true;
    b.wait(20);
    assert_eq!(b.strike("KAT"), "hi cat");
    assert_eq!(b.strike("*"), "hi ");
    assert_eq!(b.strike("*"), "");
}

#[test]
fn history_and_the_pending_space_survive_a_profile_switch() {
    let mut b = Board::new();
    b.strike("KAT");
    b.steno = false;
    b.wait(50);
    b.steno = true;
    b.wait(50);
    assert_eq!(b.strike("TKOG"), "cat dog");
    assert_eq!(b.strike("* *"), "");
}

#[test]
fn retro_join_takes_the_space_out() {
    let mut b = Board::new();
    assert_eq!(b.strike("KAT TKOG SP-LS"), "catdog");
}

#[test]
fn a_toggle_stroke_leaves_steno_and_the_unicode_stroke_picks_the_mode() {
    let mut b = Board::new();
    b.strike("SKWR-P");
    assert_eq!(b.tagteam.unicode.mode(), Mode::MacOs);
    assert_eq!(b.tagteam.unicode.take_save(), Some(unicode_mode::MAC));
    assert_eq!(b.tagteam.unicode_env(false, None, b.ms).mode, Mode::MacOs);
    b.strike("SKWR-R");
    assert!(!b.steno);
    assert_eq!(b.screen, "");
}

#[test]
fn outline_and_wrap_commands_work_on_the_keyboard() {
    let mut b = Board::new();
    assert_eq!(b.strike("PHRO*PBT KAT"), "KAT");
    assert_eq!(b.strike("TKR* TKOG KAT"), "KAT `dog` `cat`");
    // the top-left key is keymux's escape on a steno layer: back to normal
    let esc = [key_index("R1C1").unwrap()];
    b.set(&esc, true);
    b.set(&esc, false);
    b.wait(20);
    assert_eq!(b.strike("KAT"), "KAT `dog` `cat` cat");
}

#[test]
fn commands_that_need_the_pc_type_nothing_and_a_command_line_stays_on_the_board() {
    let mut b = Board::new();
    assert_eq!(b.strike("KAT R-R R-RB TKOG"), "cat dog");
    // keymux is not there: `run:screenshot` is dropped; the shell line never left the brain
    assert_eq!(b.tagteam.commands_dropped, 1);
}

/// The screen as strokes: every word one of `allowed`.
fn only_strokes<'a>(screen: &'a str, allowed: &[&str]) -> Vec<&'a str> {
    let words: Vec<&str> = screen.split(' ').filter(|w| !w.is_empty()).collect();
    for w in &words {
        assert!(allowed.contains(w), "{w:?} in {screen:?}");
    }
    words
}

#[test]
fn untranslated_strokes_type_their_keys_as_keymux_does() {
    // No dictionary yet: every stroke is typed as its keys, `A-` `-E` `AO-EU`, uppercase, spaced like words
    let mut b = Board::with_dict("{}");
    assert_eq!(
        b.strike("A- O- A- AO- -E -U AO-EU"),
        "A- O- A- AO- -E -U AO-EU"
    );
    assert_eq!(b.last, NkroReport::default(), "every key up after");
}

impl Board {
    /// The board keys `ids` pressed together and let go.
    fn chord_ids(&mut self, ids: &[&str]) -> &str {
        let keys: Vec<usize> = ids.iter().map(|id| key_index(id).unwrap()).collect();
        self.set(&keys, true);
        self.set(&keys, false);
        self.wait(40);
        &self.screen
    }
}

/// The owner's keymux steno layer (`layout_overrides`, the Glove80's too): `Q` is lyk's vowel key `ə`, `S-` is `A`
/// alone, `Z` is a second `#`.
#[test]
fn q_is_the_vowel_key_and_z_a_number_bar_as_in_the_owners_keymux() {
    let mut b = Board::with_dict(r##"{"əTABG": "attack", "STABG": "stack", "#T": "two"}"##);
    // Q W, the left thumb, K L: əTABG
    assert_eq!(
        b.chord_ids(&["R3C2", "R3C3", "T1", "R4C9", "R4C10"]),
        "attack"
    );
    // A W, the left thumb, K L: STABG
    assert_eq!(
        b.chord_ids(&["R4C2", "R3C3", "T1", "R4C9", "R4C10"]),
        "attack stack"
    );
    // Z W: #T, as the number row's 1 W is
    assert_eq!(b.chord_ids(&["R5C2", "R3C3"]), "attack stack two");
    assert_eq!(b.chord_ids(&["R2C2", "R3C3"]), "attack stack two two");
}

/// keymux types a stroke nothing reads in Plover's 23 keys (its formatter's default layout): the join key and the
/// vowel key drop out, and a number stroke with them is still its digits.
#[test]
fn an_untranslated_stroke_is_written_without_lyks_extra_keys_as_keymux_writes_it() {
    let mut b = Board::with_dict("{}");
    // ə W, then Z + W (#T with the join key: the digit 2, spaced as keymux spaces a stroke nothing reads)
    assert_eq!(b.chord_ids(&["R3C2", "R3C3"]), "T-");
    assert_eq!(b.chord_ids(&["R5C2", "R3C6", "R3C3"]), "T- 2");
}

#[test]
fn an_untranslated_stroke_held_repeats_whole_and_one_undo_takes_the_run() {
    let mut b = Board::new();
    b.strike("KAT A-");
    let keys = Board::keys_of("A-");
    b.set(&keys, true);
    b.wait(500);
    b.set(&keys, false);
    b.wait(50);
    let repeats = only_strokes(&b.screen, &["cat", "A-"]).len() - 2;
    assert!(repeats >= 4, "{:?}", b.screen);
    assert_eq!(b.strike("*"), "cat");
}

#[test]
fn presses_that_barely_overlap_make_one_stroke() {
    let mut b = Board::with_dict("{}");
    let (a, o) = (Board::keys_of("A-")[0], Board::keys_of("O-")[0]);
    // A down, O down a scan before A comes up: one stroke
    b.held[a] = true;
    b.wait(30);
    b.held[o] = true;
    b.step();
    b.held[a] = false;
    b.wait(30);
    b.held[o] = false;
    b.wait(40);
    assert_eq!(b.screen, "AO-");
    // A up a scan before O goes down: two
    b.held[a] = true;
    b.wait(30);
    b.held[a] = false;
    b.step();
    b.held[o] = true;
    b.wait(30);
    b.held[o] = false;
    b.wait(40);
    assert_eq!(b.screen, "AO- A- O-");
}

#[test]
fn a_key_flickering_across_the_actuation_line_types_whole_strokes() {
    // A thumb held near the actuation point on an uncalibrated board: it comes up and goes down again every few
    // milliseconds, then is held still past the repeat delay (each flicker is a new press within the double-tap
    // window). Every stroke is typed whole, a repeat included, and nothing is left held.
    for (period, down) in [(2u32, 1u32), (6, 3), (20, 15), (100, 90)] {
        let mut b = Board::with_dict("{}");
        let a = Board::keys_of("A-")[0];
        for i in 0..600u32 {
            b.held[a] = i % period < down;
            b.step();
        }
        b.held[a] = true;
        b.wait(500);
        b.held[a] = false;
        b.wait(200);
        let strokes = only_strokes(&b.screen, &["A-"]).len();
        assert!(
            strokes >= (600 / period + 4) as usize,
            "period {period}: {strokes}"
        );
        assert_eq!(
            b.last,
            NkroReport::default(),
            "period {period}: a key left down"
        );
    }
}
