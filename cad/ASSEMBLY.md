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
| -7.00 | power switch underside (5.8), the lowest part; cell connector -6.80 | rev C parts |
| -9.20 | case floor top (8.0 under the PCB); the 4.0 mm cell reaches -5.20, **-4.80 swollen by 10 %** (1.10 under the switch post ends) | `wireless case height`, `floor clears the tallest bottom part`, `cell swell margin` |
| -9.60 | receiver slot floor (recessed 0.4; slot top -4.45, 0.75 under the post ends) | `receiver pocket` |
| -10.80 | case floor bottom (floor 1.6); bottom screw heads flush with it | `bottom screw heads vs the floor underside` |
| -11.80 | feet bottom (1.0 pads) | UNVERIFIED |

Post at each of the 22 M2 holes (`pcb/tools/place_standoffs.py`), from the floor up: lower M2 F-F hex standoff **8.0** / PCB 1.2 / upper spacer **1.30** / plate 1.2. Top screw M2x6 button head from the plate top (2.30 mm thread in the lower standoff). Bottom screw M2x3 **countersunk** from under the floor, flush (1.44 mm). The floor never touches the PCB. Checks: `standoff reach`, `post stack`, `screw lengths / thread`.

Overall height (cap top to feet bottom) **25.05 mm** (the wired-only case was 20.05); without feet 24.05. Case 259.37 x 137.36 x 11.95.

## Wireless case (rev C, `src/wireless.py`)

Renders: `back-wall`, `inside`, `inside-iso`, `pocket`, `pocket-latch`, `section-switch`, `section-pocket`, `section-cell`.

| Feature | What | Check |
|---|---|---|
| Height | 8 mm stock standoffs, case 5 mm taller | `wireless case height` |
| Power button | round, in the back wall at board x 136.5, 5.4 mm of solid wall to the USB-C relief. Printed `button-cap` dia 5.4: **0.55 behind the wall face when off** (the flange stops it at 0.40: never proud), **2.05 when on** (+1.5), **2.55 at full push** (+2.0), in a finger dish 14 x 10 x **2.85 deep** (= recess + full push + 0.3: the cap face at full push stays 0.3 above the dish bottom; a relation in `model.py`). The switch is bought and its plunger tip is only 1.15 mm behind the wall face, so the recess cannot exceed 1.15 - the 0.6 face plate = 0.55 (the owner's 1.0 is not reachable without moving the switch). Strokes from the XKB drawing: lock 1.5 +-0.2, full 2.0 +-0.2. Pushed from behind into its boss before the board goes in; flange flats stop it turning; the plunger tip meets the cap's rear face (0.2 mm socket). Standoff H2 sits 0.43 behind the switch body and backs it. Printed in three socket sizes, 5 of each (`button-cap-socket-*.stl`, in `make fabpack`) | `power button *`, `fingertip reaches the button`, `switch slides into place`, `power switch backed`, `printable button cap` |
| Cell | **YDL 403450**, 4.0 x 34 x 52 mm with its protection board, 650 mAh, 50 mm leads (seller's figures). Bay right of J700 (key-area x 90.3 to 126.7, y 51.2 to 105.4), inner 34.8 x 52.6, ribs 0.8 x 2.5, two lips over the west long edge **0.3 above the cell swollen by 10 % (4.40)**; slide in tilted, lay down; the west rib is open in the middle. Margins: 3.60 to the PCB underside, **1.10 to the switch post ends** (the standoff-height limit), 1.10 to the nearest part / post. Lead out of the front end, two quarter turns (R 7.8, inner lead 5.07 x its diameter) into J700's mouth: **42.7 of 50 mm, 7.3 slack**, one clip pair. J700 pin 1 (+) is the right pin seen from the front: red on the right, meter it first. Details and the 5 mm (503450) change: `docs/wireless.md` 3.7 | `cell bay fits and holds`, `cell swell margin`, `cell goes in and out`, `cell lead route`, `cell lead clear of standoffs` |
| Receiver | **BACK wall (USB-C side), centre x 45.0**, mouth in the back wall face, slot running inward (-Y), **13.8 x 5.15 x 37.65** (the old side-wall pocket is gone). Free stretches of the back wall (`python cad/src/rx_search.py`): centre x 22.2 to 68.3 (standoff H5 / H1), 89.7 to 103.2 (H1 / USB-C relief), 167.2 to 174.8 (H3 / H6), 196.2 to 222.8 (H6 / H4); the widest was chosen. Latch side = local +y = CAD -X (to the right when looking at the back wall from behind); the dongle goes in plug first, dimple side towards -X, top face up. Mouth dish: elliptical countersink 13.6 x 3.0 x 1.6 over the mouth. Dongle shell (dongle shell for board v3, 13.6 x 5.0 x 37.5, walls 0.8 to 1.0; 1.2 of floor left under the slot), plug first, tail flush; scoop over the mouth for a fingernail; two 0.15 crush ribs. The shell's numbers come from `cad/receiver/shell.json` (written by `cad/receiver/shell.py` from the board's STEP: rerun both after any placement change) | `receiver pocket`, `receiver pocket clear of the board`, `receiver shell STEP` (the real shell halves) |
| Latch | arm 11 x 1.2 x 6.1 cut free by 0.6 slits (visible in the floor and beside the mouth), 0.4 bump into the shell dimple, about 1.2 N, 0.45 % strain (calculated) | `receiver latch clicks and releases` |
| Antenna | no screw, standoff, cell, receiver or switch within 10 mm (nearest 11.9, J700). **The cell lead comes within 8.8 mm** (it must leave J700's plug towards the module side; the bend rule and the keep-out cannot both be met): WARN, owner decision, `docs/wireless.md` 3.7 | `radio antenna free of metal`, `OPEN: cell lead vs antenna keep-out` |

**Charge only at room temperature (0-45 C): there is no temperature protection.**

**Assembly order:** (1) put the button cap in its boss from inside, flat side up (it is only held by the flange pocket until the plunger is in it: stand the case on its back wall or hold it with a dab of tape), (2) lay the cell in its bay (tilted under the lips, lead out of the front end, into the clip pair, plug end loose), (3) lower the board in tilted, USB first, and slide it back: the plunger enters the cap, (4) plug the cell into J700 (meter red / black first), (5) the receiver goes into its pocket plug first.

Print floor down, no supports (bridges: 13.8 mm over the receiver mouth, 1.6 mm under the cell lips). Print the cap face down. The receiver clicks only one way up (dimple towards the back).

**Board** (rev C, locked, ordered): SW700 (134.5, 4.5) without pads 5 / 6 (clip those two leads), J700 (74.75, 99.0), U800 (62, 108.74). The positions come from the board; `make cad` was run on this state (2026-12-16) and the committed STEP / STL / renders are from it.

Re-check after placement: run `make cad` and read the `BOARD:` and `rev C parts` lines, then recheck the button recess, the lead route and the antenna distance. `pcb/kicad/3d/showcase-*.step` and `lykboard.sc` still show the wired-only case (`make models3d`, `src/sc_build.py`).

**Not verified (no hardware), all still open:** the switch drawing's dimensions (**plunger length** decides everything here: measure a sample before printing); the cell's real thickness, swell, lead position and length (seller's numbers; 10 % swell is an assumption); the plug's back 1.5 mm in front of J700's mouth; **print tolerances** (0.1 mm per side is what the pocket, collar and tongues are drawn for; MJF holds less on the collar and tongues); the dongle plug's height (model 2.40 against the USB-C spec's 2.56: the collar takes both); **latch force** (1.2 N is a calculation) and fit (print the right rear corner first); the lead's 8.8 mm to the antenna (RF untested). The receiver's steel plug shell sits a few mm under some sensors.

## Thinner and flusher (history of the wired-only 20.05 mm case)

The numbers in this section are for the 3.0 mm standoff; the wireless case replaces that with 8.0 mm.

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

## Fitting the switches: one rule, no exceptions

Every one of the 76 switches goes into the plate the same way round: the side with the Hall-sensor window (the logo side) points
**toward you** (south), the switch's RGB window points **toward the USB-C** (north). The four thumb keys follow their own
20 degree tilt. There is no key that goes in turned; `pcb/tools/check_leds.py` (in `make check`) and the CAD check
`switch orientation (sensor side)` fail if the board ever disagrees. Check the sample switch against a board first
(`docs/bringup.md` A1): which side the sensor window is on is read from Gateron's drawing.

## Parts and where their geometry comes from

| Part | Count | Geometry | Checks |
|---|---|---|---|
| PCB | 1 | KiCad STEP of `steno.kicad_pcb` re-extruded to 1.2; outline 2.50 from the keycaps = 2.00 beyond the 19.29 key cells | `pcb outline bbox`, `PCB outline vs keycaps`, `pcb round holes vs KiCad pads` |
| Plate | 1 | KiCad STEP of `plate.kicad_pcb`; outline = `plate-outline.json` (PCB + 2.3); 76 windows 14.00 square (R 0.5); 22 M2 holes | `plate outline bbox`, `plate switch windows`, `plate holes = PCB holes` |
| Case tray | 1 (+2 halves) | floor 1.6 + walls 2.0 on the `plate-outline.json` outline; 0.3 from the PCB; 22 floor holes; USB-C cutout | `wall thickness`, `case walls clear the PCB`, `plate flush with the case outer face`, `case split`, `printable *` |
| Switches | 76 | Gateron LP Magnetic Jade [SPEC] dimensions. All 76 in the same way round (thumbs with their 20 deg tilt): logo / Hall sensor side SOUTH (toward you), LED window NORTH (toward the USB-C). Read from each key's Hall sensor position (4.30 from the centre) | `switch orientation (sensor side)`, `switch PCB holes = drawing`, `switch peg / post fit` |
| Keycaps + stems | 76 + 76 | F5 flat 18.29, 1.0 gaps | `cap gap`, `caps at bottom-out` |
| Lower standoffs / upper spacers | 22 / 22 | hex AF 3.5, 3.0 / 1.30 | `standoff reach`, `lower standoffs vs bottom parts`, `upper spacers vs switch housings` |
| Screws | 22 + 22 | top ISO 7380 M2x5; bottom M2 flat head M2x3 in a floor countersink | `screw lengths / thread`, `bottom screw heads vs the floor underside`, `top screw heads vs the plate top` |
| Bottom parts | 407 modelled (J1 + 406; the board has 409 footprints on the bottom, J2 and J400 are not-fitted pad rows) | courtyard - 0.25 x datasheet height (`PART_HEIGHT`; a footprint with no height FAILs `bottom part heights known`) | `PCB and bottom parts clear the case`, `rev B brain parts clear the case`, `bottom part heights known`, `no part overlaps` |
| SW700, J700, U800, cell, receiver, button cap | 1 each | envelopes (`wireless.py`); positions from `PWR_SW_AT`, `PCB_PENDING` / the board, `BATT_AT`, `RX_SLOT_FROM_BACK` | the `wireless_checks.py` lines |
| USB-C J1 | 1 | fab outline x 3.31; THT leads above the PCB per footprint (`USB_TOP_TAILS`) | `USB-C on the back edge centre`, `USB-C opening clears the connector`, `USB-C cutout parameter`, `USB-C leads above the PCB` |
| Tape, feet | 1, 6 | 0.15 film on the wall tops; 6 adhesive pads, 1.0 mm high | `plate sits on the wall tops`, `feet clear of screw heads` |

`no part overlaps` intersects every pair of the 734 solids whose bounding boxes overlap. The only intended overlap is the screw thread in the standoff bore.

### Rev B brain parts under the PCB (checked by `make cad`, 2026-12-05)

The rev B parts all hang below the PCB bottom (Z -1.20); the floor top is at -4.20, so a part of height h leaves 3.00 - h of air. None is taller than the switch posts (2.50, 0.50 air), so the case, standoffs, floor holes and USB-C pocket are unchanged.

| Part | Footprint | Height used (datasheet max) | Air to the floor | 3D model |
|---|---|---|---|---|
| U400 ESP32-S3R8 | QFN-56 7 x 7, 0.4 mm | 0.90 | 2.10 | KiCad `QFN-56-1EP_7x7mm_P0.4mm_EP4x4mm` |
| U401 W25Q01JV | WSON-8 8 x 6 | 0.80 | 2.20 | none in KiCad's library: box stand-in (courtyard - 0.25 x 0.80) |
| Y400 40 MHz | 3225 | 1.00 (was 0.9, shared with Y1) | 2.00 | KiCad 3225 |
| U402 AP2114H | SOT-223 | 1.80 (tallest new part) | 1.20 | KiCad `SOT-223` |
| C420, C421 | 0805 | 1.45 | 1.55 | KiCad |
| 11 decoupling caps | 0402 | 0.60 | 2.40 | KiCad `C_0402_1005Metric` |
| TP17, TP18 | 1.0 pad | 0.10 | 2.90 | none (pads) |
| J400 | 1 x 10 pad row, not fitted | not modelled | | |

Nearest case surface, post or screw to any brain part: 1.20 mm (the floor under U402). The tightest plan-view clearance of a post to any part is still H20 to PP1, 0.43 mm (rev A). Test pads and the WSON have no model, so they show as boxes in the STEP; the check sees them at their real height either way.

## Parameters (top of `src/model.py`; `params.json` is generated)

| Parameter | Value | Note |
|---|---|---|
| `PCB_T`, `PCB_COPPER_LAYERS` | 1.2, 4 | asserted against the KiCad stackup |
| `PLATE_T`, `PLATE_WINDOW` | 1.2, 14.00 | [SPEC] |
| `CASE_WALL`, `CASE_GAP`, `CASE_FLOOR_T` | 2.0, 0.3, 1.6 | asserted against `plate-outline.json` (grow 2.3) |
| `EDGE_FROM_CAP` | 2.5 | PCB outline to the nearest keycap |
| `SW_ABOVE_PLATE`, `SW_SHOULDER_TO_CASE` | 3.35, 2.50 | [SPEC] |
| `SW_PEG_D`, `SW_PEG_X`, `SW_PCB_PEG_HOLE`, `SW_PCB_POST_HOLE` | 1.70, 5.075, 1.70, 5.20 | [SPEC] |
| `SW_SENSOR_OFFSET`, `SW_TURN_EXCEPT` | 4.30, none | [SPEC] / `pcb/tools/underkeys.py` |
| `STANDOFF_LOW_H`, `STANDOFF_HEIGHT` | 8.0, 1.30 (= 2.50 - 1.20) | see open question 2 |
| `PWR_*`, `BATT_*`, `RX_*`, `RADIO_*` | see model.py | "Wireless case" above; `BATT_L/W/T` 52 / 34 / 4.0, `BATT_SWELL` 0.10, `BATT_AT` (108.5, 78.3), `BATT_BEND_R` 7.8, `BATT_LEAD_L` 50; `RX_*` from `cad/receiver/shell.json` |
| `USB_FLOOR_POCKET`, `USB_POCKET_MARGIN` | True, 0.5 | floor pocket under the USB-C |
| `TOP_SCREW_MODE`, `BOTTOM_SCREW_MODE` | button, countersunk | see "Thinner and flusher" |
| `CSK_HEAD_D/K`, `CSK_SINK_D`, `CSK_RECESS` | 3.8, 1.2, 3.9, 0.04 | M2 flat head and 90 deg countersink |
| `FOOT_H`, `FOOT_RECESS` | 1.0, 0.0 | pads (was 2.0) |
| `USB_CUTOUT_W`, `USB_CUTOUT_H`, `USB_CLEARANCE`, `USB_CUTOUT_R`, `USB_SHELL_FALLBACK` | None, None, 0.15, None, 8.94 x 3.16 R 1.28 | `None` = the shell outline (read from the receptacle's 3D model) grown by `USB_CLEARANCE`: 9.24 x 3.46, R 1.43; check needs >= `USB_CLEARANCE_MIN` 0.1 to the shell outline and to the real model |
| `USB_POCKET_D`, `USB_POCKET_FLUSH_GAP`, `USB_POCKET_CENTRED`, `USB_POCKET_BORDER`, `USB_POCKET_RIM`, `USB_POCKET_SKIN`, `USB_POCKET_OPEN_BOTTOM` | "flush", 0.1, True, 1.9, 0.35, 0.6, False | cable relief = the shell outline grown evenly by `USB_POCKET_BORDER` 1.9, depth to 0.1 in front of the mouth: 12.74 x 6.96 x 0.87, R 3.18, closed all round, skin 0.6 above and 1.13 behind (`USB_POCKET_W/H/R` only for the non-centred pocket); see "USB-C plug fit" |
| `USB_PLUG_FACE_MIN`, `USB_PLUG_CLEAR`, `USB_PLUGS` | 1.85, 0.2, 10x5 / 12x6.5 / 12.35x6.5 | GCT drawing "1.85 Min" (mated overmould face to receptacle mouth); plug sizes the check tries |
| `USB_RECEPTACLE`, `USB_TOP_TAILS` | USB4105-GF-A-060 (on the PCB); the USB4085 it replaced had 0.40 / 0.90, the USB4105 has 0 | leads out of the PCB top |
| `TAPE_T`, `TAPE_INSET` | 0.15, 0.3 | |

## Current result (`cad/out/check-report.txt`, 2026-12-11)

**0 FAIL, 3 WARN** (2026-12-16, `make cad`): the two below plus `OPEN: cell lead vs antenna keep-out` (8.8 mm against 10: the lead has to leave J700's plug towards the antenna; owner decision, `docs/wireless.md` 3.7).

- WARN `switch peg / post fit`: the 1.70 pegs go into 1.70 holes (the drawing's value), line to line (question 3).
- WARN `OPEN: upper spacer reading` (question 2).
- The USB-C opening and plug fit are unchanged, except that the cable relief no longer breaks out through the case bottom (the floor is 5 mm lower).

## USB-C plug fit (mouth 0.97 behind the wall face)

Numbers from the real model (`USB-C opening clears the connector`, `USB-C plug pocket`, `USB-C plug mating depth`):

| Item | mm |
|---|---|
| Mouth behind the outer wall face (wall 2.0, PCB edge 2.30 inside the face; J1 moved 0.75 toward the edge on 2026-12-02, mouth now 1.33 beyond the PCB edge) | 0.97 |
| Receptacle shell (from its 3D model, 0.5 behind the mouth) | 8.94 x 3.16, corner R 1.28, centre Z -2.935 |
| Opening in the wall | the shell outline + 0.15 each side: 9.24 x 3.46, R 1.43 |
| Cable relief in the wall face | the shell outline + 1.9 each side: 12.74 x 6.96, R 3.18, 0.87 deep (port 0.10 behind its floor), Z -6.42 to +0.55: closed all round (case bottom -10.80); rim fillet 0.35 |
| Skin left behind / above the relief | 1.13 / 0.60 (minimum 0.6; the band above is under the plate) |
| Case wall: floor underside Z -10.80, wall top +1.15, plate underside +1.30 (plate flush, uncut) | 11.95 high |
| Plug axis above the floor underside | 7.87 |
| GCT drawing (usb4105.pdf, sheet 1, mating view): mated plug overmould face to receptacle front, **1.85 min**; overmould 6.5 max high | read from the drawing |

What this means:

- A fully mated plug keeps its overmould face at least 1.85 mm in front of the mouth. With the mouth 0.97 behind the face that face stands 0.88 mm outside the wall, so no overmould has to enter the wall: every spec plug mates.
- The opening and the cable relief are the port's own outline grown evenly (0.15 and 1.9), concentric, so both follow its rounded ends. The relief makes the port look flush (0.10 behind its floor) and admits every plug body up to the 12.35 x 6.5 spec maximum (0.2 / 0.23 clearance); the 11.95 mm wall keeps it closed all round. FDM prints holes small: if the shell rubs, file the opening or raise `USB_CLEARANCE`. J1's stand-in for the checks is the body box behind the wall plus the real shell outline through it.
- Footprint vs drawing: the KiCad footprint puts the board edge 2.025 in front of the shield stakes, GCT's drawing 2.60. If the real part sits 0.575 deeper, the mouth is 1.55 behind the face and plugs still mate (0.30 to spare). `pcb/tools/generate.py` `USB_EDGE_FROM_A_ROW` (6.03 mm: the footprint's 6.78 minus J1's 0.75 mm move) is the number to check against a real part.
- `USB_POCKET_OPEN_BOTTOM = True` (off, uses the older top-anchored pocket): the pocket runs out through the floor underside for overmoulds up to 12.2 x 6.4; not needed now that plugs mate outside the wall.
- Not verified: the USB-C spec overmould (12.35 x 6.5) and shell sizes come from memory, not the spec PDF (only the 6.5 and 1.85 are on the GCT drawing); real cables were not measured.

## Open questions

0. **USB-C plug fit**: test the first print with the cables the owner uses; the model has 0.88 mm of margin (0.30 if the part sits as deep as GCT's drawing says).
1. **USB-C receptacle** (resolved in the design, open in the part): J1 is the USB4105-GF-A-060; the shield stake length (0.6 mm, from a distributor listing) and the body height (3.31, datasheet maximum) are unverified. The opening follows the receptacle automatically (`USB_CUTOUT_W/H = None`). The mouth sits 0.97 mm inside the case face; see "USB-C plug fit" (the GCT drawing puts the board edge 2.60 from the stakes, the KiCad footprint 2.025: if the part follows the drawing the mouth is 1.55 behind the face, still mating).
2. **Upper spacer, two readings of the drawing.** (a) The shoulder rests on the plate top and the 1.20 board in Gateron's section is the PCB, the case bottom rests on it, and plate top to PCB top = 2.50, so the spacer is 1.30 (modelled, `STANDOFF_HEIGHT`). (b) The same sheet gives 1.20 as latch-to-shoulder, i.e. the plate: if the case bottom does not actually touch the PCB, the plate height is set by the latches (plate of unspecified thickness) and 2.50 does not fix the spacer; this reading gives no number to build to. (a) is the safer: a spacer longer than the switch only lets the switch hang on its latches, a shorter one would press the case into the PCB. Measure a sample: shoulder to case bottom, and whether the case bottom touches the PCB. Trim with 0.3 M2 washers.
3. **Peg holes 1.70 for 1.70 +-0.05 pegs**: zero clearance, up to 0.025 interference per side. Test-fit, or ask for 1.75 to 1.80 NPTH on the PCB.
4. **Switch body in the plate window**: body 14.00 +-0.05 (13.95 modelled) in a 14.00 +0.05/-0.02 window can be a 0.035 press fit per side. The window corners are R 0.5 and the body corner radius is unknown (0.6 modelled).
5. **"Flush" interpretation**: modelled as the plate lying on the wall tops, with its edge in one plane with the outer wall face (plate outline = PCB + 2.3 = case outer outline). The rim sits under the plate, and a 0.15 tape line shows at Z +1.15 (tape inset 0.3). If "sits in the case walls" means the plate drops inside the walls with its top level with the rim, the plate outline would have to be about PCB + 0.3, which contradicts `plate-outline.json`.
6. **Bottom-out margin**: cap seat 3.6 (+-0.2, scaled) minus travel 3.5 leaves only 0.10. It could be negative. Measure the stem height on a sample. SolidCraft sweep of `Travel R1C1` (`cad/lykboard.sc`, `joint.sweep`, 2026-11-29): the full 3.5 mm runs with no contact (cap and stem against the switch and the plate); the closest approach at the bottom is the cap skirt to the switch housing, 0.14 mm (mesh method, tolerance 0.29 mm, so read it as 0.1 to 0.2), stem to housing 0.20 mm, cap to plate 3.45 mm. Travel itself is the spec figure, 3.5 +-0.2 mm (`docs/research-hardware-gates.md`); the model's rest height is scaled off the drawing, so a sample is still needed.
7. **Plate edge fixing**: tape only. The farthest edge point is 40.2 mm from a screw.
8. Unverified numbers: bottom part heights (datasheet maxima, USB-C 3.31; rev B: ESP32-S3 0.90, W25Q01JV 0.80, 0402 0.60 read from datasheets / listings, not measured), standoff hex AF 3.5 and its fit against the pads (courtyard minus 0.25 is a guess at body + pads; H20 is the tight one: 0.43 mm to PP1), cap geometry, feet, tape product and bond, the real switch on plate and PCB (sample needed), printing the lap joint.

## Back-wall pocket position table (2026-12-17, `cad/src/rx_search.py`)

Footprint 16.2 wide (slot 13.8 + 2 x 1.2 wall) x 38.85 deep, band Z -9.60 .. -4.45; wanted 0.5 mm to standoffs / parts / ribs and 1.2 mm of wall between the mouth and the USB-C relief / button dish.

| Centre x (mm) | Width | Left limit | Right limit |
|---|---|---|---|
| -2.3 .. 9.2 | blocked | outline corner | |
| **22.2 .. 68.3** (chosen 45.0) | 46.1 | standoff H5 | standoff H1 |
| 68.4 .. 89.6 | blocked | standoff H1 | |
| 89.7 .. 103.2 | 13.5 | standoff H1 | USB-C relief |
| 103.3 .. 127.5 | blocked | USB-C relief, standoff H22 | |
| 127.6 .. 147.0 | blocked | standoff H2, button boss / dish | |
| 147.1 .. 167.1 | blocked | standoff H3 | |
| 167.2 .. 174.8 | 7.6 | standoff H3 | standoff H6 |
| 174.9 .. 196.1 | blocked | standoff H6 | |
| 196.2 .. 222.8 | 26.6 | standoff H6 | standoff H4 |
| 222.9 .. 257.0 | blocked | standoff H4, outline corner | |

## Power button range of motion (XKB5858-Z-F, drawing X-XKB5858-Z-F rev A1, LCSC C780036; the PDF is the only source, nothing measured)

| From the drawing | Value |
|---|---|
| Lock stroke / full stroke | 1.5 +-0.2 / 2.0 +-0.2 mm (matches `PWR_SW_LATCH` / `PWR_SW_FULL`) |
| Operating force | 250 +-50 gf |
| Body | 5.80 +-0.10 wide x 5.10 +-0.10 deep x 5.80 high; terminals 9.40 across the feet |
| Plunger projection | 5.10 from the body front face (X.xx +-0.20); bushing 3.60 x 3.00; plunger 2.00 high |
| Scaled off the drawing (not dimensioned) | plunger 2.0 wide (the old model had 2.4), bushing 2.45 + plunger 2.65 long (old 2.2 + 2.9) |

Per state (`make cad`, `power button state: *`): released face 0.55 behind the wall / latched 2.05 / full 2.55, always 0.3 or more above the dish bottom (2.85), flange rear 2.30 / 0.80 / 0.30 from the switch body; worst stack of the drawing's tolerances (stroke +0.2, plunger 0.2 short): the cap face reaches 2.95 (0.10 below the dish bottom) and the flange touches the switch body: WARN, the cap becomes the end stop 0.1 mm before the plunger's. **Still needs a real sample** (5 XKB5858 arrive 2026-12-17): the plunger length and the bushing / plunger split decide the cap's rear cavity, the real latch point and feel.

Anti-toggle: a flat plate or any surface with curvature radius over 30 mm cannot touch the cap; a radius over 8 mm cannot push it to the latch point; a 6 mm ball or a 3 mm rod that enters the dish reaches the cap (by design: the dish is the finger opening). Recess 0.55 is the most this switch and wall allow.

## Colours (owner: everything we design is black)

Black: case and halves, button cap, dongle shell, spacers, standoffs, screws, feet, tape, cell-bay ribs / lips / clips (part of the case), plate (black FR4). Natural: green PCB, Gateron switches (clear top, teal base, white stem), cell (blue-grey), connectors, chips. The white glue guide line on the plate underside stays white (a marking).

## Dongle latch variants (`RX_LATCH`)

| | `arm` (default) | `pushpush` (`RX_LATCH=pushpush make cad`) |
|---|---|---|
| Position on the back wall | centre x 45.0 | centre x 209.8 |
| Slot depth | 37.65 | 49.70 (+12.05) |
| Latch | printed cantilever arm + dimple | heart-cam carrier, spring, follower wire |
| Extra parts | none | `pp carrier` (black, printed), `pp spring`, `pp pin` (steel) |
| Output | the committed STEP / STL / renders | same files plus `step/pushpush-carrier`, `step/pushpush-slot-piece` (+ STL), `renders/pp-*.png` |

Push-push geometry (frame of `cad/src/pp.py`; local x along the slot, 0 = wall face): shell nose face latched at -30.7; the carrier (13.4 x 4.9 x 11, prongs push the shell's nose face, an 8.65 x 2.9 x 8.8 window lets the plug through) sits behind it; the spring (generic 3.56 OD x 0.36 wire x 16 free, about 12 active coils, solid 5.04, 0.42 N/mm) runs from the carrier's rear boss to a seat on the end wall at -49.7; the follower wire (0.5 mm steel, 20 mm lever, tip bent 0.4 into the groove) lies in a tapered channel in the thickened +y wall and pivots at its far end. Strokes: 5.0 out (tail proud = grip), 1.5 push to release. The heart cam on the carrier's +y face: groove 0.68 wide, push legs 0.4 deep, end pockets A and B 0.8 deep (the wall where a push leg drops into its pocket is what makes it one-way), release legs ramp from 0.8 up to 0.4.

| State | Carrier | Spring length / force / shear | Follower |
|---|---|---|---|
| ejected | +5.0 (tail 5.0 proud) | 13.0 / 1.27 N / 9 % of 2000 MPa | E (height 0) |
| pushed in (1st and 2nd push) | -1.5 | 6.5 / 4.0 N / 40 % (1.46 above solid) | A +1.6 / B -1.6 |
| latched | 0 (tail flush) | 8.0 / 3.4 N / 34 % | L (0) |

Not tested: whether the printed groove, the 0.1 mm play per side and the ledge really make the pin go round the heart one way (kinematics are reasoned and checked as geometry only), cam and rib friction, the spring catalog part (family Lee Spring LC 014: part number not verified), spring set after days latched (stress 34 % of the wire's tensile: margin 1.3x to the 45 % rule of thumb), print tolerance on the 0.68 groove and the 0.5 mm islands (MJF), the +y wall channel (0.95 left, under the 1.2 rule: local relief). Print the carrier on its side, cam face up; the test print is `fab/pushpush/` (carrier + a 39 mm slot piece with the end seat, ridge and channel).
