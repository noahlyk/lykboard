//! The keyboard as a whole, on the host: keys down and up on the board (`steno_hands`: scan, capture, link,
//! typist, typer, the commands the F723 runs itself) and the brain behind the link, keymux's behaviours as a typist
//! would meet them. The oracle for the timings and rules is keymux's engine (`steno/engine.rs`,
//! `send_early_tests.rs`, `steno/typing.rs`).

#![allow(
    clippy::cast_possible_truncation,
    clippy::literal_string_with_formatting_args
)]

use steno_brain_core::overlay::{Overlay, REGION_LEN, Via};
use steno_brain_core::session::{Identity, Session};
use steno_brain_core::steno::{Brain, Solver};
use steno_brain_core::update::Flash;
use steno_common::hid::{NkroReport, key as k};
use steno_common::keymap::Action;
use steno_common::keymaps::Keymap;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::plover::Mode as PloverMode;
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::layout::Layout;
use steno_hands::capture::StenoMap;
use steno_hands::link::{Event, HandsLink};
use steno_hands::scankeys::{Layers, ScanKeys};
use steno_hands::tagteam::TagTeam;
use steno_hands::typing::{Typer, ascii_key};
use steno_hands::typist::Typist;
use steno_hands::unicode::Mode;
use steno_protocol::link::{CommandKind, FRAME_LEN, Part};
use steno_protocol::tagteam::{
    Hello, REPORT_LEN, StenoCommand, TAGTEAM_VERSION, caps, cmd, status, unicode_mode,
};

const DICT: &str = r#"{"KAT": "cat", "TKOG": "dog", "-G": "{^ing}", "*": "=undo", "-T": "the",
    "+TKOG": "{^dog}", "+KAT": "{^cat}",
    "TPHRUP": "pup{:firstup}", "SPWR-T": "{:firstup:except=-T}sprat",
    "SKWR-R": "{:transparent}{:engine:toggle}", "SKWR-P": "{:transparent}{:board:unicode:mac}",
    "PHRO*PBT": "{:transparent}{:outline:next}", "SP-LS": "{:retro_join}",
    "TKR*": "{:transparent}{:surround:each:`}", "R-R": "{:transparent}{:run:screenshot}",
    "PHRO*D": "{:add_translation}", "PHRAOUP": "{:lookup}", "PHRO*P": "{:tape:peek}", "R-R/R-R": "{^\n^}",
    "TPH-L": "{^\n^}",
    "R-RB": "{:transparent}{:shell:rm -rf x}"}"#;

/// The overlay's region in memory; no partitions.
struct Mem(Vec<u8>);
impl Flash for Mem {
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
    fn overlay_len(&self) -> u32 {
        self.0.len() as u32
    }
    fn overlay_read(&self, at: u32, out: &mut [u8]) -> Result<(), ()> {
        out.copy_from_slice(&self.0[at as usize..at as usize + out.len()]);
        Ok(())
    }
    fn overlay_write(&mut self, at: u32, data: &[u8]) -> Result<(), ()> {
        for (to, &b) in self.0[at as usize..].iter_mut().zip(data) {
            *to &= b;
        }
        Ok(())
    }
    fn overlay_erase(&mut self, at: u32) -> Result<(), ()> {
        self.0[at as usize..at as usize + 4096].fill(0xFF);
        Ok(())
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

/// A clock whose every look is a slice of the brain's (`Board::with_long_dict`).
fn slice_a_look() -> u64 {
    thread_local!(static US: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });
    US.with(|t| {
        t.set(t.get() + 15_000);
        t.get()
    })
}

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
    /// The steno profile is on; if not, the gaming one, else typing
    steno: bool,
    gaming: bool,
    flash: Mem,
    image: &'static [u8],
    /// What the board sent keymux
    reports: Vec<[u8; REPORT_LEN]>,
    /// The plain keys' report last scan (through the steno or, for typed text, the typing keymap)
    plain: NkroReport,
    /// What the plain keys typed into keymux's window (the board's keyboard, read by keymux)
    window: String,
    /// The typer as the app runs it (`Typer::poll_paced`, the plain keys waiting until it is done), not at once
    paced: bool,
    /// Plain keys pressed and not yet shown to the host (`paced`)
    waiting: Vec<u8>,
}

/// The steno and the typing profiles' keymaps, as the keys go through them.
static STENO_MAP: Keymap = Keymap::default_for_slot(2);
static TYPING_MAP: Keymap = Keymap::default_for_slot(1);

/// What a key types tapped (a home-row mod its letter): all the keys here are tapped.
const fn tapped(action: Action) -> Option<u8> {
    match action {
        Action::Key(u) | Action::ModTap(u, _) => Some(u),
        _ => None,
    }
}

/// The keymap's say over the keys, as far as the window's typed text needs: Enter where the typing keymap has it.
struct Plain;

impl Layers for Plain {
    fn holds(&self, _: usize) -> bool {
        false
    }

    fn press(&mut self, _: usize) {}

    fn binds(&self, _: usize) -> bool {
        false
    }

    fn unbound(&self, key: usize) -> bool {
        !self.enters(key)
    }

    fn enters(&self, key: usize) -> bool {
        TYPING_MAP.layers[0][key] == Action::Key(k::ENTER)
    }
}

impl Board {
    fn new() -> Self {
        Self::with_dict(DICT)
    }

    fn with_dict(dict: &str) -> Self {
        Self::with_solver(dict, Solver::new(None))
    }

    fn with_solver(dict: &str, solver: Solver<'static>) -> Self {
        let (entries, bad) = steno_engine::dict::json::read(dict, &Layout::lyk()).unwrap();
        assert_eq!(bad, 0);
        let mut b = Builder::new();
        b.add_table(entries);
        let image: &'static [u8] = Box::leak(b.finish(1).into_boxed_slice());
        let mut flash = Mem(vec![0xFF; REGION_LEN as usize]);
        let overlay = Overlay::open(&mut Via(&mut flash));
        let mut board = Self {
            keys: ScanKeys::new(),
            link: HandsLink::new(b"t", 0),
            typer: Typer::new(),
            typist: Typist::new(),
            tagteam: TagTeam::new(true),
            session: Session::new(),
            brain: Brain::with_overlay(PackedDict::open(image, true).unwrap(), overlay, solver),
            flash,
            image,
            reports: Vec::new(),
            plain: NkroReport::default(),
            window: String::new(),
            paced: false,
            waiting: Vec::new(),
            held: [false; NUM_KEYS],
            ms: 0,
            screen: String::new(),
            last: NkroReport::default(),
            steno: true,
            gaming: false,
        };
        board.wait(20);
        assert!(board.link.alive(board.ms));
        board
    }

    /// One millisecond: a scan, a link transfer, the typer.
    fn step(&mut self) {
        self.ms += 1;
        // As the app: a window that takes typed text (keymux's or the brain's own) makes the steno keys plain keys
        // (neither in the gaming profile, where the board's own closes)
        let hosts = self.steno || !self.gaming;
        let up = self.link.brain_window(self.ms);
        if self.keys.set_window(&mut self.link, up, hosts, self.ms) {
            self.typer.interrupt();
        }
        self.keys.set_text_entry(
            self.tagteam.text_entry(self.ms),
            self.link.brain_text_entry(self.ms) && hosts,
        );
        let map = if self.keys.text_mode() || !self.steno {
            &TYPING_MAP
        } else {
            &STENO_MAP
        };
        let scan = self.keys.scan_layers(
            &mut self.link,
            self.steno,
            false,
            self.held,
            None,
            PloverMode::Off,
            &mut Plain,
            self.ms,
        );
        self.type_plain(&scan.keys, map);
        let mut brain_tx = [0u8; FRAME_LEN];
        let mut hands_tx = [0u8; FRAME_LEN];
        self.session.link.next_frame(self.ms, &mut brain_tx);
        self.link.next_frame(self.ms, &mut hands_tx);
        self.session
            .on_frame(&mut self.brain, &mut self.flash, &ID, self.ms, &hands_tx);
        // As the brain's glue, between transfers: a slice of what is owed (a stroke read slowly, a lookup searched)
        if self.brain.reading_slow() {
            self.session.work(&mut self.brain, self.ms);
        }
        let event = self.link.on_frame(self.ms, &brain_tx);
        match event {
            Event::Output {
                backspaces, text, ..
            } => {
                let answers = self.link.answered_stroke();
                self.typer.output(answers, backspaces, text).unwrap();
            }
            Event::Command {
                kind: CommandKind::KeyCombo,
                text,
                ..
            } => {
                self.typer.combo(text).unwrap();
            }
            Event::SendEarly { stroke, send, rule } => {
                self.keys
                    .send_early(&mut self.link, stroke, send, rule, self.ms);
            }
            _ => {}
        }
        self.tagteam.on_event(&mut self.link, &event, self.ms);
        self.tagteam.poll(&mut self.link, self.ms);
        while let Some(r) = self.tagteam.take_report() {
            self.reports.push(r);
        }
        if self.tagteam.take_leave() {
            self.steno = false;
        }
        self.typer.env = self.tagteam.unicode_env(false, None, self.ms);
        if self.paced {
            // Eight scans a millisecond, each report taken before the next
            for _ in 0..8 {
                if let Some((r, _)) = self.typer.poll_paced(true, self.ms) {
                    self.feed(&r);
                }
            }
            if self.typer.rests() {
                for u in std::mem::take(&mut self.waiting) {
                    Self::show(&mut self.screen, u);
                }
            }
            return;
        }
        while let Some((r, _)) = self.typer.next_report() {
            self.feed(&r);
        }
    }

    /// A plain key's usage, on a screen.
    fn show(to: &mut String, u: u8) {
        if u == k::BACKSPACE {
            to.pop();
        } else if let Some(c) = (0u8..128).find(|&c| ascii_key(c) == Some(u)) {
            to.push(char::from(c));
        } else if u == k::ESC {
            to.push('\u{241b}');
        }
    }

    /// A board whose dictionary is long ([`DICT`] and entries nothing looks up) and takes time to read: each look at the
    /// brain's clock is a slice, so a pass over it takes as many steps as it has blocks.
    fn with_long_dict() -> Self {
        let mut dict = String::from(DICT.trim_end_matches('}'));
        for i in 0..30_000u32 {
            // Two strokes of the left hand and the right, all different
            let (a, b) = (1 + i % 127, 1 + i / 127);
            let keys = |n: u32| -> String {
                "STKPWHR"
                    .chars()
                    .enumerate()
                    .filter(|(bit, _)| n & (1 << bit) != 0)
                    .map(|(_, c)| c)
                    .collect()
            };
            dict.extend([format!(
                ",\"{}/{}/{}\": \"filler{i}\"",
                keys(a),
                keys(1 + b % 127),
                keys(1 + b / 127)
            )]);
        }
        dict.push('}');
        let mut solver = Solver::new(None);
        solver.clock = Some((slice_a_look, 15_000));
        solver.slow_budget = Some(15_000);
        Self::with_solver(&dict, solver)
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

    /// The plain keys this scan left for the keymap, through `map`'s base layer: what reaches the screen (and the
    /// brain's record of hand typing), or keymux's window while it takes them.
    fn type_plain(&mut self, keys: &[bool; NUM_KEYS], map: &Keymap) {
        let mut report = NkroReport::default();
        for (key, _) in keys.iter().enumerate().filter(|(_, d)| **d) {
            if let Some(u) = tapped(map.layers[0][key]) {
                report.set(u);
            }
        }
        if self.keys.follows_held() {
            let typed = self.link.window_typed();
            self.keys.window_report(&mut report, typed, self.ms);
        }
        if report == self.plain {
            return;
        }
        let pressed: Vec<u8> = report
            .usages()
            .filter(|&u| !self.plain.contains(u))
            .collect();
        self.plain = report;
        let elsewhere = self.keys.typing_elsewhere();
        if !elsewhere && (self.steno || !self.gaming) {
            let link = &mut self.link;
            self.typist.observe(&report, 0, None, self.ms, |c| {
                link.key(c);
            });
        }
        if self.paced && !elsewhere {
            self.waiting.extend(pressed);
            return;
        }
        let to = if elsewhere {
            &mut self.window
        } else {
            &mut self.screen
        };
        for u in pressed {
            Self::show(to, u);
        }
    }

    /// Type `text` (lower case letters, space, `\n` for Enter) on the keys, as the typing keymap has them.
    fn type_keys(&mut self, text: &str) -> &str {
        for c in text.chars() {
            let usage = if c == '\n' {
                k::ENTER
            } else if c == '\u{8}' {
                k::BACKSPACE
            } else {
                ascii_key(c as u8).unwrap()
            };
            let key = (0..NUM_KEYS)
                .find(|&i| tapped(TYPING_MAP.layers[0][i]) == Some(usage))
                .unwrap_or_else(|| panic!("no key types {c:?}"));
            self.set(&[key], true);
            self.set(&[key], false);
        }
        self.wait(40);
        &self.screen
    }

    /// The Esc key, tapped.
    fn esc(&mut self) {
        let esc = key_index("R4C1").unwrap();
        self.set(&[esc], true);
        self.set(&[esc], false);
        self.wait(50);
    }

    /// keymux says hello (and keeps saying it is there).
    fn keymux(&mut self) {
        self.keymux_with(
            caps::STENO_ON_BOARD | caps::UNICODE | caps::STROKE_CAPTURE | caps::TEXT_ENTRY,
        );
    }

    fn keymux_with(&mut self, host_caps: u32) {
        let hello = Hello {
            version: TAGTEAM_VERSION,
            caps: host_caps,
            blob_id: 0,
            dict_version: 0,
            board_fw: b"t",
            brain_fw: b"",
        }
        .encode();
        self.request(&hello);
        self.wait(20);
    }

    fn request(&mut self, r: &[u8; REPORT_LEN]) -> Option<[u8; REPORT_LEN]> {
        self.tagteam.request(&mut self.link, r, b"t", 0, self.ms)
    }

    /// The engine commands sent to keymux since the last call.
    fn commands(&mut self) -> Vec<String> {
        core::mem::take(&mut self.reports)
            .iter()
            .filter(|r| r[0] == cmd::STENO_COMMAND)
            .map(|r| {
                let c = StenoCommand::decode(r).unwrap();
                String::from_utf8(c.text.to_vec()).unwrap()
            })
            .collect()
    }

    /// The brain restarted (a power cycle): the overlay is read back from flash.
    fn reboot_brain(&mut self) {
        let overlay = Overlay::open(&mut Via(&mut self.flash));
        self.brain = Brain::with_overlay(
            PackedDict::open(self.image, true).unwrap(),
            overlay,
            Solver::new(None),
        );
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

// The add and lookup windows without keymux (`steno_brain_core::prompt`)

#[test]
fn add_translation_alone_saves_the_entry_and_it_survives_a_power_cycle() {
    let mut b = Board::new();
    b.strike("TKOG");
    assert_eq!(b.strike("PHRO*D"), "dogoutline? ");
    assert!(!b.link.brain_text_entry(b.ms), "the outline is struck");
    // The outline as struck, `*` taking the last stroke back
    assert_eq!(b.strike("STKPW -T *"), "dogoutline? STKPW");
    assert_eq!(b.strike("PHRO*D"), "dogtext? ");
    // The translation is typed on the keys, plain QWERTY (Backspace takes a letter back), Enter saves it
    assert!(b.link.brain_text_entry(b.ms), "the translation is typed");
    assert_eq!(b.type_keys("catx\u{8}ting"), "dogtext? catting");
    assert_eq!(b.type_keys("\n"), "dog", "Enter reached no application");
    assert!(!b.link.brain_text_entry(b.ms), "steno again");
    assert_eq!(b.strike("STKPW"), "dog catting");
    b.reboot_brain();
    assert_eq!(b.strike("STKPW"), "dog cattingcatting");
}

#[test]
fn add_translation_alone_is_cancelled_by_undo_and_escape_and_leaves_nothing() {
    let mut b = Board::new();
    b.strike("TKOG PHRO*D STKPW");
    assert_eq!(b.strike("* *"), "dog", "undo with no stroke left cancels");
    b.strike("PHRO*D STKPW PHRO*D");
    assert_eq!(b.type_keys("cat"), "dogtext? cat");
    // The Esc key erases it all, outline and text, and the keys are steno again
    b.esc();
    assert_eq!(b.screen, "dog");
    assert!(!b.link.brain_text_entry(b.ms));
    // Esc with nothing typed yet, on the outline
    b.strike("PHRO*D STKPW");
    b.esc();
    assert_eq!(b.screen, "dog");
    // Nothing was saved, and the text before goes on as it was
    assert_eq!(b.strike("-G"), "dogging");
    assert_eq!(b.strike("STKPW"), "dogging STKPW-");
}

#[test]
fn lookup_alone_types_the_outlines_until_the_next_stroke() {
    let mut b = Board::new();
    b.strike("TKOG PHRO*D STKPW PHRO*D");
    b.type_keys("cat\n");
    // The word is typed on the keys (plain QWERTY), Enter looks it up; the keys are steno again for the answer
    assert_eq!(b.strike("PHRAOUP"), "doglookup? ");
    assert!(b.link.brain_text_entry(b.ms));
    assert_eq!(b.type_keys("cat"), "doglookup? cat");
    assert_eq!(b.type_keys("\n"), "doglookup? cat = KAT, STKPW ");
    assert!(!b.link.brain_text_entry(b.ms), "steno again");
    assert_eq!(b.strike("*"), "dog", "undo only erases the answer");
    b.strike("PHRAOUP");
    b.type_keys("dog\n");
    assert_eq!(b.screen, "doglookup? dog = TKOG ");
    // Any other stroke erases it and is read as ever
    assert_eq!(b.strike("KAT"), "dog cat");
}

#[test]
fn lookup_alone_is_cancelled_by_esc_and_steno_goes_on_where_it_was() {
    let mut b = Board::new();
    b.strike("TKOG PHRAOUP");
    assert_eq!(b.type_keys("ca"), "doglookup? ca");
    b.esc();
    assert_eq!(b.screen, "dog");
    assert_eq!(b.strike("-G"), "dogging", "the word before goes on");
    // Esc with nothing typed
    b.strike("PHRAOUP");
    b.esc();
    assert_eq!(b.strike("KAT"), "dogging cat");
}

/// The key that types `c` in the typing profile.
fn letter(c: char) -> usize {
    let usage = if c == '\u{8}' {
        k::BACKSPACE
    } else {
        ascii_key(c as u8).unwrap()
    };
    (0..NUM_KEYS)
        .find(|&i| tapped(TYPING_MAP.layers[0][i]) == Some(usage))
        .unwrap()
}

/// The dictionary's pass begins with the word's first letter, so the answer is there with Enter.
#[test]
fn the_dictionary_is_read_while_the_word_is_typed() {
    let mut b = Board::with_long_dict();
    b.strike("TKOG PHRAOUP");
    b.type_keys("d");
    b.wait(200);
    assert!(!b.brain.reading_slow(), "the pass is over before Enter");
    b.type_keys("og");
    b.set(&[letter('\n')], true);
    assert_eq!(b.screen, "doglookup? dog = TKOG ", "10 ms after Enter");
    b.set(&[letter('\n')], false);
    // Another first letter: another pass, whatever was typed before it
    b.strike("* PHRAOUP");
    b.type_keys("dog\u{8}\u{8}\u{8}cat\n");
    b.wait(300);
    assert_eq!(b.screen, "doglookup? cat = KAT ");
    // Enter before the pass is over: it goes on
    b.strike("* PHRAOUP");
    b.type_keys("f\n");
    b.wait(300);
    assert_eq!(b.screen, "doglookup? f = ? ");
    // Nothing of it stays when the window is gone
    b.strike("* PHRAOUP");
    b.type_keys("c");
    b.esc();
    assert!(!b.brain.reading_slow());
    assert_eq!(b.screen, "dog");
}

/// The answer is taken back when the next chord's first key comes up, not when its last one is.
#[test]
fn the_answer_goes_with_the_first_key_up_of_the_next_stroke() {
    let mut b = Board::new();
    b.strike("TKOG PHRAOUP");
    b.type_keys("cat\n");
    assert_eq!(b.screen, "doglookup? cat = KAT ");
    let keys = Board::keys_of("KAT");
    b.set(&keys, true);
    assert_eq!(b.screen, "doglookup? cat = KAT ");
    b.set(&keys[..1], false);
    assert_eq!(b.screen, "dog");
    b.set(&keys[1..], false);
    b.wait(40);
    assert_eq!(b.screen, "dog cat");
}

/// Esc while the word is searched: the window goes at once, not after the search and its answer.
#[test]
fn esc_while_the_word_is_searched_closes_the_window_at_once() {
    let mut b = Board::with_long_dict();
    b.strike("TKOG PHRAOUP");
    b.type_keys("c");
    b.set(&[letter('\n')], true);
    b.set(&[letter('\n')], false);
    assert!(b.brain.busy(), "the search is on");
    b.set(&[key_index("R4C1").unwrap()], true);
    assert_eq!(b.screen, "dog", "10 ms after Esc");
    assert!(!b.brain.reading_slow() && b.brain.prompt().is_none());
    b.esc();
    b.wait(300);
    assert_eq!(b.screen, "dog", "no answer comes after it");
    assert_eq!(b.strike("-G"), "dogging");
}

/// A stroke and an Esc after Enter, before the answer: the stroke is typed as ever.
#[test]
fn a_stroke_between_enter_and_esc_is_kept() {
    let mut b = Board::with_long_dict();
    b.strike("TKOG PHRAOUP");
    b.type_keys("c");
    for key in [
        vec![letter('\n')],
        Board::keys_of("-G"),
        vec![key_index("R4C1").unwrap()],
    ] {
        for down in [true, false] {
            for &i in &key {
                b.held[i] = down;
            }
            b.wait(3);
        }
    }
    b.wait(40);
    assert_eq!(b.screen, "dogging");
    assert!(b.brain.prompt().is_none());
}

/// Esc while the board is still typing the prompt, its answer, or the erasing of one: the application's text is what
/// it was, and Esc twice is no Esc for the application.
#[test]
fn esc_while_the_typer_still_types_leaves_the_text_as_it_was() {
    for after in 0..120 {
        let mut b = Board::new();
        b.strike("TKOG");
        b.paced = true;
        let keys = Board::keys_of("PHRAOUP");
        b.set(&keys, true);
        b.set(&keys, false);
        if after >= 40 {
            b.type_keys("cat\n");
        }
        b.wait(after % 40);
        b.esc();
        b.wait(300);
        assert_eq!(b.screen, "dog", "{after}");
        b.esc();
        assert_eq!(b.strike("-G"), "dogging", "{after}");
    }
    // An answer is typed in some tens of milliseconds: Esc meanwhile does not wait for the rest of it
    let mut b = Board::new();
    b.strike("TKOG PHRAOUP");
    b.type_keys("cat");
    b.paced = true;
    b.type_keys("\n");
    let long = "KAT/".repeat(40);
    b.typer.text(&long).unwrap();
    b.wait(20);
    b.typer.take_back(long.len()).unwrap();
    b.wait(40);
    assert_eq!(b.screen, "doglookup? cat = KAT ");
}

/// A letter pressed before Esc is up is a steno key again: nothing reaches the screen, and the window's text goes whole.
#[test]
fn letters_right_after_esc_are_strokes() {
    let esc = key_index("R4C1").unwrap();
    for gap in 0..12 {
        let mut b = Board::new();
        b.paced = true;
        b.strike("TKOG PHRAOUP");
        b.type_keys("ca");
        let keys = Board::keys_of("-G");
        b.held[esc] = true;
        b.wait(gap);
        if gap == 0 {
            b.step();
        }
        for &i in &keys {
            b.held[i] = true;
        }
        b.wait(5);
        b.held[esc] = false;
        b.wait(5);
        for &i in &keys {
            b.held[i] = false;
        }
        b.wait(100);
        assert_eq!(b.screen, "dogging", "{gap} ms after Esc");
    }
}

/// keymux comes while the board's window is up: Esc still closes the board's window, also with keymux's own open.
#[test]
fn esc_closes_the_boards_window_when_keymux_has_come_meanwhile() {
    for capture in [None, Some(1)] {
        let mut b = Board::new();
        b.strike("TKOG PHRAOUP");
        b.type_keys("ca");
        b.keymux();
        if let Some(what) = capture {
            let mut r = [0u8; REPORT_LEN];
            r[0] = cmd::CAPTURE;
            r[1] = what;
            b.request(&r);
            b.wait(5);
        }
        assert_eq!(b.screen, "doglookup? ca");
        b.esc();
        assert_eq!(b.screen, "dog", "{capture:?}");
        assert!(b.brain.prompt().is_none());
    }
}

/// With another profile on the board's window still has its Esc and its Enter.
#[test]
fn esc_and_enter_are_the_windows_in_another_profile_too() {
    let mut b = Board::new();
    b.strike("TKOG PHRAOUP");
    b.steno = false;
    b.wait(5);
    b.type_keys("cat\n");
    assert_eq!(b.screen, "doglookup? cat = KAT ");
    b.steno = true;
    b.wait(5);
    b.strike("* PHRAOUP");
    b.steno = false;
    b.type_keys("ca");
    b.esc();
    assert_eq!(b.screen, "dog");
}

/// A key held in the window is not repeated by the PC (the board counts what is on screen): a letter is let go, a held
/// Backspace repeats on the board. The window stays up, and Esc finds all of it.
#[test]
fn a_key_held_in_the_window_does_not_lose_it() {
    let mut b = Board::new();
    b.strike("TKOG PHRAOUP");
    b.type_keys("c");
    b.held[letter('t')] = true;
    b.wait(400);
    b.held[letter('t')] = false;
    b.wait(20);
    assert_eq!(b.screen, "doglookup? ct");
    assert!(b.link.brain_text_entry(b.ms), "still the window's");
    b.type_keys("atatatat");
    b.held[letter('\u{8}')] = true;
    b.wait(450);
    b.held[letter('\u{8}')] = false;
    b.wait(20);
    assert!(
        b.screen.len() < "doglookup? ctatat".len() && b.screen.len() >= "doglookup? ".len(),
        "{}",
        b.screen
    );
    b.esc();
    assert_eq!(b.screen, "dog");
}

/// Backspace with no word left: the prompt and the application's text before it stay, a tap as a held key, and the
/// brain's record of that text too.
#[test]
fn backspace_stops_at_the_prompt() {
    let bs = letter('\u{8}');
    let mut b = Board::new();
    b.strike("TKOG PHRAOUP");
    assert_eq!(b.type_keys("\u{8}\u{8}\u{8}"), "doglookup? ");
    b.held[bs] = true;
    b.wait(1500);
    b.held[bs] = false;
    b.wait(20);
    assert_eq!(b.screen, "doglookup? ", "held");
    // Held over a word: it goes, and no more
    b.type_keys("cat");
    b.held[bs] = true;
    b.wait(1500);
    b.held[bs] = false;
    b.wait(20);
    assert_eq!(b.screen, "doglookup? ", "held over a word");
    assert!(b.link.brain_text_entry(b.ms), "the window stays");
    assert_eq!(b.type_keys("dog\n"), "doglookup? dog = TKOG ");
    assert_eq!(b.strike("* *"), "", "the answer, then the word before it");
    // The add window's translation the same
    b.strike("TKOG PHRO*D STKPW PHRO*D");
    b.held[bs] = true;
    b.wait(800);
    b.held[bs] = false;
    b.wait(20);
    assert_eq!(b.screen, "dogtext? ");
}

/// A Backspace the F723 let through (an older one): the brain writes the prompt again.
#[test]
fn a_backspace_into_the_prompt_is_mended() {
    let mut b = Board::new();
    b.strike("TKOG PHRAOUP");
    for _ in 0..12 {
        b.tap_plain(k::BACKSPACE);
    }
    b.wait(20);
    assert_eq!(b.screen, "doglookup? ");
    b.esc();
    assert_eq!(b.screen, "dog");
    assert_eq!(b.strike("-G"), "dogging");
}

/// The gaming profile comes on with the board's window up, at any stage: the window is over, nothing is typed into the
/// game to take it back, and Esc, Enter and held keys are the game's. What it had on screen stays there.
#[test]
fn a_game_ends_the_boards_window_and_gets_every_key() {
    for (open, typed, left) in [
        ("TKOG PHRAOUP", "", "doglookup? "),
        ("TKOG PHRAOUP", "ca", "doglookup? ca"),
        ("TKOG PHRAOUP", "cat\n", "doglookup? cat = KAT "),
        ("TKOG PHRO*D STKPW", "", "dogoutline? STKPW"),
    ] {
        let mut b = Board::new();
        b.strike(open);
        b.type_keys(typed);
        (b.steno, b.gaming) = (false, true);
        b.wait(20);
        assert_eq!(b.screen, left);
        assert!(b.brain.prompt().is_none(), "{left}");
        assert!(b.keys.passes_keys() && !b.keys.follows_held(), "{left}");
        b.held[letter('w')] = true;
        b.wait(500);
        assert!(b.plain.contains(k::W), "held for the game");
        b.held[letter('w')] = false;
        b.type_keys("\n");
        b.esc();
        assert_eq!(b.screen, format!("{left}w\n\u{241b}"));
        // Steno after the game: nothing is taken back where the caret is now
        (b.steno, b.gaming) = (true, false);
        b.wait(5);
        b.strike("KAT");
        assert!(
            b.screen.starts_with(&format!("{left}w\n\u{241b}")),
            "{}",
            b.screen
        );
    }
    // While the word is searched: no answer comes into the game
    let mut b = Board::with_long_dict();
    b.strike("TKOG PHRAOUP");
    b.type_keys("c");
    b.set(&[letter('\n')], true);
    b.set(&[letter('\n')], false);
    assert!(b.brain.busy(), "the search is on");
    (b.steno, b.gaming) = (false, true);
    b.wait(300);
    assert_eq!(b.screen, "doglookup? c");
    assert!(b.brain.prompt().is_none());
}

#[test]
fn a_tape_peek_types_nothing_and_takes_no_place_in_the_history() {
    let mut b = Board::new();
    b.strike("TKOG KAT PHRO*P");
    assert_eq!(b.screen, "dog cat");
    assert_eq!(b.strike("*"), "dog");
}

// With keymux: every meta only the PC can do goes to it as a command, and nothing is typed. The command strings are the
// ones keymux's tests run (`lykboard::end_to_end_tests`, `event_processor::machine`).

#[test]
fn every_meta_for_the_pc_reaches_keymux_as_a_command_and_types_nothing() {
    const METAS: &[(&str, &str)] = &[
        ("{:lookup}", "lookup"),
        ("{PLOVER:LOOKUP}", "LOOKUP"),
        ("{:add_translation}", "add_translation"),
        ("{PLOVER:ADD_TRANSLATION}", "ADD_TRANSLATION"),
        ("{:lookup:open}", "overlay_control:lookup:open"),
        ("{:lookup:close}", "overlay_control:lookup:close"),
        ("{:lookup:toggle}", "overlay_control:lookup:toggle"),
        ("{:overlay:show}", "overlay_control:overlay:show"),
        ("{:overlay:hide}", "overlay_control:overlay:hide"),
        ("{:overlay:toggle}", "overlay_control:overlay:toggle"),
        ("{:keyboard:toggle}", "overlay_control:keyboard:toggle"),
        ("{:tape:toggle}", "overlay_control:tape:toggle"),
        ("{:tape:clear}", "overlay_control:tape:clear"),
        ("{:run:screenshot}", "run:screenshot"),
    ];
    for (entry, command) in METAS {
        let dict = format!(r#"{{"KAT": "{entry}"}}"#);
        let mut b = Board::with_dict(&dict);
        b.keymux();
        b.strike("KAT");
        assert_eq!(b.screen, "", "{entry}");
        assert_eq!(b.commands(), [*command], "{entry}");
    }
}

#[test]
fn keymux_takes_the_strokes_of_its_open_window_and_the_board_types_nothing_for_them() {
    let mut b = Board::new();
    b.keymux();
    b.strike("TKOG");
    let capture = |on: u8| {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::CAPTURE;
        r[1] = on;
        r
    };
    assert_eq!(b.request(&capture(1)).unwrap()[1], status::OK);
    b.wait(10);
    b.reports.clear();
    b.strike("KAT -G");
    assert_eq!(b.screen, "dog", "the board typed nothing");
    let handed: Vec<u32> = b
        .reports
        .iter()
        .filter(|r| r[0] == cmd::HANDOFF_STROKE)
        .map(|r| u32::from_le_bytes([r[2], r[3], r[4], r[5]]))
        .collect();
    let lyk = Layout::lyk();
    assert_eq!(
        handed,
        [
            lyk.parse_stroke("KAT").unwrap(),
            lyk.parse_stroke("-G").unwrap()
        ]
    );
    assert_eq!(b.request(&capture(0)).unwrap()[1], status::OK);
    b.wait(10);
    assert_eq!(b.strike("KAT"), "dog cat");
    // keymux gone: the strokes are the brain's again
    assert_eq!(b.request(&capture(1)).unwrap()[1], status::OK);
    b.wait(3_200);
    assert_eq!(b.strike("-G"), "dog catting");
}

/// keymux's lookup window takes typed text (`[0x92, 2]`): the keys are plain QWERTY keys for it (keymux reads them
/// from the board's keyboard), nothing reaches the screen or the brain's history, Esc is keymux's escape (a stroke
/// with no keys) and steno again at once, and the strokes are the brain's again once the window is closed.
#[test]
fn keymuxs_window_that_takes_text_gets_the_keys_and_the_board_types_nothing() {
    let mut b = Board::new();
    b.keymux();
    b.strike("TKOG");
    let capture = |what: u8| {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::CAPTURE;
        r[1] = what;
        r
    };
    assert_eq!(b.request(&capture(2)).unwrap()[1], status::OK);
    b.wait(10);
    b.type_keys("cat");
    assert_eq!(b.screen, "dog", "nothing on screen");
    assert_eq!(b.window, "cat", "typed into the window");
    b.reports.clear();
    b.esc();
    let handed: Vec<u32> = b
        .reports
        .iter()
        .filter(|r| r[0] == cmd::HANDOFF_STROKE)
        .map(|r| u32::from_le_bytes([r[2], r[3], r[4], r[5]]))
        .collect();
    assert_eq!(handed, [0], "keymux's escape");
    assert_eq!(b.window, "cat", "Esc typed nothing");
    assert_eq!(b.request(&capture(0)).unwrap()[1], status::OK);
    b.wait(10);
    assert_eq!(b.strike("-G"), "dogging", "the history went on untouched");
    // keymux stops saying the window is open (its closing lost): steno again by itself
    assert_eq!(b.request(&capture(2)).unwrap()[1], status::OK);
    b.wait(10);
    b.type_keys("x");
    assert_eq!(b.window, "catx");
    b.keymux();
    b.wait(steno_protocol::tagteam::TEXT_ENTRY_MS);
    b.keymux();
    assert_eq!(b.strike("KAT"), "dogging cat");
}

/// The same strokes and Escapes, to the letter, as keymux's `escape_on_a_steno_layer_is_the_boards_escape`
/// (`event_processor/steno_tests.rs`).
#[test]
fn the_esc_key_in_steno_is_keymuxs_escape() {
    const ESC_DICT: &str = r#"{"KAT": "{cat^}", "-PB": "and", "-S": "{-|}", "-T": "{:transparent}{:outline:raw}",
        "-Z": "{:transparent}{:surround:each:`}", "*": "=undo"}"#;
    let mut b = Board::with_dict(ESC_DICT);
    let esc = key_index("R4C1").unwrap();
    let tap = |b: &mut Board| {
        b.set(&[esc], true);
        b.set(&[esc], false);
        b.wait(30);
    };
    b.strike("-PB -S");
    tap(&mut b);
    assert_eq!(b.strike("-PB"), "and and", "the capital let go");
    b.strike("KAT");
    tap(&mut b);
    assert_eq!(b.strike("-PB"), "and and cat and", "the join let go");
    b.strike("-T -PB");
    tap(&mut b);
    assert_eq!(b.strike("-PB"), "and and cat and -PB and", "raw mode off");
    b.strike("-Z -PB");
    tap(&mut b);
    assert_eq!(
        b.strike("-PB"),
        "and and cat and -PB and `and` and",
        "the wrap off"
    );
    let held = Board::keys_of("-PB");
    b.set(&held, true);
    tap(&mut b);
    b.set(&held, false);
    b.wait(40);
    assert_eq!(
        b.screen, "and and cat and -PB and `and` and",
        "the stroke in progress let go"
    );
    assert_eq!(
        b.strike("*"),
        "and and cat and -PB and `and`",
        "undo goes on: the history is kept"
    );
}

/// keymux hears of the Esc the brain obeys (`ESC_ECHO`), after what was struck before it: its overlay lets go of the
/// keys it shows. Nothing is typed, no stroke is made of the keys held, and steno goes on.
#[test]
fn keymux_hears_of_esc_in_steno_and_the_board_goes_on_as_ever() {
    let mut b = Board::new();
    b.keymux_with(caps::STENO_ON_BOARD | caps::STROKE_ECHO | caps::ESC_ECHO);
    b.reports.clear();
    let echoes = |b: &mut Board| {
        core::mem::take(&mut b.reports)
            .iter()
            .filter(|r| r[0] == cmd::STROKE_ECHO)
            .map(|r| (r[1], u32::from_le_bytes([r[2], r[3], r[4], r[5]])))
            .collect::<Vec<_>>()
    };
    let kat = Layout::lyk().parse_stroke("KAT").unwrap();
    b.strike("KAT");
    let held = Board::keys_of("TKOG");
    b.set(&held, true);
    b.esc();
    b.set(&held, false);
    b.wait(40);
    assert_eq!(b.screen, "cat");
    assert_eq!(echoes(&mut b), [(0, kat), (0b100, 0)]);
    assert_eq!(b.strike("KAT"), "cat cat");
    assert_eq!(echoes(&mut b), [(0, kat)]);
}

/// The owner's lookup strokes (PHRUP opens, PHR*UP toggles and PHRUPD closes, the last two sent when their first key
/// that is not exempt comes up), struck as fingers strike them: keys down in any order, let go in every order, close
/// together or far apart, the rest held on for a while. keymux gets each stroke's command once: a toggle sent twice
/// would open its window and close it again.
#[test]
fn the_lookup_strokes_reach_keymux_once_however_the_keys_come_up() {
    const LOOKUPS: &str = r#"{"KAT": "cat",
        "PHRUP": "{:transparent}{:lookup:open}",
        "PHR*UP": "{:firstup:except=PHRO*}{:transparent}{:lookup:toggle}",
        "PHRUPD": "{:firstup:except=PHRO*}{:transparent}{:lookup:close}"}"#;
    let mut rng = 0x2545_F491_4F6C_DD1Du64;
    let mut next = move |n: u64| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng % n
    };
    for (stroke, command) in [
        ("PHRUP", "overlay_control:lookup:open"),
        ("PHR*UP", "overlay_control:lookup:toggle"),
        ("PHRUPD", "overlay_control:lookup:close"),
    ] {
        for round in 0..120 {
            let mut b = Board::with_dict(LOOKUPS);
            b.keymux();
            let mut keys = Board::keys_of(stroke);
            // down in a shuffled order, 0 to 12 ms apart
            for i in (1..keys.len()).rev() {
                keys.swap(i, next(i as u64 + 1) as usize);
            }
            for &key in &keys {
                b.held[key] = true;
                b.wait(next(13) as u32);
            }
            b.wait(20 + next(60) as u32);
            // up in another order: together, a few ms apart, or the rest held on (up to 700 ms)
            for i in (1..keys.len()).rev() {
                keys.swap(i, next(i as u64 + 1) as usize);
            }
            let gaps = match round % 4 {
                0 => 1,
                1 => 6,
                2 => 40,
                _ => 700,
            };
            for &key in &keys {
                b.held[key] = false;
                b.wait(next(gaps) as u32);
            }
            b.wait(400);
            assert_eq!(b.commands(), [command], "{stroke} round {round}");
            assert_eq!(b.screen, "", "{stroke} round {round}: nothing typed");
        }
    }
}
