//! A stroke lyk's solver needs long for, through the board's real path: keys on the board (`steno_hands`: scan,
//! capture with lyk's map, the link, the typer) and the brain behind the link (`Session`, `Brain`, the solver with the
//! real lexicon), with the brain's time modelled: every deadline check of the solver costs [`TICK_US`] of the brain's
//! clock, and while the brain reads, its SPI slave is armed only with the frame it had ready (the F723's transfers after
//! that one get nothing), as `brain/src/main.rs` runs.
//!
//! The owner's report (2026-12-28): `STWI` (lyk's *city*, `STW-EU`) typed "stwih" on the board, every time, and
//! " city" through keymux. The brain gave each question keymux's 30 ms; on the ESP32-S3 lyk's solver needs more for most
//! strokes, and a reading cut short inside its first stroke is the keys read back as sounds (`s t w ih`).
//!
//! Needs the images (skipped without them): `LYK_LEXICON` (`steno-lexicon-pack` of `05-lyk-solver.bin`) and `LYK_DICT`
//! (`steno-dict-pack` of the same steno folder); the sample also `RUNS` (lyk's `out/lyk/02-lyk-backups.json`, every
//! `STEP`th line, default 700).

#![allow(
    clippy::cast_possible_truncation,
    clippy::literal_string_with_formatting_args
)]

use std::cell::Cell;
use steno_brain_core::session::{Identity, Session};
use steno_brain_core::steno::{
    Brain, SOLVER_AHEAD_US, SOLVER_BUDGET_US, SOLVER_SLICE_US, SOLVER_SLOW_BUDGET_US, Solver,
};
use steno_brain_core::update::Flash;
use steno_common::hid::{NkroReport, key as k};
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_engine::dict::PackedDict;
use steno_engine::layout::Layout;
use steno_hands::capture::{Capture, StenoMap};
use steno_hands::link::{Event, HandsLink, PATIENT_LOST_MS, PATIENT_RESEND_MS, PATIENT_TRIES};
use steno_hands::scankeys::ScanKeys;
use steno_hands::tagteam::TagTeam;
use steno_hands::typing::{Typer, ascii_key};
use steno_protocol::link::{CommandKind, FRAME_LEN, Part};
use steno_protocol::tagteam::{self, Hello, Offload};

/// The brain's time a deadline check of the solver stands for: a desktop core's 35 us between checks (lyk's backups,
/// beam 512, mean) times 70, the slow end of the ESP32-S3's estimated 50-70.
const TICK_US: u64 = 2_500;

thread_local! {
    static BRAIN_US: Cell<u64> = const { Cell::new(0) };
}

/// The brain's clock: each look at it is a deadline check, and costs [`TICK_US`].
fn brain_us() -> u64 {
    BRAIN_US.with(|t| {
        let now = t.get();
        t.set(now + TICK_US);
        now
    })
}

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
    caps: steno_brain_core::caps(true, true),
    slot: 0,
    blob_id: 0,
    dict_version: 1,
    fw: "t",
    have_dict: true,
};

fn images() -> Option<(&'static [u8], &'static [u8])> {
    let read = |var: &str| -> Option<&'static [u8]> {
        let bytes = std::fs::read(std::env::var(var).ok()?).ok()?;
        Some(Box::leak(Box::new(steno_solver::Aligned::from_bytes(&bytes))).bytes())
    };
    Some((read("LYK_LEXICON")?, read("LYK_DICT")?))
}

/// How the brain's solver is given time.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Clock {
    /// No deadline: every reading in full, as keymux on a PC (the reference)
    None,
    /// The brain's budgets on the modelled clock, a stroke that runs out read on in slices ([`SOLVER_SLICE_US`], up to
    /// [`SOLVER_SLOW_BUDGET_US`] in all)
    Board,
    /// The brain before the fix: one budget, a reading cut short typed as it is
    OneBudget,
}

fn brain(lex: &'static [u8], dict: &'static [u8], clock: Clock) -> Brain<'static> {
    let model = steno_solver::Model::open_whole(lex, false).expect("the lexicon opens");
    let mut solver = Solver::new(Some(model));
    if clock != Clock::None {
        solver.clock = Some((brain_us as fn() -> u64, SOLVER_BUDGET_US));
    }
    if clock == Clock::Board {
        solver.slow_budget = Some(SOLVER_SLICE_US);
    }
    Brain::new(
        PackedDict::open(dict, false).expect("the dictionary opens"),
        solver,
    )
}

/// The keyboard with the brain's time modelled (see the file's doc).
struct Board {
    keys: ScanKeys,
    link: HandsLink,
    typer: Typer,
    tagteam: TagTeam,
    session: Session,
    brain: Brain<'static>,
    held: [bool; NUM_KEYS],
    ms: u32,
    screen: String,
    last: NkroReport,
    /// The frame the brain's slave is armed with (`None`: not listening)
    armed: Option<[u8; FRAME_LEN]>,
    /// What the F723 clocked in, for the brain's loop once it is free
    received: Option<[u8; FRAME_LEN]>,
    /// The brain's core is busy until then
    free_at: u32,
    /// Times the F723 called the brain lost, and the longest the brain was busy (ms)
    lost: u32,
    longest_busy: u32,
    /// keymux on the host, racing the brain's solver (`None`: not there)
    keymux: Option<Keymux>,
    /// When the last character was typed, and when the last stroke's keys were all up
    typed_at: u32,
    up_at: u32,
    /// The F723 clocks only when it has something to send or the brain's line asks (else every millisecond), and
    /// whether the brain's line asks (its slave armed with a frame that wants out)
    on_demand: bool,
    irq: bool,
}

/// keymux's side of the solver race on the host: lyk's solver over the same lexicon, every reading in full (as its
/// plugin reads on a PC), each question answered `delay_ms` after it came off the board (the USB round trip and the
/// plugin's time), with `blob_id`. No clock of the brain's is looked at.
struct Keymux {
    model: steno_solver::Model<'static, steno_solver::Paged>,
    scratch: steno_solver::Scratch,
    blob_id: u64,
    delay_ms: u32,
    /// Agrees to the race and never answers
    silent: bool,
    due: std::collections::VecDeque<(u32, [u8; tagteam::REPORT_LEN])>,
    questions: u32,
}

impl Keymux {
    fn new(lex: &'static [u8], blob_id: u64, delay_ms: u32, silent: bool) -> Self {
        Self {
            model: steno_solver::Model::open_whole(lex, false).expect("the lexicon opens"),
            scratch: Solver::scratch(),
            blob_id,
            delay_ms,
            silent,
            due: std::collections::VecDeque::new(),
            questions: 0,
        }
    }

    /// A report the board sent: a race question is read and its answer queued.
    fn report(&mut self, r: &[u8; tagteam::REPORT_LEN], ms: u32) {
        let Ok(Offload::Question {
            id,
            lane,
            outline,
            context,
        }) = Offload::decode(r)
        else {
            return;
        };
        self.questions += 1;
        if self.silent {
            return;
        }
        let (outline, context) = (
            std::str::from_utf8(outline).unwrap(),
            std::str::from_utf8(context).unwrap(),
        );
        let reading = self
            .model
            .answer_in(&mut self.scratch, outline, context, lane);
        let verified = Offload::Verified {
            id,
            blob_id: self.blob_id,
            reading: reading.as_deref().map(str::as_bytes),
        }
        .encode()
        .or_else(|_| {
            Offload::Verified {
                id,
                blob_id: 0,
                reading: None,
            }
            .encode()
        })
        .unwrap();
        self.due.push_back((ms + self.delay_ms, verified));
    }
}

impl Board {
    fn new(brain: Brain<'static>) -> Self {
        let mut b = Self {
            keys: ScanKeys::new(),
            link: HandsLink::new(b"t", 0),
            typer: Typer::new(),
            tagteam: TagTeam::new(true),
            session: Session::new(),
            brain,
            held: [false; NUM_KEYS],
            ms: 0,
            screen: String::new(),
            last: NkroReport::default(),
            armed: None,
            received: None,
            free_at: 0,
            lost: 0,
            longest_busy: 0,
            keymux: None,
            typed_at: 0,
            up_at: 0,
            on_demand: false,
            irq: false,
        };
        b.wait(30);
        assert!(b.link.alive(b.ms));
        b
    }

    /// [`Self::new`] with keymux racing the brain's solver: the brain knows its lexicon's blob, keymux agreed.
    fn racing(mut brain: Brain<'static>, lex: &'static [u8], keymux: Keymux) -> Self {
        brain.blob_id = steno_solver::Model::blob_id(lex).expect("a blob id");
        let mut b = Self::new(brain);
        b.keymux = Some(keymux);
        b.wait(600);
        assert!(b.brain.racing(), "keymux agreed to the race");
        b
    }

    /// keymux's turn of a millisecond: its hello (also its heartbeat) every 500 ms, the board's reports read, answers
    /// that are due sent.
    fn keymux_step(&mut self) {
        let Some(km) = self.keymux.as_mut() else {
            return;
        };
        self.tagteam.poll(&mut self.link, self.ms);
        if self.ms % 500 == 1 {
            let hello = Hello {
                version: tagteam::TAGTEAM_VERSION,
                caps: tagteam::caps::SOLVER_RACE,
                blob_id: 0,
                dict_version: 0,
                board_fw: b"keymux",
                brain_fw: &[],
            };
            let _ = self
                .tagteam
                .request(&mut self.link, &hello.encode(), b"board", 0, self.ms);
        }
        while let Some(r) = self.tagteam.take_report() {
            km.report(&r, self.ms);
        }
        while km.due.front().is_some_and(|(at, _)| *at <= self.ms) {
            let (_, answer) = km.due.pop_front().unwrap();
            assert_eq!(
                self.tagteam
                    .request(&mut self.link, &answer, b"board", 0, self.ms),
                None,
                "an answer gets no reply"
            );
        }
    }

    /// Run `f` on the brain and keep its core busy for the time the solver's clock moved meanwhile.
    fn brain_runs(&mut self, f: impl FnOnce(&mut Session, &mut Brain<'static>, u32)) {
        let start = BRAIN_US.with(Cell::get);
        f(&mut self.session, &mut self.brain, self.ms);
        let busy = (BRAIN_US.with(Cell::get) - start).div_ceil(1000) as u32;
        self.longest_busy = self.longest_busy.max(busy);
        self.free_at = self.ms + busy;
    }

    /// One millisecond: a scan, the brain's loop if its core is free, a transfer, the typer.
    fn step(&mut self) {
        self.ms += 1;
        self.keys
            .scan(&mut self.link, true, false, self.held, self.ms);
        if self.ms >= self.free_at
            && let Some(rx) = self.received.take()
        {
            self.brain_runs(|s, b, now| s.on_frame(b, &mut NoFlash, &ID, now, &rx));
        }
        if self.ms >= self.free_at && self.armed.is_none() && self.received.is_none() {
            let mut frame = [0u8; FRAME_LEN];
            self.session.link.next_frame(self.ms, &mut frame);
            self.armed = Some(frame);
        }
        // main.rs: a slow stroke is read in slices while a frame (with its ack) is armed
        if self.ms >= self.free_at && self.received.is_none() && self.brain.reading_slow() {
            self.brain_runs(|s, b, now| s.work(b, now));
        }
        // The F723 clocks a transfer every millisecond, or (`on_demand`, as `app/src/steno.rs` does) only when it has
        // something to send or the brain's line asks
        // The brain's line: pulled while its slave is armed and its link has a frame that wants out (`main.rs` looks
        // at it every pass of its wait loop)
        self.irq = self.armed.is_some() && self.session.link.wants_irq();
        let clocks = !self.on_demand || self.link.wants_transfer(self.ms) || self.irq;
        let mut brain_tx = [0u8; FRAME_LEN];
        let event = if clocks {
            let mut hands_tx = [0u8; FRAME_LEN];
            let was_up = self.link.alive(self.ms);
            self.link.next_frame(self.ms, &mut hands_tx);
            if was_up && !self.link.alive(self.ms) {
                self.lost += 1;
            }
            // A slave that is not armed answers nothing (the line idles)
            if let Some(frame) = self.armed.take() {
                self.received = Some(hands_tx);
                self.irq = false;
                brain_tx = frame;
            }
            let was_up = self.link.alive(self.ms);
            let event = self.link.on_frame(self.ms, &brain_tx);
            if was_up && !self.link.alive(self.ms) {
                self.lost += 1;
            }
            event
        } else {
            Event::None
        };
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
            Event::SendEarly { stroke, send, rule } => {
                self.keys
                    .send_early(&mut self.link, stroke, send, rule, self.ms);
            }
            _ => {}
        }
        self.tagteam.on_event(&mut self.link, &event, self.ms);
        self.keymux_step();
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
            self.typed_at = self.ms;
        }
        self.last = *r;
    }

    fn wait(&mut self, ms: u32) {
        for _ in 0..ms {
            self.step();
        }
    }

    /// Nothing left to do: the brain free and idle, nothing on its way either way.
    fn quiet(&self) -> bool {
        self.ms >= self.free_at
            && !self.brain.reading_slow()
            && self.session.link.pending() == 0
            && self.link.pending() == 0
            && self.received.is_none()
            && self.typer.idle()
            && self.keymux.as_ref().is_none_or(|k| k.due.is_empty())
    }

    /// From the last stroke's keys all up to its last character typed, ms (0: it typed nothing after).
    const fn settle_ms(&self) -> u32 {
        self.typed_at.saturating_sub(self.up_at)
    }

    /// Board keys that make `bits`, one a bit (`None`: a bit no key has).
    fn keys_of(bits: u32) -> Option<Vec<usize>> {
        (0..32)
            .filter(|b| bits & (1 << b) != 0)
            .map(|b| (0..NUM_KEYS).find(|&key| StenoMap::LYK.bits(key) == 1 << b))
            .collect()
    }

    fn set(&mut self, keys: &[usize], down: bool) {
        for &key in keys {
            self.held[key] = down;
            self.wait(10);
        }
    }

    /// Strike each stroke as a typist does (keys down and up, the next one 40 ms later, however busy the brain is),
    /// then wait for everything to be typed.
    fn strike(&mut self, strokes: &[Vec<usize>]) -> &str {
        for keys in strokes {
            self.set(keys, true);
            self.set(keys, false);
            self.up_at = self.ms;
            self.wait(40);
        }
        let mut waited = 0;
        while !self.quiet() && waited < 10_000 {
            self.step();
            waited += 1;
        }
        &self.screen
    }

    /// A fresh start: the brain forgets the text, the screen is cleared.
    fn fresh(&mut self) {
        self.brain.reset();
        self.screen.clear();
    }
}

/// The keys by id, pressed together and let go: the stroke the keyboard chip sends.
fn chord(ids: &[&str]) -> u32 {
    let mut c = Capture::new(StenoMap::LYK);
    let keys: Vec<usize> = ids
        .iter()
        .map(|id| key_index(id).expect("a key id"))
        .collect();
    for (i, &key) in keys.iter().enumerate() {
        assert!(c.press_at(key, i as u32));
    }
    let mut stroke = None;
    for (i, &key) in keys.iter().enumerate() {
        let up = c.release_at(key, 100 + i as u32);
        stroke = stroke.or(up);
    }
    stroke.expect("a stroke")
}

#[test]
fn a_slice_fits_the_f723s_patience() {
    // The F723 resends a stroke every PATIENT_RESEND_MS to a busy brain, PATIENT_TRIES times, and calls it lost after
    // PATIENT_LOST_MS: the longest the brain is away from the link for the solver (a stroke's first reading, then a
    // slice at a time) must end well inside both. The whole of a slow stroke may take longer: the link is served
    // in between
    let worst_ms = (SOLVER_BUDGET_US + SOLVER_SLICE_US) / 1000;
    const { assert!(SOLVER_SLOW_BUDGET_US >= 20 * SOLVER_SLICE_US) };
    assert!(worst_ms + 200 < u64::from(PATIENT_RESEND_MS) * u64::from(PATIENT_TRIES));
    assert!(worst_ms + 200 < u64::from(PATIENT_LOST_MS));
}

#[test]
fn the_keys_of_city_are_lyks_stwi() {
    // A, W, D and the two right thumbs, as the owner strikes it
    let bits = chord(&["R4C2", "R3C3", "R4C4", "T3", "T4"]);
    assert_eq!(Layout::lyk().render_stroke(bits), "STWEU");
    assert_eq!(Layout::lyk().parse_stroke("STW-EU"), Some(bits));
}

fn city_keys() -> Vec<Vec<usize>> {
    vec![
        ["R4C2", "R3C3", "R4C4", "T3", "T4"]
            .iter()
            .map(|id| key_index(id).unwrap())
            .collect(),
    ]
}

#[test]
fn city_typed_on_the_board_is_city() {
    let Some((lex, dict)) = images() else {
        eprintln!("skipped: LYK_LEXICON and LYK_DICT not set");
        return;
    };
    // One budget and no second reading: its 30 ms run out inside the stroke, and the keys are read back as sounds
    // (every time before the solver kept a walk cut short; now the same run struck again goes on from it)
    let mut old = Board::new(brain(lex, dict, Clock::OneBudget));
    for _ in 0..3 {
        old.strike(&city_keys());
    }
    assert!(old.screen.starts_with("stwih "), "{}", old.screen);
    // Read again with more time once its ack is out: city, every time, and the F723 never lost the brain
    let mut b = Board::new(brain(lex, dict, Clock::Board));
    for _ in 0..3 {
        b.strike(&city_keys());
    }
    assert_eq!(b.screen, "city city city");
    assert_eq!(b.lost, 0);
    assert!(
        b.brain.read_again >= 1,
        "the first reading ran out: read again"
    );
    assert_eq!(b.brain.read_again_late, 0);
    // The reference: no deadline at all
    let mut r = Board::new(brain(lex, dict, Clock::None));
    for _ in 0..3 {
        r.strike(&city_keys());
    }
    assert_eq!(r.screen, "city city city");
}

/// A stroke of the board's add window that the solver is still reading, others and a typed letter waiting behind it, and
/// Esc: the window closes now, all of it, and nothing more comes of those strokes.
#[test]
fn esc_does_not_wait_for_a_stroke_the_window_still_reads() {
    use steno_brain_core::link::{BrainLink, Out};
    let Some((lex, _)) = images() else {
        eprintln!("skipped: LYK_LEXICON and LYK_DICT not set");
        return;
    };
    let city = Layout::lyk().parse_stroke("STWEU").expect("a stroke");
    let mut dict = steno_engine::dict::Builder::new();
    dict.add_table([(vec![1], "{:add_translation}".into())]);
    let image: &'static [u8] = Box::leak(dict.finish(1).into_boxed_slice());
    for behind in 0..3 {
        let mut b = brain(lex, image, Clock::Board);
        let mut link = BrainLink::new();
        b.stroke(&mut link, 1, 1, 0, 0);
        assert!(b.prompt().is_some());
        let mut seq = 2;
        // Strokes until one is not read at its first go
        while !b.busy() && seq < 40 {
            b.stroke(&mut link, seq, city | 1 << (seq % 22), 0, 0);
            seq += 1;
        }
        assert!(b.busy(), "a stroke the solver needs long for");
        for _ in 0..behind {
            b.stroke(&mut link, seq, city, 0, 0);
            seq += 1;
        }
        b.keys(&mut link, "\u{1b}");
        assert!(b.prompt().is_none() && !b.busy(), "{behind} behind it");
        // What is on screen by what was queued: nothing
        let mut screen = String::new();
        for out in link.take_queued() {
            if let Out::Output {
                backspaces, text, ..
            } = out
            {
                for _ in 0..backspaces {
                    assert!(screen.pop().is_some(), "the application's text");
                }
                screen.push_str(&text);
            }
        }
        assert_eq!(screen, "");
    }
}

/// The same with Enter pressed behind the stroke still read, and a stroke after that: Enter was the end of the window, so
/// the stroke after it is typed as ever (and the Esc after that is not the window's).
#[test]
fn a_stroke_after_a_waiting_enter_is_kept() {
    use steno_brain_core::link::{BrainLink, Out};
    use steno_protocol::link::keys;
    let Some((lex, _)) = images() else {
        eprintln!("skipped: LYK_LEXICON and LYK_DICT not set");
        return;
    };
    let stroke = |s: &str| Layout::lyk().parse_stroke(s).expect("a stroke");
    let mut dict = steno_engine::dict::Builder::new();
    dict.add_table([
        (vec![1], "{:add_translation}".into()),
        (vec![stroke("KAT")], "cat".into()),
    ]);
    let image: &'static [u8] = Box::leak(dict.finish(1).into_boxed_slice());
    let mut b = brain(lex, image, Clock::Board);
    let mut link = BrainLink::new();
    for (seq, bits) in [(1, 1), (2, stroke("KAT")), (3, 1)] {
        b.stroke(&mut link, seq, bits, 0, 0);
    }
    assert!(b.text_entry(), "the translation");
    let mut seq = 4;
    while !b.busy() && seq < 40 {
        b.stroke(&mut link, seq, stroke("STWEU") | 1 << (seq % 22), 0, 0);
        seq += 1;
    }
    assert!(b.busy(), "a stroke the solver needs long for");
    b.stroke(&mut link, seq, stroke("STWEU"), 0, 0);
    b.keys(&mut link, &keys::CONFIRM.to_string());
    b.stroke(&mut link, seq + 1, stroke("KAT"), 0, 0);
    b.keys(&mut link, &keys::ESCAPE.to_string());
    assert!(b.prompt().is_none(), "closed at once");
    while b.reading_slow() {
        b.read_slow(&mut link, 0);
    }
    let mut screen = String::new();
    for out in link.take_queued() {
        if let Out::Output {
            backspaces, text, ..
        } = out
        {
            for _ in 0..backspaces {
                assert!(screen.pop().is_some(), "the application's text");
            }
            screen.push_str(&text);
        }
    }
    assert_eq!(screen.trim(), "cat");
    assert!(b.take_save().is_none(), "Esc: nothing is saved");
}

/// lyk's backups (outline -> word, the words its rules make outlines for that no dictionary holds: the solver's), every
/// `step`th, as lyk's notation reads them.
fn runs(dict: &'static [u8], step: usize) -> Option<Vec<Vec<u32>>> {
    let text = std::fs::read_to_string(std::env::var("RUNS").ok()?).ok()?;
    let notation = PackedDict::open(dict, false).ok()?.notation(Layout::lyk());
    Some(
        text.lines()
            .step_by(step.max(1))
            .filter_map(|line| {
                let (outline, _) = line.trim().strip_prefix('"')?.split_once("\": \"")?;
                notation.parse_strokes(outline)
            })
            .collect(),
    )
}

#[test]
fn solver_words_typed_on_the_board_match_the_full_reading() {
    let Some((lex, dict)) = images() else {
        eprintln!("skipped: LYK_LEXICON and LYK_DICT not set");
        return;
    };
    let step = std::env::var("STEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(700);
    let Some(runs) = runs(dict, step) else {
        eprintln!("skipped: RUNS not set");
        return;
    };
    let mut board = Board::new(brain(lex, dict, Clock::Board));
    let mut reference = Board::new(brain(lex, dict, Clock::None));
    let (mut compared, mut no_keys, mut differ, mut strokes) = (0usize, 0usize, 0usize, 0usize);
    for run in &runs {
        let Some(keys) = run
            .iter()
            .map(|&s| Board::keys_of(s))
            .collect::<Option<Vec<_>>>()
        else {
            no_keys += 1;
            continue;
        };
        board.fresh();
        reference.fresh();
        let want = reference.strike(&keys).to_owned();
        let got = board.strike(&keys).to_owned();
        compared += 1;
        strokes += keys.len();
        if got != want {
            differ += 1;
            if differ <= 20 {
                eprintln!(
                    "differs: {} -> board {got:?}, full reading {want:?}",
                    Layout::lyk().render_strokes(run)
                );
            }
        }
    }
    println!(
        "runs {compared} ({strokes} strokes, {no_keys} with a key the board lacks), differ {differ}; read again {}, \
         of those out of time again {}; longest the brain was busy {} ms; brain lost {} times",
        board.brain.read_again, board.brain.read_again_late, board.longest_busy, board.lost
    );
    assert!(compared > 0);
    assert_eq!(board.lost, 0);
    assert_eq!(differ, 0);
}

#[test]
fn strokes_read_ahead_type_what_they_type_read_when_they_come() {
    // The keyboard chip tells the brain of a chord when its first key comes up; the brain reads that stroke on the
    // time until the last key is up (`Brain::read_ahead`), for as many goes as there is time, sometimes none,
    // sometimes for a chord that then becomes another stroke. What is typed must not know
    let Some((lex, dict)) = images() else {
        eprintln!("skipped: LYK_LEXICON and LYK_DICT not set");
        return;
    };
    let step = std::env::var("STEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(700);
    let Some(runs) = runs(dict, step) else {
        eprintln!("skipped: RUNS not set");
        return;
    };
    let mut reference = brain(lex, dict, Clock::None);
    let mut ahead = {
        let model = steno_solver::Model::open_whole(lex, false).expect("the lexicon opens");
        let mut solver = Solver::new(Some(model));
        solver.clock = Some((brain_us as fn() -> u64, SOLVER_BUDGET_US));
        solver.slow_budget = Some(SOLVER_SLICE_US);
        solver.ahead_budget = Some(SOLVER_AHEAD_US);
        Brain::new(
            PackedDict::open(dict, false).expect("the dictionary opens"),
            solver,
        )
    };
    let (mut a, mut b) = (
        steno_brain_core::link::BrainLink::new(),
        steno_brain_core::link::BrainLink::new(),
    );
    let mut rng = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    let (mut strokes, mut differ) = (0usize, 0usize);
    for run in runs.iter().take(400) {
        for (i, &bits) in run.iter().enumerate() {
            // Now and then the chord told of is not the stroke that comes (a key more went down after the first up)
            let told = if next() % 8 == 0 {
                bits ^ 1 << (next() % 20)
            } else {
                bits
            };
            if told != 0 {
                ahead.read_ahead(told);
            }
            for _ in 0..next() % 5 {
                if !ahead.reading_slow() {
                    break;
                }
                ahead.read_slow(&mut b, 0);
            }
            assert_eq!(
                b.take_queued(),
                Vec::new(),
                "a stroke read ahead types nothing"
            );
            reference.stroke(&mut a, i as u16, bits, 0, 0);
            ahead.stroke(&mut b, i as u16, bits, 0, 0);
            while ahead.reading_slow() {
                ahead.read_slow(&mut b, 0);
            }
            strokes += 1;
            differ += usize::from(a.take_queued() != b.take_queued());
        }
        reference.reset();
        ahead.reset();
    }
    assert!(strokes > 0);
    assert!(ahead.read_ahead > 0, "strokes were read ahead");
    assert_eq!(differ, 0, "of {strokes} strokes");
}

/// Race boards against the brain alone: `(board, keymux)` for each kind of keymux.
fn race_board(lex: &'static [u8], dict: &'static [u8], kind: Race) -> Board {
    let brain = brain(lex, dict, Clock::Board);
    let mut b = match kind {
        Race::Alone => Board::new(brain),
        Race::Answers(delay) => {
            let blob = steno_solver::Model::blob_id(lex).unwrap();
            Board::racing(brain, lex, Keymux::new(lex, blob, delay, false))
        }
        Race::Silent => {
            let blob = steno_solver::Model::blob_id(lex).unwrap();
            Board::racing(brain, lex, Keymux::new(lex, blob, 0, true))
        }
        Race::OtherBlob => {
            let blob = steno_solver::Model::blob_id(lex).unwrap();
            Board::racing(brain, lex, Keymux::new(lex, blob ^ 1, 3, false))
        }
    };
    // The F723's link task as it runs: a transfer only when one is due or the brain's line asks
    b.on_demand = true;
    b
}

/// Which keymux a race board has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Race {
    /// None: the brain alone (keymux not there)
    Alone,
    /// Answers every question this many ms after it came off the board
    Answers(u32),
    /// Agreed to the race, never answers
    Silent,
    /// Answers from another blob (one lexicon push behind)
    OtherBlob,
}

#[test]
fn city_raced_against_keymux_is_city_and_comes_sooner() {
    let Some((lex, dict)) = images() else {
        eprintln!("skipped: LYK_LEXICON and LYK_DICT not set");
        return;
    };
    let mut alone = race_board(lex, dict, Race::Alone);
    let mut raced = race_board(lex, dict, Race::Answers(4));
    let (mut slow, mut fast) = (0, 0);
    for _ in 0..3 {
        alone.fresh();
        raced.fresh();
        alone.strike(&city_keys());
        raced.strike(&city_keys());
        assert_eq!(raced.screen, alone.screen);
        slow += alone.settle_ms();
        fast += raced.settle_ms();
    }
    assert_eq!(raced.screen, "city");
    let s = raced.brain.race_stats;
    println!(
        "city: brain alone {slow} ms, raced {fast} ms over 3 strokes; {} questions, keymux first {}, brain first {}, \
         checked {} mismatches {}",
        s.offloaded, s.keymux_first, s.brain_first, s.verified, s.mismatches
    );
    assert!(s.offloaded >= 1 && s.keymux_first >= 1, "{s:?}");
    assert_eq!(s.mismatches, 0);
    assert_eq!(raced.lost, 0);
    assert!(fast < slow, "raced {fast} ms, alone {slow} ms");
}

/// The steno-diff of the race: lyk's backups struck on a racing board, on one whose keymux never answers, on one
/// whose keymux reads another blob, and on the brain alone, each against the full reading. Zero differences, the
/// brain never lost, no mismatch; and the time from the last key up to the last character typed, by kind.
#[test]
fn raced_words_type_what_the_brain_alone_types() {
    let Some((lex, dict)) = images() else {
        eprintln!("skipped: LYK_LEXICON and LYK_DICT not set");
        return;
    };
    let step = std::env::var("STEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(700);
    let Some(runs) = runs(dict, step) else {
        eprintln!("skipped: RUNS not set");
        return;
    };
    let delay = std::env::var("RACE_DELAY_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(4);
    let kinds = [
        Race::Alone,
        Race::Answers(delay),
        Race::Silent,
        Race::OtherBlob,
    ];
    let mut boards: Vec<Board> = kinds.iter().map(|&k| race_board(lex, dict, k)).collect();
    let mut reference = Board::new(brain(lex, dict, Clock::None));
    let mut differ = [0usize; 4];
    let mut settle: [Vec<u32>; 4] = Default::default();
    let mut compared = 0usize;
    for run in &runs {
        let Some(keys) = run
            .iter()
            .map(|&s| Board::keys_of(s))
            .collect::<Option<Vec<_>>>()
        else {
            continue;
        };
        reference.fresh();
        let want = reference.strike(&keys).to_owned();
        for (i, b) in boards.iter_mut().enumerate() {
            b.fresh();
            let got = b.strike(&keys).to_owned();
            differ[i] += usize::from(got != want);
            settle[i].push(b.settle_ms());
        }
        compared += 1;
    }
    assert!(compared > 0);
    for (i, kind) in kinds.iter().enumerate() {
        let b = &boards[i];
        let t = &mut settle[i];
        t.sort_unstable();
        let mean = t.iter().map(|&v| u64::from(v)).sum::<u64>() / t.len().max(1) as u64;
        let at = |p: usize| t[(t.len() - 1) * p / 100];
        let s = b.brain.race_stats;
        println!(
            "{kind:?}: {compared} runs, differ {}, last key up to typed: mean {mean} ms, p50 {} p95 {} max {} ms; \
             questions {}, keymux first {}, brain first {}, timeouts {}, refused {}, declined {}, unsent {}, checked \
             {} mismatches {}; brain lost {}",
            differ[i],
            at(50),
            at(95),
            at(100),
            s.offloaded,
            s.keymux_first,
            s.brain_first,
            s.timeouts,
            s.refused,
            s.declined,
            s.unsent,
            s.verified,
            s.mismatches,
            b.lost
        );
        assert_eq!(differ[i], 0, "{kind:?}: typed output differs");
        assert_eq!(b.lost, 0, "{kind:?}");
        assert_eq!(s.mismatches, 0, "{kind:?}");
    }
    let raced = boards[1].brain.race_stats;
    assert!(
        raced.keymux_first > 0,
        "keymux answered first at least once"
    );
    assert_eq!(
        boards[3].brain.race_stats.keymux_first, 0,
        "another blob is never typed"
    );
    assert!(boards[3].brain.race_stats.refused > 0);
}
