//! Puts this crate's memory.x on the linker search path and stamps the firmware version.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]
#[path = "../../tools/build_version.rs"]
mod build_version;

use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    fs::copy("memory.x", out.join("memory.x")).unwrap();
    println!("cargo:rustc-link-search={}", out.display());
    println!("cargo:rerun-if-changed=memory.x");
    // the image header section (radio_link::image), right behind the vector table
    fs::copy("../meta.x", out.join("meta.x")).unwrap();
    println!("cargo:rerun-if-changed=../meta.x");
    // Linker scripts here rather than in .cargo/config.toml rustflags: a RUSTFLAGS environment variable replaces
    // config rustflags entirely and would silently drop them (an empty ELF).
    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    println!("cargo:rustc-link-arg-bins=-Tmeta.x");
    println!(
        "cargo:rustc-env=STENO_FW_VERSION={}",
        build_version::firmware_version()
    );
}
