// Firmware version string for build scripts (included with #[path] by app/build.rs and bootloader/build.rs).
//
// Same scheme as keymux: STENO_FW_VERSION wins; otherwise `git describe --tags --long --match 'v[0-9]*'` gives
// `1.2.3+45.gabcdef0`; with no tag yet, `<Cargo version>+g<hash>`; `.dirty` when tracked files have uncommitted
// changes; no git at all, the plain Cargo version. Only a build exactly on a release tag reports a plain version.

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8(out.stdout).ok()?.trim().to_owned())
}

pub fn firmware_version() -> String {
    println!("cargo:rerun-if-env-changed=STENO_FW_VERSION");
    if let Ok(v) = std::env::var("STENO_FW_VERSION")
        && !v.is_empty()
    {
        return v;
    }
    let pkg = std::env::var("CARGO_PKG_VERSION").unwrap();
    if let Some(dir) = git(&["rev-parse", "--absolute-git-dir"]) {
        println!("cargo:rerun-if-changed={dir}/HEAD");
        println!("cargo:rerun-if-changed={dir}/index");
        println!("cargo:rerun-if-changed={dir}/refs/tags");
    }
    let Some(hash) = git(&["rev-parse", "--short=7", "HEAD"]) else {
        return pkg;
    };
    let dirty =
        git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    let suffix = if dirty { ".dirty" } else { "" };
    match git(&["describe", "--tags", "--long", "--match", "v[0-9]*"]) {
        Some(d) => {
            // v1.2.3-45-gabcdef0
            let mut parts = d.rsplitn(3, '-');
            let (g, n, tag) = (
                parts.next().unwrap_or(""),
                parts.next().unwrap_or("0"),
                parts.next().unwrap_or(""),
            );
            let tag = tag.trim_start_matches('v');
            if n == "0" && !dirty {
                tag.to_owned()
            } else {
                format!("{tag}+{n}.{g}{suffix}")
            }
        }
        None => format!("{pkg}+g{hash}{suffix}"),
    }
}
