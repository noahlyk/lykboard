//! lyk's solver on the board's brain: a run of strokes that missed every dictionary, read as the word it most
//! likely meant (ARCHITECTURE.md 5.3).
//!
//! [`core`] is lyk-steno-theory's `src/rules/solve/core.rs` (GPL-3.0-or-later, same author; revision 5d9d4e2,
//! 2026-12-11, with the vowel key `ə`: the core of the deployed `05-lyk-solver.rs`), which lyk keeps self-contained
//! so it can be spliced into keymux's plugin unchanged. The board's changes to it, all marked:
//!
//! - `no_std` + `alloc`: `alloc` types, `libm` for the one `log2` (checked equal to `std`'s for every rank in the
//!   real blob), no environment tuning (the constants, as in the plugin), no `Mutex`ed working memory (callers pass
//!   a [`core::Scratch`]; the names model keeps its own inside it).
//! - The model is opened in place from a flat image ([`core::Model::open`], made by [`flatten`] from lyk's
//!   `05-lyk-solver.bin`) instead of decoded into a heap: 28 MB of heap in keymux, a few KB here.
//! - The working memory's slot per trie node (7 MB) is a small hash table ([`core::SlotMap`]).
//! - Generic over its storage (`Model<'a, S>`, [`Mapped`] or [`Paged`]), compiled once per kind: the image mapped
//!   whole reads plain slices, one read through the page window reads columns that may be paged.
//! - A beam width other than 512 ([`core::Model::set_beam`]), for the benchmark.
//! - A hard deadline with best-so-far ([`core::Scratch::set_deadline`]): out of time inside a stroke, the answer is
//!   the best reading of the strokes before it with the rest read back as keys, and the next call goes on from
//!   where this one stopped.
//!
//! Without a deadline and at beam 512 the answers are lyk's own: `tests/equivalence.rs` (and `solver-bench
//! --compare`, against lyk's own decoder) check that.

#![cfg_attr(not(any(test, feature = "std")), no_std)]
#![deny(unsafe_code)]
// lyk's decoder is clean under lyk's own lints (pedantic and nursery, casts allowed where it casts); these are the
// ones the board's workspace flags in it, allowed rather than edited so the code stays lyk's.
#![allow(
    dead_code,
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::many_single_char_names,
    clippy::missing_const_for_fn,
    clippy::must_use_candidate,
    clippy::needless_lifetimes,
    clippy::elidable_lifetime_names,
    clippy::redundant_pub_crate,
    clippy::too_long_first_doc_paragraph,
    clippy::too_many_lines,
    clippy::use_self,
    clippy::items_after_statements,
    clippy::missing_errors_doc
)]

extern crate alloc;

pub mod core;

pub use crate::core::{
    Deadline, FlatError, Model, Reading, Scratch, header_reads, parse_stroke, pin_plan, to_host,
};
/// The model's storage kinds: [`Model::open`] gives a [`Mapped`] one (plain slices, the fast path), the page window
/// a [`Paged`] one.
pub use steno_pages::{Mapped, Paged};

#[cfg(feature = "std")]
pub use crate::core::pack::{blob_id, flatten};

/// CRC-32/ISO-HDLC (zlib) of the flat image's body.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                0xEDB8_8320 ^ (crc >> 1)
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// keymux's stroke bits (`S-` bit 0 ... `#` bit 22, lyk's `+` bit 23 and `ə` bit 24) as the solver's (`#` bit 0,
/// every key one bit higher, `+` where it is, `ə` at [`core::WEAK`]: the solver's bit 24 is lyk's spelling mark
/// `~`, which keymux has no key for). keymux hands lyk's plugin the outline as text, where `ə` parses as `WEAK`.
pub const fn from_host(bits: u32) -> u32 {
    ((bits & 0x3F_FFFF) << 1)
        | ((bits >> 22) & 1)
        | (bits & core::JOIN)
        | if bits & (1 << 24) != 0 { core::WEAK } else { 0 }
}

/// A byte image kept 8-aligned (the flat image needs it): what the brain gets from mapped flash, on the host.
pub struct Aligned {
    words: alloc::vec::Vec<u64>,
    len: usize,
}

impl Aligned {
    pub fn from_bytes(bytes: &[u8]) -> Self {
        let mut words = alloc::vec![0u64; bytes.len().div_ceil(8)];
        bytemuck::cast_slice_mut::<u64, u8>(&mut words)[..bytes.len()].copy_from_slice(bytes);
        Self {
            words,
            len: bytes.len(),
        }
    }

    pub fn bytes(&self) -> &[u8] {
        &bytemuck::cast_slice::<u64, u8>(&self.words)[..self.len]
    }
}
