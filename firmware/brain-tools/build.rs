//! Stamps the host tools' version (`--version`): `LYKBOARD_VERSION` if set (the PKGBUILD's pkgver), else from git,
//! the same scheme as the firmware (`tools/build_version.rs`).

#[path = "../tools/build_version.rs"]
mod build_version;

fn main() {
    println!(
        "cargo:rustc-env=LYKBOARD_VERSION={}",
        build_version::tools_version()
    );
}
