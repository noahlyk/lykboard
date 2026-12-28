// Version string for build scripts (included with #[path] by app/build.rs, bootloader/build.rs, brain/build.rs and
// the host tools' calib/build.rs and brain-tools/build.rs).
//
// Same scheme as keymux and the PKGBUILD's pkgver(): the environment variable wins (STENO_FW_VERSION for firmware,
// LYKBOARD_VERSION for the host tools); otherwise `git describe --tags --long --match 'v[0-9]*'` gives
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

/// The firmware's version (`STENO_FW_VERSION` wins).
#[allow(dead_code)]
pub fn firmware_version() -> String {
    version("STENO_FW_VERSION")
}

/// The host tools' version (`LYKBOARD_VERSION` wins; the PKGBUILD sets it to its pkgver).
#[allow(dead_code)]
pub fn tools_version() -> String {
    version("LYKBOARD_VERSION")
}

/// Re-run the build script when the commit, the branch, the tags or the index change (`.dirty` follows the index;
/// an edit that is not yet staged is caught at the next `git status`-touching command or commit). Works in a linked
/// worktree too: `--git-path` resolves HEAD and the index per worktree and the refs in the common directory.
fn watch_git() {
    let mut paths = vec![
        "HEAD".to_owned(),
        "index".to_owned(),
        "packed-refs".to_owned(),
        "refs/tags".to_owned(),
    ];
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        paths.push(branch);
    }
    for p in paths {
        if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", &p]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
}

fn version(var: &str) -> String {
    println!("cargo:rerun-if-env-changed={var}");
    if let Ok(v) = std::env::var(var)
        && !v.is_empty()
    {
        return v;
    }
    let pkg = std::env::var("CARGO_PKG_VERSION").unwrap();
    watch_git();
    let Some(hash) = git(&["rev-parse", "--short=7", "HEAD"]) else {
        return pkg;
    };
    let dirty =
        git(&["status", "--porcelain", "--untracked-files=no"]).is_some_and(|s| !s.is_empty());
    let suffix = if dirty { ".dirty" } else { "" };
    let Some(d) = git(&["describe", "--tags", "--long", "--match", "v[0-9]*"]) else {
        return format!("{pkg}+g{hash}{suffix}");
    };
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
