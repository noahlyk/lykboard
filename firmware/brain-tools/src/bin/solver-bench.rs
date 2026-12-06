//! Open check 4 of ARCHITECTURE.md 5.5: the solver on a desktop core, time per stroke and per miss, and accuracy at
//! several beam widths. Prints aggregates only (counts, rates, times), never outlines or words.
//!
//! ```text
//! solver-bench --blob 05-lyk-solver.bin --dict DIR [--step N] [--beams 32,64,128,512] [--compare]
//! ```
//!
//! `DIR` holds lyk's dictionary files in raw keys (`lyk build --raw --out DIR`): the misses are its backups
//! (`02-lyk-backups.json`, outline -> the word the rules made it for), every `N`th, less the ones another file
//! shadows, as lyk's own `solve --eval` takes them. A run is "right" when the solver's answer (what the board would
//! type) is the word, ignoring case; "top 1" when its best reading is.
//!
//! - cold: one call per miss with fresh working memory (the whole run read at once).
//! - per stroke: the run asked stroke by stroke as keymux and the brain ask (after each stroke, the run so far),
//!   one working memory per word: the time of each call, and their sum per word.
//!
//! `--compare` (feature `reference`, `LYK_SOLVER_CORE` set at build time) also runs lyk's own decoder on every
//! sample at beam 512 and counts the answers and the five best readings that differ.

#![allow(clippy::cast_precision_loss, clippy::too_many_lines)]

use std::collections::HashSet;
use std::time::{Duration, Instant};
use steno_solver::{Aligned, Model, parse_stroke};

#[cfg(feature = "reference")]
#[allow(dead_code, clippy::all, clippy::pedantic, clippy::nursery, unused)]
mod reference {
    include!(env!("LYK_SOLVER_CORE"));
}

/// `"outline": "word",` lines of a Plover JSON file lyk writes, as lyk's own eval reads them.
fn rows(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let l = l.trim().trim_end_matches(',').strip_prefix('"')?;
            let at = l.find("\": \"")?;
            Some((
                l[..at].to_string(),
                l[at + 4..].strip_suffix('"')?.to_lowercase(),
            ))
        })
        .collect()
}

struct Times(Vec<Duration>);

impl Times {
    fn line(&mut self) -> String {
        self.0.sort();
        let n = self.0.len().max(1);
        let at = |p: usize| self.0.get((n - 1) * p / 100).copied().unwrap_or_default();
        let mean = self.0.iter().sum::<Duration>() / u32::try_from(n).unwrap_or(u32::MAX);
        format!(
            "mean {:>7.0?}  p50 {:>7.0?}  p99 {:>7.0?}  max {:>7.0?}",
            mean,
            at(50),
            at(99),
            self.0.last().copied().unwrap_or_default()
        )
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut blob, mut dict, mut step, mut beams, mut compare) =
        (None, None, 400usize, vec![32, 64, 128, 512], false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--blob" => blob = args.next(),
            "--dict" => dict = args.next(),
            "--step" => step = args.next().and_then(|v| v.parse().ok()).unwrap_or(step),
            "--beams" => {
                beams = args
                    .next()
                    .map(|v| v.split(',').filter_map(|b| b.parse().ok()).collect())
                    .unwrap_or(beams);
            }
            "--compare" => compare = true,
            _ => {
                eprintln!(
                    "solver-bench --blob FILE --dict DIR [--step N] [--beams 32,64,128,512] [--compare]"
                );
                std::process::exit(2);
            }
        }
    }
    let (Some(blob), Some(dict)) = (blob, dict) else {
        eprintln!(
            "solver-bench --blob FILE --dict DIR [--step N] [--beams 32,64,128,512] [--compare]"
        );
        std::process::exit(2)
    };
    let blob = std::fs::read(&blob).expect("the blob");
    let flat = steno_solver::flatten(&blob).expect("a LYKS v12 blob");
    let image = Aligned::from_bytes(&flat);
    let mut model = Model::open(image.bytes(), true).expect("the flat image opens");
    println!(
        "blob {:.1} MB, flat image {:.1} MB, {} words, {} trie nodes",
        blob.len() as f64 / 1e6,
        flat.len() as f64 / 1e6,
        model.word_count(),
        model.node_count()
    );

    // The misses: backups no other file shadows
    let dir = std::path::Path::new(&dict);
    let mut shadowed = HashSet::new();
    for entry in std::fs::read_dir(dir).expect("the dictionary folder") {
        let path = entry.expect("an entry").path();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
            && (name.starts_with("02-") || name.starts_with("03-"))
            && !name.contains("backups")
        {
            let text = std::fs::read_to_string(&path).expect("a dictionary file");
            shadowed.extend(rows(&text).into_iter().map(|(o, _)| o));
        }
    }
    let backups =
        std::fs::read_to_string(dir.join("02-lyk-backups.json")).expect("02-lyk-backups.json");
    let all = rows(&backups);
    let mut skipped = 0;
    let sample: Vec<(String, String, Vec<u32>)> = all
        .iter()
        .step_by(step.max(1))
        .filter_map(|(outline, word)| {
            if shadowed.contains(outline) {
                skipped += 1;
                return None;
            }
            let run: Vec<u32> = outline
                .split('/')
                .map(parse_stroke)
                .collect::<Option<_>>()?;
            Some((outline.clone(), word.clone(), run))
        })
        .collect();
    let strokes: usize = sample.iter().map(|s| s.2.len()).sum();
    println!(
        "misses: {} of {} backups (every {step}th, {skipped} shadowed by another file), {strokes} strokes, {:.2} strokes a miss",
        sample.len(),
        all.len(),
        strokes as f64 / sample.len().max(1) as f64
    );
    drop(backups);

    for &beam in &beams {
        model.set_beam(beam);
        // Cold: the whole run at once, fresh memory
        let (mut right, mut top1, mut cold) = (0usize, 0usize, Times(Vec::new()));
        let mut answers = Vec::with_capacity(sample.len());
        for (outline, word, run) in &sample {
            let mut sc = model.scratch();
            let t = Instant::now();
            let got = model.answer_with(&mut sc, outline);
            cold.0.push(t.elapsed());
            right += usize::from(
                got.as_deref().map(str::to_lowercase).as_deref() == Some(word.as_str()),
            );
            let mut sc = model.scratch();
            let best = model.solve_with(&mut sc, run, 1);
            top1 += usize::from(best.first().is_some_and(|r| r.text.to_lowercase() == *word));
            answers.push(got);
        }
        // Stroke by stroke, as the brain asks
        let (mut per_stroke, mut per_word) = (Times(Vec::new()), Times(Vec::new()));
        for (outline, _, _) in &sample {
            let mut sc = model.scratch();
            let parts: Vec<&str> = outline.split('/').collect();
            let mut total = Duration::ZERO;
            for k in 1..=parts.len() {
                let so_far = parts[..k].join("/");
                let t = Instant::now();
                let _ = model.answer_with(&mut sc, &so_far);
                let took = t.elapsed();
                per_stroke.0.push(took);
                total += took;
            }
            per_word.0.push(total);
        }
        let n = sample.len().max(1) as f64;
        println!(
            "beam {beam:>4}: answer right {:5.1}%  top 1 {:5.1}%",
            100.0 * right as f64 / n,
            100.0 * top1 as f64 / n
        );
        println!("  cold, per miss:        {}", cold.line());
        println!("  per stroke:            {}", per_stroke.line());
        println!("  per miss, by strokes:  {}", per_word.line());
        if beam == 512 && compare {
            compare_with_lyk(&blob, &model, &sample, &answers);
        }
    }
}

#[cfg(feature = "reference")]
fn compare_with_lyk(
    blob: &[u8],
    model: &Model<'_>,
    sample: &[(String, String, Vec<u32>)],
    answers: &[Option<String>],
) {
    let lyk = reference::Model::load(blob).expect("lyk's decoder loads the blob");
    let (mut answer_diff, mut readings_diff) = (0usize, 0usize);
    let mut lyk_time = Times(Vec::new());
    let mut sc_lyk = lyk.scratch();
    let mut sc = model.scratch();
    for ((outline, _, run), ours) in sample.iter().zip(answers) {
        let t = Instant::now();
        let theirs = lyk.answer_with(&mut sc_lyk, outline);
        lyk_time.0.push(t.elapsed());
        answer_diff += usize::from(theirs != *ours);
        let a = lyk.solve_with(&mut sc_lyk, run, 5);
        let b = model.solve_with(&mut sc, run, 5);
        let same = a.len() == b.len()
            && a.iter()
                .zip(&b)
                .all(|(x, y)| x.text == y.text && x.cost == y.cost && x.pieces == y.pieces);
        readings_diff += usize::from(!same);
    }
    println!(
        "  lyk's own decoder: {answer_diff} answers and {readings_diff} five-best lists of {} differ; lyk's time per miss (warm memory): {}",
        sample.len(),
        lyk_time.line()
    );
}

#[cfg(not(feature = "reference"))]
fn compare_with_lyk(
    _: &[u8],
    _: &Model<'_>,
    _: &[(String, String, Vec<u32>)],
    _: &[Option<String>],
) {
    println!(
        "  --compare needs the `reference` feature (LYK_SOLVER_CORE=.../core.rs at build time)"
    );
}
