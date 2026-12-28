# Maintainer: noahlyk <noahlykins@gmail.com>
#
# The lykboard's host tools only (no firmware images): lykboard-calib, steno-dict-pack, steno-lexicon-pack, and the
# udev rule that lets the logged-in user reach the board without root. Built from this checkout (firmware/Makefile).
pkgname=lykboard-tools
pkgver=0.1.0
pkgrel=1
pkgdesc="Host tools for the lykboard keyboard: calibration, settings, brain and radio (lykboard-calib), dictionary and lexicon packers"
arch=('x86_64' 'aarch64')
url="https://github.com/noahlyk/lykboard"
license=('GPL-3.0-or-later')
# hidapi's hidraw backend links libudev
depends=('systemd-libs' 'gcc-libs' 'glibc')
makedepends=('rust' 'cargo' 'git' 'make')
optdepends=('keymux: keeps the board in step with its config and steno folder, using these tools'
            'dfu-util: flash the board firmware (firmware/README.md)')
options=('!debug' '!lto')
install=lykboard.install

source=()
sha256sums=()

# Local builds from a git checkout report the tag, commit count and hash, the same as firmware/tools/build_version.rs:
#   1.2.0+8.g0587d41, 0.1.0+g0587d41 before the first tag, `.dirty` with uncommitted changes.
# Without git the declared workspace version is used; exactly on a release tag, the plain version.
pkgver() {
    cd "$startdir"
    local cargo_version
    cargo_version=$(sed -n 's/^version = "\(.*\)"/\1/p' firmware/Cargo.toml | head -n1)
    git rev-parse --git-dir >/dev/null 2>&1 || { echo "${cargo_version:-$pkgver}"; return; }

    local hash dirty="" described
    hash=$(git rev-parse --short=7 HEAD)
    [ -n "$(git status --porcelain --untracked-files=no)" ] && dirty=.dirty
    if described=$(git describe --tags --long --match 'v[0-9]*' 2>/dev/null); then
        # v1.2.0-8-g0587d41
        local g="${described##*-}" rest="${described%-*}"
        local count="${rest##*-}" tag="${rest%-*}"
        tag="${tag#v}"
        if [ "$count" = 0 ] && [ -z "$dirty" ]; then
            echo "$tag"
        else
            echo "$tag+$count.$g$dirty"
        fi
    else
        echo "$cargo_version+g$hash$dirty"
    fi
}

build() {
    cd "$startdir/firmware"
    LYKBOARD_VERSION="$pkgver" make build
}

package() {
    cd "$startdir/firmware"
    LYKBOARD_VERSION="$pkgver" make install DESTDIR="$pkgdir" PREFIX=/usr
}
