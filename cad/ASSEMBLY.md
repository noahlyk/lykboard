# Assembly: stack-up, parameters, open questions

Everything below is produced by `make cad` (`src/build.py` then `src/check.py`) from `pcb/kicad` and the parameter block at the top of `src/model.py`. When the final PCB lands, rerun `make cad`. Nothing else should need editing unless a check fails or WARNs. Report: `cad/out/check-report.txt`. Coordinates: mm, Z 0 = PCB top face, Y towards the back (USB-C side).

## Stack-up (Z levels, mm)

| Z | Level | Source / check |
|---|---|---|
| +13.25 | cap top (F5 flat, 3.8 tall) | `docs/keycaps.md`; cap numbers UNVERIFIED |
| +9.45 | cap skirt at rest (stem top 3.6 above the housing) | scaled off the Gateron drawing, +-0.2 |
| +5.85 | switch housing top (3.35 above the shoulder) | [SPEC] KS-33CF10B030NW-D272; `stack heights vs sources` |
| +2.50 | **plate top = switch shoulder = top surface of the enclosure** | `plate top = enclosure top` |
| +1.30 | plate underside = upper spacer top | |
| +1.15 | case rim (wall top), under the plate; 0.15 film tape between them | `plate sits on the wall tops` |
| 0.00 | PCB top = switch case bottom (2.50 below the shoulder) | [SPEC]; `stack heights vs sources` |
| -1.20 | PCB bottom (4 layers, 1.2) = lower standoff top | `PCB layers / parts on the underside` |
| -3.70 | switch post end (2.50 below the PCB): the lowest thing under the PCB outside the USB-C | [SPEC] 6.20 below the shoulder |
| -4.20 | case floor top (0.50 air under the switch posts) | `floor clears the tallest bottom part`, `lowest practical standoff` |
| -4.51 | USB-C receptacle underside (3.31), stands in a floor pocket | datasheet maximum, no 3D model |
| -5.01 | floor pocket under the USB-C (0.50 below the receptacle) | `USB-C floor pocket` |
| -5.80 | case floor bottom (floor 1.6); bottom screw heads flush with it | `bottom screw heads vs the floor underside` |
| -6.80 | feet bottom (1.0 pads) | UNVERIFIED |

Post at each of the 21 M2 holes (`pcb/tools/place_standoffs.py`), from the floor up: lower M2 F-F hex standoff **3.0** / PCB 1.2 / upper spacer **1.30** / plate 1.2. Top screw M2x5 button head from the plate top (1.30 mm thread in the lower standoff). Bottom screw M2x3 **countersunk** (flat head) from under the floor, flush (1.44 mm). The tips are 0.26 apart. The floor never touches the PCB. Checks: `standoff reach` (each part touches both neighbours), `post stack`, `screw lengths / thread`.

Overall height (cap top to feet bottom) **20.05 mm, was 22.05**; without feet 19.05 (was 20.05). Plate top to feet bottom 9.30 (was 11.30). Case 259.37 x 137.36 x 6.95 mm (was 7.95).

## Thinner and flusher (what sticks out, what each option saves)

Contributors to the overall thickness, cap top to the underside of the feet (mm), before -> now:

| Contributor | Before | Now | Can it change? |
|---|---|---|---|
| keycap F5 | 3.80 | 3.80 | no (keycap) |
| cap seat above the housing (exposed stem + bottom-out margin) | 3.60 | 3.60 | no (switch, margin only 0.10) |
| switch housing above the plate | 3.35 | 3.35 | no (switch) |
| plate | 1.20 | 1.20 | **saves nothing**: shoulder to PCB top is fixed at 2.50, a thinner plate only makes the spacer longer |
| upper spacer zone (plate underside to PCB top) | 1.30 | 1.30 | no (2.50 - 1.20) |
| PCB | 1.20 | 1.20 | PCB spec, not touched |
| lower standoff | 4.00 | **3.00** | applied |
| case floor | 1.60 | 1.60 | option |
| feet | 2.00 | **1.00** | applied |
| **Total** | **22.05** | **20.05** | |

What sticks out today vs now: top screw heads 1.10 above the plate (unchanged by default; they do not add to the height, the caps are 10.75 higher); bottom screw heads 1.10 below the floor (now flush, -0.04); feet 2.00 below the floor (now 1.00); case 7.95 high (now 6.95).

Options (every one is a parameter at the top of `src/model.py`; the checks verify the chosen combination):

| Option (parameter) | Saving | Cost / risk | Owner decision? |
|---|---|---|---|
| **Lower standoff 4.0 -> 3.0** + floor pocket under the USB-C (`STANDOFF_LOW_H`, `USB_FLOOR_POCKET`) APPLIED | 1.00 | 3.0 is the stock M2 F-F length. Limit: the switch post ends 2.50 under the PCB, so 3.0 leaves exactly 0.50 (worst case +0.05 post tolerance: 0.45). The USB-C (3.31, datasheet maximum, unverified) sits in a 9.9 x 7.6 pocket, 0.79 mm of floor left under it. Both screws engage only 1.30 / 1.44 mm (3 threads). Without the pocket the minimum is 3.81, stock 4.0 | no (revert: `USB_FLOOR_POCKET=False`, `STANDOFF_LOW_H=4.0`) |
| **Bottom screws: M2x3 flat head in a 90 deg countersink in the floor** (`BOTTOM_SCREW_MODE="countersunk"`) APPLIED | 0 alone; it is what lets the feet shrink (button heads need feet >= 1.4) | flat head dk 3.8 / k 1.2 (ISO 7046 / DIN 965 class; check the supplier's drawing), cone dia 3.9, 0.75 deep, 0.85 floor left. Printed with the floor on the bed the cone needs no support. Alternative `"counterbore"`: ISO 7380 head sunk flat, leaves 0.50 floor (and a 3.0 standoff then needs a button top screw, countersunk top + counterbore fails the tip gap by 0.04) | no |
| **Feet 2.0 -> 1.0 adhesive pads** (`FOOT_H`) APPLIED | 1.00 | pad 1.0 clears the flush heads by 1.0 (>= 0.3 checked); thin pads grip less | no |
| Feet recessed in 0.6 pockets in the floor underside (`FOOT_RECESS=0.6`) | 0.60 more (total 2.60) | pad stands 0.40 proud, floor left under it 1.00 (checked >= 1.0), pockets cut thin the floor | yes (taste) |
| No feet, floor on the desk (`FOOT_H=0`) | 1.00 more than the pads (total 3.00) | slides, scratches the desk, a printed floor may rock; needs flush heads (checked) | yes |
| Floor 1.6 -> 1.2 (`CASE_FLOOR_T`) | 0.40 | warps on a 260 mm print; the USB pocket then leaves only 0.39 (check FAILs), the foot pockets 0.6 (FAIL). Needs a 1.6 floor under the USB-C | yes |
| Floor as a 1.0 machined / FR4 sheet glued into the tray | 0.60 | separate part, new case design, USB-C needs a through opening | yes (not modelled) |
| PCB 1.2 -> 1.0 | 0.20 | PCB stackup, not this folder | yes (not modelled) |
| Plate 1.2 -> thinner | 0 | the switch latches need 1.2; saves nothing anyway (spacer grows) | no |
| Standoff below 3.0, switch posts in floor dimples (76 dimples) | about 0.5 | custom turned standoffs, 76 dimples thin the floor | no, not recommended |
| **Top screws countersunk into the plate** (`TOP_SCREW_MODE="countersunk"`) | 0 thickness; removes the 1.1 mm bumps on the plate | **changes the plate**: 90 deg countersink dia 3.9 in the 1.2 plate is 0.85 deep, leaving a 0.35 mm FR4 land (check >= 0.3), 0.46 from the nearest switch window (>= 0.4). Needs a fab that countersinks FR4 (CNC) and a plate re-order (`pcb/` is not touched here). Any head >= 1.2 high (listed k 1.2) is the whole plate: not possible with a deeper cone | yes |
| **No hardware on the plate top** (`TOP_SCREW_MODE="below"`) | 0 thickness | one M2x8 from under the floor threads 1.30 mm into a tapped upper spacer (stock lengths have no 7); the plate is bonded to the spacer tops (adhesive adds height: trim the spacer) and the 21 plate holes stay open unless the plate is re-ordered without them; opening the case means breaking the bond | yes |

A countersink in the plate is possible but only barely (1.2 plate, head k 1.2): the head is the plate thickness. Pan-head recess pockets in a thicker local plate are not done: a thicker plate cannot fit the switch (shoulder is on the plate top, latches need 1.2).

## Parts and where their geometry comes from

| Part | Count | Geometry | Checks |
|---|---|---|---|
| PCB | 1 | KiCad STEP of `steno.kicad_pcb` re-extruded to 1.2; outline 2.50 from the keycaps = 2.00 beyond the 19.29 key cells | `pcb outline bbox`, `PCB outline vs keycaps`, `pcb round holes vs KiCad pads` |
| Plate | 1 | KiCad STEP of `plate.kicad_pcb`; outline = `plate-outline.json` (PCB + 2.3); 76 windows 14.00 square (R 0.5); 21 M2 holes | `plate outline bbox`, `plate switch windows`, `plate holes = PCB holes` |
| Case tray | 1 (+2 halves) | floor 1.6 + walls 2.0 on the `plate-outline.json` outline; 0.3 from the PCB; 21 floor holes; USB-C cutout | `wall thickness`, `case walls clear the PCB`, `plate flush with the case outer face`, `case split`, `printable *` |
| Switches | 76 | Gateron LP Magnetic Jade [SPEC] dimensions. Turned 180 deg except R1C7, T1-T4. The turn is read from each key's Hall sensor position (4.30 from the centre) | `switch orientation (sensor side)`, `switch PCB holes = drawing`, `switch peg / post fit` |
| Keycaps + stems | 76 + 76 | F5 flat 18.29, 1.0 gaps | `cap gap`, `caps at bottom-out` |
| Lower standoffs / upper spacers | 21 / 21 | hex AF 3.5, 3.0 / 1.30 | `standoff reach`, `lower standoffs vs bottom parts`, `upper spacers vs switch housings` |
| Screws | 21 + 21 | top ISO 7380 M2x5; bottom M2 flat head M2x3 in a floor countersink | `screw lengths / thread`, `bottom screw heads vs the floor underside`, `top screw heads vs the plate top` |
| Bottom parts | 382 modelled (the board has 384 footprints on the bottom) | courtyard - 0.25 x datasheet height | `PCB and bottom parts clear the case`, `no part overlaps` |
| USB-C J1 | 1 | fab outline x 3.31; THT leads above the PCB per footprint (`USB_TOP_TAILS`) | `USB-C on the back edge centre`, `USB-C opening clears the connector`, `USB-C cutout parameter`, `USB-C leads above the PCB` |
| Tape, feet | 1, 6 | 0.15 film on the wall tops; 6 adhesive pads, 1.0 mm high | `plate sits on the wall tops`, `feet clear of screw heads` |

`no part overlaps` intersects every pair of the 705 solids whose bounding boxes overlap. The only intended overlap is the screw thread in the standoff bore.

## Parameters (top of `src/model.py`; `params.json` is generated)

| Parameter | Value | Note |
|---|---|---|
| `PCB_T`, `PCB_COPPER_LAYERS` | 1.2, 4 | asserted against the KiCad stackup |
| `PLATE_T`, `PLATE_WINDOW` | 1.2, 14.00 | [SPEC] |
| `CASE_WALL`, `CASE_GAP`, `CASE_FLOOR_T` | 2.0, 0.3, 1.6 | asserted against `plate-outline.json` (grow 2.3) |
| `EDGE_FROM_CAP` | 2.5 | PCB outline to the nearest keycap |
| `SW_ABOVE_PLATE`, `SW_SHOULDER_TO_CASE` | 3.35, 2.50 | [SPEC] |
| `SW_PEG_D`, `SW_PEG_X`, `SW_PCB_PEG_HOLE`, `SW_PCB_POST_HOLE` | 1.70, 5.075, 1.70, 5.20 | [SPEC] |
| `SW_SENSOR_OFFSET`, `SW_TURN_EXCEPT` | 4.30, R1C7 T1 T2 T3 T4 | [SPEC] / `pcb/tools/underkeys.py` |
| `STANDOFF_LOW_H`, `STANDOFF_HEIGHT` | 3.0, 1.30 (= 2.50 - 1.20) | see open question 2 |
| `USB_FLOOR_POCKET`, `USB_POCKET_MARGIN` | True, 0.5 | floor pocket under the USB-C |
| `TOP_SCREW_MODE`, `BOTTOM_SCREW_MODE` | button, countersunk | see "Thinner and flusher" |
| `CSK_HEAD_D/K`, `CSK_SINK_D`, `CSK_RECESS` | 3.8, 1.2, 3.9, 0.04 | M2 flat head and 90 deg countersink |
| `FOOT_H`, `FOOT_RECESS` | 1.0, 0.0 | pads (was 2.0) |
| `USB_CUTOUT_W`, `USB_CUTOUT_H` | 9.95, 4.31 | fixed. `None` = receptacle + 2 x `USB_CLEARANCE` 0.5; check needs >= `USB_CLEARANCE_MIN` 0.3 |
| `USB_RECEPTACLE`, `USB_TOP_TAILS` | USB4105-GF-A-060 (on the PCB); the USB4085 it replaced had 0.40 / 0.90, the USB4105 has 0 | leads out of the PCB top |
| `TAPE_T`, `TAPE_INSET` | 0.15, 0.3 | |

## Current result (final routed 4-layer PCB, `cad/out/check-report.txt`, 2026-11-29)

48 PASS, **0 FAIL**, 2 WARN, 6 INFO:

- WARN `switch peg / post fit`: the 1.70 pegs go into 1.70 holes (the drawing's value), line to line (question 3).
- WARN `OPEN: upper spacer reading` (question 2).
- PASS `USB-C cutout parameter`: the fixed 9.95 x 4.31 opening against 9.94 x 4.31 computed from the receptacle on the PCB (a difference of 0.02 mm or more would WARN; the opening clears the connector by 0.50 / 0.51 mm).
- The earlier FAILs (`no part overlaps`, `USB-C leads above the PCB`: the USB4085's through-hole tails under the R1C7 switch) are gone: J1 is now the USB4105-GF-A-060 and no lead or stake rises above the PCB.
- INFO `plate edge vs screws`: the farthest plate-edge point is 40.2 mm from the nearest of the 21 screws; the edge is held by tape.

## Open questions

1. **USB-C receptacle** (resolved in the design, open in the part): J1 is the USB4105-GF-A-060; the shield stake length (0.6 mm, from a distributor listing) and the body height (3.31, datasheet maximum) are unverified. If J1 changes again, `USB-C cutout parameter` WARNs when the fixed 9.95 x 4.31 no longer equals the receptacle + 0.5; then set `USB_CUTOUT_W/H` (or `None` for auto). The mouth sits 1.72 mm inside the case face.
2. **Upper spacer, two readings of the drawing.** (a) The 1.20 board in Gateron's section is the PCB, the case bottom rests on it, and plate top to PCB top = 2.50, so the spacer is 1.30 (modelled). (b) The same sheet gives 1.20 as latch-to-shoulder, i.e. the plate. If the case bottom does not actually touch the PCB, the plate height is set by the latches and 2.50 does not fix the spacer. Measure a sample: shoulder to case bottom, and whether the case bottom touches the PCB. Trim with 0.3 M2 washers.
3. **Peg holes 1.70 for 1.70 +-0.05 pegs**: zero clearance, up to 0.025 interference per side. Test-fit, or ask for 1.75 to 1.80 NPTH on the PCB.
4. **Switch body in the plate window**: body 14.00 +-0.05 (13.95 modelled) in a 14.00 +0.05/-0.02 window can be a 0.035 press fit per side. The window corners are R 0.5 and the body corner radius is unknown (0.6 modelled).
5. **"Flush" interpretation**: modelled as the plate lying on the wall tops, with its edge in one plane with the outer wall face (plate outline = PCB + 2.3 = case outer outline). The rim sits under the plate, and a 0.15 tape line shows at Z +1.15 (tape inset 0.3). If "sits in the case walls" means the plate drops inside the walls with its top level with the rim, the plate outline would have to be about PCB + 0.3, which contradicts `plate-outline.json`.
6. **Bottom-out margin**: cap seat 3.6 (+-0.2, scaled) minus travel 3.5 leaves only 0.10. It could be negative. Measure the stem height on a sample.
7. **Plate edge fixing**: tape only. The farthest edge point is 40.2 mm from a screw.
8. Unverified numbers: bottom part heights (datasheet maxima), standoff hex AF 3.5 (H20 is the tight one: 0.43 mm to PP1), cap geometry, feet, tape product.
