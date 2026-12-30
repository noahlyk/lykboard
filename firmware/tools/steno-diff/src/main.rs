//! The board's steno against keymux's, stroke for stroke.
//!
//! keymux's translator is built exactly as `keymux steno read` builds it from a config (its dictionaries in their
//! priority order, its plugins compiled to WebAssembly: lyk's solver, sticky `+`, outline join); the brain's is
//! built as the brain builds it (`steno-dict-pack`'s image of the same folder, the flat lexicon, brain-core's
//! `Brain` and `Solver`). Every stroke goes to both and what each asks of the keyboard (backspaces, text, key
//! combinations, engine commands) is compared. Key combinations are compared as keymux's key events.
//!
//! ```text
//! cd firmware/tools/steno-diff && cargo build --release
//! target/release/steno-diff CONFIG_DIR LEXICON MODE [COUNT] [SEED]
//! ```
//!
//! - `CONFIG_DIR`: a copy of `~/.config/keymux` holding `config.ron` and `steno/` (never the live one: keymux caches
//!   compiled plugins under `steno/.cache` of a folder that is not `~/.config/keymux`). Needs the
//!   `wasm32-unknown-unknown` target for the plugins.
//! - `LEXICON`: `steno-lexicon-pack`'s image of the folder's `05-lyk-solver.bin`.
//! - `MODE`:
//!   - `dict`: every entry keymux has in force, looked up on the board (missing, different, board-only).
//!   - `stream`: `COUNT` random sequences: dictionary entries, metas and macros (a fifth), `*`, words then `+` runs,
//!     fresh solver runs (some with `ə`), number strokes, random strokes.
//!   - `metas`: each meta or macro entry in turn, `COUNT` sequences, between words, `*` and other metas.
//!   - `solver`: lyk's backups (`RUNS=out/lyk/02-lyk-backups.json`, every `STEP`th, default 97), each run after a
//!     word or alone; `SCHWA=1` adds the vowel key to each run's first stroke.
//!   - `firstup`: `COUNT` timelines of keys going down and up at their own times (taps, a held base with keys tapped
//!     and rolled, an exempt key up first, double taps held, random keys), on keymux's whole engine and on the board
//!     with time: the strokes sent, when, and what the host got (`src/firstup.rs`; `LATE_MS`, `ONLY`, `SHOW=1`,
//!     `TRACE=N`).
//! - `BOARD=1` (any mode): the brain's side runs as the board runs it, not straight into its translator: each stroke
//!   is struck on the board's keys (lyk's map, `steno_hands::capture`: the bits the keyboard chip sends), goes to
//!   `Brain::stroke` and comes back as the link's frames, and the solver has the brain's own budgets
//!   (`SOLVER_BUDGET_US`, a stroke that runs out read again with `SOLVER_SLOW_BUDGET_US`) on a clock that is this
//!   machine's time times `SLOWDOWN` (default 60, the ESP32-S3's estimated 50-70). Without it the brain's solver never
//!   runs out of time, which hid the board typing `STWI` as "stwih" (2026-12-28). keymux's translator hands some
//!   commands to its engine, which the board's engine runs itself: `{:outline:last}` and `{:surround:once:...}` are
//!   run on keymux's side as its engine runs them (`KeymuxCommands`) and what both type is compared;
//!   `{:add_translation}` and `{:lookup}` open a window in keymux and type a prompt on the board
//!   (`brain-core/src/prompt.rs`), counted apart; any other command the board runs with nothing typed stops the
//!   sequence there.
//!
//! - `TYPED=1` (any mode but `dict`): what reaches the host, key by key. Each sequence is struck on the board's keys
//!   through the whole chain with time (`brain-core/tests/sim`: scan, the SPI link, the brain's loop busy for what its
//!   work costs, its solver's budgets on a clock where every deadline check costs `CHECK_US` (default 2100: a desktop
//!   core's 35 us times 60), the typer's paced reports, a USB endpoint a Linux host polls every millisecond) and the
//!   keys the host saw (every backspace, every character, `Ctrl+Shift+U` for what US QWERTY lacks, key combinations)
//!   and its screen are held to what keymux's translator asked for; a key held long enough to repeat, a report
//!   written over, a dropped stroke and a lost brain count too. `EVERY_MS` (default 180) is the time from one
//!   stroke to the next, `HOLD_MS` (50) how long its keys are held. Prints the stroke-to-typed latency (last key up
//!   to the last report of its typing taken by the host) at p50 / p90 / p95 / p99 / max. The brain is kept from one
//!   sequence to the next (restarted in between), so its solver remembers runs as the board's does while it runs
//!   (`MEMO_RUNS`); `NO_MEMO=1` turns that off, `WARM1=1` asks every stroke of a sequence alone first (what a host-made
//!   table of single-stroke runs would be worth), and `PASSES=N` (`solver` mode) goes through the runs N times.
//!
//! A sequence stops at its first difference (printed with its strokes, up to 60), so the counts are sequences that
//! differ. Prints aggregates, outlines and the two outputs of a difference; nothing is written anywhere.

#![allow(
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

/// The whole keyboard with time and a host (`TYPED=1`): the same simulation `brain-core`'s `tests/typed.rs` runs.
#[path = "../../../brain-core/tests/sim/mod.rs"]
mod sim;

mod firstup;

use keymux::steno::answer::EngineSetup;
use keymux::steno::translate::{OutputOp as KOp, StenoOutput, Translator as KTranslator};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;
use std::time::Instant;
use steno_brain_core::link::BrainLink;
use steno_brain_core::steno::{
    Brain, SOLVER_BUDGET_US, SOLVER_SLICE_US, SOLVER_SLOW_BUDGET_US, Solver,
};
use steno_engine::dict::{META, PackedDict};
use steno_engine::layout::{Layout, UNDO_STROKE};
use steno_engine::translate::OutputOp as BOp;
use steno_hands::capture::{Capture, StenoMap};
use steno_protocol::link::{self as wire, CommandKind, FRAME_LEN, Header, Message};

const JOIN: u32 = 1 << 23;
const SCHWA: u32 = 1 << 24;
const NUMBER: u32 = 1 << 22;
const STAR: u32 = 1 << 9;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Op {
    Back(usize),
    Text(String),
    Keys(String),
    Command(String),
}

/// Text after text is one text, backspaces after backspaces one count, as keymux's `StenoOutput::from_ops` has it.
fn merge(ops: impl IntoIterator<Item = Op>) -> Vec<Op> {
    let mut out: Vec<Op> = Vec::new();
    for op in ops {
        match (out.last_mut(), op) {
            (Some(Op::Text(a)), Op::Text(b)) => a.push_str(&b),
            (Some(Op::Back(a)), Op::Back(b)) => *a += b,
            (_, Op::Text(t)) if t.is_empty() => {}
            (_, Op::Back(0)) => {}
            (_, op) => out.push(op),
        }
    }
    out
}

fn keymux_ops_of(ops: Vec<KOp>) -> Vec<Op> {
    merge(ops.into_iter().map(|op| match op {
        KOp::Backspaces(n) => Op::Back(n),
        KOp::Text(t) => Op::Text(t),
        KOp::Keys(k) => Op::Keys(format!("{k:?}")),
        KOp::Command(c) => Op::Command(c),
    }))
}

fn board_ops(ops: Vec<BOp>) -> Vec<Op> {
    merge(ops.into_iter().map(|op| match op {
        BOp::Backspaces(n) => Op::Back(n),
        BOp::Text(t) => Op::Text(t),
        BOp::Combo(c) => Op::Keys(match keymux::steno::keycombo::key_events(&c) {
            Ok(k) => format!("{k:?}"),
            Err(e) => format!("unparsed {c}: {e}"),
        }),
        BOp::Command(c) => Op::Command(c),
    }))
}

fn shape(ops: &[Op]) -> String {
    ops.iter()
        .map(|o| match o {
            Op::Back(_) => 'B',
            Op::Text(_) => 'T',
            Op::Keys(_) => 'K',
            Op::Command(_) => 'C',
        })
        .collect()
}

/// The commands keymux's engine (`StenoEngine::run_commands`) runs on what its translator typed, which the board's
/// engine runs itself: `{:outline:last}` (`:keys` too) types the last translation's outline as a word, written as its
/// tape line was, and `{:surround:once:OPEN:CLOSE}` arms the marks for the next text. `BOARD=1` runs them on keymux's
/// translator as its engine does, so what both type is held to the same text. Other commands are left in the output.
struct KeymuxCommands<'a> {
    notation: &'a keymux::steno::notation::Notation,
    layout: &'a keymux::steno::layout::Layout,
    /// The last translation's strokes and how they split, as `StenoEngine::split_of_last` keeps them after a stroke
    /// that is not a command or a transparent one
    last_display: Option<(Vec<u32>, Vec<Option<keymux::steno::notation::Split>>)>,
}

impl KeymuxCommands<'_> {
    /// After a stroke keymux's translator took: what `{:outline:last}` would write the last outline as.
    fn after_stroke(&mut self, t: &KTranslator, ops: &[KOp]) {
        let command_only = !ops.is_empty() && ops.iter().all(|op| matches!(op, KOp::Command(_)));
        if t.was_transparent() || command_only || self.notation.is_plain() {
            return;
        }
        let strokes = t.last_outline();
        self.last_display = (!strokes.is_empty()).then(|| {
            let splits =
                keymux::steno::preview::splits_of(self.notation, &strokes, t.plugin_groups());
            (strokes, splits)
        });
    }

    /// The ops of a stroke with the commands keymux's engine runs run, and whether a wrap was armed.
    fn run(&self, t: &mut KTranslator, ops: Vec<KOp>) -> (Vec<KOp>, bool) {
        use keymux::steno::outline_control::{Style, Verb, verb_of};
        let (mut rest, mut wrapped) = (Vec::new(), false);
        for op in ops {
            let KOp::Command(command) = op else {
                rest.push(op);
                continue;
            };
            let outline = command.strip_prefix("outline_control:").and_then(verb_of);
            if let Some((Verb::Last, style, _)) = outline {
                let strokes = t.last_outline();
                if strokes.is_empty() {
                    continue;
                }
                let text = if style == Style::Keys {
                    keymux::steno::notation::Notation::plain(self.layout.clone())
                        .render_strokes(&strokes)
                } else {
                    self.render_display(&strokes)
                };
                rest.extend(
                    t.type_text(&text)
                        .map_or_else(Vec::new, StenoOutput::into_ops),
                );
            } else if let Some(surround) = command.strip_prefix("surround:").and_then(surround_once)
            {
                t.arm_surround(&surround);
                wrapped = true;
            } else {
                rest.push(KOp::Command(command));
            }
        }
        (rest, wrapped)
    }

    /// `StenoEngine::render_display` for the last outline.
    fn render_display(&self, strokes: &[u32]) -> String {
        let n = self.notation;
        if n.is_plain() || n.outline_override(strokes).is_some() {
            return n.render_strokes(strokes);
        }
        let splits = self
            .last_display
            .as_ref()
            .filter(|(shown, _)| shown == strokes)
            .map_or_else(
                || keymux::steno::preview::splits_of(n, strokes, None),
                |(_, splits)| splits.clone(),
            );
        strokes
            .iter()
            .zip(&splits)
            .map(|(&bits, split)| {
                n.render_stroke_pieces_split(bits, split.as_deref())
                    .into_iter()
                    .map(|piece| piece.text)
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("/")
    }
}

/// The marks of a `surround:once:OPEN:CLOSE` command's argument (`once:OPEN:CLOSE`), as keymux's `meta::surround_once`
/// reads them (`\:` and `\\` escaped, one mark for both sides when there is no CLOSE).
fn surround_once(args: &str) -> Option<keymux::steno::action::Surround> {
    let (kind, rest) = args.split_once(':')?;
    if !kind.trim().eq_ignore_ascii_case("once") {
        return None;
    }
    let mut parts = vec![String::new()];
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let part = parts.last_mut()?;
                match chars.next() {
                    Some(escaped @ (':' | '\\')) => part.push(escaped),
                    Some(other) => {
                        part.push('\\');
                        part.push(other);
                    }
                    None => part.push('\\'),
                }
            }
            ':' => parts.push(String::new()),
            other => parts.last_mut()?.push(other),
        }
    }
    let (open, close) = match parts.as_slice() {
        [open] => (open.clone(), open.clone()),
        [open, close] => (open.clone(), close.clone()),
        _ => return None,
    };
    (!open.is_empty() || !close.is_empty())
        .then_some(keymux::steno::action::Surround { open, close })
}

/// The board's own windows for keymux's (`brain-core`'s `prompt_kind`): `{:add_translation}` and `{:lookup}`, which
/// keymux opens a window for and the board, with no screen, types a prompt for (`brain-core/src/prompt.rs`).
fn board_window(command: &str) -> bool {
    matches!(
        command,
        "add_translation"
            | "lookup"
            | "overlay_control:lookup:open"
            | "overlay_control:lookup:toggle"
    )
}

struct Rng(u64);

impl Rng {
    const fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    const fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
    /// Some keys of both hands, without `#` and `*`.
    const fn keys(&mut self) -> u32 {
        (self.next() as u32) & (self.next() as u32) & 0x3F_FFFF & !NUMBER & !STAR
    }
}

/// The brain's clock on this machine: its time since the start times [`SLOWDOWN`], in microseconds.
static SLOWDOWN: AtomicU64 = AtomicU64::new(60);
static START: OnceLock<Instant> = OnceLock::new();

fn board_us() -> u64 {
    let since = START.get_or_init(Instant::now).elapsed().as_micros() as u64;
    since * SLOWDOWN.load(Ordering::Relaxed)
}

/// The board's key for a stroke bit (lyk's map), the first key that has it.
fn board_key(bit: u32) -> Option<usize> {
    (0..steno_common::keytable::NUM_KEYS).find(|&key| StenoMap::LYK.bits(key) == 1 << bit)
}

/// The stroke the keyboard chip sends for the keys that make `bits`: pressed in key order, let go in the same order
/// (`None`: a key the board does not have).
fn struck(bits: u32) -> Option<u32> {
    let keys: Vec<usize> = (0..32)
        .filter(|b| bits & (1 << b) != 0)
        .map(board_key)
        .collect::<Option<_>>()?;
    let mut capture = Capture::new(StenoMap::LYK);
    for (i, &key) in keys.iter().enumerate() {
        capture.press_at(key, i as u32);
    }
    let mut stroke = None;
    for (i, &key) in keys.iter().enumerate() {
        let up = capture.release_at(key, 1000 + i as u32);
        stroke = stroke.or(up);
    }
    stroke
}

/// The brain's side as the board runs it (`BOARD=1`).
struct BoardPath {
    link: BrainLink,
    seq: u16,
    /// Strokes the board's keys cannot strike, and strokes whose keys made other bits
    no_keys: usize,
    other_bits: usize,
}

impl BoardPath {
    /// What the brain sent for a stroke: every frame read and acknowledged, as the F723 does.
    fn drain(&mut self) -> Vec<Op> {
        let mut ops = Vec::new();
        let mut guard = 0;
        while self.link.pending() > 0 && guard < 10_000 {
            guard += 1;
            let mut frame = [0u8; FRAME_LEN];
            self.link.next_frame(0, &mut frame);
            let Ok((header, message)) = wire::decode(&frame) else {
                break;
            };
            match message {
                Message::Output {
                    backspaces, text, ..
                } => {
                    ops.push(Op::Back(usize::from(backspaces)));
                    ops.push(Op::Text(String::from_utf8_lossy(text).into_owned()));
                }
                Message::Command { kind, text, .. } => {
                    let text = String::from_utf8_lossy(text).into_owned();
                    ops.push(if kind == CommandKind::KeyCombo {
                        Op::Keys(match keymux::steno::keycombo::key_events(&text) {
                            Ok(k) => format!("{k:?}"),
                            Err(e) => format!("unparsed {text}: {e}"),
                        })
                    } else {
                        Op::Command(text)
                    });
                }
                _ => {}
            }
            let mut ack = [0u8; FRAME_LEN];
            let _ = Message::Heartbeat { uptime_ms: 0 }.encode(
                Header {
                    seq: 0,
                    ack: header.seq,
                    flags: 0,
                },
                &mut ack,
            );
            let _ = self.link.on_frame(0, &ack);
        }
        merge(ops)
    }
}

/// Both translators and what they found.
struct Diff<'a> {
    keymux: KTranslator,
    fresh: KTranslator,
    brain: Brain<'static>,
    layout: &'a keymux::steno::layout::Layout,
    sequences: usize,
    strokes: usize,
    differ: usize,
    shown: usize,
    kinds: BTreeMap<String, usize>,
    board: Option<BoardPath>,
    typed: Option<Typed>,
    /// What keymux's engine does with its translator's commands (`BOARD=1`)
    commands: KeymuxCommands<'a>,
}

/// `TYPED=1`: what the sim needs to build a fresh board per sequence, and what it found.
struct Typed {
    dict: &'static [u8],
    lexicon: &'static [u8],
    timing: sim::Timing,
    strike: sim::Strike,
    latencies: Vec<u64>,
    longest_busy_us: u64,
    faults: sim::Faults,
    /// Sequences with a stroke the board's keys cannot strike, and those cut at an engine command
    no_keys: usize,
    cut: usize,
    /// The brain, kept from one sequence to the next (restarted in between, as a new session: its solver keeps what it
    /// remembers, as the board's does while it runs)
    brain: Option<Brain<'static>>,
}

/// A keymux key (evdev code) as a keyboard-page HID usage (Linux's `hid_keyboard` table, inverted).
fn usage_of(evdev: u16) -> Option<u8> {
    const TABLE: [u16; 0x74] = [
        0, 0, 0, 0, 30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20,
        22, 47, 17, 45, 21, 44, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 28, 1, 14, 15, 57, 12, 13, 26, 27,
        43, 0, 39, 40, 41, 51, 52, 53, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 87, 88, 99, 70,
        119, 110, 102, 104, 111, 107, 109, 106, 105, 108, 103, 69, 98, 55, 74, 78, 96, 79, 80, 81,
        75, 76, 77, 71, 72, 73, 82, 83, 86, 127, 116, 117, 183, 184, 185, 186, 187, 188, 189, 190,
        191, 192, 193, 194,
    ];
    const MODS: [u16; 8] = [29, 42, 56, 125, 97, 54, 100, 126];
    if let Some(i) = MODS.iter().position(|&c| c == evdev) {
        return Some(0xE0 + i as u8);
    }
    TABLE
        .iter()
        .position(|&c| c == evdev && c != 0)
        .map(|u| u as u8)
}

/// The brain as `TYPED=1` builds it: its solver on the sim's clock with the brain's budgets.
fn typed_brain(dict: &'static [u8], lexicon: &'static [u8]) -> Brain<'static> {
    let model = steno_solver::Model::open_whole(lexicon, false).expect("the lexicon opens");
    let mut solver = Solver::new(Some(model));
    solver.clock = Some((sim::brain_us as fn() -> u64, SOLVER_BUDGET_US));
    if std::env::var("NO_SLOW").is_err() {
        solver.slow_budget = Some(SOLVER_SLICE_US);
    }
    if std::env::var("NO_MEMO").is_ok() {
        solver.forget_readings();
    }
    Brain::new(
        PackedDict::open(dict, false).expect("the dictionary opens"),
        solver,
    )
}

const fn typed_identity() -> steno_brain_core::session::Identity<'static> {
    steno_brain_core::session::Identity {
        caps: steno_brain_core::caps(true, true),
        slot: 0,
        blob_id: 0,
        dict_version: 1,
        fw: "sim",
        have_dict: true,
    }
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let i = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[i]
}

impl Diff<'_> {
    /// `TYPED=1`: strike `seq` on a fresh simulated board and hold what the host got to keymux's ops.
    fn run_typed(&mut self, seq: &[u32]) -> bool {
        let typed = self.typed.as_mut().expect("typed");
        self.sequences += 1;
        if seq.iter().any(|&s| sim::Sim::keys_of(s).is_none()) {
            typed.no_keys += 1;
            return true;
        }
        let mut keymux = self.fresh.clone();
        let mut want = sim::Expected::default();
        let mut struck = Vec::new();
        for &stroke in seq {
            let ops = keymux
                .stroke(stroke)
                .map_or_else(Vec::new, StenoOutput::into_ops);
            // An engine command the board's engine runs itself: what follows is its mode's, which keymux's translator
            // alone does not have
            if ops.iter().any(|op| matches!(op, KOp::Command(_))) {
                typed.cut += 1;
                break;
            }
            struck.push(stroke);
            for op in ops {
                match op {
                    KOp::Backspaces(n) => want.backspaces(n),
                    KOp::Text(t) => want.text(&t),
                    KOp::Keys(events) => {
                        let events: Vec<(u8, bool)> = events
                            .iter()
                            .filter_map(|&(key, down)| usage_of(key.code()).map(|u| (u, down)))
                            .collect();
                        want.events(&events);
                    }
                    KOp::Command(_) => {}
                }
            }
        }
        self.strokes += struck.len();
        let brain = if let Some(mut brain) = typed.brain.take() {
            brain.restart();
            brain
        } else {
            typed_brain(typed.dict, typed.lexicon)
        };
        // `WARM1=1`: every stroke of the sequence asked alone first (its readings remembered), as a table of
        // single-stroke runs made on the host would give them: what that table would be worth
        if std::env::var("WARM1").is_ok() {
            use steno_engine::translate::Reader;
            let reader = brain.engine.translator.reader();
            for &s in &struck {
                let _ = reader.read(&[s], "", None);
            }
        }
        let mut board = sim::Sim::new(
            brain,
            typed_identity(),
            typed.timing,
            sim::Inject::default(),
        );
        board.strike(&struck, typed.strike);
        let settled = board.settle(60_000_000);
        let faults = board.check();
        typed.latencies.extend(&board.latencies);
        typed.longest_busy_us = typed.longest_busy_us.max(board.longest_busy_us);
        let f = &mut typed.faults;
        f.held_too_long += faults.held_too_long;
        f.still_down += faults.still_down;
        f.overwritten += faults.overwritten;
        f.strokes_dropped += faults.strokes_dropped;
        f.brain_lost += faults.brain_lost;
        f.typer_full += faults.typer_full;
        let at = sim::first_difference(want.taps(), &board.host.taps);
        let kind = if let Some(at) = at {
            let backspaces = |taps: &[sim::Tap]| {
                taps.iter()
                    .filter(|t| matches!(t, sim::Tap::Key { usage: 0x2A, .. }))
                    .count()
            };
            let (w, g) = (backspaces(want.taps()), backspaces(&board.host.taps));
            Some(if w == g {
                format!(
                    "typed: keys differ (backspaces the same), first at tap {}",
                    at.min(9)
                )
            } else {
                format!("typed: backspaces {}", if g > w { "more" } else { "fewer" })
            })
        } else if board.host.screen != want.screen() {
            Some("typed: screen differs, keys the same".into())
        } else if !settled {
            Some("typed: never settled".into())
        } else if !faults.clean() {
            Some(format!("typed: faults {faults:?}"))
        } else {
            None
        };
        let text_board = board.host.text();
        let (read_again, read_again_late) = (board.brain.read_again, board.brain.read_again_late);
        let busy = board.busy();
        typed.brain = Some(board.brain);
        let Some(kind) = kind else {
            return true;
        };
        self.differ += 1;
        *self.kinds.entry(kind.clone()).or_default() += 1;
        if self.shown < 60 {
            self.shown += 1;
            let strokes: Vec<String> = struck
                .iter()
                .map(|&s| self.layout.render_stroke(s))
                .collect();
            println!(
                "DIFF [{kind}] {}
   keymux {:?}
   board  {:?}
   board read again {} (out of time again {}); {}",
                strokes.join(" "),
                want.text_now(),
                text_board,
                read_again,
                read_again_late,
                busy
            );
        }
        false
    }

    /// Strike `seq` on both from a fresh start; false at the first difference.
    fn run(&mut self, seq: &[u32]) -> bool {
        if self.typed.is_some() {
            return self.run_typed(seq);
        }
        self.sequences += 1;
        self.keymux = self.fresh.clone();
        self.commands.last_display = None;
        if self.board.is_some() {
            // The board's engine runs engine commands itself (an outline or wrap mode stays on): a fresh start
            // has none on
            self.brain.restart();
        } else {
            self.brain.engine.translator.start_fresh();
        }
        for (i, &stroke) in seq.iter().enumerate() {
            self.strokes += 1;
            if self.layout.render_stroke(stroke) != Layout::lyk().render_stroke(stroke) {
                *self
                    .kinds
                    .entry("strokes written differently".into())
                    .or_default() += 1;
            }
            let raw = self
                .keymux
                .stroke(stroke)
                .map_or_else(Vec::new, StenoOutput::into_ops);
            let b = match self.board.as_mut() {
                None => board_ops(self.brain.engine.translator.stroke(stroke)),
                Some(board) => {
                    let bits = if let Some(bits) = struck(stroke) {
                        if bits != stroke {
                            board.other_bits += 1;
                        }
                        bits
                    } else {
                        board.no_keys += 1;
                        stroke
                    };
                    board.seq = board.seq.wrapping_add(1);
                    self.brain.stroke(&mut board.link, board.seq, bits, 0, 0);
                    // `Session::work`: a stroke that ran out of time is read on in slices, its ack out
                    while self.brain.reading_slow() {
                        self.brain.read_slow(&mut board.link, 0);
                    }
                    board.drain()
                }
            };
            let command =
                self.board.is_some() && raw.iter().any(|op| matches!(op, KOp::Command(_)));
            // `{:add_translation}` and `{:lookup}`: keymux opens its window, the board types its prompt
            if command
                && raw
                    .iter()
                    .any(|op| matches!(op, KOp::Command(c) if board_window(c)))
                && (b.is_empty() || matches!(b.as_slice(), [Op::Text(t)] if t.ends_with("? ")))
            {
                *self
                    .kinds
                    .entry("windows the board types its prompt for (sequence stopped there)".into())
                    .or_default() += 1;
                return true;
            }
            let (ops, wrapped) = if command {
                self.commands.run(&mut self.keymux, raw)
            } else {
                (raw, false)
            };
            self.commands.after_stroke(&self.keymux, &ops);
            let k = keymux_ops_of(ops);
            let ran = command && !k.iter().any(|op| matches!(op, Op::Command(_)));
            // An engine command keymux's translator hands its engine is run by the board's engine itself: what
            // follows is that mode's, which the translator alone does not have
            if self.board.is_some()
                && k.iter().any(|op| matches!(op, Op::Command(_)))
                && b.is_empty()
            {
                *self
                    .kinds
                    .entry("engine commands the board runs itself (sequence stopped there)".into())
                    .or_default() += 1;
                return true;
            }
            if k != b {
                self.differ += 1;
                let kind = format!("{} vs {}", shape(&k), shape(&b));
                *self.kinds.entry(kind.clone()).or_default() += 1;
                if self.shown < 60 {
                    self.shown += 1;
                    let strokes: Vec<String> = seq[..=i]
                        .iter()
                        .map(|&s| self.layout.render_stroke(s))
                        .collect();
                    println!(
                        "DIFF [{kind}] {}\n   keymux {k:?}\n   board  {b:?}",
                        strokes.join(" ")
                    );
                }
                return false;
            }
            // `{:outline:last}` and `{:surround:once:...}` typed the same on both. After a wrap the sequence stops: a
            // one-shot wrap that is undone before it is used is the engine's to take back
            if ran {
                *self
                    .kinds
                    .entry("outline and wrap commands typed alike".into())
                    .or_default() += 1;
                if wrapped {
                    return true;
                }
            }
        }
        true
    }

    fn report(&self, what: &str) {
        println!(
            "{what}: sequences {}, strokes {}, sequences that differ {}",
            self.sequences, self.strokes, self.differ
        );
        if let Some(board) = &self.board {
            let reader = self.brain.engine.translator.reader();
            println!(
                "  board path: solver questions {}, out of time {}; strokes read again {}, out of time again {}; \
                 strokes the keys cannot strike {}, keys that made other bits {}",
                reader.asked.get(),
                reader.late.get(),
                self.brain.read_again,
                self.brain.read_again_late,
                board.no_keys,
                board.other_bits
            );
        }
        if let Some(t) = &self.typed {
            let mut l = t.latencies.clone();
            l.sort_unstable();
            let ms = |us: u64| us as f64 / 1000.0;
            println!(
                "  typed: strokes timed {}, stroke to typed p50 {:.1} / p90 {:.1} / p95 {:.1} / p99 {:.1} / max {:.1} ms; \
                 longest the brain was busy {:.1} ms; sequences with keys the board lacks {}, cut at an engine command {}",
                l.len(),
                ms(percentile(&l, 0.5)),
                ms(percentile(&l, 0.9)),
                ms(percentile(&l, 0.95)),
                ms(percentile(&l, 0.99)),
                ms(l.last().copied().unwrap_or(0)),
                ms(t.longest_busy_us),
                t.no_keys,
                t.cut
            );
            println!("  typed faults (all sequences): {:?}", t.faults);
            if let Some(brain) = &t.brain {
                let reader = brain.engine.translator.reader();
                let (hits, misses) = reader.memo_counts();
                println!(
                    "  solver: questions {}, out of time {}, answered from remembered readings {hits} of {}",
                    reader.asked.get(),
                    reader.late.get(),
                    hits + misses
                );
            }
        }
        for (kind, n) in &self.kinds {
            println!("  {kind}: {n}");
        }
    }
}

fn leak<T>(t: T) -> &'static T {
    Box::leak(Box::new(t))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 4 {
        eprintln!("steno-diff CONFIG_DIR LEXICON dict|stream|metas|solver|firstup [COUNT] [SEED]");
        std::process::exit(2);
    }
    let cfg = PathBuf::from(&args[1]);
    let mode = args[3].as_str();
    let count: usize = args.get(4).and_then(|v| v.parse().ok()).unwrap_or(2000);
    let seed: u64 = args
        .get(5)
        .and_then(|v| v.parse().ok())
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
        .max(1);

    let setup = EngineSetup::load(&cfg.join("config.ron"), &cfg, None);
    let (mut keymux, problem) = setup.translator();
    if let Some(problem) = problem {
        eprintln!("keymux: {problem}");
    }
    keymux.set_plugin_deadline(Duration::from_secs(10));

    let packed =
        steno_brain_tools::pack(&[cfg.join("steno")], &steno_brain_tools::Options::default())
            .unwrap_or_else(|e| panic!("steno-dict-pack: {e}"));
    println!(
        "board: {} files, {} entries read, {} keys not parsed, {} too long, plugins left out {:?}",
        packed.files.len(),
        packed.entries_read,
        packed.keys_not_parsed,
        packed.skipped,
        packed.plugins_left_out
    );
    let image = leak(steno_solver::Aligned::from_bytes(&packed.image));
    let lexicon = leak(steno_solver::Aligned::from_bytes(
        &std::fs::read(&args[2]).expect("the lexicon image"),
    ));
    let model = steno_solver::Model::open_whole(lexicon.bytes(), false).expect("the lexicon opens");
    let mut solver = Solver::new(Some(model));
    let board = std::env::var("BOARD").is_ok().then(|| {
        if let Some(slow) = std::env::var("SLOWDOWN").ok().and_then(|v| v.parse().ok()) {
            SLOWDOWN.store(slow, Ordering::Relaxed);
        }
        solver.clock = Some((board_us as fn() -> u64, SOLVER_BUDGET_US));
        // `NO_SLOW=1`: the brain before 2026-12-28, one budget and a reading cut short typed as it is
        if std::env::var("NO_SLOW").is_err() {
            solver.slow_budget = Some(SOLVER_SLICE_US);
        }
        println!(
            "board path: the keys, Brain::stroke and the link; the brain's budgets ({} / {} ms) on this machine's time x{}",
            SOLVER_BUDGET_US / 1000,
            SOLVER_SLOW_BUDGET_US / 1000,
            SLOWDOWN.load(Ordering::Relaxed)
        );
        BoardPath {
            link: BrainLink::new(),
            seq: 0,
            no_keys: 0,
            other_bits: 0,
        }
    });
    let brain = Brain::new(
        PackedDict::open(image.bytes(), true).expect("the dictionary opens"),
        solver,
    );
    let env_ms = |name: &str, default: u64| {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let typed = std::env::var("TYPED").is_ok().then(|| {
        let timing = sim::Timing {
            check_us: env_ms("CHECK_US", 2_100),
            ..sim::Timing::default()
        };
        println!(
            "typed: the whole chain with time, a deadline check {} us of the brain's clock, a stroke every {} ms",
            timing.check_us,
            env_ms("EVERY_MS", 180)
        );
        Typed {
            dict: image.bytes(),
            lexicon: lexicon.bytes(),
            timing,
            strike: sim::Strike {
                every_us: env_ms("EVERY_MS", 180) * 1000,
                hold_us: env_ms("HOLD_MS", 50) * 1000,
                stagger_us: 2_000,
            },
            latencies: Vec::new(),
            longest_busy_us: 0,
            faults: sim::Faults::default(),
            no_keys: 0,
            cut: 0,
            brain: None,
        }
    });

    let layout = &setup.layout;
    let written = (0..26)
        .filter(|bit| layout.render_stroke(1 << bit) != Layout::lyk().render_stroke(1 << bit))
        .count();
    println!("keys written differently: {written}");

    let chain = keymux.chain();
    let dict = chain.as_dictionary();
    let entries: Vec<(Vec<u32>, String)> = dict
        .iter()
        .map(|(s, t)| (s.to_vec(), t.to_string()))
        .collect();
    println!("keymux entries in force: {}", entries.len());
    let special: Vec<Vec<u32>> = entries
        .iter()
        .filter(|(_, t)| t.contains('{') || t.starts_with('=') || t.contains('\\'))
        .map(|(s, _)| s.clone())
        .collect();
    let mut rng = Rng(seed);
    let mut diff = Diff {
        fresh: keymux.clone(),
        keymux,
        brain,
        layout,
        sequences: 0,
        strokes: 0,
        differ: 0,
        shown: 0,
        kinds: BTreeMap::new(),
        board,
        typed,
        commands: KeymuxCommands {
            notation: &setup.notation,
            layout: &setup.layout,
            last_display: None,
        },
    };
    let word = |rng: &mut Rng| entries[rng.below(entries.len())].0.clone();

    match mode {
        "dict" => {
            let board = PackedDict::open(image.bytes(), false).unwrap();
            let (mut missing, mut differ, mut extra) = (0usize, 0usize, 0usize);
            for (strokes, _) in &entries {
                let want = dict.lookup_for_use(strokes);
                match steno_engine::translate::Dictionary::lookup(&board, strokes) {
                    None => {
                        missing += 1;
                        println!("missing on the board: {}", layout.render_strokes(strokes));
                    }
                    Some(text) if Some(&*text) != want.as_deref() => {
                        differ += 1;
                        println!("differs: {}", layout.render_strokes(strokes));
                    }
                    Some(_) => {}
                }
            }
            for (strokes, text) in board.iter() {
                if strokes[0] < META && dict.lookup(&strokes).is_none() {
                    extra += 1;
                    println!(
                        "board only: {} -> {}",
                        Layout::lyk().render_strokes(&strokes),
                        &*text
                    );
                }
            }
            println!(
                "dict: missing on the board {missing}, text differs {differ}, board only {extra}"
            );
        }
        "stream" => {
            for _ in 0..count {
                let mut seq = Vec::new();
                let len = 4 + rng.below(20);
                while seq.len() < len {
                    match rng.below(100) {
                        0..40 => seq.extend(word(&mut rng)),
                        40..62 => seq.extend(&special[rng.below(special.len())]),
                        62..72 => seq.push(UNDO_STROKE),
                        72..82 => {
                            seq.extend(word(&mut rng));
                            for _ in 0..=rng.below(3) {
                                seq.push(rng.keys() | JOIN);
                            }
                        }
                        82..88 => {
                            let schwa = if rng.chance(30) { SCHWA } else { 0 };
                            seq.push(rng.keys().max(1) | schwa);
                            for _ in 0..rng.below(3) {
                                let schwa = if rng.chance(20) { SCHWA } else { 0 };
                                seq.push(rng.keys() | JOIN | schwa);
                            }
                        }
                        88..93 => seq
                            .push(NUMBER | ((rng.next() as u32) & (rng.next() as u32) & 0x3F_FFFF)),
                        _ => seq
                            .push(((rng.next() as u32) & (rng.next() as u32) & 0x1FF_FFFF).max(1)),
                    }
                }
                diff.run(&seq);
            }
            diff.report("stream");
        }
        "metas" => {
            println!("metas and macros: {}", special.len());
            for n in 0..count {
                let mut seq = Vec::new();
                for _ in 0..rng.below(4) {
                    seq.extend(word(&mut rng));
                }
                let meta = &special[n % special.len()];
                seq.extend(meta);
                for _ in 0..=rng.below(4) {
                    match rng.below(5) {
                        0 => seq.push(UNDO_STROKE),
                        1 => seq.extend(&special[rng.below(special.len())]),
                        2 => seq.extend(meta),
                        _ => seq.extend(word(&mut rng)),
                    }
                }
                diff.run(&seq);
            }
            diff.report("metas");
        }
        "firstup" => {
            let late_ms = std::env::var("LATE_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(25);
            let mut run = firstup::Run::new(
                &setup,
                &cfg,
                diff.fresh.clone(),
                &entries,
                image.bytes(),
                lexicon.bytes(),
                seed,
                late_ms,
            );
            for _ in 0..count {
                run.one();
            }
            run.report();
        }
        "solver" => {
            let path = std::env::var("RUNS").expect("RUNS=lyk's out/lyk/02-lyk-backups.json");
            let text = std::fs::read_to_string(path).expect("the runs");
            let step: usize = std::env::var("STEP")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(97);
            let schwa = std::env::var("SCHWA").is_ok();
            let passes: usize = std::env::var("PASSES")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(1);
            let mut unparsed = 0usize;
            for line in (0..passes).flat_map(|_| text.lines().step_by(step.max(1))) {
                let Some(outline) = line
                    .trim()
                    .strip_prefix('"')
                    .and_then(|l| l.split_once("\": \""))
                    .map(|(outline, _)| outline)
                else {
                    continue;
                };
                let Some(mut run) = setup.notation.parse_strokes(outline) else {
                    unparsed += 1;
                    continue;
                };
                if schwa {
                    run[0] |= SCHWA;
                }
                let mut seq = if rng.chance(70) {
                    word(&mut rng)
                } else {
                    Vec::new()
                };
                seq.extend(run);
                diff.run(&seq);
            }
            println!("runs not parsed: {unparsed}");
            diff.report("solver");
        }
        other => panic!("unknown mode {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::surround_once;

    #[test]
    fn once_marks_read_as_keymux_reads_them() {
        let marks = |args| surround_once(args).map(|s| (s.open, s.close));
        assert_eq!(marks("once:`"), Some(("`".into(), "`".into())));
        assert_eq!(marks("once:(:)"), Some(("(".into(), ")".into())));
        assert_eq!(marks("ONCE:\\::\\:"), Some((":".into(), ":".into())));
        assert_eq!(marks("next:`"), None);
        assert_eq!(marks("once:a:b:c"), None);
        assert_eq!(marks("once:"), None);
    }
}
