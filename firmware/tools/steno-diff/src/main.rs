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
//!
//! A sequence stops at its first difference (printed with its strokes, up to 60), so the counts are sequences that
//! differ. Prints aggregates, outlines and the two outputs of a difference; nothing is written anywhere.

#![allow(clippy::too_many_lines, clippy::cast_possible_truncation)]

use keymux::steno::answer::EngineSetup;
use keymux::steno::translate::{OutputOp as KOp, StenoOutput, Translator as KTranslator};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;
use steno_brain_core::steno::{Brain, Solver};
use steno_engine::dict::{META, PackedDict};
use steno_engine::layout::{Layout, UNDO_STROKE};
use steno_engine::translate::OutputOp as BOp;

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

fn keymux_ops(out: Option<StenoOutput>) -> Vec<Op> {
    merge(
        out.map_or_else(Vec::new, StenoOutput::into_ops)
            .into_iter()
            .map(|op| match op {
                KOp::Backspaces(n) => Op::Back(n),
                KOp::Text(t) => Op::Text(t),
                KOp::Keys(k) => Op::Keys(format!("{k:?}")),
                KOp::Command(c) => Op::Command(c),
            }),
    )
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
}

impl Diff<'_> {
    /// Strike `seq` on both from a fresh start; false at the first difference.
    fn run(&mut self, seq: &[u32]) -> bool {
        self.sequences += 1;
        self.keymux = self.fresh.clone();
        self.brain.engine.translator.start_fresh();
        for (i, &stroke) in seq.iter().enumerate() {
            self.strokes += 1;
            if self.layout.render_stroke(stroke) != Layout::lyk().render_stroke(stroke) {
                *self
                    .kinds
                    .entry("strokes written differently".into())
                    .or_default() += 1;
            }
            let k = keymux_ops(self.keymux.stroke(stroke));
            let b = board_ops(self.brain.engine.translator.stroke(stroke));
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
        }
        true
    }

    fn report(&self, what: &str) {
        println!(
            "{what}: sequences {}, strokes {}, sequences that differ {}",
            self.sequences, self.strokes, self.differ
        );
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
        eprintln!("steno-diff CONFIG_DIR LEXICON dict|stream|metas|solver [COUNT] [SEED]");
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
    let brain = Brain::new(
        PackedDict::open(image.bytes(), true).expect("the dictionary opens"),
        Solver::new(Some(model)),
    );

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
        "solver" => {
            let path = std::env::var("RUNS").expect("RUNS=lyk's out/lyk/02-lyk-backups.json");
            let text = std::fs::read_to_string(path).expect("the runs");
            let step: usize = std::env::var("STEP")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(97);
            let schwa = std::env::var("SCHWA").is_ok();
            let mut unparsed = 0usize;
            for line in text.lines().step_by(step.max(1)) {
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
