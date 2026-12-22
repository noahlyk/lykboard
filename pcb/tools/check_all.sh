#!/bin/sh
# Run every PCB check on the committed board in pcb/kicad/ and print one summary (DRC, fab spec (house spacing / ring / edge rules), ERC, plate DRC, USB pair,
# bottom-side holes, standoffs, outline margin to the keycaps, BOM, connectivity, schematic parity, manufacturability
# (drills, rings, mask web, acid traps, export), power integrity, signal integrity, no trespassing (vias between, or tracks within 0.2 mm of, the pads of foreign passives), brain decoupling
# (rev B caps within 2 / 3 mm of their pins, GND via at each), LEDs (chain order, cut-outs under the RGB windows, copper clear of the cut-outs, 5 V rail), routing hygiene (no loops or same-net crossings, quality limits), via to pad (mask dam between every via and every SMD pad)).
# Usage: pcb/tools/check_all.sh   (needs kicad-cli, python3 with pcbnew; scratch goes to $TMPDIR, default ~/.cache/tmp; /tmp is RAM-backed on the dev machine)
set -u
cd "$(dirname "$0")/.." || exit 2
mkdir -p "${TMPDIR:-$HOME/.cache/tmp}"
T=$(mktemp -d "${TMPDIR:-$HOME/.cache/tmp}/steno-check.XXXXXX"); trap 'rm -rf "$T"' EXIT
fail=0
step() { printf '%-26s' "$1"; shift; if out=$("$@" 2>&1); then echo "ok   $(echo "$out" | tail -1)"; else echo "FAIL $(echo "$out" | tail -1)"; fail=1; fi; }

step "DRC"             python3 -I tools/check_drc.py
step "Fab spec"        python3 -I tools/check_spec.py

erc=$(kicad-cli sch erc --severity-all -o "$T/erc.rpt" kicad/steno.kicad_sch 2>&1)
printf '%-26s' "ERC"; if echo "$erc" | grep -q 'Found 0 violations'; then echo "ok   0 violations"; else echo "FAIL $(echo "$erc" | grep -i found)"; fail=1; fi

kicad-cli pcb drc --severity-all --format report -o "$T/plate.rpt" kicad/plate.kicad_pcb >/dev/null 2>&1
printf '%-26s' "Plate DRC"; if grep -q 'Found 0 DRC violations' "$T/plate.rpt"; then echo "ok   0 violations"; else echo "FAIL $(grep -E '^\*\* Found' "$T/plate.rpt" | head -2 | tr '\n' ' ')"; fail=1; fi

step "USB pair"        python3 -I tools/check_usb.py
step "Bottom-side holes" python3 -I tools/check_bottom.py
step "No bottom parts through the top" python3 -I tools/check_tht_tops.py
step "Standoffs"       python3 -I tools/check_standoffs.py
step "Outline margin"  python3 -I tools/check_outline.py
step "BOM vs board"    python3 -I tools/check_bom.py
step "Parts index"      python3 -I tools/parts_index.py --check
step "Silkscreen"      python3 -I tools/silk.py --check
step "Connectivity"    python3 -I tools/check_connectivity.py
step "Schematic parity" python3 -I tools/check_parity.py
step "Manufacturability" python3 -I tools/check_mfg.py --export
step "Power integrity" python3 -I tools/check_power.py
step "Signal integrity" python3 -I tools/check_si.py
step "No trespassing"  python3 -I tools/check_trespass.py
step "Brain decoupling" python3 -I tools/check_decap.py
step "Via to pad"       python3 -I tools/check_via_pad.py
step "Orientation"      python3 -I tools/check_orientation.py
step "LEDs"              python3 -I tools/check_leds.py
step "Routing hygiene"   python3 -I tools/check_routing.py
echo; [ $fail = 0 ] && echo "ALL CHECKS PASSED" || echo "SOME CHECKS FAILED"
exit $fail
