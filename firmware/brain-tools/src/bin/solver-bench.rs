//! Open check 4 of ARCHITECTURE.md 5.5: the solver on a desktop core, time per stroke and per miss, and accuracy at
//! several beam widths. Prints aggregates only (counts, rates, times), never outlines or words.
//!
//! ```text
//! solver-bench --blob 05-lyk-solver.bin --dict DIR [--step N] [--beams 32,64,128,512] [--compare]
//!              [--window 16,64,256]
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
//!
//! `--window SLOTS,...`: the brain's page window (`steno_pages::Window`, 64 KB pages, LRU), at each beam and each
//! window size: the model opened through it, asked stroke by stroke as above; page misses (remaps) per stroke and
//! per miss, pages touched, and the answers that differ from the model mapped whole (must be 0). With `--pin MB`
//! the hottest sections (`steno_solver::pin_plan`) are mapped whole within MB and only the rest is windowed.
//! `--sections`: reads of each section per stroke.

#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::items_after_statements,
    clippy::too_many_lines
)]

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
            "mean {:>7.0?}  p50 {:>7.0?}  p95 {:>7.0?}  p99 {:>7.0?}  max {:>7.0?}",
            mean,
            at(50),
            at(95),
            at(99),
            self.0.last().copied().unwrap_or_default()
        )
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut blob, mut dict, mut step, mut beams, mut compare) =
        (None, None, 400usize, vec![32, 64, 128, 512], false);
    let mut windows: Vec<usize> = Vec::new();
    let mut sections = false;
    let mut dcache_sim = false;
    let mut slices = false;
    let mut pin_mb = 0u32;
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
            "--sections" => sections = true,
            "--dcache" => dcache_sim = true,
            "--slices" => slices = true,
            "--pin" => pin_mb = args.next().and_then(|v| v.parse().ok()).unwrap_or(0),
            "--window" => {
                windows = args
                    .next()
                    .map(|v| v.split(',').filter_map(|b| b.parse().ok()).collect())
                    .unwrap_or_default();
            }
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
        for &slots in &windows {
            window(image.bytes(), beam, slots, pin_mb, &model, &sample);
        }
        if sections {
            section_reads(image.bytes(), beam, &sample);
        }
        if slices {
            sliced(&model, &sample);
        }
        if dcache_sim {
            for line in [32, 64] {
                dcache(image.bytes(), beam, line, &sample);
            }
        }
    }
}

/// The model through a window of `slots` pages, asked stroke by stroke as the brain asks: page misses and answers
/// against the model mapped whole.
fn window(
    image: &[u8],
    beam: usize,
    slots: usize,
    pin_mb: u32,
    whole: &Model<'_>,
    sample: &[(String, String, Vec<u32>)],
) {
    let win = steno_pages::Window::new(steno_pages::MemMapper::new(image, slots));
    // The hottest sections mapped whole within `pin_mb` (the brain maps them once; here they are slices)
    let plan = steno_solver::pin_plan(&win, pin_mb << 20);
    let pinned: Vec<(u32, &[u8])> = plan
        .iter()
        .map(|&(off, len)| (off, &image[off as usize..(off + len) as usize]))
        .collect();
    let pinned_mb = plan
        .iter()
        .map(|&(off, len)| f64::from(((off + len).div_ceil(65536) - off / 65536) * 65536))
        .sum::<f64>()
        / 1e6;
    let mut paged =
        Model::open_pages_pinned(&win, &pinned, false).expect("the image opens through the window");
    paged.set_beam(beam);
    win.reset_stats();
    let (mut per_stroke, mut per_word, mut reads) = (Vec::new(), Vec::new(), 0u64);
    let mut differ = 0usize;
    let mut time = Times(Vec::new());
    for (outline, _, _) in sample {
        let (mut sc, mut sc_whole) = (paged.scratch(), whole.scratch());
        let parts: Vec<&str> = outline.split('/').collect();
        let mut word = 0u64;
        for k in 1..=parts.len() {
            let so_far = parts[..k].join("/");
            let before = win.stats();
            let t = Instant::now();
            let got = paged.answer_with(&mut sc, &so_far);
            time.0.push(t.elapsed());
            let after = win.stats();
            per_stroke.push(after.misses - before.misses);
            reads += after.reads - before.reads;
            word += after.misses - before.misses;
            differ += usize::from(got != whole.answer_with(&mut sc_whole, &so_far));
        }
        per_word.push(word);
    }
    let line = |v: &mut Vec<u64>| {
        v.sort_unstable();
        let n = v.len().max(1);
        let mean = v.iter().sum::<u64>() as f64 / n as f64;
        format!(
            "mean {mean:6.1}  p50 {:4}  p99 {:4}  max {:4}",
            v[(n - 1) / 2],
            v[(n - 1) * 99 / 100],
            v[n - 1]
        )
    };
    println!(
        "  window {slots:>4} pages ({:>5.1} MB) + {pinned_mb:.1} MB mapped whole ({} sections): misses per stroke {}; per miss {}; reads per stroke {:.0}; answers differing from whole {differ}; time per stroke {}",
        slots as f64 * f64::from(steno_pages::PAGE) / 1e6,
        plan.len(),
        line(&mut per_stroke),
        line(&mut per_word),
        reads as f64 / per_stroke.len().max(1) as f64,
        time.line()
    );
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

/// Reads of each section of the flat image per stroke (asked stroke by stroke), and the bytes it spans: which
/// sections are hot, to map those whole on the brain and window the rest.
fn section_reads(image: &[u8], beam: usize, sample: &[(String, String, Vec<u32>)]) {
    struct Counting<'a> {
        image: &'a [u8],
        /// Section starts, ends and names, sorted by start
        spans: Vec<(u32, u32, usize)>,
        reads: std::cell::RefCell<Vec<u64>>,
        pages: std::cell::RefCell<Vec<std::collections::HashSet<u32>>>,
    }
    impl steno_pages::Pages for Counting<'_> {
        fn len(&self) -> u32 {
            self.image.len() as u32
        }
        fn read(&self, offset: u32, out: &mut [u8]) {
            let at = self.spans.partition_point(|s| s.0 <= offset);
            if let Some(&(start, end, i)) = at.checked_sub(1).map(|k| &self.spans[k])
                && offset < end
                && offset >= start
            {
                self.reads.borrow_mut()[i] += 1;
                self.pages.borrow_mut()[i].insert(offset >> 16);
            }
            out.copy_from_slice(&self.image[offset as usize..offset as usize + out.len()]);
        }
    }
    let u32_at = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap_or([0; 4]));
    const NAMES: [&str; 34] = [
        "small",
        "stem slots",
        "stem items",
        "stem ends",
        "stem text",
        "stem text ends",
        "stem cost",
        "stem node items",
        "stem node ends",
        "word text",
        "word text ends",
        "word cost",
        "known slots",
        "spell hashes",
        "spell ranks",
        "spell buckets",
        "morpheme prefix",
        "node words",
        "end start",
        "masks",
        "ends word",
        "ends extra",
        "ctx text",
        "ctx text ends",
        "ctx slots",
        "ctx left",
        "ctx right",
        "ctx rows",
        "ctx next",
        "ctx pmi",
        "shown",
        "names lane",
        "node counts",
        "node big",
    ];
    let mut spans: Vec<(u32, u32, usize)> = (0..34)
        .map(|i| {
            let (off, len) = (u32_at(64 + 8 * i), u32_at(68 + 8 * i));
            (off, off + len, i)
        })
        .collect();
    spans.sort_unstable();
    let c = Counting {
        image,
        spans: spans.clone(),
        reads: std::cell::RefCell::new(vec![0; 34]),
        pages: std::cell::RefCell::new(vec![std::collections::HashSet::new(); 34]),
    };
    let mut m = Model::open_pages(&c, false).expect("opens");
    m.set_beam(beam);
    c.reads.borrow_mut().fill(0);
    c.pages
        .borrow_mut()
        .iter_mut()
        .for_each(std::collections::HashSet::clear);
    let mut strokes = 0u64;
    let mut touched = vec![0u64; 34];
    let mut all_pages: Vec<std::collections::HashSet<u32>> =
        vec![std::collections::HashSet::new(); 34];
    for (outline, _, _) in sample {
        let mut sc = m.scratch();
        let parts: Vec<&str> = outline.split('/').collect();
        for k in 1..=parts.len() {
            let _ = m.answer_with(&mut sc, &parts[..k].join("/"));
            strokes += 1;
            // Distinct pages of each section this stroke touched
            for (i, set) in c.pages.borrow_mut().iter_mut().enumerate() {
                touched[i] += set.len() as u64;
                all_pages[i].extend(set.drain());
            }
        }
    }
    let reads = c.reads.borrow();
    let pages = all_pages;
    let mut order: Vec<usize> = (0..34).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(reads[i]));
    println!(
        "  sections by reads per stroke (beam {beam}): name, reads, MB, pages touched over the run, distinct pages a stroke"
    );
    for i in order.into_iter().filter(|&i| reads[i] > 0) {
        let (s, e, _) = spans.iter().find(|s| s.2 == i).copied().unwrap_or_default();
        println!(
            "    {:<16} {:>9.0} {:>6.2} {:>5} {:>7.1}",
            NAMES[i],
            reads[i] as f64 / strokes as f64,
            f64::from(e - s) / 1e6,
            pages[i].len(),
            touched[i] as f64 / strokes as f64
        );
    }
}

/// The ESP32-S3's data cache (64 KB, 8 ways, `line` bytes a line, least recently used way replaced) in front of the
/// image: every read of the model goes through it (the image laid out in address space as in the file), asked
/// stroke by stroke as the brain asks. Lines fetched from flash per stroke, and which sections they are in: the
/// part of a stroke's time on the brain that is not the core's own work.
fn dcache(image: &[u8], beam: usize, line: u32, sample: &[(String, String, Vec<u32>)]) {
    const SIZE: u32 = 64 << 10;
    const WAYS: usize = 8;
    struct Sim<'a> {
        image: &'a [u8],
        line_shift: u32,
        sets: u32,
        /// (line tag + 1, last use) per way of each set
        ways: std::cell::RefCell<Vec<(u32, u64)>>,
        clock: std::cell::Cell<u64>,
        misses: std::cell::Cell<u64>,
        reads: std::cell::Cell<u64>,
        spans: Vec<(u32, u32, usize)>,
        by_section: std::cell::RefCell<Vec<u64>>,
    }
    impl Sim<'_> {
        fn touch(&self, tag: u32, offset: u32) {
            let set = (tag % self.sets) as usize * WAYS;
            let now = self.clock.get() + 1;
            self.clock.set(now);
            let mut ways = self.ways.borrow_mut();
            let ways = &mut ways[set..set + WAYS];
            if let Some(w) = ways.iter_mut().find(|w| w.0 == tag + 1) {
                w.1 = now;
                return;
            }
            self.misses.set(self.misses.get() + 1);
            let at = self.spans.partition_point(|s| s.0 <= offset);
            if let Some(&(_, end, i)) = at.checked_sub(1).map(|k| &self.spans[k])
                && offset < end
            {
                self.by_section.borrow_mut()[i] += 1;
            }
            if let Some(w) = ways.iter_mut().min_by_key(|w| w.1) {
                *w = (tag + 1, now);
            }
        }
    }
    impl steno_pages::Pages for Sim<'_> {
        fn len(&self) -> u32 {
            self.image.len() as u32
        }
        fn read(&self, offset: u32, out: &mut [u8]) {
            self.reads.set(self.reads.get() + 1);
            let last = offset + out.len().max(1) as u32 - 1;
            for tag in offset >> self.line_shift..=last >> self.line_shift {
                self.touch(tag, offset);
            }
            out.copy_from_slice(image_at(self.image, offset, out.len()));
        }
    }
    fn image_at(image: &[u8], offset: u32, len: usize) -> &[u8] {
        &image[offset as usize..offset as usize + len]
    }
    let u32_at = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap_or([0; 4]));
    let mut spans: Vec<(u32, u32, usize)> = (0..34)
        .map(|i| {
            let (off, len) = (u32_at(64 + 8 * i), u32_at(68 + 8 * i));
            (off, off + len, i)
        })
        .collect();
    spans.sort_unstable();
    let sets = SIZE / line / WAYS as u32;
    let sim = Sim {
        image,
        line_shift: line.trailing_zeros(),
        sets,
        ways: std::cell::RefCell::new(vec![(0, 0); sets as usize * WAYS]),
        clock: std::cell::Cell::new(0),
        misses: std::cell::Cell::new(0),
        reads: std::cell::Cell::new(0),
        spans,
        by_section: std::cell::RefCell::new(vec![0; 34]),
    };
    let mut m = Model::open_pages(&sim, false).expect("opens");
    m.set_beam(beam);
    sim.by_section.borrow_mut().fill(0);
    let (mut misses, mut reads) = (Vec::new(), Vec::new());
    for (outline, _, _) in sample {
        let mut sc = m.scratch();
        let parts: Vec<&str> = outline.split('/').collect();
        for k in 1..=parts.len() {
            let (m0, r0) = (sim.misses.get(), sim.reads.get());
            let _ = m.answer_with(&mut sc, &parts[..k].join("/"));
            misses.push(sim.misses.get() - m0);
            reads.push(sim.reads.get() - r0);
        }
    }
    let line_of = |v: &mut Vec<u64>| {
        v.sort_unstable();
        let n = v.len().max(1);
        let at = |p: usize| v.get((n - 1) * p / 100).copied().unwrap_or(0);
        format!(
            "mean {:7.0}  p50 {:6}  p95 {:6}  p99 {:6}  max {:6}",
            v.iter().sum::<u64>() as f64 / n as f64,
            at(50),
            at(95),
            at(99),
            at(100)
        )
    };
    println!(
        "  data cache 64 KB, 8 ways, {line} B lines: lines fetched per stroke {}",
        line_of(&mut misses)
    );
    println!("    reads per stroke {}", line_of(&mut reads));
    let by = sim.by_section.borrow();
    let mut order: Vec<usize> = (0..34).filter(|&i| by[i] > 0).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(by[i]));
    let n = misses.len().max(1) as f64;
    let top: Vec<String> = order
        .iter()
        .take(8)
        .map(|&i| format!("section {i}: {:.0}", by[i] as f64 / n))
        .collect();
    println!(
        "    lines fetched per stroke by section: {}",
        top.join(", ")
    );
}

/// Every run asked stroke by stroke with a few steps a call (1 to 8, by the call's number), again and again until
/// its reading is not cut short, as the brain reads a slow stroke in slices: the answers that differ from reading
/// the run in one go (must be 0), and how many calls a stroke took.
fn sliced(model: &Model<'_>, sample: &[(String, String, Vec<u32>)]) {
    let (mut differ, mut calls, mut strokes, mut most) = (0usize, 0u64, 0u64, 0u64);
    let (mut groups_differ, mut groups_known, mut groups_calls, mut groups_most) =
        (0usize, 0usize, 0u64, 0u64);
    let mut n = 0u64;
    for (outline, _, _) in sample {
        let (mut sc, mut whole) = (model.scratch(), model.scratch());
        let mut tracing = model.tracing();
        let parts: Vec<&str> = outline.split('/').collect();
        for k in 1..=parts.len() {
            let so_far = parts[..k].join("/");
            let want = model.answer_with(&mut whole, &so_far);
            let mut took = 0u64;
            let got = loop {
                n = n
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                sc.set_step_budget(Some(1 + (n >> 61)));
                let got = model.answer_with(&mut sc, &so_far);
                took += 1;
                if !sc.expired() || took > 1_000_000 {
                    break got;
                }
            };
            differ += usize::from(got != want);
            calls += took;
            most = most.max(took);
            strokes += 1;
            // How the reading split each stroke's keys (the outline commands ask), the same way, in one working
            // memory that goes on from the run a stroke shorter, as the brain's does
            let want = model.groups_after(&so_far, "", false);
            let mut took = 0u64;
            let got = loop {
                n = n
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                tracing.set_step_budget(Some(1 + (n >> 61)));
                let got = model.groups_in(&mut tracing, &so_far, "", false);
                took += 1;
                if !tracing.expired() || took > 1_000_000 {
                    break got;
                }
            };
            groups_differ += usize::from(got != want);
            groups_known += usize::from(want.is_some());
            groups_calls += took;
            groups_most = groups_most.max(took);
        }
    }
    println!(
        "  in slices of 1-8 steps: {differ} answers differ from one go; {:.1} calls a stroke, {most} at most",
        calls as f64 / strokes.max(1) as f64
    );
    // A stroke's readings made only when near enough, against all of them listed and the far ones dropped: every
    // stroke of the sample as a word's first and as a later one, and strokes of many keys (any eleven to twenty)
    let (mut checked, mut readings_differ) = (0usize, 0usize);
    let mut strokes_seen: Vec<u32> = sample
        .iter()
        .flat_map(|(outline, _, _)| outline.split('/').filter_map(steno_solver::parse_stroke))
        .collect();
    strokes_seen.sort_unstable();
    strokes_seen.dedup();
    for round in 0..400u64 {
        let mut bits = 0u32;
        let keys = 11 + round % 10;
        while u64::from(bits.count_ones()) < keys {
            n = n
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            bits |= 1 << ((n >> 59) % 23);
        }
        strokes_seen.push(bits);
    }
    for &stroke in &strokes_seen {
        for first in [true, false] {
            checked += 1;
            readings_differ += usize::from(!model.readings_agree(stroke, first));
        }
    }
    println!(
        "  a stroke's readings made only when near the cheapest: {readings_differ} of {checked} differ from all of \
         them listed"
    );
    println!(
        "  the key groups of a reading in slices of 1-8 steps: {groups_differ} of {strokes} differ from one go \
         ({groups_known} with groups); {:.1} calls a run, {groups_most} at most",
        groups_calls as f64 / strokes.max(1) as f64
    );
}
