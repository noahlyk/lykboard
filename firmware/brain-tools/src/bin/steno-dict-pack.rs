//! Pack Plover JSON dictionaries (and Plover's word list for the orthography) into the brain's dictionary image.
//!
//! ```text
//! steno-dict-pack [--layout plover|lyk] [--words american_english_words.txt] [--version N] [--keymux-order]
//!                 -o dict.bin FILE.json...
//! ```
//!
//! Files are in priority order, the first highest, as keymux loads them; `--keymux-order` sorts them as keymux sorts a
//! steno folder (a numbered name before a plain one, lowest number first, then alphabetical ignoring case). Keys are
//! read in raw steno (`lyk build --raw` for lyk; lyk's alias notation is keymux's `notation.rs`, not ported). Prints
//! aggregates only: counts, sizes, times.

#![allow(clippy::cast_precision_loss, clippy::too_many_lines)]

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
}

fn fail(msg: &str) -> ! {
    eprintln!("steno-dict-pack: {msg}");
    std::process::exit(2)
}
