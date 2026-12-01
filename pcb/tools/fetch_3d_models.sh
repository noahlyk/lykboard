#!/bin/sh
# Download only the KiCad 3D models this board references (about 15 STEP files, ~10 MB) into a user folder, so the 3D viewer and the CAD build
# show the real parts without installing the 3 GB kicad-library-3d package.  Source: the official KiCad 3D library (CC-BY-SA 4.0 with the
# KiCad library exception).  Usage: pcb/tools/fetch_3d_models.sh [DIR]     (default ~/.local/share/steno-3dmodels)
# Use it:  KICAD10_3DMODEL_DIR=<DIR> kicad pcb/kicad/steno.kicad_pcb     (the CAD build sets it itself)
set -eu
cd "$(dirname "$0")/../.."
D="${1:-$HOME/.local/share/steno-3dmodels}"
BASE=https://gitlab.com/kicad/libraries/kicad-packages3D/-/raw/master
grep -oh '(model "${KICAD10_3DMODEL_DIR}/[^"]*"' pcb/kicad/steno.kicad_pcb | sed 's/.*3DMODEL_DIR}\///; s/"$//' | sort -u | while read -r f; do
  [ -s "$D/$f" ] && continue
  mkdir -p "$D/$(dirname "$f")"
  curl -fsS -o "$D/$f.part" "$BASE/$f" && mv "$D/$f.part" "$D/$f" && echo "got $f" || { echo "FAILED $f" >&2; rm -f "$D/$f.part"; }
done
