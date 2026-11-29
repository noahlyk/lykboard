# steno-board: reproduce and check the whole design.  See docs/SETUP.md for the tools.
PCB := pcb/kicad
.PHONY: help layout pcb check fab plate print outline clean cad fabpack

help:
	@echo "make layout   regenerate pcb/layout.json from layout/layout.html (node)"
	@echo "make pcb      regenerate the KiCad project from layout.json (placement only; routing is a separate step, see pcb/HANDOFF.md)"
	@echo "make check    run every PCB check (DRC, ERC, plate DRC, USB pair, holes, standoffs, BOM)"
	@echo "make fab      write Gerbers and drill files to pcb/fab/ (not committed)"
	@echo "make print    1:1 layout print PDF (layout/print/)"
	@echo "make outline  outline drawing pcb/kicad/renders/outline.png"
	@echo "make fabpack  write the ready-to-send folder cad/fab/ (needs make cad first; docs/manufacturing.md)"
	@echo "make cad      3D CAD of the whole keyboard + case: cad/step, cad/stl, cad/renders, then cad/src/check.py (venv: cad/README.md)"

layout:
	node pcb/tools/export-layout.js

# WARNING: this rewrites an UNROUTED board over pcb/kicad/steno.kicad_pcb.  Route with pcb/tools/route.py afterwards (pcb/HANDOFF.md 4a/5).
pcb:
	python3 pcb/tools/generate.py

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

outline:
	python3 pcb/tools/render_outline.py

CAD_PY ?= $(HOME)/.cache/steno-cad-venv/bin/python
cad:
	nice -n 10 $(CAD_PY) cad/src/build.py
	nice -n 10 $(CAD_PY) cad/src/check.py

# Ready-to-send manufacturing folder cad/fab/ (plate DXF/SVG, case STEP/STL, PCB Gerbers, MANIFEST).  Needs `make cad` outputs.  Never uploads anything; see docs/manufacturing.md.
fabpack:
	nice -n 10 $(CAD_PY) cad/src/export_fab.py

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
