# steno-router

A two-layer grid maze router in Rust that finishes the connections an autorouter left open. It is a port of the
Python `pcb/tools/complete.py`, made fast and tested. KiCad is only touched by two thin Python scripts (KiCad's
scripting API is Python-only); everything else is Rust.

    pcb/router/route.sh BOARD.kicad_pcb OUT.kicad_pcb [--nets A,B] [--threads N]

chains

1. `export_board.py` (pcbnew): board -> `board.json`
2. `steno-router route` (Rust): `board.json` -> `result.json`
3. `import_tracks.py` (pcbnew): applies the result, one process, removals last, no zone fill
4. `../tools/finalize.py` (existing, not edited): removes dangling copper reported by DRC and refills zones

Direct use of the router:

    cargo run --release -p steno-router -- route --in board.json --out result.json [--nets A,B] [--rip-up] [--threads N]

Other options: `--width 0.2 --clr 0.16 --via-cost 12 --rip-cost 18` (cells) `--hole-margin 0.3 --expand-cap 500000
--quiet`. The wrapper passes `--rip-up` and `--hole-margin 0.35` (env `ROUTER_HOLE_MARGIN`), keeps its scratch in
`~/.cache/tmp` (or `ROUTER_WORK`), and uses `ROUTER_BIN` instead of `cargo run` when set.

Checks: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test` (clean with the strict
`RUSTFLAGS` of the owner's shell as well as without).

## What it does (same model as the Python tool)

* Grid of 0.1 mm cells on F.Cu and B.Cu (inner layers are planes), 8-neighbour moves (0 / 45 / 90 degrees), no diagonal
  squeeze between two blocked cells, via cost 12 cells, a via needs a free disc (radius 3 cells) on both layers.
* Obstacles: every other net's pads / tracks / vias grown by `HALO = clearance 0.16 + width/2 0.1 + 0.07` (pads by their
  bounding box), drilled holes (radius `drill/2 + hole margin`), the board-edge band (0.8 mm inside the outline;
  the erosion looks along 4 axes and 4 diagonals only, as the original), outside the outline. Own-net copper is passable.
  Two halos of different nets that overlap block the cells between them.
* Unlocked tracks / vias of routable nets are REMOVABLE copper: kept in a separate raster (`ripown`, `rm_copper`), never an
  obstacle in `owner`. GND, +3V3A and nets without a name are planes: not routed, their copper is fixed.
* Islands = pads / tracks / vias joined by contact (exact shapes: pad outlines from pcbnew, track and via capsules,
  touch distance 1 nm). Nets with more than one island are done fewest islands first (name order on ties); islands are
  joined nearest pair first (centres), the 3 nearest pairs are tried, window = both islands + 20 mm margin, retried with
  40 mm; at most 12 joins per net; 500 000 expanded nodes per search.
* Rip-up (`--rip-up`): when a net cannot be closed, the cheapest path that may cross other nets' removable copper
  (18 cells per crossed cell) is searched; if it crosses 1..8 nets, all their unlocked copper is ripped up, the stuck net
  is routed first, then each ripped net is re-routed; if anything fails everything is restored (new copper dropped, ripped
  copper brought back) and the next pair is tried.
* New copper is unlocked, 0.2 mm tracks, 0.6 / 0.3 vias, and is itself removable for later rip-ups.
* A net that fails keeps the partial copper it did lay (as the original); `finalize.py` removes dangling stubs.

## What is different from the Python tool (and why)

| | Python | Rust |
|---|---|---|
| Search | float costs, heap of tuples, heuristic = min octile over 40 sampled target cells | integer costs (tenths of a cell: 10 / 14, via 120, rip 180), packed `u64` heap keys, heuristic = exact obstacle-free octile distance to the nearest target cell (distance transform over the window) |
| Memory per search | whole-grid boolean rasters rebuilt per route | search arrays only for the window, cell state read from the shared raster |
| Raster after rip-up | `build_raster()` from scratch every time | incremental: adding is a halo + copper pass over the item, ripping clears and redraws only the neighbourhood of the removed items |
| Halo vs copper in the removable raster | an incremental add can overwrite another net's copper cell with "several nets" | actual copper always wins over halos (same as a rebuild), so incremental == rebuild (tested) |
| Island cells | same (cells of the shape's bounding box that carry the net's copper) | same |
| Pairs | tried one after the other | the 3 pairs are searched in parallel (read-only), the first success in order is used: same result as sequential |
| Item order in a net | board order (tracks and vias interleaved) | tracks, then vias (only matters for the order of ties) |
| Hole keep-out | `drill/2 + 0.3` | same by default; `--hole-margin`. 0.3 leaves up to 0.015 mm too little against the board's 0.25 mm hole clearance (DRC `hole_clearance`); 0.35 does not |
| Outline | first outline only, matplotlib point test | first outline only, scanline even-odd |

Paths can differ cell by cell (tie-breaking, exact heuristic), so the set of connected nets is the parity measure, not
the tracks.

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
