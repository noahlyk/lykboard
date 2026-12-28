//! Turn lyk's solver blob (`05-lyk-solver.bin`, LYKS v12) into the flat image the brain reads in place.
//!
//! ```text
//! steno-lexicon-pack 05-lyk-solver.bin -o lexicon.bin
//! steno-lexicon-pack --version
//! ```

#![allow(clippy::cast_precision_loss, clippy::too_many_lines)]

use std::time::Instant;
use steno_solver::{Aligned, Model};

fn main() {
    if matches!(std::env::args().skip(1).collect::<Vec<_>>().as_slice(), [a] if a == "--version" || a == "-V")
    {
        println!("steno-lexicon-pack {}", env!("LYKBOARD_VERSION"));
        return;
    }
    let mut args = std::env::args().skip(1);
    let (mut input, mut out) = (None, None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-o" | "--out" => out = args.next(),
            "-h" | "--help" => {
                println!(
                    "steno-lexicon-pack BLOB -o OUT\nsteno-lexicon-pack --version      this tool's version"
                );
                return;
            }
            _ => input = Some(a),
        }
    }
    let (Some(input), Some(out)) = (input, out) else {
        eprintln!("steno-lexicon-pack BLOB -o OUT");
        std::process::exit(2)
    };
    let blob = std::fs::read(&input).unwrap_or_else(|e| fail(&format!("{input}: {e}")));
    let t = Instant::now();
    let flat = steno_solver::flatten(&blob).unwrap_or_else(|| fail("not a LYKS v12 blob"));
    let flattened = t.elapsed();
    let image = Aligned::from_bytes(&flat);
    let t = Instant::now();
    let model = Model::open(image.bytes(), true)
        .unwrap_or_else(|e| fail(&format!("the image does not open: {e:?}")));
    let verified = t.elapsed();
    let t = Instant::now();
    let _ = Model::open(image.bytes(), false).unwrap_or_else(|e| fail(&format!("{e:?}")));
    let opened = t.elapsed();
    std::fs::write(&out, &flat).unwrap_or_else(|e| fail(&format!("{out}: {e}")));
    println!(
        "blob {:.2} MB -> flat {:.2} MB ({} words, {} trie nodes); flattened in {flattened:.0?}, opened in {opened:.0?}, verified in {verified:.0?}; blob id {:016x}",
        blob.len() as f64 / 1e6,
        flat.len() as f64 / 1e6,
        model.word_count(),
        model.node_count(),
        steno_solver::blob_id(&blob)
    );
}

fn fail(msg: &str) -> ! {
    eprintln!("steno-lexicon-pack: {msg}");
    std::process::exit(2)
}
