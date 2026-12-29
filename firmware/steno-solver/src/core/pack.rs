//! LYKS blob -> flat image (host). The decoding is lyk's `Model::load`, step for step, with what it builds into
//! the heap written out as the flat image's sections instead ([`super::flat`]).

use super::flat::{FLAT_MAGIC, FLAT_VERSION, HEADER, sec};
use super::{
    BELOW_PREFIX, BELOW_SUFFIX, BELOW_WORD, COUNT_BIG, COUNT_BLOCK, Costs, MAGIC, Model, Node,
    Reader, SPELLING_BUCKET_BITS, VERSION,
};
use super::{le, outline_hash, rank_cost, spelling_hash};
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// lyk's `Table` while it is built: slots of id + 1, 0 empty.
struct Slots {
    slots: Vec<u32>,
    shift: u32,
}

impl Slots {
    fn new(n: usize) -> Self {
        let bits = (2 * n).max(2).next_power_of_two().trailing_zeros();
        Self {
            slots: vec![0; 1 << bits],
            shift: 64 - bits,
        }
    }
    fn find(&self, hash: u64, same: impl Fn(u32) -> bool) -> usize {
        let t = super::Table::<steno_pages::Mapped> {
            slots: steno_pages::Slice(&self.slots),
            shift: self.shift,
        };
        t.find(hash, same)
    }
}

/// lyk's `Texts` while it is built.
#[derive(Default)]
struct TextsBuf {
    pool: String,
    ends: Vec<u32>,
}

impl TextsBuf {
    fn push(&mut self, text: &str) {
        self.pool.push_str(text);
        self.ends.push(self.pool.len() as u32);
    }
    fn get(&self, at: usize) -> &str {
        let start = at.checked_sub(1).map_or(0, |b| self.ends[b] as usize);
        &self.pool[start..self.ends[at] as usize]
    }
    fn len(&self) -> usize {
        self.ends.len()
    }
}

#[derive(Default)]
struct ListsBuf {
    items: Vec<u32>,
    ends: Vec<u32>,
}

impl ListsBuf {
    fn push(&mut self, items: impl IntoIterator<Item = u32>) {
        self.items.extend(items);
        self.ends.push(self.items.len() as u32);
    }
    fn get(&self, at: usize) -> &[u32] {
        let start = at.checked_sub(1).map_or(0, |b| self.ends[b] as usize);
        &self.items[start..self.ends[at] as usize]
    }
}

/// FNV-1a over the whole blob: the id the handshake reports.
pub fn blob_id(blob: &[u8]) -> u64 {
    blob.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

struct Out {
    bytes: Vec<u8>,
    sections: [(u32, u32); sec::COUNT],
}

impl Out {
    fn put(&mut self, i: usize, data: &[u8]) {
        while !self.bytes.len().is_multiple_of(8) {
            self.bytes.push(0);
        }
        self.sections[i] = (self.bytes.len() as u32, data.len() as u32);
        self.bytes.extend_from_slice(data);
    }
    fn put_u32(&mut self, i: usize, data: &[u32]) {
        self.put(i, bytemuck::cast_slice(data));
    }
}

/// The flat image of a LYKS blob, `None` for a blob this decoder cannot read (another version, truncated).
pub fn flatten(blob: &[u8]) -> Option<Vec<u8>> {
    if blob.len() < 8 || &blob[..4] != MAGIC {
        return None;
    }
    let mut r = Reader { b: blob, at: 4 };
    let c = Costs::new();
    if r.u32() != VERSION {
        return None;
    }
    let small = <Model>::small(&mut r, c)?;
    let small_end = r.at;
    // Board: whether every text a reading can be made of is plain (none begins as a dictionary's macros do: `=`,
    // `{:` or `{*`; a name's `{Mc^}` is no macro): the header says so, and the translator then asks less
    // ([`Model::plain`])
    let fancy =
        |text: &str| text.starts_with('=') || text.starts_with("{:") || text.starts_with("{*");
    let mut plain = !(small.sound_spelling.iter().any(|t| fancy(t))
        || small.suffixes.iter().any(|s| fancy(&s.1))
        || small.two_suffixes.iter().any(|s| fancy(&s.2))
        || small.spelling.iter().any(|s| fancy(&s.1)));
    // --- the rest of `Model::load`, as lyk has it ---
    let n = r.u32() as usize;
    let mut stems = Slots::new(n);
    let mut stem_outlines = ListsBuf::default();
    let mut stem_text = TextsBuf::default();
    let mut stem_cost = Vec::with_capacity(n);
    let mut stem_nodes = ListsBuf::default();
    let mut max_stem = 0;
    for i in 0..n {
        let len = r.u8() as usize;
        stem_outlines.push((0..len).map(|_| r.u32()));
        max_stem = max_stem.max(len);
        stem_text.push(&r.text());
        plain &= !fancy(stem_text.get(i));
        stem_cost.push(rank_cost(r.u32(), c.rank_weight));
        let ends = r.u8();
        stem_nodes.push((0..ends).map(|_| r.u32()));
        let outline = stem_outlines.get(i).to_vec();
        let at = stems.find(outline_hash(outline.iter().copied()), |id| {
            stem_outlines.get(id as usize) == outline.as_slice()
        });
        if stems.slots[at] == 0 {
            stems.slots[at] = i as u32 + 1;
        }
    }
    let n = r.u32() as usize;
    let mut words = TextsBuf::default();
    let mut word_cost = Vec::with_capacity(n);
    for i in 0..n {
        words.push(&r.text());
        plain &= !fancy(words.get(i));
        word_cost.push(rank_cost(r.u32(), c.rank_weight));
    }
    let n = r.u32() as usize;
    let spellings: Vec<(u64, u32)> = r
        .rows(n, 12)
        .map(|row| {
            (
                u64::from_le_bytes(le(row, 0)),
                u32::from_le_bytes(le(row, 8)),
            )
        })
        .collect();
    let mut spelling_buckets = vec![0u32; (1 << SPELLING_BUCKET_BITS) + 1];
    for &(hash, _) in &spellings {
        spelling_buckets[(hash >> (64 - SPELLING_BUCKET_BITS)) as usize + 1] += 1;
    }
    for at in 1..spelling_buckets.len() {
        spelling_buckets[at] += spelling_buckets[at - 1];
    }
    let first_morpheme = words.len() as u32;
    let mut known = Slots::new(words.len());
    for i in 0..words.len() {
        let at = known.find(spelling_hash(words.get(i)), |id| {
            words.get(id as usize) == words.get(i)
        });
        known.slots[at] = i as u32 + 1;
    }
    let n = r.u32() as usize;
    let mut morpheme_prefix = Vec::with_capacity(n);
    for _ in 0..n {
        words.push(&r.text());
        plain &= !fancy(words.get(words.len() - 1));
        word_cost.push(c.morpheme);
        morpheme_prefix.push(r.u8() != 0);
    }
    let n = r.u32() as usize;
    let edge_start: Vec<u32> = r
        .rows(n + 1, 4)
        .map(|row| u32::from_le_bytes(le(row, 0)))
        .collect();
    let end_start: Vec<u32> = r
        .rows(n + 1, 4)
        .map(|row| u32::from_le_bytes(le(row, 0)))
        .collect();
    let m = r.u32() as usize;
    let masks: Vec<u64> = (0..m).map(|_| r.u64()).collect();
    let m = r.u32() as usize;
    if n == 0 || m + 1 != n || edge_start[n] as usize != m {
        return None;
    }
    let mut nodes = vec![
        Node {
            lookahead: u32::MAX / 4,
            ..Node::default()
        };
        n + 1
    ];
    for (at, node) in nodes.iter_mut().enumerate() {
        node.first = edge_start[at] + 1;
    }
    for (k, (row, node)) in r.rows(m, 8).zip(&mut nodes[1..]).enumerate() {
        if u32::from_le_bytes(le(row, 0)) as usize != k + 1 {
            return None;
        }
        (node.class, node.letters, node.flags) = (u16::from_le_bytes(le(row, 4)), row[6], row[7]);
    }
    let m = r.u32() as usize;
    let ends: Vec<(u32, u8)> = r
        .rows(m, 5)
        .map(|row| (u32::from_le_bytes(le(row, 0)), row[4]))
        .collect();
    for at in (0..n).rev() {
        let kids = nodes[at].first as usize..nodes[at + 1].first as usize;
        let mut below = 0;
        let mut best = nodes[at].lookahead;
        let mut skip = u32::from(u16::MAX);
        for &(w, extra) in &ends[end_start[at] as usize..end_start[at + 1] as usize] {
            below |= match w.checked_sub(first_morpheme) {
                None => BELOW_WORD,
                Some(m) if morpheme_prefix[m as usize] => BELOW_PREFIX,
                Some(_) => BELOW_SUFFIX,
            };
            let cost = if w < first_morpheme {
                word_cost[w as usize]
            } else {
                word_cost[w as usize].max(c.morpheme_lookahead)
            };
            best = best.min(cost + u32::from(extra));
        }
        for kid in &nodes[kids] {
            below |= kid.below;
            best = best.min(kid.lookahead);
            skip = skip.min(kid.drop() + kid.lookahead);
        }
        (nodes[at].below, nodes[at].lookahead, nodes[at].skip) = (below, best, skip as u16);
    }
    nodes[0].lookahead = 0;
    let unseen = r.u32();
    let n = r.u32() as usize;
    let ctx_n = n;
    let mut ctx_table = Slots::new(n);
    let mut ctx_words = TextsBuf::default();
    let (mut left, mut right, mut rows) = (Vec::new(), Vec::new(), vec![0u32]);
    for i in 0..n {
        ctx_words.push(&r.text());
        left.push(r.u8());
        right.push(r.u8());
        let row = r.u32();
        rows.push(rows[i] + row);
        let at = ctx_table.find(spelling_hash(ctx_words.get(i)), |id| {
            ctx_words.get(id as usize) == ctx_words.get(i)
        });
        ctx_table.slots[at] = i as u32 + 1;
    }
    let m = *rows.last().unwrap_or(&0) as usize;
    let (next, pmi): (Vec<u32>, Vec<i8>) = r
        .rows(m, 5)
        .map(|row| (u32::from_le_bytes(le(row, 0)), row[4].cast_signed()))
        .unzip();
    let nested = r.u32() as usize;
    let names = if nested == 0 {
        Vec::new()
    } else {
        let inner = blob.get(r.at..r.at + nested)?;
        r.at += nested;
        let names = flatten(inner)?;
        plain &= names.get(60).is_some_and(|flags| flags & 1 != 0);
        names
    };
    let shown_start = r.at;
    let n = r.u32() as usize;
    for _ in 0..n {
        let (key, shown) = (r.str(), r.str());
        plain &= !(fancy(&key) || fancy(&shown));
    }
    if r.at != blob.len() {
        return None;
    }
    let _ = small;

    // --- write the sections ---
    let mut out = Out {
        bytes: vec![0u8; HEADER + 8 * sec::COUNT],
        sections: [(0, 0); sec::COUNT],
    };
    // The small tables keep the blob's own bytes, headed by its magic and version
    out.put(sec::SMALL, &blob[..small_end]);
    out.put_u32(sec::STEM_SLOTS, &stems.slots);
    out.put_u32(sec::STEM_ITEMS, &stem_outlines.items);
    out.put_u32(sec::STEM_ENDS, &stem_outlines.ends);
    out.put(sec::STEM_TEXT, stem_text.pool.as_bytes());
    out.put_u32(sec::STEM_TEXT_ENDS, &stem_text.ends);
    out.put_u32(sec::STEM_COST, &stem_cost);
    out.put_u32(sec::STEM_NODE_ITEMS, &stem_nodes.items);
    out.put_u32(sec::STEM_NODE_ENDS, &stem_nodes.ends);
    out.put(sec::WORD_TEXT, words.pool.as_bytes());
    out.put_u32(sec::WORD_TEXT_ENDS, &words.ends);
    out.put_u32(sec::WORD_COST, &word_cost);
    out.put_u32(sec::KNOWN_SLOTS, &known.slots);
    let hashes: Vec<u64> = spellings.iter().map(|e| e.0).collect();
    let ranks: Vec<u32> = spellings.iter().map(|e| e.1).collect();
    out.put(sec::SPELL_HASHES, bytemuck::cast_slice(&hashes));
    out.put_u32(sec::SPELL_RANKS, &ranks);
    out.put_u32(sec::SPELL_BUCKETS, &spelling_buckets);
    out.put(
        sec::MORPHEME_PREFIX,
        &morpheme_prefix
            .iter()
            .map(|&p| u8::from(p))
            .collect::<Vec<_>>(),
    );
    // Board: a word a node and a count byte in a block of twelve; a blob whose nodes do not fit is refused
    let n = nodes.len() - 1;
    let hot: Vec<u32> = nodes[..n].iter().map(|n| n.hot()).collect::<Option<_>>()?;
    let mut counts = vec![[0u32; 4]; n.div_ceil(COUNT_BLOCK)];
    let mut big = Vec::new();
    for at in 0..n {
        let count = nodes[at + 1].first.checked_sub(nodes[at].first)?;
        let (block, k) = (&mut counts[at / COUNT_BLOCK], at % COUNT_BLOCK);
        if k == 0 {
            block[0] = nodes[at].first;
        }
        if count >= COUNT_BIG {
            big.extend([at as u32, count]);
        }
        block[1 + k / 4] |= count.min(COUNT_BIG) << (8 * (k % 4));
    }
    out.put_u32(sec::NODE_HOT, &hot);
    out.put_u32(sec::NODE_COUNTS, bytemuck::cast_slice(&counts));
    out.put_u32(sec::NODE_BIG, &big);
    out.put_u32(sec::END_START, &end_start);
    out.put(sec::MASKS, bytemuck::cast_slice(&masks));
    out.put_u32(
        sec::ENDS_WORD,
        &ends.iter().map(|e| e.0).collect::<Vec<_>>(),
    );
    out.put(
        sec::ENDS_EXTRA,
        &ends.iter().map(|e| e.1).collect::<Vec<_>>(),
    );
    out.put(sec::CTX_TEXT, ctx_words.pool.as_bytes());
    out.put_u32(sec::CTX_TEXT_ENDS, &ctx_words.ends);
    out.put_u32(sec::CTX_SLOTS, &ctx_table.slots);
    out.put(sec::CTX_LEFT, &left);
    out.put(sec::CTX_RIGHT, &right);
    out.put_u32(sec::CTX_ROWS, &rows);
    out.put_u32(sec::CTX_NEXT, &next);
    out.put(sec::CTX_PMI, bytemuck::cast_slice(&pmi));
    // The shown names as the blob has them: `n u32`, then each pair as two u16-length strings
    out.put(sec::SHOWN, &blob[shown_start..]);
    out.put(sec::NAMES, &names);
    while !out.bytes.len().is_multiple_of(8) {
        out.bytes.push(0);
    }
    let total = out.bytes.len() as u32;
    let mut header = [0u8; HEADER];
    header[..4].copy_from_slice(FLAT_MAGIC);
    let mut w = |at: usize, v: u32| header[at..at + 4].copy_from_slice(&v.to_le_bytes());
    w(4, FLAT_VERSION);
    w(8, VERSION);
    w(24, stems.shift);
    w(28, known.shift);
    // lyk always has the context table, empty or not; its shift is never 0
    let _ = ctx_n;
    w(32, ctx_table.shift);
    w(36, first_morpheme);
    w(40, max_stem as u32);
    w(44, unseen);
    w(48, sec::COUNT as u32);
    w(56, total);
    w(60, u32::from(plain));
    header[16..24].copy_from_slice(&blob_id(blob).to_le_bytes());
    out.bytes[..HEADER].copy_from_slice(&header);
    for (i, (off, len)) in out.sections.iter().enumerate() {
        out.bytes[HEADER + 8 * i..HEADER + 8 * i + 4].copy_from_slice(&off.to_le_bytes());
        out.bytes[HEADER + 8 * i + 4..HEADER + 8 * i + 8].copy_from_slice(&len.to_le_bytes());
    }
    let crc = crate::crc32(&out.bytes[HEADER..]);
    out.bytes[52..56].copy_from_slice(&crc.to_le_bytes());
    Some(out.bytes)
}
