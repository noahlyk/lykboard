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

Post at each of the 22 M2 holes (`pcb/tools/place_standoffs.py`), from the floor up: lower M2 F-F hex standoff **3.0** / PCB 1.2 / upper spacer **1.30** / plate 1.2. Top screw M2x5 button head from the plate top (1.30 mm thread in the lower standoff). Bottom screw M2x3 **countersunk** (flat head) from under the floor, flush (1.44 mm). The tips are 0.26 apart. The floor never touches the PCB. Checks: `standoff reach` (each part touches both neighbours), `post stack`, `screw lengths / thread`.

Overall height (cap top to feet bottom) **20.05 mm, was 22.05**; without feet 19.05 (was 20.05). Plate top to feet bottom 9.30 (was 11.30). Case size: `README.md` "Design".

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
| **No hardware on the plate top** (`TOP_SCREW_MODE="below"`) | 0 thickness | one M2x8 from under the floor threads 1.30 mm into a tapped upper spacer (stock lengths have no 7); the plate is bonded to the spacer tops (adhesive adds height: trim the spacer) and the 22 plate holes stay open unless the plate is re-ordered without them; opening the case means breaking the bond | yes |

A countersink in the plate is possible but only barely (1.2 plate, head k 1.2): the head is the plate thickness. Pan-head recess pockets in a thicker local plate are not done: a thicker plate cannot fit the switch (shoulder is on the plate top, latches need 1.2).

## Parts and where their geometry comes from

| Part | Count | Geometry | Checks |
|---|---|---|---|
| PCB | 1 | KiCad STEP of `steno.kicad_pcb` re-extruded to 1.2; outline 2.50 from the keycaps = 2.00 beyond the 19.29 key cells | `pcb outline bbox`, `PCB outline vs keycaps`, `pcb round holes vs KiCad pads` |
| Plate | 1 | KiCad STEP of `plate.kicad_pcb`; outline = `plate-outline.json` (PCB + 2.3); 76 windows 14.00 square (R 0.5); 22 M2 holes | `plate outline bbox`, `plate switch windows`, `plate holes = PCB holes` |
| Case tray | 1 (+2 halves) | floor 1.6 + walls 2.0 on the `plate-outline.json` outline; 0.3 from the PCB; 22 floor holes; USB-C cutout | `wall thickness`, `case walls clear the PCB`, `plate flush with the case outer face`, `case split`, `printable *` |
| Switches | 76 | Gateron LP Magnetic Jade [SPEC] dimensions. Turned 180 deg except R1C7, T1-T4. The turn is read from each key's Hall sensor position (4.30 from the centre) | `switch orientation (sensor side)`, `switch PCB holes = drawing`, `switch peg / post fit` |
| Keycaps + stems | 76 + 76 | F5 flat 18.29, 1.0 gaps | `cap gap`, `caps at bottom-out` |
| Lower standoffs / upper spacers | 22 / 22 | hex AF 3.5, 3.0 / 1.30 | `standoff reach`, `lower standoffs vs bottom parts`, `upper spacers vs switch housings` |
| Screws | 22 + 22 | top ISO 7380 M2x5; bottom M2 flat head M2x3 in a floor countersink | `screw lengths / thread`, `bottom screw heads vs the floor underside`, `top screw heads vs the plate top` |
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
| `USB_POCKET_W/H/D`, `USB_POCKET_SKIN`, `USB_POCKET_OPEN_BOTTOM` | 12.6, 5.75, 1.4, 0.6, False | plug pocket in the back wall face (None = off, then the 0.8 chamfer is back); see "USB-C plug fit" |
| `USB_PLUG_FACE_MIN`, `USB_PLUG_CLEAR`, `USB_PLUGS` | 1.85, 0.2, 10x5 / 12x6.5 / 12.35x6.5 | GCT drawing "1.85 Min" (mated overmould face to receptacle mouth); plug sizes the check tries |
| `USB_RECEPTACLE`, `USB_TOP_TAILS` | USB4105-GF-A-060 (on the PCB); the USB4085 it replaced had 0.40 / 0.90, the USB4105 has 0 | leads out of the PCB top |
| `TAPE_T`, `TAPE_INSET` | 0.15, 0.3 | |

## Current result (final routed 4-layer PCB, `cad/out/check-report.txt`, 2026-11-29)

**49 PASS, 0 FAIL, 3 WARN, 6 INFO**. The 3 WARN:

- WARN `USB-C plug mating depth`: the mouth is 1.72 mm behind the wall face, the mated overmould face stands 1.85 mm (GCT minimum) in front of the mouth, so it clears the wall face by only 0.13 mm (WARN under 0.3). See "USB-C plug fit".

- WARN `switch peg / post fit`: the 1.70 pegs go into 1.70 holes (the drawing's value), line to line (question 3).
- WARN `OPEN: upper spacer reading` (question 2).
- PASS `USB-C cutout parameter`: the fixed 9.95 x 4.31 opening against 9.94 x 4.31 computed from the receptacle on the PCB (a difference of 0.02 mm or more would WARN; the opening clears the connector by 0.50 / 0.51 mm).
- The earlier FAILs (`no part overlaps`, `USB-C leads above the PCB`: the USB4085's through-hole tails under the R1C7 switch) are gone: J1 is now the USB4105-GF-A-060 and no lead or stake rises above the PCB.
- INFO `plate edge vs screws`: the farthest plate-edge point is 40.2 mm from the nearest of the 22 screws; the edge is held by tape.

## USB-C plug fit (mouth 1.72 behind the wall face)

Numbers from the real model (`USB-C opening clears the connector`, `USB-C plug pocket`, `USB-C plug mating depth`):

| Item | mm |
|---|---|
| Mouth behind the outer wall face (wall 2.0, PCB edge 2.30 inside the face, connector overhangs the PCB by 0.58) | 1.725 |
| Opening in the wall | 9.95 x 4.31, centre Z -2.855 (receptacle centre) |
| Case wall: floor underside Z -5.80, wall top +1.15, plate underside +1.30 (plate flush, uncut) | 6.95 high |
| Plug axis above the floor underside | 2.945 |
| GCT drawing (usb4105.pdf, sheet 1, mating view): mated plug overmould face to receptacle front, **1.85 min**; overmould 6.5 max high | read from the drawing |

What this means:

- A fully mated plug keeps its overmould face at least 1.85 mm in front of the mouth, not at the mouth. With the mouth 1.725 behind the face the overmould face ends 0.125 mm OUTSIDE the wall face, so the overmould does not have to enter the opening at all: any spec plug mates through the 9.95 x 4.31 hole. The margin is only 0.125 mm (WARN under 0.3): it covers the overmould face distance (1.85 is a minimum), the mouth tolerance (GCT: +-0.15 on the stake-related dimensions) and the PCB edge. The brief's premise (overmould face stops at the mouth) is not what the drawing says.
- The bigger risk is the 0.575 mm footprint/drawing difference. The footprint has the edge 2.025 in front of the stakes, the drawing 2.60. If the PCB were moved to the drawing the mouth would be 2.30 behind the face, the overmould face 0.45 INSIDE the wall face, and only an overmould that enters the wall would mate. `pcb/tools/generate.py` `USB_EDGE_FROM_A_ROW` (6.78 mm: contact row at y -3.68, PCB-edge mark at y +3.1, front stakes at y +1.075, so 3.1 - 1.075 = 2.025 in front of the stakes) is the number to check against the real part (not changed here). The overhang is also why the plug mates today: it puts the mouth 0.575 mm further out than the drawing's board edge would.
- Plug pocket (default on): 12.6 wide x 5.75 high x 1.4 deep in the wall face, skin kept 0.6 behind, above and below, bottom Z -5.20, top Z +0.55; the 0.8 chamfer is dropped (it would break through the 0.6 skin). It covers a mouth up to 1.85 + 1.4 = 3.25 mm behind the face. Admits overmoulds up to 12.2 wide (0.2 clearance each side) x **4.29 high** (centred on the shell; the limit is the floor: the plug axis is only 2.945 above the floor underside, so with a 0.6 floor skin plus 0.2 clearance only 4.29 fits). The common 5 to 6.5 mm tall overmoulds do NOT fit the pocket: they depend on the 0.125 mm margin.
- Second option `USB_POCKET_OPEN_BOTTOM = True` (off): the pocket runs out through the floor underside. Admits overmoulds up to 12.2 x 6.4 mm (top skin 0.6 limits the height to 6.40; a 12.35 x 6.5 plug is 0.04 mm short of the 0.2 clearance, the width gives 0.12 mm instead of 0.2). Cost: a 12.6 x 1.4 notch in the floor edge (floor left under the receptacle itself unchanged, 0.79), the plug hangs 0.3 mm below the floor underside, 0.7 above the desk (feet 1.0). Checks pass with it (run with the flag set). A notch through the plate or top edge does not help: the top has room (6.5 mm overmould top at Z +0.40 against the wall top +1.15). A thinner wall changes nothing: the recess is measured from the outer face, which the flush plate fixes.
- Not verified: the USB-C spec overmould (12.35 x 6.5), shell 8.25 x 2.56 and the 6.65 shell length come from memory and the task, not from the spec PDF (only the 6.5 and the 1.85 are on the GCT drawing); real cables were not measured. The GCT stake-row-to-edge numbers (2.60 against 2.025) were not re-measured from the drawing here; the 2.025 is the KiCad footprint (stake centre y +1.075 to the edge mark y +3.1).

## Open questions

0. **USB-C plug fit**: test the first print with the cables the owner uses (see the README decision list); the default admits any spec plug by the 0.125 mm margin only.
1. **USB-C receptacle** (resolved in the design, open in the part): J1 is the USB4105-GF-A-060; the shield stake length (0.6 mm, from a distributor listing) and the body height (3.31, datasheet maximum) are unverified. If J1 changes again, `USB-C cutout parameter` WARNs when the fixed 9.95 x 4.31 no longer equals the receptacle + 0.5; then set `USB_CUTOUT_W/H` (or `None` for auto). The mouth sits 1.72 mm inside the case face; see "USB-C plug fit" below (the GCT drawing puts the board edge 2.60 from the stakes, the KiCad footprint 2.025: a 0.575 mm difference that would push the mouth to 2.30 behind the face if the PCB followed the drawing).
2. **Upper spacer, two readings of the drawing.** (a) The shoulder rests on the plate top and the 1.20 board in Gateron's section is the PCB, the case bottom rests on it, and plate top to PCB top = 2.50, so the spacer is 1.30 (modelled, `STANDOFF_HEIGHT`). (b) The same sheet gives 1.20 as latch-to-shoulder, i.e. the plate: if the case bottom does not actually touch the PCB, the plate height is set by the latches (plate of unspecified thickness) and 2.50 does not fix the spacer; this reading gives no number to build to. (a) is the safer: a spacer longer than the switch only lets the switch hang on its latches, a shorter one would press the case into the PCB. Measure a sample: shoulder to case bottom, and whether the case bottom touches the PCB. Trim with 0.3 M2 washers.
3. **Peg holes 1.70 for 1.70 +-0.05 pegs**: zero clearance, up to 0.025 interference per side. Test-fit, or ask for 1.75 to 1.80 NPTH on the PCB.
4. **Switch body in the plate window**: body 14.00 +-0.05 (13.95 modelled) in a 14.00 +0.05/-0.02 window can be a 0.035 press fit per side. The window corners are R 0.5 and the body corner radius is unknown (0.6 modelled).
5. **"Flush" interpretation**: modelled as the plate lying on the wall tops, with its edge in one plane with the outer wall face (plate outline = PCB + 2.3 = case outer outline). The rim sits under the plate, and a 0.15 tape line shows at Z +1.15 (tape inset 0.3). If "sits in the case walls" means the plate drops inside the walls with its top level with the rim, the plate outline would have to be about PCB + 0.3, which contradicts `plate-outline.json`.
6. **Bottom-out margin**: cap seat 3.6 (+-0.2, scaled) minus travel 3.5 leaves only 0.10. It could be negative. Measure the stem height on a sample. SolidCraft sweep of `Travel R1C1` (`cad/steno-board.sc`, `joint.sweep`, 2026-11-29): the full 3.5 mm runs with no contact (cap and stem against the switch and the plate); the closest approach at the bottom is the cap skirt to the switch housing, 0.14 mm (mesh method, tolerance 0.29 mm, so read it as 0.1 to 0.2), stem to housing 0.20 mm, cap to plate 3.45 mm. Travel itself is the spec figure, 3.5 +-0.2 mm (`docs/research-hardware-gates.md`); the model's rest height is scaled off the drawing, so a sample is still needed.
7. **Plate edge fixing**: tape only. The farthest edge point is 40.2 mm from a screw.
8. Unverified numbers: bottom part heights (datasheet maxima, USB-C 3.31), standoff hex AF 3.5 and its fit against the pads (courtyard minus 0.25 is a guess at body + pads; H20 is the tight one: 0.43 mm to PP1), cap geometry, feet, tape product and bond, the real switch on plate and PCB (sample needed), printing the lap joint.
