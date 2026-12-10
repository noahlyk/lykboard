#!/bin/sh
# One command from the generator's placed board to the routed, cleaned board (76-LED layout, 4 layers).
#   pcb/tools/route_all.sh [WORKDIR] [STAGE ...]     (default ~/.cache/steno-route, all stages; the result is WORKDIR/final.kicad_pcb)
# Stages, each resumable from the files the one before left in WORKDIR (each fits in a few minutes):
#   pre    generate.py (unrouted board into WORKDIR/gen), brain_decap.py, qfn_fanout.py (U400), route.py --scripted-only
#          (USB pair, MCU capacitor stubs, LED 5 V rails, GND / +3V3A fan-out vias, MCU pin fan-out)
#   local  the Rust router on the delicate nets, group by group, locked after each group
#   bulk   everything unlocked except the pair, the rails, the crystals and the plane fan-out, then the Rust router in
#          negotiated mode (rip up what is in the way, re-route it, with history) until nothing is open or the time budget ends
#   post   gap joins, dangling clean-up, GND islands, via sizes, spec nudges, polish, vias off pads, silk, DRC
# No Freerouting: with 572 parts and 98 keep-outs it did not finish a pass in 9 minutes; the negotiated pass replaced it.
# Build the router once first:  (cd pcb/router && cargo build --release).  NEGOTIATE_SECS (default 420) per bulk pass.
set -eu
cd "$(dirname "$0")/.."
export TMPDIR="${TMPDIR:-$HOME/.cache/tmp}"; mkdir -p "$TMPDIR"
W="${1:-$HOME/.cache/steno-route}"; [ $# -gt 0 ] && shift; mkdir -p "$W/gen"
W=$(cd "$W" && pwd)
STAGES="${*:-pre local bulk post}"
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

# order matters (other orders left nets open): brain flash and crystal, LED control, F723 reset / crystal, reference nets,
# +3V3, the mux outputs, the F723 <-> brain link, the mux selects
stage_local() {
    prev="$W/stage.kicad_pcb"; i=0
    for nets in "QSPI_CLK,QSPI_CS,QSPI_IO0,QSPI_IO1,QSPI_IO2,QSPI_IO3,BRAIN_XN,BRAIN_XP,BRAIN_GPIO45" \
                "LED_DATA3V3,LED_EN,LED_FAULT" "NRST,HSE_IN,HSE_OUT" "VCAP1,VCAP2,VDD12OTGHS,USB_REXT,BOOT0,CC1,CC2" "+3V3" "+3V3B" \
                "MUX0_OUT,MUX1_OUT,MUX2_OUT,MUX3_OUT,MUX4_OUT,MUX5_OUT,MUX6_OUT,MUX7_OUT,MUX8_OUT,MUX9_OUT" \
                "BRAIN_SCK,BRAIN_MOSI,BRAIN_MISO,BRAIN_CS,BRAIN_TXD,BRAIN_RXD,BRAIN_EN,BRAIN_IRQ,HOST_IRQ,BRAIN_BOOT,BRAIN_USB_DP,BRAIN_USB_DM" \
                "MUX_S0,MUX_S1,MUX_S2"; do
        i=$((i + 1))
        router "$prev" "$W/l$i.kicad_pcb" "l$i" --nets "$nets" --rip-up --second-pass
        python3 tools/lock_nets.py lock "$W/l$i.kicad_pcb" "$W/l$i.kicad_pcb" "$nets" > /dev/null
        pro "l$i"
        prev="$W/l$i.kicad_pcb"
    done
    cp "$prev" "$W/pre.kicad_pcb"; pro pre
}

stage_bulk() {
    python3 tools/lock_nets.py unlock "$W/pre.kicad_pcb" "$W/preu.kicad_pcb"; pro preu
    router "$W/preu.kicad_pcb" "$W/bulk.kicad_pcb" bulk --negotiate 100000 --negotiate-secs "${NEGOTIATE_SECS:-420}" --width 0.15 --clr 0.15
}

# the router's copper joins by overlap; KiCad wants end-to-end joints and no dangling ends (planarize before every clean-up)
tidy() {   # tidy IN OUT NAME
    python3 tools/close_gaps.py "$1" "$W/$3c.kicad_pcb" >> "$W/post.log" 2>&1; pro "$3c"
    python3 tools/planarize.py "$W/$3c.kicad_pcb" "$W/$3p.kicad_pcb" >> "$W/post.log" 2>&1; pro "$3p"
    python3 tools/finalize.py --in "$W/$3p.kicad_pcb" --out "$2" >> "$W/post.log" 2>&1; pro "$(basename "$2" .kicad_pcb)"
}

stage_post() {
    : > "$W/post.log"
    python3 tools/join_gaps.py "$W/bulk.kicad_pcb" "$W/p1.kicad_pcb" >> "$W/post.log" 2>&1; pro p1
    python3 tools/dedup_vias.py "$W/p1.kicad_pcb" "$W/p2.kicad_pcb" >> "$W/post.log" 2>&1; pro p2
    python3 tools/gnd_islands.py "$W/p2.kicad_pcb" "$W/p3.kicad_pcb" >> "$W/post.log" 2>&1; pro p3
    python3 tools/planarize.py "$W/p3.kicad_pcb" "$W/p4.kicad_pcb" >> "$W/post.log" 2>&1; pro p4
    tidy "$W/p4.kicad_pcb" "$W/p5.kicad_pcb" t1
    python3 tools/lock_nets.py unlock "$W/p5.kicad_pcb" "$W/p6.kicad_pcb" >> "$W/post.log" 2>&1; pro p6
    router "$W/p6.kicad_pcb" "$W/p7.kicad_pcb" p7 --negotiate 100000 --negotiate-secs 120 --width 0.15 --clr 0.15
    python3 tools/planarize.py "$W/p7.kicad_pcb" "$W/p8.kicad_pcb" >> "$W/post.log" 2>&1; pro p8
    tidy "$W/p8.kicad_pcb" "$W/p9.kicad_pcb" t2
    python3 tools/upsize_small_vias.py "$W/p9.kicad_pcb" "$W/p10.kicad_pcb" >> "$W/post.log" 2>&1; pro p10
    python3 tools/spec_fix.py --in "$W/p10.kicad_pcb" --out "$W/p11.kicad_pcb" >> "$W/post.log" 2>&1; pro p11
    python3 tools/via_off_pads.py "$W/p11.kicad_pcb" "$W/p12.kicad_pcb" >> "$W/post.log" 2>&1 || true; pro p12
    tidy "$W/p12.kicad_pcb" "$W/final.kicad_pcb" t3
    python3 tools/attach_3d_models.py --in "$W/final.kicad_pcb" >> "$W/post.log" 2>&1 || true
    python3 tools/silk.py --pcb "$W/final.kicad_pcb" > "$W/silk.log" 2>&1 || true
    pro final
    python3 tools/check_spec.py --pcb "$W/final.kicad_pcb" > "$W/spec.log" 2>&1 || true
    python3 tools/check_drc.py --pcb "$W/final.kicad_pcb" > "$W/drc.log" 2>&1 || true
    tail -1 "$W/spec.log"; tail -1 "$W/drc.log"
}

[ "${ROUTE_FUNCS_ONLY:-}" ] || for s in $STAGES; do "stage_$s"; done
