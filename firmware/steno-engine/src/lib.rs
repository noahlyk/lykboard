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
//! - [`engine::Engine`] is keymux's engine loop around the translator: the modes (`{:outline:...}`, the wrap),
//!   `{:normal}`, held repeats, first-up.
//! - [`notation`] writes outlines in the theory's own notation.
//!
//! What differs from keymux is listed in `translate`'s and `regex`'s module comments.

#![cfg_attr(not(any(test, feature = "std")), no_std)]
#![forbid(unsafe_code)]
// keymux's own pedantic opt-outs (its `src/lib.rs`), so the ported code reads as keymux's.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::format_push_string,
    clippy::implicit_hasher,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_fields_in_debug,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self,
    // keymux silences these where they fire; the port keeps keymux's code shape
    clippy::collapsible_if,
    clippy::literal_string_with_formatting_args,
    clippy::too_long_first_doc_paragraph
)]

extern crate alloc;

pub mod action;
pub mod controls;
pub mod dict;
pub mod engine;
pub mod formatter;
pub mod layout;
pub mod meta;
pub mod notation;
pub mod orthography;
pub mod regex;
pub mod translate;

/// CRC-32/ISO-HDLC (zlib), for the image checks.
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
