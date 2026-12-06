//! The packed dictionary read through a page window (the brain's way for a dictionary it cannot map whole) answers
//! exactly as the image mapped whole: every outline, every word, misses, records across page edges.

#![allow(clippy::cast_possible_truncation)]

use steno_engine::dict::{Builder, PackedDict};
use steno_engine::translate::Dictionary;
use steno_pages::{MemMapper, PAGE, Window};

const fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

#[test]
fn a_paged_dictionary_answers_as_the_whole_one() {
    let mut seed = 0x1234_5678_9ABC_DEF0u64;
    let mut entries = Vec::new();
    for i in 0..40_000u32 {
        let n = 1 + (rng(&mut seed) % 4) as usize;
        let strokes: Vec<u32> = (0..n).map(|_| rng(&mut seed) as u32 & 0x7F_FFFF).collect();
        // Texts of every length up to a few hundred bytes, some non-ASCII, so records straddle page edges
        let len = (rng(&mut seed) % 120) as usize;
        let text: String = (0..len)
            .map(|k| {
                if (k + i as usize).is_multiple_of(17) {
                    'é'
                } else {
                    char::from(b'a' + (k % 26) as u8)
                }
            })
            .collect();
        entries.push((strokes, format!("{i}{text}")));
    }
    let mut b = Builder::new();
    b.add_table(entries.clone());
    b.set_words((0..5000u32).map(|i| (format!("word{i}"), i)));
    let image = b.finish(7);
    assert!(
        image.len() > 40 * PAGE as usize / 10,
        "{} bytes",
        image.len()
    );
    let whole = PackedDict::open(&image, true).unwrap();
    for slots in [1, 2, 8] {
        let window = Window::new(MemMapper::new(&image, slots));
        let paged = PackedDict::open_pages(&window, true).unwrap();
        assert_eq!(paged.len(), whole.len());
        assert_eq!(paged.version(), 7);
        assert_eq!(paged.longest_key(), whole.longest_key());
        for (strokes, _) in &entries {
            assert_eq!(
                paged.lookup(strokes).as_deref(),
                whole.lookup(strokes).as_deref()
            );
        }
        for i in 0..2000u32 {
            let miss = [i | 0x80_0000, 5];
            assert_eq!(
                paged.lookup(&miss).as_deref(),
                whole.lookup(&miss).as_deref()
            );
        }
        for i in (0..5000u32).step_by(7) {
            use steno_engine::orthography::WordRank;
            assert_eq!(paged.rank(&format!("word{i}")), Some(i));
            assert_eq!(paged.rank(&format!("word{i}x")), None);
        }
        let a: Vec<(Vec<u32>, String)> = whole.iter().map(|(s, t)| (s, t.to_string())).collect();
        let b: Vec<(Vec<u32>, String)> = paged.iter().map(|(s, t)| (s, t.to_string())).collect();
        assert_eq!(a, b);
        assert!(window.stats().misses > 0);
    }
}

#[test]
fn a_corrupt_paged_image_is_refused() {
    let mut b = Builder::new();
    b.add_table([(vec![1u32], "one".to_string())]);
    let mut image = b.finish(1);
    let last = image.len() - 1;
    image[last] ^= 1;
    let window = Window::new(MemMapper::new(&image, 1));
    assert!(PackedDict::open_pages(&window, true).is_err());
    assert!(PackedDict::open_pages(&window, false).is_ok());
}
