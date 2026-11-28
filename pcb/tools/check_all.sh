#!/bin/sh
# Run every PCB check on the committed board in pcb/kicad/ and print one summary (DRC, ERC, plate DRC, USB pair,
# bottom-side holes, standoffs, outline margin to the keycaps, BOM).
# Usage: pcb/tools/check_all.sh   (needs kicad-cli, python3 with pcbnew; scratch goes to $TMPDIR)
set -u
cd "$(dirname "$0")/.." || exit 2
T=$(mktemp -d "${TMPDIR:-/tmp}/steno-check.XXXXXX"); trap 'rm -rf "$T"' EXIT
fail=0
step() { printf '%-26s' "$1"; shift; if out=$("$@" 2>&1); then echo "ok   $(echo "$out" | tail -1)"; else echo "FAIL $(echo "$out" | tail -1)"; fail=1; fi; }

kicad-cli pcb drc --severity-all --refill-zones --format report -o "$T/drc.rpt" kicad/steno.kicad_pcb >/dev/null 2>&1
unconn=$(grep -E '^\*\* Found [0-9]+ unconnected' "$T/drc.rpt" | grep -oE '[0-9]+' | head -1)
other=$(grep -E '^\[' "$T/drc.rpt" | grep -v -E 'silk_edge_clearance' | wc -l)
printf '%-26s' "DRC (unconnected/other)"; if [ "${unconn:-1}" = 0 ] && [ "$other" = 0 ]; then echo "ok   0 unconnected, only the USB-C silk-edge warnings"; else echo "FAIL unconnected=${unconn:-?} other=$other"; fail=1; fi

erc=$(kicad-cli sch erc --severity-all -o "$T/erc.rpt" kicad/steno.kicad_sch 2>&1)
printf '%-26s' "ERC"; if echo "$erc" | grep -q 'Found 0 violations'; then echo "ok   0 violations"; else echo "FAIL $(echo "$erc" | grep -i found)"; fail=1; fi

kicad-cli pcb drc --severity-all --format report -o "$T/plate.rpt" kicad/plate.kicad_pcb >/dev/null 2>&1
printf '%-26s' "Plate DRC"; if grep -q 'Found 0 DRC violations' "$T/plate.rpt"; then echo "ok   0 violations"; else echo "FAIL $(grep -E '^\*\* Found' "$T/plate.rpt" | head -2 | tr '\n' ' ')"; fail=1; fi

step "USB pair"        python3 -I tools/check_usb.py
step "Bottom-side holes" python3 -I tools/check_bottom.py
step "Standoffs"       python3 -I tools/check_standoffs.py
step "Outline margin"  python3 -I tools/check_outline.py
step "BOM vs board"    python3 -I tools/check_bom.py
echo; [ $fail = 0 ] && echo "ALL CHECKS PASSED" || echo "SOME CHECKS FAILED"
exit $fail
