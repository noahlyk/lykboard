# Host tools of the lykboard: lykboard-calib, steno-dict-pack, steno-lexicon-pack (no firmware images; those are
# `cargo fw-build`, README.md). Run from firmware/. The repository root's Makefile is the PCB and CAD one.
#
# The version comes from git (tools/build_version.rs), the same as the PKGBUILD's pkgver():
#   tag v1.2.0 checked out        -> 1.2.0
#   8 commits past v1.2.0         -> 1.2.0+8.g0587d41
#   no tag yet                    -> 0.1.0+g0587d41 (the workspace version)
#   uncommitted changes           -> ... .dirty
# LYKBOARD_VERSION overrides it (the PKGBUILD passes its pkgver).

PREFIX ?= /usr/local
DESTDIR ?=
# udev reads /usr/lib/udev/rules.d (and /etc/udev/rules.d), not /usr/local: set UDEVDIR for a /usr/local install
UDEVDIR ?= $(PREFIX)/lib/udev/rules.d
CARGO ?= cargo
BINS := lykboard-calib steno-dict-pack steno-lexicon-pack
PKGS := -p lykboard-calib -p steno-brain-tools
REL := $(or $(CARGO_TARGET_DIR),target)/release
LICDIR = $(DESTDIR)$(PREFIX)/share/licenses/lykboard-tools
# The workspace's release profile is the firmware's (debug info kept in the ELF); the host tools do not need it.
HOST_PROFILE := CARGO_PROFILE_RELEASE_DEBUG=0

.PHONY: all build install uninstall version clean check pkg

all: build

build:
	$(HOST_PROFILE) $(CARGO) build --release --locked $(PKGS) $(addprefix --bin ,$(BINS))

install: build
	install -Dm755 -t $(DESTDIR)$(PREFIX)/bin $(addprefix $(REL)/,$(BINS))
	install -Dm644 tools/50-lykboard.rules $(DESTDIR)$(UDEVDIR)/50-lykboard.rules
	install -Dm644 ../LICENSE $(LICDIR)/LICENSE
	install -Dm644 ../NOTICE $(LICDIR)/NOTICE
	@echo "installed lykboard-tools $$($(DESTDIR)$(PREFIX)/bin/lykboard-calib --version | cut -d' ' -f2) to $(DESTDIR)$(PREFIX)/bin"

uninstall:
	rm -f $(addprefix $(DESTDIR)$(PREFIX)/bin/,$(BINS))
	rm -f $(DESTDIR)$(UDEVDIR)/50-lykboard.rules
	rm -rf $(LICDIR)

version: build
	@for b in $(BINS); do $(REL)/$$b --version; done

# What CI's firmware job runs on the host (.github/workflows/check.yml), without the target builds
check:
	$(CARGO) fmt --all --check
	$(CARGO) clippy --all-targets --locked -- -D warnings
	$(CARGO) test --locked -- --test-threads=4

# Arch package from this checkout (../PKGBUILD); the package lands in the repository root
pkg:
	cd .. && makepkg -f

clean:
	$(CARGO) clean --release $(PKGS)
