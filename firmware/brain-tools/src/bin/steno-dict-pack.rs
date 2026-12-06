//! Pack Plover JSON dictionaries (and Plover's word list for the orthography) into the brain's dictionary image.
//!
//! ```text
//! steno-dict-pack [--layout plover|lyk] [--words american_english_words.txt] [--version N] [--keymux-order]
//!                 [--window SLOTS,...] -o dict.bin FILE.json...
//! ```
//!
//! Files are in priority order, the first highest, as keymux loads them; `--keymux-order` sorts them as keymux sorts a
//! steno folder (a numbered name before a plain one, lowest number first, then alphabetical ignoring case). Keys are
//! read in raw steno: for lyk, **`lyk build --raw --out DIR`** and pack `DIR` (lyk's default output is its alias
//! notation, `NAEM` for `TPHAEPL`, which keymux reads through `notation.rs`; that reader is not ported, so the packer
//! refuses such files and says so). Prints aggregates only: counts, sizes, times.
//!
//! `--window SLOTS,...`: the image read through the brain's page window (`steno_pages`, 64 KB pages, LRU) of that
//! many pages: page misses per lookup over 20,000 outlines of the image in a random order, and as many misses.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::too_many_lines
)]

use std::time::Instant;
use steno_engine::dict::{Builder, PackedDict};
use steno_engine::layout::Layout;
use steno_engine::translate::Dictionary;

fn priority(path: &str) -> (u32, String) {
    let name = std::path::Path::new(path)
        .file_name()
        .map_or(String::new(), |n| n.to_string_lossy().into_owned());
    let number = name
        .split('-')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(u32::MAX);
    (number, name.to_lowercase())
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut layout, mut words, mut version, mut out, mut files, mut keymux_order) =
        (Layout::plover(), None, 0u32, None, Vec::new(), false);
    let mut windows: Vec<usize> = Vec::new();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--layout" => {
                layout = match args.next().as_deref() {
                    Some("lyk") => Layout::lyk(),
                    Some("plover") => Layout::plover(),
                    other => fail(&format!("unknown layout {other:?}")),
                }
            }
            "--words" => words = args.next(),
            "--version" => {
                version = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or_else(|| fail("--version N"));
            }
            "-o" | "--out" => out = args.next(),
            "--keymux-order" => keymux_order = true,
            "--window" => {
                windows = args
                    .next()
                    .map(|v| v.split(',').filter_map(|b| b.parse().ok()).collect())
                    .unwrap_or_default();
            }
            "-h" | "--help" => {
                println!(
                    "steno-dict-pack [--layout plover|lyk] [--words FILE] [--version N] [--keymux-order] -o OUT FILE.json..."
                );
                return;
            }
            _ => files.push(a),
        }
    }
    let out = out.unwrap_or_else(|| fail("-o OUT is required"));
    if keymux_order {
        files.sort_by_key(|f| priority(f));
    }
    let t = Instant::now();
    let mut builder = Builder::new();
    let (mut entries, mut invalid, mut json_bytes) = (0usize, 0usize, 0usize);
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap_or_else(|e| fail(&format!("{f}: {e}")));
        json_bytes += text.len();
        let (table, bad) = steno_engine::dict::json::read(&text, &layout)
            .unwrap_or_else(|e| fail(&format!("{f}: {e}")));
        // Most keys not in raw steno: lyk's alias notation (its default output), which this packer does not read
        if bad > 0 && bad * 10 > table.len() + bad {
            let notation = std::path::Path::new(f)
                .parent()
                .is_some_and(|d| d.join(".keymux-notation.json").exists());
            fail(&format!(
                "{f}: {bad} of {} keys are not raw steno{}. The packer reads raw steno only: run `lyk build --raw \
                 --out DIR` and pack the files in DIR.",
                table.len() + bad,
                if notation {
                    " (a .keymux-notation.json beside it: lyk's alias notation)"
                } else {
                    ""
                }
            ));
        }
        entries += table.len();
        invalid += bad;
        builder.add_table(table);
    }
    if let Some(w) = words {
        let text = std::fs::read_to_string(&w).unwrap_or_else(|e| fail(&format!("{w}: {e}")));
        builder.set_words(steno_engine::orthography::parse_wordlist(&text));
    }
    let image = builder.finish(version);
    let packed_in = t.elapsed();
    std::fs::write(&out, &image).unwrap_or_else(|e| fail(&format!("{out}: {e}")));
    let t = Instant::now();
    let dict = PackedDict::open(&image, true)
        .unwrap_or_else(|e| fail(&format!("the image does not open: {e:?}")));
    let opened = t.elapsed();
    // Every outline looked up once, timed
    let all: Vec<Vec<u32>> = dict.iter().map(|(s, _)| s).collect();
    let t = Instant::now();
    let found = all.iter().filter(|s| dict.lookup(s).is_some()).count();
    let per = t.elapsed() / u32::try_from(all.len().max(1)).unwrap_or(u32::MAX);
    println!(
        "files {}, JSON {:.1} MB, entries read {entries}, keys not parsed {invalid}",
        files.len(),
        json_bytes as f64 / 1e6
    );
    println!(
        "outlines {}, longest {} strokes, words {}, image {:.2} MB, packed in {:.0?}, opened + CRC in {:.0?}",
        dict.len(),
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
    for &slots in &windows {
        window(&image, &dict, &all, slots);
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
