# cad: 3D model of the whole keyboard and a printable case

**This is the wireless (rev C) case** (docs/wireless.md): 6 mm standoffs (M2 F-F hex, 3.0 to 3.2 mm across flats, held in floor sockets), power button, cell bay, dongle slot with a hook latch. `CASE_VARIANT=dongle8 make cad` builds the older 8 mm case into `cad/out/dongle8/` (ASSEMBLY.md "Case variants"; where the text below says otherwise it describes that one). The board is placed and ordered (locked); the case follows it. What the case does for rev C, and what is still unverified, is in `ASSEMBLY.md` "Wireless case".

Script-driven, reproducible from the KiCad files. PCB and plate geometry come from `pcb/kicad/*.kicad_pcb` and the case outline from `pcb/kicad/plate-outline.json`; everything else is built from the parameter block at the top of `src/model.py`. The same numbers are written to `params.json` for the later native SolidCraft rebuild.

## Folder layout

```
cad/
  README.md  ASSEMBLY.md   this file; stack-up table, parameters, open questions
  params.json              generated parameters (read by other tools)
  src/                     the scripts (model, extract, build, check, render, stepasm, export_fab)
  step/                    STEP: lykboard-assembly.step (everything), case, plate, pcb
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
| `src/wireless.py` | the wireless case features (round power button and finger dish, YDL 403450 cell bay with swell margin, lips and a lead route of two R 7.8 turns into J700, receiver pocket in the BACK wall and its latch, USB-C funnel) and the stand-ins of SW700, J700, U800 |
| `receiver/shell.py`, `receiver/walls.py`, `receiver/shell.json` | the printed shell of the receiver dongle (board v3): `shell.py` exports `pcb/receiver/receiver.kicad_pcb` with kicad-cli, measures it (size, plug, tallest and widest part, module overhang, SW1 and D1) and builds, checks and writes the two halves (STL, STEP) and `shell.json`; `walls.py` audits wall thickness on the STLs. After a placement change: run `shell.py`, then `make cad` (model.py reads `shell.json` for the pocket) |
| `src/check.py`, `src/wireless_checks.py` | geometry checks (below); report also in `out/check-report.txt` |
| `step/button-cap.step`, `stl/button-cap.stl` (+ `-socket-plus0.1`, `-socket-plus0.2`) | printed power button: square socket over the XKB5858 tip, key block behind the wall (`ASSEMBLY.md` "Power button") |
| `stl/spacer-1.30-plate.stl`, `step/parts/spacer_0.step` | upper spacers: 22 printed rings (30 on the plate), OD 4.0, height = `PLATE_GAP` |
| `src/print_set.py` | writes the case, the button caps and the spacer plate into `fab/print-6mm/` in print orientation (run after `make cad`) |
| `src/export_fab.py` | `make fabpack`: writes `fab/` (plate DXF/SVG/STEP, case STEP/STL halves, PCB and FR4-plate Gerber zips, `MANIFEST.md` with SHA-256, `BOM-CPL-NOTE.md`); never uploads anything. **For vendors only, git-ignored and only as new as its MANIFEST date: to print at home use `fab/print-6mm/`** |
| `params.json` | shared parameters (wall, gap, floor, standoffs, tallest bottom part, screws, tape, USB, Z levels), generated |
| `src/render.py`, `src/stepasm.py` | matplotlib renderer (no OpenGL), STEP assembly writer with instancing |
| `step/lykboard-assembly.step` | everything, named and coloured, switches / caps / screws as instances |
| `lykboard.sc` | The SolidCraft project of the 6 mm case, rebuilt headless 2026-12-31 (80 sliders: 76 keys, power button, `Press latch button`, `Latch pusher`, `Pull dongle out`; studies `Press all keys`, `Press power button`, `Eject dongle`; the latch arm is part of the case and does not bend in it; the dongle is one closed envelope). **What follows describes the 8 mm version of 2026-12-18 where it names push-push parts, washers, tape or the 20 dongle parts:** built from the `step/lykboard-assembly.step` (push-push dongle latch) by `python3 src/sc_build.py` (`solidcraft-cli` on PATH, four timed runs, about 15 s in all). Tree: `Keys` holds **one component per key, `Key R1C1` ... `Key T4`** (switch top, switch base, its SK6812 LED, and a `Keycap <id>` holding stem and cap); the shared definitions (switch halves, stem, cap, 5 LED orientations) are ONE mesh each with an occurrence per key, as the STEP gives them, so 76 keys cost 9 distinct meshes. Other groups: `PCB assembly` (PCB, J1, the underside parts named by footprint, SW700, J700, U800), `Top plate`, `Mounting` (22 standoffs, spacers, washers, screws), `Case` (tray, tape, feet, power button cap), `Battery`, `Push-push latch` (carrier, spring, follower pin) and **`Dongle`: 20 parts (`dongle shell top` and `dongle shell bottom` as two parts, PCB, plug, BC840M module, LDO, ESD, LED, button, diode, 5 capacitors, 4 resistors, inductor)**. 79 joints, all sliders, all at 0, glyphs hidden: `Travel R1C1` ... `Travel T4` (-3.5 to 0 mm along Z, drives the `Keycap` component), `Travel power button` (-2.0 to 0 along -Y), `Push-push carrier` (-1.5 to +5.0 along +Y, case to carrier) and `Pull dongle out` (0 to 45.2 along +Y, carrier to dongle: 37.7 shell length + 7.5 to clear the wall; the dongle rides on the carrier). No rigid joints: the case, each switch base and SW700 are grounded and a joint on a component moves everything inside it. Studies `Press all keys`, `Press power button`, `Push-push eject` (push, spring throws it out, push, latch) and `Pull dongle out`. `joint.sweep` of the carrier path and of the pull path against the case, carrier and dongle: no contact, nearest 0.115 mm (case to carrier). Colours as ordered (green PCB, everything we designed black, clear switch top over a teal base, white stems, white glue guide line, blue-grey cell, natural dongle parts). The file carries SolidCraft's model cache (`run --save` writes it: `bench-open` shows `saved_model:true, adopted:true`, evaluate about 13 ms instead of recomputing the import). Not in the file: a Hall sensor per key (the board has none; each key has its LED). |
| `step/parts/*.step` | one STEP per distinct part (switch, stem, cap, standoff, spacer, screws, foot, tape, USB-C, each underside footprint), written by `make cad` |
| `step/pcb.step`, `step/plate.step` | boards at full 1.2 mm thickness (kicad-cli exports only the dielectric, so the body face is re-extruded) |
| `step/case.step`, `stl/case.stl` | one-piece tray |
| `step/case-left.step`, `step/case-right.step`, `stl/case-left.stl`, `stl/case-right.stl` | tray in two halves (lap joint) |
| `renders/` | `top`, `front-three-quarter`, `back-usb`, `back-usb-closeup`, `exploded`, `section` (through a key and a post), `section-wall` (through the side wall: flush plate edge); wireless: `back-wall`, `back-button`, `inside`, `inside-iso`, `section-switch(-on)`, `section-cell`, `pocket`, `pocket-latch`, `section-pocket`, `dongle-shell` |
| `out/` | intermediate files; git-ignored |

Coordinates: mm, X right, Y towards the back (USB-C side), Z up, origin at the front-left corner of the PCB, **Z 0 = PCB top face**.

## Design

The **plate is the top surface**; the case is a tray (floor + walls). The plate sits on the wall tops and has the same outline as the case, so its edge is flush with the outer wall face all round (no lip, no seam to align).

- **Current stack (2026-12-31):** switches clipped into the plate, plate **1.30** above the PCB on 22 printed rings, case 10.35 high, cap top to feet 23.05, no tape, top screws M2x5; the power button cap rides on the switch. Numbers in the bullets below that disagree (11.95, 1.0 + 0.3 washer, M2x6, tape) are older: `ASSEMBLY.md` is current.
- **Outline**: `plate-outline.json` = PCB outline grown by `CASE_GAP` 0.3 + `CASE_WALL` 2.0, true arcs. The case follows it (not a rounded rectangle); the inner face is that outline offset by 2.0, so the walls are exactly 2.0 mm and 0.3 mm from the PCB all round. 259.37 x 137.36 x 11.95 mm, about 69 cm3.
- **Floor 1.6 mm**: 8 layers at 0.2 / 4 perimeters. It carries nothing but itself: the 22 posts hold the PCB, and a post every 40 mm or so stiffens it. The bottom screw heads sit flush in countersinks in the floor, with 1.0 mm feet under it. Thinner would warp on a 260 mm print; thicker only adds height.
- **Floor height and posts**: Z levels, the post stack (8 mm variant: 8.0 mm stock M2 F-F hex lower standoff, 4.0 AF, 1.0 spacer + 0.3 washer = 1.30, M2x6 button top screw, M2x4 countersunk bottom screw, 0.6 mm feet) and the options: `ASSEMBLY.md`. 22 posts at the 22 M2 holes (two in the T1/T2 and T3/T4 gaps). The button top head was chosen because a countersunk head would need the whole 1.2 mm plate. `TOP_SCREW_MODE` / `BOTTOM_SCREW_MODE` / `FOOT_*` switch the alternatives. Tallest under the PCB: switch post 2.50 (spec: 3.70 below the case bottom minus the 1.2 PCB, 0.50 mm air, check >= 0.5), pegs 1.8, SOT-223 1.80 (U301 and the rev B U402), SOIC-16 1.75, LQFP-100 1.60, crystals 1.0, ESP32-S3 QFN-56 0.90, W25Q01JV WSON-8 0.80, 0402 caps 0.60 (rev B adds 23 parts under the PCB; none is taller than the posts, nearest case surface 1.20 mm, `ASSEMBLY.md` "Rev B brain parts"); the USB-C (3.31, UNVERIFIED) needs no floor pocket with the 8 mm standoff (`USB_FLOOR_POCKET` is then a no-op); the tallest are the rev C power switch (5.8) and cell connector (5.6). Heights for the checks are package maxima from `PART_HEIGHT` (the assembly STEP uses KiCad's real models, boxes stay for the checks). THT protrusion under the PCB is only the switch post and pegs; USB-C tails, if any, point up into the plate gap.
- **Plate edge fixing**: the farthest plate-edge point is 40.2 mm from a screw, the walls are 2.0 mm and the PCB leaves 0.3 mm, so no boss fits (M2 boss needs about 5 mm) and the PCB outline leaves no free corner (pockets are filled). Options weighed: edge bosses (do not fit), pins into plate edge holes (needs holes in the plate, which is a PCB-side change, and 0.4 mm of FR4 ring), tape. **Chosen: 22 screws plus double-sided film tape on the wall tops** (`TAPE_T` 0.15 mm, strip 1.4 mm wide, 0.3 mm in from both faces so nothing oozes at the flush edge; the wall top is 0.15 mm below the plate underside to make room). **Weakness**: bond strength and the tape product are unverified; it is hard to open (pry the plate, replace the tape; use repositionable tape if you open it often); the edge between screws can still lift if the plate is warped or the wall top is not flat over 260 mm (print flat, sand the wall top).
- **USB-C opening**: the shell's own outline (8.94 x 3.16, corner R 1.28, read from the receptacle's 3D model; `USB_SHELL_FALLBACK` without it) grown by `USB_CLEARANCE` 0.15 each side: 9.24 x 3.46 mm, R 1.43, centred on the shell (dX 0.0000). check.py WARNs when fixed `USB_CUTOUT_W/H` no longer match the receptacle (`USB_RECEPTACLE`: USB4105-GF-A-060). `PART_HEIGHT["USB_C_Receptacle"]` is the fallback for any `USB_C_Receptacle*` footprint (USB4105 3.31, USB4216 3.16 per `docs/research-hardware-gates.md`). The mouth sits 0.97 mm inside the case outer face, and no tail or stake protrudes above the PCB.
- **USB-C cable relief**: the same outline grown by 1.9 (12.74 x 6.96, concentric), deep enough that the port sits 0.10 behind its floor (looks flush), 0.35 rim fillet; it closed all round (the 11.95 mm wall keeps it closed). Plugs mate without entering the wall (overmould face 0.88 outside it). Numbers: `ASSEMBLY.md` "USB-C plug fit".
- **Split**: lap joint in the floor (lower half of the floor of the left part reaches under the right) and the outer half of the walls (a band that follows the outline), `SPLIT_LAP` 8 (clear of posts, USB, button boss, cell bay and pocket), fit gap 0.15; glue the lap, the posts clamp it afterwards. The plane is chosen by the build (`SPLIT_X_OFFSET = None`): nearest the board centre where the lap zone is 3 mm from every post and 2 mm from the USB opening (now X 159.6, +32.2 from the centre). Halves 169.9 x 137.4 and 97.3 x 124.4 mm (fit a 180 x 180 bed). The 0.8 mm floor half and 1.0 mm wall half are thin: print with 100 % of the lap solid.

## Switch: Gateron LP Magnetic Jade (spec sheet KS-33CF10B030NW-D272 v2, 2024-08-08)

Dimensions marked [SPEC] in `src/model.py` come from that drawing (page 7, via `docs/research-hardware-gates.md`): top housing 14.60, lower body 14.00 -0.05 (modelled 13.95) in a 14.00 plate window, housing 3.35 above the shoulder, shoulder to case bottom 2.50, pegs dia 1.70 at +-5.075 and 3.00 long, post dia 5.00 ending 6.20 below the shoulder, stem cross 4.00 x 1.10 / 1.28, travel 3.5. Still UNVERIFIED: corner radii, the stem well, stem insert, cap numbers, and the stem height above the housing (3.6, scaled off the drawing, +-0.2).

**Orientation.** The Hall sensor sits 4.30 from the switch centre on the logo side. All 76 switches are mounted the same way round, as drawn: sensor side south (toward the typist), LED window north; no key is turned. The KiCad switch footprint is symmetric and not turned, so the CAD reads each key's turn from where its sensor U<n> sits and rotates the switch instance. `SW_TURN_EXCEPT` is the expected list, and check.py fails on any mismatch.

Plate height: 1.30 between PCB and plate (2.50 - 1.20), with the rim on the plate top and the lower case on the PCB. `PLATE_GAP` in `src/model.py` is the one constant. (3.60 from 2026-12-29 to 12-31 was a plate laid on top of the switch rims: `ASSEMBLY.md` "Stack-up".)

## Checks (`src/check.py`)

Stack-up, parameters, part sources, the current result and open questions: **`ASSEMBLY.md`**. The checks cover: parts present (22 standoffs, 22 spacers, 22 + 22 screws), every underside footprint has a datasheet height (a missing one FAILs: no silent 2.0 mm), rev B brain parts clear the case, 4 copper layers and no top-side parts, outline 2.500 from the caps (2.000 beyond the cells), 76 plate windows 14.00, 71 switches turned 180 deg / 5 not (R1C7, T1-T4, read from the sensor positions, 4.30 off centre), switch holes = drawing, standoff reach (each part touches both neighbours), stack heights vs the switch drawing, plate top = enclosure top, USB-C centred on the back edge, cutout parameter vs the receptacle on the PCB, floor pocket, screw lengths, overall thickness. A failed OCC boolean between a switch and the PCB counts as a failure. Rerun `make cad` after any change to `pcb/kicad`.

## 3D models of the rev C and dongle parts (2026-12-17)

KiCad's own library models are used wherever they exist (SMD passives, SOT-23, TSSOP, QFN, LQFP, the GCT USB4105, the SK6812 LEDs). The parts KiCad does not ship are built with build123d from the makers' drawings in `pcb/tools/part_models.py` (keyboard board, written to `pcb/kicad/3d/`) and `pcb/receiver/tools/models.py` (dongle, `pcb/receiver/3d/`). The board files are not touched: the footprints already point at these files. The assembly takes J700, SW700 and U800 from KiCad's export (placed and oriented by KiCad), not from boxes (the boxes stay for the checks).

| Part | Source | Bounding box | Datasheet / footprint | Was |
|---|---|---|---|---|
| SW700 XKB5858-Z-F | drawing X-XKB5858-Z-F rev A1 (LCSC C780036): body, bushing, two-groove plunger, 4 gull-wing terminals (NC legs 5 / 6 omitted: clipped) | 9.40 x 10.23 x 5.80 | 9.40 across feet, 5.80 high, 5.10 + 5.10 deep, pads +-4.0 | 3 boxes |
| J700 JST S2B-PH-SM4-TB | JST drawing outline via KiCad's fab layer: housing with cavity, 2 contact blades, tails, hold-down tabs | 8.20 x 8.30 x 5.50 | body 7.9 x 7.6 x 5.5 | 9 boxes |
| U800 E73-2G4M08S1C | Ebyte manual 13 x 18 x 3.0: laminate, 28 castellated pads from the footprint, shield can, ceramic antenna with terminations | 13.0 x 18.0 x 3.0 (was oversize: pads clipped to the laminate) | 13 x 18 x 3.0 | 3 boxes |
| W25Q01JV WSON-8 | datasheet 8 x 6 x 0.8: body, 8 lands, pin 1 dot | 8.00 x 6.00 x 0.82 | | (unchanged) |
| Dongle plug TYPE-C-31-G-03 | HRO drawing (previous agent) | 8.25 x 2.40 plug | spec shell 8.25 x 2.40 | (unchanged) |
| Dongle BC840M | Fanstel datasheet p. 10: laminate, antenna block, 64 pads; shield can size estimated | 7.0 x 12.0 x 1.5 | 1.5 overall | (unchanged) |
| Dongle E73 (v2 board, unused) | the detailed model above (copy) | | | boxes |

Close-ups with `kicad-cli pcb render`: `renders/pcb-keyboard-top.png`, `pcb-keyboard-bottom.png`, `pcb-keyboard-bottom-revc.png` (J700, U800, Y800), `pcb-keyboard-bottom-sw700.png`, `pcb-dongle-top.png`, `pcb-dongle-bottom.png`. Not done: the LED models of five LEDs are rejected by the CAD matcher (known, 5 of 76).
