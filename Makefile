# lykboard: reproduce and check the whole design.  See docs/SETUP.md for the tools.
PCB := pcb/kicad
.PHONY: help layout pcb check fab jlcasm plate print outline clean cad fabpack test test-all models3d showcase brain-build brain-clippy brain-image check-order minimal-view minimal-svg

help:
	@echo "make layout   regenerate pcb/layout.json from layout/layout.html (node)"
	@echo "make pcb      regenerate the KiCad project from layout.json (placement only; routing is a separate step, see pcb/README.md)"
	@echo "make check    run every PCB check (DRC, ERC, plate DRC, USB pair, holes, standoffs, BOM)"
	@echo "make plate    regenerate the top plate pcb/kicad/plate.kicad_pcb + plate.kicad_pro from the PCB outline and layout.json"
	@echo "make fab      write Gerbers and drill files to pcb/fab/ (not committed)"
	@echo "make print    1:1 layout print PDF (layout/print/)"
	@echo "make outline  outline drawing pcb/kicad/renders/outline.png"
	@echo "make jlcasm   JLCPCB assembly BOM + CPL into cad/fab/jlc/ (no CAD needed; JLC_ARGS=\"--exclude U300 Y1\" for hybrid orders; docs/shopping-list.md section 6)"
	@echo "make fabpack  write the ready-to-send folder cad/fab/ (needs make cad first; docs/manufacturing.md)"
	@echo "make test     fast tests (unit, consistency, CAD report, negative checks), about 30 s; see tests/README.md"
	@echo "make test-all everything: fast tests plus check_all.sh, make cad and firmware cargo test (STENO_SLOW=1, many minutes)"
	@echo "make check-order   live check of docs/order/lcsc.csv against LCSC packs and stock (network)"
	@echo "make brain-build   ESP32-S3 brain firmware (needs espup: firmware/brain/README.md): cargo +esp build --release"
	@echo "make brain-clippy  clippy -D warnings on the brain crate (+esp)"
	@echo "make brain-image   flashable merged image firmware/brain/target/brain-merged.bin (or $$CARGO_TARGET_DIR/brain-merged.bin) (espflash; FLASH_MB=128, or 64), prints the sizes"
	@echo "make minimal-view  write pcb/kicad/steno-minimal.kicad_pcb: a COPY with a Stage field on every part and DNP on all but the minimum-population set (docs/minimal-bringup.md section 7); the real board is not touched"
	@echo "make minimal-svg   redraw the placement images docs/img/min-*.svg of the minimum-population guide"
	@echo "make clean    remove pcb/fab/ and pcb/tools/__pycache__"
	@echo "make -C firmware build|install|version|check|pkg   host tools package lykboard-tools (firmware/Makefile, PKGBUILD)"
	@echo "make cad      3D CAD of the whole keyboard + case: cad/step, cad/stl, cad/renders, then cad/src/check.py (venv: cad/README.md)"

layout:
	node pcb/tools/export-layout.js

# WARNING: this rewrites an UNROUTED board over pcb/kicad/steno.kicad_pcb and regenerates every generated file next to it:
# steno.kicad_pcb, steno.kicad_pro, steno.kicad_dru, steno.kicad_sch, steno.kicad_sym, fp-lib-table, sym-lib-table,
# steno_fp.pretty/*.kicad_mod, bom.csv, netlist.md, libhmk-analog.json, plate-outline.json.  Routing, plane/via work and
# local hand edits in them are lost.  Route with pcb/tools/route_all.sh afterwards (pcb/README.md section 3).  Try it safely with:
#   STENO_OUT=~/.cache/gen-out make pcb      (writes there instead of pcb/kicad/)
pcb:
	python3 pcb/tools/generate.py

plate:
	python3 pcb/tools/plate.py

check:
	pcb/tools/check_all.sh

fab:
	rm -rf pcb/fab && mkdir -p pcb/fab
	kicad-cli pcb export gerbers --output pcb/fab/ $(PCB)/steno.kicad_pcb
	kicad-cli pcb export drill --output pcb/fab/ $(PCB)/steno.kicad_pcb
	kicad-cli pcb export gerbers --output pcb/fab/plate/ $(PCB)/plate.kicad_pcb
	kicad-cli pcb export drill --output pcb/fab/plate/ $(PCB)/plate.kicad_pcb
	@echo "Gerbers in pcb/fab/. Check them in the fab's viewer before ordering; ask before uploading."

print:
	python3 layout/print/make-print.py

# Minimum-population guide (docs/minimal-bringup.md). Read-only on the board; the copy is generated, not committed (.gitignore).
minimal-view:
	python3 pcb/tools/min_population.py minimal-pcb
	@echo "open $(PCB)/steno-minimal.kicad_pcb in KiCad (docs/minimal-bringup.md section 7)"

minimal-svg:
	python3 pcb/tools/min_population.py svg

outline:
	python3 pcb/tools/render_outline.py

CAD_PY ?= $(HOME)/.cache/steno-cad-venv/bin/python
cad:
	nice -n 10 $(CAD_PY) cad/src/build.py
	nice -n 10 $(CAD_PY) cad/src/check.py
ifneq ($(CASE_VARIANT),dongle8)
	nice -n 10 $(CAD_PY) cad/src/kicad_models.py
endif

# CASE_VARIANT=dongle8 make cad: the older 8 mm case with the dongle slot, written to cad/out/dongle8/ (cad/ASSEMBLY.md)
# KiCad's 3D viewer models (coloured switch, stem, keycap, plate, case, hardware in pcb/kicad/3d/) from the assembly STEP: needs `make cad` first
models3d:
	nice -n 10 $(CAD_PY) cad/src/kicad_models.py
	python3 pcb/tools/attach_3d_models.py

# a copy of the board for looking at (keyboard as built: caps, plate, hardware; case off): open pcb/kicad/steno-showcase.kicad_pcb in KiCad.  Not for the fab.
showcase: models3d
	python3 pcb/tools/showcase.py
	git checkout pcb/kicad/steno.kicad_pro 2>/dev/null || true

# Ready-to-send manufacturing folder cad/fab/ (plate DXF/SVG, case STEP/STL, PCB Gerbers, MANIFEST).  Needs `make cad` outputs.  Never uploads anything; see docs/manufacturing.md.
fabpack:
	nice -n 10 $(CAD_PY) cad/src/export_fab.py

# JLCPCB assembly upload files (BOM + CPL, bottom side) from the board and pcb/kicad/bom.csv; make fabpack also writes them.  Uploads nothing.
JLC_ARGS ?=
jlcasm:
	nice -n 10 python3 -I pcb/tools/make_jlc_assembly.py $(JLC_ARGS)

# ---- ESP32-S3 brain (firmware/brain, its own workspace; Xtensa toolchain from `espup install`) ----
ESP_ENV ?= $(HOME)/export-esp.sh
# Cargo's target directory for the brain: CARGO_TARGET_DIR if set (relative ones are relative to firmware/brain, where
# cargo runs), else firmware/brain/target
BRAIN_TARGET = $(abspath $(if $(CARGO_TARGET_DIR),$(if $(filter /%,$(CARGO_TARGET_DIR)),,firmware/brain/)$(CARGO_TARGET_DIR),firmware/brain/target))
BRAIN_ELF = $(BRAIN_TARGET)/xtensa-esp32s3-none-elf/release/steno-brain
# STENO_FW_VERSION for the brain, as PKGBUILD pkgver() would give it: `1.2.3+45.gabcdef0`, `0.1.0+gabcdef0` before the
# first tag, `.dirty` with uncommitted changes. Empty without git (brain/build.rs then uses the Cargo version).
BRAIN_VERSION = $(or $(STENO_FW_VERSION),$(shell h=$$(git rev-parse --short=7 HEAD 2>/dev/null) || exit 0; \
  d=; test -z "$$(git status --porcelain --untracked-files=no)" || d=.dirty; \
  if t=$$(git describe --tags --long --match 'v[0-9]*' 2>/dev/null); then \
    g=$${t##*-}; t=$${t%-*}; n=$${t##*-}; t=$${t%-*}; t=$${t#v}; \
    if test $$n = 0 && test -z "$$d"; then echo $$t; else echo $$t+$$n.$$g$$d; fi; \
  else v=$$(sed -n 's/^version = "\(.*\)"/\1/p' firmware/brain/Cargo.toml); echo $$v+g$$h$$d; fi))
BRAIN_CARGO = cd firmware/brain && . $(ESP_ENV) && env -u RUSTFLAGS STENO_FW_VERSION="$(BRAIN_VERSION)" nice -n 10 cargo +esp
# Live check of docs/order/lcsc.csv against LCSC minimums, multiples and stock (needs network; run before ordering)
check-order:
	python3 -I pcb/tools/check_lcsc_order.py

brain-build:
	$(BRAIN_CARGO) build --release --locked

brain-clippy:
	$(BRAIN_CARGO) clippy --release --locked -- -D warnings

# FLASH_MB: 128 (W25Q01JV) or 64 (W25Q512JV), picks the partition table and the image header's size
FLASH_MB ?= 128
# --skip-padding: the merged image without the 0xFF tail up to the flash size (what `lykboard-calib brain recover` streams)
brain-image: brain-build
	cd firmware/brain && . $(ESP_ENV) && espflash save-image --chip esp32s3 --merge --skip-padding --flash-size $(FLASH_MB)mb \
	  --partition-table partitions-$(FLASH_MB)mb.csv $(BRAIN_ELF) $(BRAIN_TARGET)/brain-merged.bin
	cd firmware/brain && . $(ESP_ENV) && espflash partition-table partitions-$(FLASH_MB)mb.csv
	cd firmware/brain && . $(ESP_ENV) && xtensa-esp32s3-elf-size -A $(BRAIN_ELF) | grep -E '^\.(text|rodata|rwtext|data|bss|stack|vectors) ' ; ls -l $(BRAIN_TARGET)/brain-merged.bin

clean:
	rm -rf pcb/fab pcb/tools/__pycache__

# ---- tests (tests/README.md) ----
PYTHON ?= python3
.PHONY: test test-all
# fast: unit + consistency + CAD-report/negative checks, about 30 s, no routers; the pcbnew 'Debug: Adding duplicate image handler' lines on stderr are KiCad noise
test:
	$(PYTHON) -W ignore -m unittest discover -s tests -t tests -v
# everything: adds check_all.sh, `make cad` (rebuild + 45+ geometry checks) and firmware `cargo test` (many minutes)
test-all:
	STENO_SLOW=1 $(PYTHON) -W ignore -m unittest discover -s tests -t tests -v
