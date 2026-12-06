//! keymux's steno engine on the board's brain: Plover's translator (longest match over several strokes, undo,
//! redo and the retro macros), its formatter (spacing, capitalisation, attach, glue, case modes, the `{...}` meta
//! commands) and its orthography, ported from `keymux/src/steno` (GPL-3.0-or-later, same author) to `no_std` +
//! `alloc`, and gated by keymux's own reference tests (Plover's outputs for 4,437 stroke sequences, 7,800 suffix
//! spellings).
//!
//! - [`translate::Translator`] turns strokes into [`translate::OutputOp`]s: backspaces, text, key combinations,
//!   engine commands.
//! - [`dict::PackedDict`] is the dictionary, read in place from a byte image ([`dict::Builder`] packs one).
//! - [`translate::Reader`] is where a miss goes next: the lyk solver (`steno-solver`).
//!
//! What differs from keymux is listed in `translate`'s and `regex`'s module comments.

#![cfg_attr(not(any(test, feature = "std")), no_std)]
#![forbid(unsafe_code)]
// Same pedantic opt-outs as keymux and `steno-common`, plus the ones a verbatim port needs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::module_name_repetitions,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::needless_pass_by_value,
    clippy::option_if_let_else
)]

extern crate alloc;

pub mod action;
pub mod controls;
pub mod dict;
pub mod formatter;
pub mod layout;
pub mod meta;
pub mod orthography;
pub mod regex;
pub mod translate;

/// CRC-32/ISO-HDLC (zlib), for the image checks.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { 0xEDB8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    !crc
}
