# cad: 3D model of the whole keyboard and a printable case

Script-driven, reproducible from the KiCad files. PCB and plate geometry come from `pcb/kicad/*.kicad_pcb` and the case outline from `pcb/kicad/plate-outline.json`; everything else is built from the parameter block at the top of `src/model.py`. The same numbers are written to `params.json` for the later native SolidCraft rebuild.

## Folder layout

```
cad/
  README.md  ASSEMBLY.md   this file; stack-up table, parameters, open questions
  params.json              generated parameters (read by other tools)
  src/                     the scripts (model, extract, build, check, render, stepasm, export_fab)
  step/                    STEP: steno-board-assembly.step (everything), case, plate, pcb
  stl/                     meshes for printing / quick viewing
  renders/                 PNG views and sections
  out/                     scratch from the last build (git-ignored)
  fab/                     ready-to-send manufacturing folder from `make fabpack` (git-ignored, regenerate before use; MANIFEST.md lists SHA-256)
```

## Run

```
# once: a throwaway venv (Python 3.12; build123d has no wheels for the system 3.14)
uv venv ~/.cache/steno-cad-venv --python 3.12
VIRTUAL_ENV=~/.cache/steno-cad-venv uv pip install -r cad/requirements.txt

make cad          # = build.py (about 45 s) then check.py (about 70 s); exit 1 on a failed check
```

`src/build.py` also needs the system `python3` with KiCad's `pcbnew` (set `KICAD_PYTHON` to use another one) and `kicad-cli`. It only reads `pcb/`: it first copies what it needs (boards, footprints, outline json, layout.json) into `cad/out/pcb-snapshot/`, works on the copy and deletes it, so a regeneration of `pcb/kicad` during a run cannot mix two states and `pcb/` gets no lock files.

## Files

| Path | What |
|---|---|
| `src/model.py` | **parameters** (top of the file) and every part |
| `src/kicad_models.py` | coloured per-part STEP models for KiCad's 3D viewer (`pcb/kicad/3d/`: switch, stem, keycap, standoff, plate, case, hardware), read from the assembly STEP (`make models3d`; `make showcase` also writes the viewing copy of the board) |
| `src/extract.py` | reads outline, holes, switch footprints, USB-C, bottom-part courtyards and `plate-outline.json` |
| `src/build.py` | one command: snapshot, extract, `kicad-cli pcb export step`, build, write STEP / STL / PNG / `params.json` |
| `src/check.py` | geometry checks (below); report also in `out/check-report.txt` |
| `src/export_fab.py` | `make fabpack`: writes `fab/` (plate DXF/SVG/STEP, case STEP/STL halves, PCB and FR4-plate Gerber zips, `MANIFEST.md` with SHA-256, `BOM-CPL-NOTE.md`); never uploads anything |
| `params.json` | shared parameters (wall, gap, floor, standoffs, tallest bottom part, screws, tape, USB, Z levels), generated |
| `src/render.py`, `src/stepasm.py` | matplotlib renderer (no OpenGL), STEP assembly writer with instancing |
| `step/steno-board-assembly.step` | everything, named and coloured, switches / caps / screws as instances |
| `steno-board.sc` | the SolidCraft project: the whole assembly in named components (case, plate, PCB, 76 switches, stems, caps, standoffs, spacers, screws, feet, every underside part), the structure grounded to the case, and a slider joint `Travel R1C1` ... `Travel T4` on every key (limits -3.5 to 0 mm along Z, `SW_TRAVEL`) with its cap fixed to its stem; colours as ordered (green PCB, black plate / case / caps / standoffs / screws / spacers, clear switch top over a teal base, white stems, a white glue guide line on the plate underside); motion study `Press all keys` (0 to 3.5 mm). The joint glyphs are hidden (browser folder `joints`; show them again with `browser.visibility {"folder":"joints","visible":true}`). Open it in SolidCraft, drive any `Travel` joint or play the study. It was made from `step/steno-board-assembly.step` (see below); rebuild after a model change by repeating those steps |
| `step/parts/*.step` | one STEP per distinct part (switch, stem, cap, standoff, spacer, screws, foot, tape, USB-C, each underside footprint), written by `make cad` |
| `step/pcb.step`, `step/plate.step` | boards at full 1.2 mm thickness (kicad-cli exports only the dielectric, so the body face is re-extruded) |
| `step/case.step`, `stl/case.stl` | one-piece tray |
| `step/case-left.step`, `step/case-right.step`, `stl/case-left.stl`, `stl/case-right.stl` | tray in two halves (lap joint) |
| `renders/` | `top`, `front-three-quarter`, `back-usb`, `back-usb-closeup`, `exploded`, `section` (through a key and a post), `section-wall` (through the side wall: flush plate edge) |
| `out/` | intermediate files; git-ignored |

Coordinates: mm, X right, Y towards the back (USB-C side), Z up, origin at the front-left corner of the PCB, **Z 0 = PCB top face**.

## Design

The **plate is the top surface**; the case is a tray (floor + walls). The plate sits on the wall tops and has the same outline as the case, so its edge is flush with the outer wall face all round (no lip, no seam to align).

- **Outline**: `plate-outline.json` = PCB outline grown by `CASE_GAP` 0.3 + `CASE_WALL` 2.0, true arcs. The case follows it (not a rounded rectangle); the inner face is that outline offset by 2.0, so the walls are exactly 2.0 mm and 0.3 mm from the PCB all round. 259.37 x 137.36 x 6.95 mm, about 60 cm3.
- **Floor 1.6 mm**: 8 layers at 0.2 / 4 perimeters. It carries nothing but itself: the 22 posts hold the PCB, and a post every 40 mm or so stiffens it. The bottom screw heads sit flush in countersinks in the floor, with 1.0 mm feet under it. Thinner would warp on a 260 mm print; thicker only adds height.
- **Floor height and posts**: Z levels, the post stack (3.0 mm stock M2 F-F lower standoff, 1.30 spacer, M2x5 button top screw, M2x3 countersunk bottom screw, 1.0 mm feet) and the options: `ASSEMBLY.md`. 22 posts at the 22 M2 holes (two in the T1/T2 and T3/T4 gaps). The button top head was chosen because a countersunk head would need the whole 1.2 mm plate. `TOP_SCREW_MODE` / `BOTTOM_SCREW_MODE` / `FOOT_*` switch the alternatives. Tallest under the PCB: switch post 2.50 (spec: 3.70 below the case bottom minus the 1.2 PCB, 0.50 mm air, check >= 0.5), pegs 1.8, SOT-223 1.80, SOIC-16 1.75, LQFP-100 1.60; the USB-C (3.31, UNVERIFIED) stands in a floor pocket (`USB_FLOOR_POCKET`). Heights for the checks are package maxima from `PART_HEIGHT` (the assembly STEP uses KiCad's real models, boxes stay for the checks). THT protrusion under the PCB is only the switch post and pegs; USB-C tails, if any, point up into the plate gap.
- **Plate edge fixing**: the farthest plate-edge point is 40.2 mm from a screw, the walls are 2.0 mm and the PCB leaves 0.3 mm, so no boss fits (M2 boss needs about 5 mm) and the PCB outline leaves no free corner (pockets are filled). Options weighed: edge bosses (do not fit), pins into plate edge holes (needs holes in the plate, which is a PCB-side change, and 0.4 mm of FR4 ring), tape. **Chosen: 22 screws plus double-sided film tape on the wall tops** (`TAPE_T` 0.15 mm, strip 1.4 mm wide, 0.3 mm in from both faces so nothing oozes at the flush edge; the wall top is 0.15 mm below the plate underside to make room). **Weakness**: bond strength and the tape product are unverified; it is hard to open (pry the plate, replace the tape; use repositionable tape if you open it often); the edge between screws can still lift if the plate is warped or the wall top is not flat over 260 mm (print flat, sand the wall top).
- **USB-C opening**: `USB_CUTOUT_W/H = None` means shell + `USB_CLEARANCE` 0.5 each side, taken from the connector's KiCad fab outline (8.95 wide) and `PART_HEIGHT` (3.31): 9.95 x 4.31 mm, corner R 1.2 (clears a sharp-cornered shell box by 0.21 mm), 0.8 mm 45 degree lead-in chamfer on the outside, centred on the shell pins (dX 0.0000). `USB_CUTOUT_W/H` are now fixed at 9.95 x 4.31 (`None` = auto); check.py WARNs when the receptacle on the PCB no longer matches them (`USB_RECEPTACLE`: USB4105-GF-A-060 recommended). `PART_HEIGHT["USB_C_Receptacle"]` is the fallback for any `USB_C_Receptacle*` footprint (USB4105 3.31, USB4216 3.16 per `docs/research-hardware-gates.md`). The USB4105-GF-A-060 mouth sits 1.72 mm inside the case outer face (`mouth_beyond_outer_face` in `params.json`; the USB4085 it replaced stuck out 0.21 mm), and no tail or stake protrudes above the PCB (`USB-C leads above the PCB` passes).
- **USB-C plug pocket** (`USB_POCKET_W/H/D` 12.6 x 5.75 x 1.4, `None` = off): a spec plug keeps its overmould face 1.85 mm (GCT drawing, min) in front of the mouth; the mouth is 1.72 behind the wall face, so it clears the face by 0.125 mm and no plug needs the pocket today. The pocket is margin against a deeper mouth (covers up to 3.25 behind the face) but only admits overmoulds up to 4.29 high (floor limit); `USB_POCKET_OPEN_BOTTOM = True` (off) opens it through the floor underside for up to 6.4 high, costing a 12.6 x 1.4 floor-edge notch. Details and numbers: `ASSEMBLY.md` "USB-C plug fit". The chamfer is dropped while the pocket is on.
- **Split**: lap joint in the floor (lower half of the floor of the left part reaches under the right) and the outer half of the walls (a band that follows the outline), `SPLIT_LAP` 8, fit gap 0.15; glue the lap, the posts clamp it afterwards. The plane is chosen by the build (`SPLIT_X_OFFSET = None`): nearest the board centre where the lap zone is 3 mm from every post and 2 mm from the USB opening (now X 140.6, +13.2 from the centre). Halves 150.9 x 137.4 and 116.3 x 130.6 mm (fit a 180 x 180 bed). The 0.8 mm floor half and 1.0 mm wall half are thin: print with 100 % of the lap solid.

## Switch: Gateron LP Magnetic Jade (spec sheet KS-33CF10B030NW-D272 v2, 2024-08-08)

Dimensions marked [SPEC] in `src/model.py` come from that drawing (page 7, via `docs/research-hardware-gates.md`): top housing 14.60, lower body 14.00 -0.05 (modelled 13.95) in a 14.00 plate window, housing 3.35 above the shoulder, shoulder to case bottom 2.50, pegs dia 1.70 at +-5.075 and 3.00 long, post dia 5.00 ending 6.20 below the shoulder, stem cross 4.00 x 1.10 / 1.28, travel 3.5. Still UNVERIFIED: corner radii, the stem well, stem insert, cap numbers, and the stem height above the housing (3.6, scaled off the drawing, +-0.2).

**Orientation.** The Hall sensor sits 4.30 from the switch centre on the logo side. 71 switches are mounted turned 180 deg (sensor toward the back of the key), and R1C7 and T1-T4 are not. The KiCad switch footprint is symmetric and not turned, so the CAD reads each key's turn from where its sensor U<n> sits and rotates the switch instance. `SW_TURN_EXCEPT` is the expected list, and check.py fails on any mismatch.

Spacer height: `ASSEMBLY.md` open question 2.

## Checks (`src/check.py`)

Stack-up, parameters, part sources, the current result and open questions: **`ASSEMBLY.md`**. The checks cover: parts present (22 standoffs, 22 spacers, 22 + 22 screws), 4 copper layers and no top-side parts, outline 2.500 from the caps (2.000 beyond the cells), 76 plate windows 14.00, 71 switches turned 180 deg / 5 not (R1C7, T1-T4, read from the sensor positions, 4.30 off centre), switch holes = drawing, standoff reach (each part touches both neighbours), stack heights vs the switch drawing, plate top = enclosure top, USB-C centred on the back edge, cutout parameter vs the receptacle on the PCB, floor pocket, screw lengths, overall thickness. A failed OCC boolean between a switch and the PCB counts as a failure. Rerun `make cad` after any change to `pcb/kicad`.

## Decisions for the owner (USB-C plug)

| Cable overmould | Today (pocket on, margin 0.125) | `USB_POCKET_OPEN_BOTTOM = True` |
|---|---|---|
| shell-only / very small, up to 9.95 x 4.31 | enters the opening | same |
| up to 12.2 x 4.29 (0.2 clearance each side) | enters the pocket | same |
| 10-12 x 5-6.5 (retail cables) | mates only if the face stays out (needs the mouth <= 1.85 behind the face) | enters the pocket up to 12.2 x 6.4 |
| 12.35 x 6.5 (spec maximum) | as above, 0.125 mm | 0.12 side / 0.16 vertical clearance (below 0.2): fits, tight |

Test with the first 3D print (case half plus a real receptacle on a scrap board, or the real board): (1) the owner's own cables seat fully (click, no gap between the overmould and the face beyond ~0.1 to 0.2 mm; measure the gap with a caliper); (2) a fat 12 x 6.5 cable and a thin one both work; (3) caliper the real mouth to wall face distance. If a cable stops short, set `USB_POCKET_OPEN_BOTTOM = True` and reprint; if the mouth measures deeper than 1.85, the PCB footprint edge (0.575 mm) needs a decision before ordering boards.

## Not verified

`ASSEMBLY.md` open questions; with how to verify each: `docs/STATUS.md` section 2.

## Rebuilding `steno-board.sc`

STEP carries no joints, and SolidCraft does not read the STEP colours, so the project is made from `step/steno-board-assembly.step` with `src/sc_build.py` (SolidCraft 0.45; the app must be running and connected):

1. `make cad` (writes the STEP and `params.json`). Copy the STEP into a folder the SolidCraft MCP may read, open it (it opens in a new tab), switch to that tab.
2. `component.list {"compact": true}`: the reply is saved to a file by the tool. `python3 cad/src/sc_build.py REPLY.json OUTDIR` writes `step1.json`, `step2.json`, `step3.json`.
3. Run them with the `batch` tool (`path`), in order: (1) unlock the import, ground the case, one rigid group for every part that does not move; (2) per key a slider joint `Travel <id>` from the switch base to the stem (0 to -3.5 mm along Z) and a rigid joint stem to cap; (3) readable component names, the colours of the real parts (green PCB, black plate, case, caps and hardware, clear switch top, teal switch base, white stems, the white glue guide line), and the study `Press all keys`.
4. Hide the joint glyphs (`browser.visibility {"folder":"joints","visible":false}`), `motion.play` the study at step 0, save.

**Headless (no app needed), as done on 2026-12-01:** `solidcraft-cli run LIST.json --in cad/step/steno-board-assembly.step --results --json-out REPLY.json` with `LIST.json` = `{"commands":[{"command":"component.list","params":{"compact":true}}]}`; the CLI wraps the reply in a list, so keep its first element (`python3 -c` to write `{"components": ...}`), run `sc_build.py` on that, join `step1..3.json` plus `browser.visibility {"folder":"joints","visible":false}` into one script and run it again on the same STEP with `--save cad/steno-board.sc`. The ids are the same in both runs because the import is deterministic. 190 commands, 0 errors, 152 joints, 15 colour assignments and the study on the 2026-12-01 build (real part models: 821 bodies).

Checked after the build: 76 sliders, 708 rigid joints, no conflicts, nothing floating, 152 parts with one degree of freedom (stems and caps), and at the end of the study every stem is 3.5 mm lower (z 5.85 to 2.35) and every cap too (9.45 to 5.95), back at rest after step 0.
