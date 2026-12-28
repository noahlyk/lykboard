//! Pack a keymux steno folder (or dictionary files) into the brain's dictionary image.
//!
//! ```text
//! steno-dict-pack [--layout lyk|plover] [--dict-version N] [--spaces-after] [--start-capitalized] [--space-first-word]
//!                 [--no-board-commands] [--window SLOTS,...] -o dict.bin FOLDER_OR_FILE...
//! steno-dict-pack --version
//! ```
//!
//! `--dict-version N` (or `--version N`, as keymux passes it) is the dictionary image's version; `--version` alone
//! prints this tool's version.
//!
//! Give it what keymux reads: your steno folder (`lyk deploy`'s target, with `00-user.json`, the lyk files and
//! `.keymux-notation.json`). Priority, notation and the word list are as keymux's (`steno_brain_tools`). Earlier
//! arguments win. Prints file names and counts only, never entries.
//!
//! `--window SLOTS,...`: the image read through the brain's page window (`steno_pages`, 64 KB pages, LRU) of that
//! many pages: page misses per lookup over 20,000 outlines of the image in a random order, and as many misses.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::too_many_lines
)]

use std::path::PathBuf;
use std::time::Instant;
use steno_brain_tools::{Options, pack};
use steno_engine::dict::{META, PackedDict};
use steno_engine::layout::Layout;
use steno_engine::translate::Dictionary;

/// The biggest dictionary a brain without 4-byte flash writes takes over the link: the partition starts at 0x520000
/// and its writes stop at 16 MB. A brain with them (`brain status`: `lexicon-update yes`) takes the whole partition.
const OVER_LINK: usize = 0x100_0000 - 0x52_0000;

fn main() {
    // alone, it is this tool's version; followed by a number, the dictionary's (keymux passes `--version N`)
    if matches!(std::env::args().skip(1).collect::<Vec<_>>().as_slice(), [a] if a == "--version" || a == "-V")
    {
        println!("steno-dict-pack {}", env!("LYKBOARD_VERSION"));
        return;
    }
    let mut args = std::env::args().skip(1);
    let mut options = Options::default();
    let (mut out, mut roots, mut windows) = (None, Vec::new(), Vec::<usize>::new());
    let (mut spaces_after, mut start_attached, mut start_capitalized) = (false, true, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--layout" => {
                options.layout = match args.next().as_deref() {
                    Some("lyk") => Layout::lyk(),
                    Some("plover") => Layout::plover(),
                    other => fail(&format!("unknown layout {other:?}")),
                }
            }
            "--version" | "--dict-version" => {
                options.version = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| fail("--dict-version N"));
            }
            "--spaces-after" => spaces_after = true,
            "--start-capitalized" => start_capitalized = true,
            "--space-first-word" => start_attached = false,
            "--no-board-commands" => options.board_commands = false,
            "-o" | "--out" => out = args.next(),
            "--window" => {
                windows = args
                    .next()
                    .map(|v| v.split(',').filter_map(|b| b.parse().ok()).collect())
                    .unwrap_or_default();
            }
            "-h" | "--help" => {
                println!(
                    "steno-dict-pack [--layout lyk|plover] [--dict-version N] [--spaces-after] [--start-capitalized] \
                     [--space-first-word] [--no-board-commands] -o OUT FOLDER_OR_FILE...\n\
                     steno-dict-pack --version      this tool's version"
                );
                return;
            }
            _ => roots.push(PathBuf::from(a)),
        }
    }
    let out = out.unwrap_or_else(|| fail("-o OUT is required"));
    if roots.is_empty() {
        fail("give your steno folder (or dictionary files, highest priority first)");
    }
    if spaces_after || start_capitalized || !start_attached {
        options.session = Some((spaces_after, start_attached, start_capitalized));
    }
    let t = Instant::now();
    let packed = pack(&roots, &options).unwrap_or_else(|e| fail(&e));
    let packed_in = t.elapsed();
    let image = &packed.image;
    std::fs::write(&out, image).unwrap_or_else(|e| fail(&format!("{out}: {e}")));
    let t = Instant::now();
    let dict = PackedDict::open(image, true)
        .unwrap_or_else(|e| fail(&format!("the image does not open: {e:?}")));
    let opened = t.elapsed();
    // Every outline looked up once, timed
    let all: Vec<Vec<u32>> = dict
        .iter()
        .map(|(s, _)| s)
        .filter(|s| s[0] < META)
        .collect();
    let t = Instant::now();
    let found = all.iter().filter(|s| dict.lookup(s).is_some()).count();
    let per = t.elapsed() / u32::try_from(all.len().max(1)).unwrap_or(u32::MAX);
    println!("dictionaries, highest priority first:");
    for file in &packed.files {
        println!("  {}", file.display());
    }
    let found_or = |p: &Option<PathBuf>| {
        p.as_ref()
            .map_or_else(|| "none".to_string(), |p| p.display().to_string())
    };
    println!("word list: {}", found_or(&packed.words));
    println!("notation: {}", found_or(&packed.notation));
    if !packed.plugins_left_out.is_empty() {
        println!(
            "plugins the board cannot run: {}",
            packed.plugins_left_out.join(", ")
        );
    }
    println!(
        "entries read {}, keys not parsed {}, too long {}",
        packed.entries_read, packed.keys_not_parsed, packed.skipped
    );
    println!(
        "outlines {}, longest {} strokes, words {}, image {:.2} MB, packed in {:.0?}, opened + CRC in {:.0?}",
        all.len(),
        dict.longest_key(),
        dict.word_count(),
        image.len() as f64 / 1e6,
        packed_in,
        opened
    );
    println!(
        "lookups: {found} of {} found again, {per:.0?} per lookup (this machine)",
        all.len()
    );
    if image.len() > OVER_LINK {
        println!(
            "over {OVER_LINK} bytes: `lykboard-calib dict push` needs a brain with 4-byte flash writes (`brain status`: \
             lexicon-update yes), else write it with espflash (firmware/brain/README.md)"
        );
    }
    for &slots in &windows {
        window(image, &dict, &all, slots);
    }
}

/// Page misses per lookup through a window of `slots` pages: 20,000 outlines of the image in a random order, each
/// looked up, and the same outline with one stroke more (a miss, as the translator's longer tries mostly are).
fn window(image: &[u8], whole: &PackedDict<'_>, all: &[Vec<u32>], slots: usize) {
    let win = steno_pages::Window::new(steno_pages::MemMapper::new(image, slots));
    let paged = PackedDict::open_pages(&win, false).unwrap_or_else(|e| fail(&format!("{e:?}")));
    win.reset_stats();
    let mut rng = 0x2545_F491_4F6C_DD1Du64;
    let (mut lookups, mut differ) = (0u64, 0usize);
    for _ in 0..20_000 {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        let Some(strokes) = all.get((rng % all.len().max(1) as u64) as usize) else {
            break;
        };
        let longer: Vec<u32> = strokes.iter().copied().chain([0x1234]).collect();
        for s in [strokes, &longer] {
            lookups += 1;
            differ += usize::from(paged.lookup(s).as_deref() != whole.lookup(s).as_deref());
        }
    }
    let st = win.stats();
    println!(
        "window {slots:>4} pages ({:.1} MB of {:.1} MB): {:.2} page misses per lookup, {:.1} reads per lookup, {differ} answers differ",
        slots as f64 * 65536.0 / 1e6,
        image.len() as f64 / 1e6,
        st.misses as f64 / lookups as f64,
        st.reads as f64 / lookups as f64
    );
}

fn fail(msg: &str) -> ! {
    eprintln!("steno-dict-pack: {msg}");
    std::process::exit(2)
}
