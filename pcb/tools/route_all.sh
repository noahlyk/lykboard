#!/bin/sh
# From the generator's placed board to a routed board (76-LED layout, 4 layers).
#   pcb/tools/route_all.sh [WORKDIR] [STAGE ...]     (default ~/.cache/steno-route, all stages; the result is WORKDIR/final.kicad_pcb)
# Stages, each resumable from the files the one before left in WORKDIR (each fits in 10 minutes):
#   pre    generate.py (unrouted board), brain_decap.py, qfn_fanout.py (U400), route.py --scripted-only (USB pair, MCU
#          capacitor stubs, LED 5 V rails, GND / +3V3A fan-out vias, MCU pin fan-out)
#   local  the grid router (pcb/router) on the nets an autorouter leaves open, group by group, locked after each
#   fr     Freerouting 2.5 on F.Cu / B.Cu only (fr_roundtrip.py: In1 / In2 are not in the DSN), 8.75 minutes
#   finish the grid router on what is open (negotiated: unlocked copper may move)
#   post   joins, loops, dangling ends, GND islands, J2 ground, vias off pads, widths, polish, wedges, silk, checks
# THE COMMITTED BOARD was made with these tools and then repaired by hand over several rounds (single vias and segments
# moved, trespassing nets ripped and laid again with tools/rip_violations.py, si_reroute.py).  This script has NOT been
# re-run end to end in this form: expect a board close to the committed one that still needs the checks and such repairs.
# Build the router once first:  (cd pcb/router && cargo build --release).
set -eu
cd "$(dirname "$0")/.."
export TMPDIR="${TMPDIR:-$HOME/.cache/tmp}"; mkdir -p "$TMPDIR"
W="${1:-$HOME/.cache/steno-route}"; [ $# -gt 0 ] && shift; mkdir -p "$W/gen"
W=$(cd "$W" && pwd)
STAGES="${*:-pre local fr finish post}"
BIN=router/target/release/steno-router
[ -x "$BIN" ] || { echo "build the router first: (cd pcb/router && cargo build --release)"; exit 2; }

pro() {   # every board gets the project's rules beside it (without them pcbnew writes a default .kicad_pro)
    for s in "$@"; do cp "$W/gen/kicad/steno.kicad_pro" "$W/$s.kicad_pro"; cp "$W/gen/kicad/steno.kicad_dru" "$W/$s.kicad_dru"; done
}

router() {   # router IN OUT NAME [steno-router arguments]: export, route, import
    in=$1; out=$2; n=$3; shift 3
    python3 router/export_board.py "$in" "$W/$n.json" > "$W/$n.log" 2>&1
    nice -n 10 "$BIN" route --in "$W/$n.json" --out "$W/$n.result.json" --hole-margin 0.35 --threads 4 --connect-limit 400 "$@" >> "$W/$n.log" 2>&1
    python3 router/import_tracks.py "$in" "$W/$n.result.json" "$out" >> "$W/$n.log" 2>&1
    pro "$(basename "$out" .kicad_pcb)"
    echo "$n: $(grep -a 'saved .*failed nets' "$W/$n.log" | sed 's/.*| failed/failed/')"
}

stage_pre() {
    cp fab_spec.json "$W/gen/"
    STENO_OUT="$W/gen/kicad" nice -n 10 python3 tools/generate.py > "$W/gen.log" 2>&1 || { tail "$W/gen.log"; exit 1; }
    pro placed decap fan stage
    cp "$W/gen/kicad/steno.kicad_pcb" "$W/placed.kicad_pcb"
    python3 tools/brain_decap.py "$W/placed.kicad_pcb" "$W/decap.kicad_pcb" > "$W/decap.log" 2>&1 || { cat "$W/decap.log"; exit 1; }
    python3 tools/qfn_fanout.py "$W/decap.kicad_pcb" "$W/fan.kicad_pcb" U400 > "$W/fan.log" 2>&1
    nice -n 10 python3 -u tools/route.py --scripted-only --in "$W/fan.kicad_pcb" --work "$W/fr" > "$W/scripted.log" 2>&1 || { tail -20 "$W/scripted.log"; exit 1; }
    cp "$W/fr/scripted.kicad_pcb" "$W/stage.kicad_pcb"; pro stage
    grep -E "USB pair|fanout|fan-out|drawn|rails|no via" "$W/scripted.log" || true
}

stage_local() {
    prev="$W/stage.kicad_pcb"; i=0
    for group in "HSE_IN,HSE_OUT,NRST 0.2" "QSPI_CLK,QSPI_CS,QSPI_IO0,QSPI_IO1,QSPI_IO2,QSPI_IO3,BRAIN_XN,BRAIN_XP,BRAIN_GPIO45 0.2" \
                 "VCAP1,VCAP2,VDD12OTGHS,USB_REXT,BOOT0,CC1,CC2 0.2" "+3V3,+3V3B 0.2" "LED_5V 0.4" "USB_FS_DM,USB_FS_DP,VBUS,VBUS_RAW 0.2" \
                 "LED_EN,LED_ILIM,LED_FAULT,LED_DATA3V3,LED_DATA5V,LED_DIN0,LED_LINK0,SCAN_STROBE 0.2" \
                 "BRAIN_SCK,BRAIN_MOSI,BRAIN_MISO,BRAIN_CS,BRAIN_TXD,BRAIN_RXD,BRAIN_EN,BRAIN_IRQ,HOST_IRQ,BRAIN_BOOT,BRAIN_USB_DP,BRAIN_USB_DM 0.2"; do
        i=$((i + 1)); nets=${group% *}
        router "$prev" "$W/l$i.kicad_pcb" "l$i" --nets "$nets" --rip-up --second-pass --width "${group#* }"
        python3 tools/lock_nets.py lock "$W/l$i.kicad_pcb" "$W/l$i.kicad_pcb" "$nets" > /dev/null
        pro "l$i"
        prev="$W/l$i.kicad_pcb"
    done
    cp "$prev" "$W/pre.kicad_pcb"; pro pre
}

stage_fr() {
    nice -n 10 python3 -u tools/fr_roundtrip.py --in "$W/pre.kicad_pcb" --out "$W/fr.kicad_pcb" --work "$W/frw" --passes 100 \
        --keep-tracks --job-timeout 00:08:45 --timeout 575 > "$W/fr.log" 2>&1
    pro fr
}

stage_finish() {
    router "$W/fr.kicad_pcb" "$W/f1.kicad_pcb" f1 --rip-up --second-pass
    python3 tools/lock_nets.py unlock "$W/f1.kicad_pcb" "$W/f2.kicad_pcb" > /dev/null; pro f2
    router "$W/f2.kicad_pcb" "$W/finished.kicad_pcb" f3 --negotiate 100000 --negotiate-secs 100 --width 0.15 --clr 0.15
}

step() {   # step TOOL IN OUT [args]   (WORKDIR names without extension)
    t=$1; in=$2; out=$3; shift 3
    python3 "tools/$t.py" "$W/$in.kicad_pcb" "$W/$out.kicad_pcb" "$@" >> "$W/post.log" 2>&1 || echo "$t failed, see $W/post.log"
    [ -f "$W/$out.kicad_pcb" ] || cp "$W/$in.kicad_pcb" "$W/$out.kicad_pcb"
    pro "$out"
}

stage_post() {
    : > "$W/post.log"
    step join_gaps finished p1; step planarize p1 p2; step close_gaps p2 p3; step deloop p3 p4; step prune p4 p5
    step gnd_islands p5 p6; step j2_ground p6 p7; step via_off_pads p7 p8; step widen p8 p9
    python3 tools/route_polish.py --in "$W/p9.kicad_pcb" --out "$W/p10.kicad_pcb" >> "$W/post.log" 2>&1; pro p10
    step tidy_joints p10 p11; step detrap p11 p12; step dedup_vias p12 p13; step prune p13 final
    python3 tools/attach_3d_models.py --in "$W/final.kicad_pcb" >> "$W/post.log" 2>&1 || true
    python3 tools/silk.py --pcb "$W/final.kicad_pcb" > "$W/silk.log" 2>&1 || true
    pro final
    python3 tools/check_spec.py --pcb "$W/final.kicad_pcb" > "$W/spec.log" 2>&1 || true
    python3 tools/check_drc.py --pcb "$W/final.kicad_pcb" > "$W/drc.log" 2>&1 || true
    tail -1 "$W/spec.log"; tail -1 "$W/drc.log"
}

for s in $STAGES; do "stage_$s"; done
