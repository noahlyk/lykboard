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
| -3.70 | switch post end (2.50 below the PCB) | [SPEC] 6.20 below the shoulder |
| -4.51 | lowest bottom part (USB-C receptacle, 3.31) | datasheet maximum, no 3D model |
| -5.20 | case floor top (0.69 air under the USB-C) | `floor clears the tallest bottom part` |
| -6.80 | case floor bottom (floor 1.6) | |
| -8.80 | feet bottom (2.0 bumpers) | UNVERIFIED |

Post at each of the 20 M2 holes (`pcb/tools/place_standoffs.py`), from the floor up: lower M2 F-F hex standoff **4.0** / PCB 1.2 / upper spacer **1.30** / plate 1.2. Top screw M2x6 button head from the plate top (2.30 mm thread in the lower standoff). Bottom screw M2x3 from under the floor (1.40 mm). The tips are 0.30 apart. The floor never touches the PCB. Checks: `standoff reach` (each part touches both neighbours), `post stack`, `screw lengths / thread`.

Overall height 20.05 mm without feet, 22.05 with them. Case 259.37 x 137.36 x 7.95 mm.

## Parts and where their geometry comes from

| Part | Count | Geometry | Checks |
|---|---|---|---|
| PCB | 1 | KiCad STEP of `steno.kicad_pcb` re-extruded to 1.2; outline 2.50 from the keycaps = 2.00 beyond the 19.29 key cells | `pcb outline bbox`, `PCB outline vs keycaps`, `pcb round holes vs KiCad pads` |
| Plate | 1 | KiCad STEP of `plate.kicad_pcb`; outline = `plate-outline.json` (PCB + 2.3); 76 windows 14.00 square (R 0.5); 20 M2 holes | `plate outline bbox`, `plate switch windows`, `plate holes = PCB holes` |
| Case tray | 1 (+2 halves) | floor 1.6 + walls 2.0 on the `plate-outline.json` outline; 0.3 from the PCB; 20 floor holes; USB-C cutout | `wall thickness`, `case walls clear the PCB`, `plate flush with the case outer face`, `case split`, `printable *` |
| Switches | 76 | Gateron LP Magnetic Jade [SPEC] dimensions. Turned 180 deg except R1C7, T1-T4. The turn is read from each key's Hall sensor position (4.30 from the centre) | `switch orientation (sensor side)`, `switch PCB holes = drawing`, `switch peg / post fit` |
| Keycaps + stems | 76 + 76 | F5 flat 18.29, 1.0 gaps | `cap gap`, `caps at bottom-out` |
| Lower standoffs / upper spacers | 20 / 20 | hex AF 3.5, 4.0 / 1.30 | `standoff reach`, `lower standoffs vs bottom parts`, `upper spacers vs switch housings` |
| Screws | 20 + 20 | ISO 7380 M2x6 / M2x3 | `screw lengths / thread` |
| Bottom parts | 380 | courtyard - 0.25 x datasheet height | `PCB and bottom parts clear the case`, `no part overlaps` |
| USB-C J1 | 1 | fab outline x 3.31; THT leads above the PCB per footprint (`USB_TOP_TAILS`) | `USB-C on the back edge centre`, `USB-C opening clears the connector`, `USB-C cutout parameter`, `USB-C leads above the PCB` |
| Tape, feet | 1, 6 | 0.15 film on the wall tops; 10 x 2 bumpers | `plate sits on the wall tops`, `feet clear of screw heads` |

`no part overlaps` intersects every pair of the 700 solids whose bounding boxes overlap. The only intended overlap is the screw thread in the standoff bore.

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
| `STANDOFF_LOW_H`, `STANDOFF_HEIGHT` | 4.0, 1.30 (= 2.50 - 1.20) | see open question 2 |
| `USB_CUTOUT_W`, `USB_CUTOUT_H` | 9.95, 4.31 | fixed. `None` = receptacle + 2 x `USB_CLEARANCE` 0.5; check needs >= `USB_CLEARANCE_MIN` 0.3 |
| `USB_RECEPTACLE`, `USB_TOP_TAILS` | USB4105-GF-A-060 recommended; USB4085 0.40 / 0.90, USB4105 0 | leads out of the PCB top |
| `TAPE_T`, `TAPE_INSET` | 0.15, 0.3 | |

## Current result (PCB snapshot of 2026-11-28 16:45, routing still in progress)

41 PASS, **2 FAIL**, 2 WARN, 6 INFO; all real:

- **FAIL `no part overlaps` + `USB-C leads above the PCB`**: the USB4085's 16 signal tails (0.40 above the PCB) and 2 of its 4 shell legs (0.90) are under the R1C7 switch case, which sits on the PCB top. Overlap 1.93 mm3. The R1C7 switch cannot sit flat. This is a PCB fix: change J1 to USB4105-GF-A-060, whose stakes stay inside the board (`USB_TOP_TAILS` already knows it), or trim the tails flush. Then rerun `make cad`.
- WARN `switch peg / post fit`: the 1.70 pegs go into 1.70 holes (the drawing's value), line to line.
- WARN `OPEN: upper spacer reading` (question 2).

## Open questions

1. **USB-C receptacle** (see FAIL above). When J1 changes, `USB-C cutout parameter` WARNs if the fixed 9.95 x 4.31 no longer equals the receptacle + 0.5. Then set `USB_CUTOUT_W/H` (or `None` for auto). Also check the mouth position: the USB4085 sticks out 0.21 past the case face.
2. **Upper spacer, two readings of the drawing.** (a) The 1.20 board in Gateron's section is the PCB, the case bottom rests on it, and plate top to PCB top = 2.50, so the spacer is 1.30 (modelled). (b) The same sheet gives 1.20 as latch-to-shoulder, i.e. the plate. If the case bottom does not actually touch the PCB, the plate height is set by the latches and 2.50 does not fix the spacer. Measure a sample: shoulder to case bottom, and whether the case bottom touches the PCB. Trim with 0.3 M2 washers.
3. **Peg holes 1.70 for 1.70 +-0.05 pegs**: zero clearance, up to 0.025 interference per side. Test-fit, or ask for 1.75 to 1.80 NPTH on the PCB.
4. **Switch body in the plate window**: body 14.00 +-0.05 (13.95 modelled) in a 14.00 +0.05/-0.02 window can be a 0.035 press fit per side. The window corners are R 0.5 and the body corner radius is unknown (0.6 modelled).
5. **"Flush" interpretation**: modelled as the plate lying on the wall tops, with its edge in one plane with the outer wall face (plate outline = PCB + 2.3 = case outer outline). The rim sits under the plate, and a 0.15 tape line shows at Z +1.15 (tape inset 0.3). If "sits in the case walls" means the plate drops inside the walls with its top level with the rim, the plate outline would have to be about PCB + 0.3, which contradicts `plate-outline.json`.
6. **Bottom-out margin**: cap seat 3.6 (+-0.2, scaled) minus travel 3.5 leaves only 0.10. It could be negative. Measure the stem height on a sample.
7. **Plate edge fixing**: tape only. The farthest edge point is 46 mm from a screw.
8. Unverified numbers: bottom part heights (datasheet maxima), standoff hex AF 3.5 (H20 is 0.20 from R331 in plan), cap geometry, feet, tape product.
