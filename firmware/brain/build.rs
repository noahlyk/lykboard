//! Linker arguments, here and not in `.cargo/config.toml` `rustflags`: a `RUSTFLAGS` set in the environment
//! (this machine's shell sets clippy lints in it) replaces the config file's `rustflags` and the link then fails
//! with undefined `__exception`; `build.rs` link args are always applied.
fn main() {
    println!("cargo:rustc-link-arg=-nostartfiles");
    println!("cargo:rustc-link-arg=-Tlinkall.x");
    println!("cargo:rerun-if-changed=build.rs");
}
