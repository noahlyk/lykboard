# steno-router

A two-layer grid maze router in Rust that finishes the connections an autorouter left open. It is a port of the
Python `pcb/tools/complete.py`, made fast and tested. KiCad is only touched by two thin Python scripts (KiCad's
scripting API is Python-only); everything else is Rust.

    pcb/router/route.sh BOARD.kicad_pcb OUT.kicad_pcb [--no-second-pass] [--nets A,B] [--threads N] [--explain NET]

chains

1. `export_board.py` (pcbnew): board -> `board.json`
2. `steno-router route` (Rust): `board.json` -> `result.json`
3. `import_tracks.py` (pcbnew): applies the result, one process, removals last, no zone fill
4. `../tools/finalize.py` (existing, not edited): removes dangling copper reported by DRC and refills zones

Direct use of the router:

    cargo run --release -p steno-router -- route --in board.json --out result.json [--nets A,B] [--rip-up] [--threads N]

Other options: `--width 0.2 --clr 0.16 --via-cost 12 --rip-cost 18` (cells) `--hole-margin 0.3 --expand-cap 5000000
--second-pass --relaxed-width 0.15 --relaxed-clr 0.13 --explain NET[,NET] --allow-pad-vias --quiet`. Width and clearance (also the relaxed
ones) are refused below the fab minimum 0.127 mm. The wrapper passes `--rip-up --second-pass` (`--no-second-pass` turns the
second pass off) and `--hole-margin 0.35` (env `ROUTER_HOLE_MARGIN`), keeps its scratch in
`~/.cache/tmp` (or `ROUTER_WORK`), and uses `ROUTER_BIN` instead of `cargo run` when set.

Checks: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` (clean with the strict
`RUSTFLAGS` of the owner's shell as well as without).

## What it does (same model as the Python tool)

* Grid of 0.1 mm cells on F.Cu and B.Cu (inner layers are planes), 8-neighbour moves (0 / 45 / 90 degrees), no diagonal
  squeeze between two blocked cells, via cost 12 cells, a via needs a free disc (radius 3 cells) on both layers.
* No vias in SMD pads (on by default, `--allow-pad-vias` turns it off): a via whose disc (diameter 0.6 mm) would overlap
  the copper of any pad without a hole on F.Cu or B.Cu, whatever the net, is not allowed, so a layer change always
  happens beside the pad (solder wicks down an open via barrel and starves a hand-soldered joint). Through-hole pads
  are not covered. Implemented as `Grid::no_via` (centres closed to vias, checked in the A* via test and in `--explain`).
  `../tools/strip_pad_vias.py IN OUT [--locked]` removes the vias an older run (or Freerouting) left in pads, with the
  track pieces that hang on them (one pass, no DRC round per piece), so this router can redo those nets; vias of GND
  and +3V3A are kept (planes are not routed). In `route_all.sh` it goes between the Freerouting step and the completion:

      python3 tools/strip_pad_vias.py "$W/routed.kicad_pcb" "$W/stripped.kicad_pcb" --locked > "$W/strip.log" 2>&1
      nice -n 10 router/route.sh "$W/stripped.kicad_pcb" "$W/completed.kicad_pcb" > "$W/complete.log" 2>&1

  Net that cannot leave its pad without a via in it stays open and is reported (`--explain NET`); `--allow-pad-vias
  --nets NET` is the explicit fallback.
* Obstacles: every other net's pads / tracks / vias grown by `HALO = clearance 0.16 + width/2 0.1 + 0.07` (pads by their
  bounding box), drilled holes (radius `drill/2 + hole margin`), the board-edge band (0.8 mm inside the outline;
  the erosion looks along 4 axes and 4 diagonals only, as the original), outside the outline. Own-net copper is passable.
  Two halos of different nets that overlap block the cells between them.
* Part keep-outs ("no trespassing", `../tools/check_trespass.py`): the exporter writes `keepout_margin` (`house.part_keepout_margin` of
  `pcb/fab_spec.json`, 0.2 mm) and `keepouts[{ref, layer, nets, hull}]` (the convex hull of the pad copper of every 2-pad passive and
  test-pad group on each copper layer: the area between and around its pads; the hulls come from the checker's own
  `keepouts()`, so the router and the audit share one definition and one margin). `Grid::block_keepouts` closes every still
  free cell (`owner` 0) within `margin + width/2` of a hull to every net, so a track's copper edge stays a margin away from the
  pads of a part it does not belong to. Cells already owned by a net (a pad's copper and its clearance halo) keep their owner:
  a part's own nets reach their pads, everybody else was shut out of the halo anyway; what the keep-out adds is the gap between
  the pads and the corners. `--no-keepouts` / `--keepout-margin MM` (0 = off) override the board file. `--explain` counts the
  boundary cells a keep-out closes ("part keep-out of C150 (B.Cu ...)").
* Unlocked tracks / vias of routable nets are REMOVABLE copper: kept in a separate raster (`ripown`, `rm_copper`), never an
  obstacle in `owner`. GND, +3V3A and nets without a name are planes: not routed, their copper is fixed.
* Islands = pads / tracks / vias joined by contact (exact shapes: pad outlines from pcbnew, track and via capsules,
  touch distance 1 nm). Nets with more than one island are done fewest islands first (name order on ties); islands are
  joined nearest pair first (centres), the 3 nearest pairs are tried, window = both islands + 20 mm margin, retried with
  40 mm; at most 12 joins per net; 5 000 000 expanded nodes per search (the Python original stopped at 500 000, which is too few for the long nets of the
  real board: with the cap raised they close).
* Rip-up (`--rip-up`): when a net cannot be closed, the cheapest path that may cross other nets' removable copper
  (18 cells per crossed cell) is searched; if it crosses 1..8 nets, all their unlocked copper is ripped up, the stuck net
  is routed first, then each ripped net is re-routed; if anything fails everything is restored (new copper dropped, ripped
  copper brought back) and the next pair is tried.
* New copper is unlocked, 0.2 mm tracks, 0.6 / 0.3 vias, and is itself removable for later rip-ups.
* A net that fails keeps the partial copper it did lay (as the original); `finalize.py` removes dangling stubs.

## Oriented pads

The exporter writes each pad's shape, size, orientation and corner radius (`circle`, `rect`, `oval`, `roundrect`; other
shapes fall back to the bounding box). The raster blocks the true shape (a rotated rounded rectangle, grown by the halo)
instead of its axis-aligned bounding box, so the rotated thumb-key pads no longer wall in their neighbours.

## Passes (`--second-pass`)

1. join every net with the normal rules (0.2 mm / 0.16 mm),
2. join the nets still open with the relaxed rules (0.15 / 0.13; never below 0.127),
3. rip-up with the normal rules (`--rip-up`), 4. rip-up with the relaxed rules.

Each pass starts from the board the previous one left and only works on the open nets, so everything that closed with the
normal rules is kept as it is. New copper keeps the width it was drawn with.

Rip-up first takes only the unlocked items whose clearance covers the crossing path (the net is re-joined around the gap, one
or two joins), and only if that fails whole nets as the Python tool did (a big net such as +3V3 needs more joins than the limit of 12).

Rip-up invariant: an attempt that closes the stuck net but leaves any net open that was closed before it started (all
routable nets are checked, not only the ripped ones) is reverted like a failed one. `stats.open_before` / `open_after`
count the open nets of the board and never grow.

## `--explain NET`

For each named net that is still open at the end: the first island pair that cannot be joined (pads, bounding boxes in
board mm, straight-line length), what A* does (no path / expansion cap), and for both islands a flood fill over the cells
they can reach (both layers, vias where one fits, window = islands + 40 mm): the number of reachable cells, whether the
other island is reached, `WALLED IN` when only a small closed pocket is reachable, and a tally of what blocks the
boundary of the flood (net, nearest pad / track / via, removable or fixed, board edge, hole keep-out, pinched gap).

## What is different from the Python tool (and why)

| | Python | Rust |
|---|---|---|
| Search | float costs, heap of tuples, heuristic = min octile over 40 sampled target cells | integer costs (tenths of a cell: 10 / 14, via 120, rip 180), packed `u64` heap keys, heuristic = exact obstacle-free octile distance to the nearest target cell (distance transform over the window) |
| Memory per search | whole-grid boolean rasters rebuilt per route | search arrays only for the window, cell state read from the shared raster |
| Raster after rip-up | `build_raster()` from scratch every time | incremental: adding is a halo + copper pass over the item, ripping clears and redraws only the neighbourhood of the removed items |
| Halo vs copper in the removable raster | an incremental add can overwrite another net's copper cell with "several nets" | actual copper always wins over halos (same as a rebuild), so incremental == rebuild (tested) |
| Island cells | cells of each shape's bounding box that carry the net's copper (a long diagonal track also took the cells of other islands, and the net was given up) | only cells inside the shape itself |
| Pairs | tried one after the other | the 3 pairs are searched in parallel (read-only), the first success in order is used: same result as sequential |
| Item order in a net | board order (tracks and vias interleaved) | tracks, then vias (only matters for the order of ties) |
| Hole keep-out | `drill/2 + 0.3`, closed to every net | `drill/2 + margin`; a pad's own net may enter its ring (the DRC measures no hole clearance between a pad and its own net; a 1.0 mm pad with a 0.65 mm drill, like the SWD header, is otherwise unreachable). Mounting holes without a net stay closed. `--hole-margin`, default 0.3 (as Python). 0.3 leaves up to 0.015 mm too little against the board's 0.25 mm hole clearance (DRC `hole_clearance`); 0.35 does not |
| Pad shapes | bounding box | true oriented shape |
| Outline | first outline only, matplotlib point test | first outline only, scanline even-odd |

Paths can differ cell by cell (tie-breaking, exact heuristic), so the set of connected nets is the parity measure, not
the tracks.

## Re-routing trespassers (`reroute_trespass.py`)

    ROUTER_BIN=target/release/steno-router python3 -I reroute_trespass.py IN.kicad_pcb OUT.kicad_pcb [--skip-refs R340,..] [--nets A,B]

One finding at a time: the offending stretch of the offending track (the part inside the keep-out plus `--lead` 0.6 mm each
side; a via is removed whole) is cut out, the board is exported, the router joins the two ends again (only that net, keep-outs
as hard obstacles, `--via-cost 60` so that a jog beside the part beats a hop over it), the result is imported, and the next
finding is looked up on the new board. One cut per run keeps the net at two islands, so the router joins exactly the cut
ends instead of pairing far-apart islands. `finalize.py` runs once at the end. A finding the router cannot close is left as it was and listed.

## Speed

Everything is flat arrays; the two layers are rasterised in parallel, the outline erosion runs per row in parallel,
the island pairs of a net are searched in parallel. Nets are routed one after the other: each new track changes the
obstacles of the next net, and the sequential run is already ~2 s on the real board.

## JSON

`board.json` (mm, board coordinates): `bbox` of the board edges, `outline` (first polygon), `nets[{code,name}]`,
`pads[{net,ref,layers,bbox,pos,polys{layer:[[x,y]..]},drill}]`, `tracks[{uuid,net,layer,w,a,b,locked}]`,
`vias[{uuid,net,pos,d,drill,locked}]`.

`result.json`: `tracks[{net,layer,w,a,b}]` and `vias[{net,pos,d,drill}]` to add, `removed[uuid]` to delete,
`connected`, `connected_by_rip_up`, `failed` (net names), `stats`.

## Files

`export_board.py` also writes the keep-outs; `reroute_trespass.py` re-routes only the stretches that break one (below).
`src/geom.rs` shapes and touch test, `src/grid.rs` raster (fixed + removable), `src/astar.rs` search,
`src/router.rs` islands / connect / rip-up / result, `src/model.rs` JSON types, `src/main.rs` CLI,
`tests/e2e.rs` end-to-end tests on hand-made boards (`tests/common`).

## Measured (board `r5`, 1344 pads, 2018 tracks, 619 vias, 26 nets with more than one island, 50 DRC unconnected)

| | Python `complete.py` | Rust |
|---|---|---|
| Whole completion with rip-up | 521 s CPU (8 min 46 s wall) | 2.0 s wall (2.9 s on 1 thread) |
| Nets still open | 10: BOOT0_PAD MUX0_OUT MUX2_OUT MUX7_OUT MUX8_OUT USB_FS_DP VDD12OTGHS SENSE_T2 MUX_S2 MUX_S1 | 9: BOOT0_PAD MUX0_OUT MUX8_OUT USB_FS_DM USB_FS_DP VDD12OTGHS SENSE_T2 +3V3 MUX_S2 |
| DRC unconnected after (before finalize) | 21 | 10 |

Rust-only connections: MUX2_OUT (needs 337 k expanded nodes with the exact heuristic; the Python search has a weaker
heuristic and hits its 500 k cap), MUX7_OUT and MUX_S1. Python-only: USB_FS_DM and +3V3 in the full run; each net run
alone gives the same answer in both tools for +3V3 (open) and USB_FS_DM (closed), so those two differences come from
different earlier paths changing the obstacles. A 10x higher `--expand-cap` closes nothing more, so the nine open nets
are blocked in this model, not by the cap.
DRC (`kicad-cli pcb drc --severity-all --refill-zones`): no new clearance, short or via errors. With `--hole-margin 0.3`
(the Python value) 7 new `hole_clearance` (0.235-0.246 against 0.25 mm) appear, 3 with Python's own output; 0.35 gives none.
The only new items are dangling stubs of nets that stayed open, which `tools/finalize.py` removes.

## Measured on the real board (`routed.kicad_pcb` of the autorouter run, 1341 pads, 1861 tracks, 620 vias)

`route.sh` (export, router, import, `finalize.py`): 26 s wall, of which the router is 3.4 s (the rest is pcbnew and the
DRC rounds of `finalize.py`). Before: 43 unconnected, after: 0 unconnected, no new DRC items (clearance 3 -> 2 present
before, 2 `silk_edge_clearance` unchanged; `lib_footprint_issues` and `pth_inside_courtyard` ignored). Pass 1 left
HSE_IN, MUX4_OUT and SENSE_R5C12 open; pass 2 (relaxed) closed HSE_IN and MUX4_OUT, pass 3 (rip-up) SENSE_R5C12.
With the normal rules alone only HSE_IN stays open: its source pad U300.12 is walled in (`--explain HSE_IN`).
