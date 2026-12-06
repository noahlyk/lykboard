//! The page window: reads are the bytes, wherever they fall; the least recently used page goes first; columns read
//! the same through a window as from a slice.

#![allow(clippy::cast_possible_truncation)]

use steno_pages::{Col, MemMapper, PAGE, Pages, Whole, Window};

fn data(n: usize) -> Vec<u8> {
    (0..n as u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 7) as u8)
        .collect()
}

#[test]
fn reads_across_page_edges_are_the_bytes() {
    let d = data(5 * PAGE as usize + 123);
    let w = Window::new(MemMapper::new(&d, 2));
    assert_eq!(w.len() as usize, d.len());
    for at in [0, 1, PAGE - 3, 2 * PAGE - 1, 5 * PAGE] {
        let mut out = [0u8; 40];
        let n = out.len().min(d.len() - at as usize);
        w.read(at, &mut out[..n]);
        assert_eq!(&out[..n], &d[at as usize..at as usize + n], "at {at}");
    }
    // A read across two pages maps both
    w.reset_stats();
    w.flush();
    let mut out = [0u8; 8];
    w.read(PAGE - 4, &mut out);
    assert_eq!(w.stats().misses, 2);
}

#[test]
fn the_least_recently_used_page_is_remapped() {
    let d = data(4 * PAGE as usize);
    let w = Window::new(MemMapper::new(&d, 2));
    let mut b = [0u8; 1];
    let page = |p: u32| p * PAGE + 10;
    w.read(page(0), &mut b);
    w.read(page(1), &mut b);
    w.read(page(0), &mut b); // 0 is the most recent now
    w.read(page(2), &mut b); // evicts 1
    assert_eq!(w.stats().misses, 3);
    w.read(page(0), &mut b); // still in
    assert_eq!(w.stats().misses, 3);
    w.read(page(1), &mut b); // was evicted
    assert_eq!(w.stats().misses, 4);
    assert_eq!(w.resident(), 2);
    assert_eq!(w.with_mapper(|m| m.maps), 4);
}

#[test]
fn columns_read_the_same_paged_as_mapped() {
    let words: Vec<u64> = (0..100_000u64).map(|i| i * 3 + (i >> 5)).collect();
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let w = Window::new(MemMapper::new(&bytes, 3));
    let paged: Col<'_, u64> = Col::paged(&w, 0, words.len() as u32);
    let mem: Col<'_, u64> = Col::Mem(&words);
    assert_eq!(paged.len(), mem.len());
    for i in (0..words.len()).step_by(97) {
        assert_eq!(paged.get(i), mem.get(i));
    }
    let (ps, ms) = (paged.slice(1000..90_000), mem.slice(1000..90_000));
    assert!(ps.iter().eq(ms.iter()));
    assert!(ps.iter().rev().take(10).eq(ms.iter().rev().take(10)));
    for x in [0u64, 3, 4, 3001, 300_000, u64::MAX] {
        assert_eq!(ps.binary_search(&x), ms.binary_search(&x), "{x}");
    }
    assert_eq!(paged.try_get(words.len()), None);
    assert_eq!(paged.to_vec(5..9), words[5..9].to_vec());
    // Bytes: u32s, texts short and long, equality, CRC
    let text =
        "a long text, longer than the inline buffer of a Txt: ééé and more and more".repeat(3);
    let mut b = vec![0u8; 3];
    b.extend_from_slice(&7u32.to_le_bytes());
    b.extend_from_slice(text.as_bytes());
    let whole = Whole(&b);
    let pb: Col<'_, u8> = Col::paged(&whole, 0, b.len() as u32);
    let mb: Col<'_, u8> = Col::Mem(&b);
    assert_eq!(pb.u32_at(3), 7);
    assert_eq!(&*pb.text(7..7 + text.len()), text.as_str());
    assert_eq!(&*pb.text(7..12), &text[..5]);
    assert_eq!(&*mb.text(7..12), &text[..5]);
    assert!(pb.eq_at(7, text.as_bytes()));
    assert!(!pb.eq_at(8, text.as_bytes()));
    // A cut inside a character is not UTF-8: empty
    let e = text.find('é').unwrap() + 7;
    assert_eq!(&*pb.text(e..e + 1), "");
    assert_eq!(
        steno_pages::crc32(&pb, 0..b.len()),
        steno_pages::crc32(&mb, 0..b.len())
    );
    let u32s = mb.slice(3..7).cast::<u32>();
    assert!(u32s.is_none() || u32s.unwrap().get(0) == 7);
    assert_eq!(pb.slice(3..7).cast::<u32>().map(|c| c.len()), None);
    assert_eq!(pb.slice(0..8).cast::<u32>().map(|c| c.len()), Some(2));
}
