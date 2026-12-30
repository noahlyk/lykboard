# Assembly: stack-up, parameters, open questions

Everything below is produced by `make cad` (`src/build.py` then `src/check.py`) from `pcb/kicad` and the parameter block at the top of `src/model.py`. When the final PCB lands, rerun `make cad`. Nothing else should need editing unless a check fails or WARNs. Report: `cad/out/check-report.txt`. Coordinates: mm, Z 0 = PCB top face, Y towards the back (USB-C side).

## Case variants

| | **default (`make cad`)**: 6 mm | `CASE_VARIANT=dongle8 make cad`: the older 8 mm |
|---|---|---|
| Lower standoff / case height / cap top to feet | 6.0 / **12.70** / **25.35** (plate gap 3.60 as built; 10.35 / 23.05 with the drawing's 1.30) | 8.0 / 12.35 / 25.05 before 2026-12-29; +2.35 / +2.30 with the 3.60 gap (**not rebuilt**) |
| Output | `cad/step`, `cad/stl`, `cad/renders`, `cad/params.json` | `cad/out/dongle8/` (git-ignored) |
| Dongle | between two key columns, hook latch with button (`src/latch.py`), shell 13.3 x 4.6 (`cad/receiver/slim/`) | roofed slot, push-push carrier or click arm, shell 13.8 x 5.0 (`cad/receiver/`) |
| Cell | 304050, 3.0 x 40 x 50 (303450 also), taped in a 0.5 floor recess | YDL 403450 4.0 x 34 x 52 under two lips |
| Screws | countersunk both ends: top **M2x8**, bottom M2x4 | button M2x8 top, countersunk M2x4 bottom |
| Standoffs | 22 x hex M2 F-F, 3.0 to 3.2 AF, in floor sockets, floor hole 2.2 | 21 hex 4.0 AF + 1 round 3.0 (H22), floor hole 2.4 |
| Floor pockets | SW700 0.7, J700 0.5, cell 0.5, dongle slot 0.8 | none (dongle slot recess 0.8) |

## Stack-up, default case (Z levels, mm; 0 = PCB top)

**2026-12-29: the plate sits 3.60 above the PCB, not 1.30.** Measured on the owner's build: plate top to PCB bottom 6.0 (an M2x6 from the plate top ended at the PCB bottom, an M2x8 holds) = plate 1.2 + 3.6 + PCB 1.2. One constant drives it: `PLATE_GAP` in `src/model.py` (spacer, wall height, screws and every level follow; 1.30 takes it all back).

**The Gateron drawing does not support 3.6.** Front view of KS-33CF10B030NW-D272: shoulder (plate top) to the bottom of the lower case 2.50 +-0.05, latch 1.20, pegs 3.00 below the case bottom, post end 6.20 below the shoulder; the section shows the case bottom lying on a 1.20 board. That gives 2.50 - 1.20 = 1.30. No dimension on it is 3.6 or 4.8; the 3.70 in `README.md` is the post below the case bottom (and, by chance, the drawing's plate top to PCB bottom, 2.50 + 1.20). So in the build the lower case stands **2.30 above the PCB** (`SW_SEAT_LIFT`). Likely cause, not verified: the 3.00 pegs (1.70 +-0.05, tapered over the last 0.8 or so) stand on their tapers in the line-to-line 1.70 holes, 0.70 of peg in the hole. **Look under the board:** seated as drawn, the pegs stand 1.8 and the posts 2.5 below the PCB; lifted, no peg shows and the posts stand about 0.2. If that is what it is, the Hall sensors sit 2.3 further from the magnets than Gateron's section shows, and opening the peg holes to 1.75 to 1.8 would bring the plate down to 1.30. The case does not depend on which: everything under the board is checked against the seated switch (post ends at -3.70).

| Z | Level |
|---|---|
| +15.55 | cap top |
| +4.80 | plate top (switch shoulder) |
| +3.60 / +3.50 | plate underside / wall top (0.10 air, no tape: the posts carry the plate) |
| +2.30 | bottom of the switch's lower case as built (0.00 as drawn) |
| 0.00 / -1.20 | PCB top / PCB bottom = standoff top |
| -3.00 | switch peg tips when seated and the tallest small parts (1.8 under the PCB): the dongle's ceiling |
| -3.40 | dongle shell top (on the floor of its slot) |
| -3.70 | switch post ends when seated as drawn (as built: about -1.40) |
| -4.00 | latch arm, slot walls, rails |
| -4.40 | swollen cell top (0.55 under the seated post ends, after 0.15 tape) |
| -7.00 / -6.80 | SW700 / J700 undersides |
| -7.20 | **floor top** (6.0 under the PCB) |
| -7.70 / -7.90 / -8.00 | J700 and cell recess / SW700 pocket / dongle slot floor |
| -9.20 | floor underside (2.0 floor); bottom screw heads flush |
| -9.80 | feet (0.6) |

Case 259.37 x 137.36 x **12.70** (was 10.35): only the walls grew, by 2.35 (2.30 of gap + 0.05, the wall top now stands 0.10 under the plate where the 0.15 tape was). Floor, standoffs, USB-C opening, button axis, cell bay, floor pockets, dongle slot and latch are where they were relative to the PCB.

## Post stack and opening the case

Per hole: bottom M2x4 / floor 2.0 / **standoff 6.0** (brass, M2 F-F) / PCB 1.2 / 3.6 gap / plate 1.2 / top **M2x8**.

- **No upper spacer is needed** and none is on a shopping list: the 76 switches hold the plate at 3.6. Optional: `stl/spacer-3.60-plate.stl` (30 printed rings, 3.60 high, OD 4.0, bore 2.3; height = `PLATE_GAP`). A ring takes the top screw's clamp load, so the screw cannot pull the plate down between the switches. Without rings: snug only.
- **Nothing is glued or taped** (`TAPE_T = 0`): the plate comes off with the 22 top screws, the board lifts out, the cap stays on the power switch. To open only the underside, leave the top screws alone.
- **Threads:** every screw runs in the brass standoff, metal in metal, good for any number of cycles. No screw threads into plastic, so heat-set inserts would add nothing; the printed parts only have clearance holes (floor 2.2) and countersinks. What wears: the printed floor countersinks if overtightened, and the hand-cut countersinks in the FR4 plate.
- The halves' lap joint is glued once; it is not part of opening the case.

## Screws (owner's: black countersunk, length sold WITHOUT the head)

The thread of an M2x6 from the plate top ended at the PCB bottom, so the reach under the plate top equals the nominal length: either the length includes the head and the head is flush, or the head (0.9) is extra and stands proud on a plate that is not countersunk. Both are checked by `make cad`:

| top M2x8 / bottom M2x4 in the 6.0 standoff | top thread | bottom thread | gap between the tips |
|---|---|---|---|
| length includes the head, both flush | 2.04 | 2.04 | 1.92 |
| head 0.9 extra, top head proud on the plain plate | 2.00 | 2.94 | 1.06 |
| head 0.9 extra, **plate countersunk flush** (WARN) | 2.94 | 2.94 | **0.12** |
| head 1.2 extra, plate countersunk flush (WARN) | 3.24 | 3.24 | **-0.48: the tips meet** |

At least 1.2 engaged everywhere (3 threads); 2.0 is 5 threads. **Top M2x5 and M2x6 do not reach the standoff.** Caliper one M2x8 overall: if it is about 8.9 (head extra) **and** you countersink the plate, use **M2x3 below** (1.94 of thread, tips 1.12 apart) or leave the plate plain. Otherwise the bottom M2x4 stays.

**Countersinking the plate (optional):** 90 degrees, 3.8 to 3.9 across at the top face, 0.85 deep, 0.35 of FR4 left under the cone, 0.46 to the nearest switch window at the tightest hole. Go by the diameter: try a screw, stop when the head is flush. Deeper than that cuts through.

## Standoffs: 3.0 to 3.2 across flats, in floor sockets

A hex collar on the floor round each of the 22 holes (`STANDOFF_SOCKET_*`: 3.35 AF, 0.8 high, round outside 5.2, no level changes) takes a 3.0 to 3.2 AF standoff, turns it so its flats clear the pads and stops it spinning when the second screw is tightened. The floor pockets cut the collar where they run; at H2 it is open towards SW700 (the switch and its way in). **A 4.0 AF standoff does not go in**: trim the collar off with a knife, or set `STANDOFF_SOCKET_H = 0` and rerun.

`make cad` checks 3.0 and 3.2 at all 22 posts: seated without overlap, blocked when turned 30 degrees, nearest pad 0.40 / 0.30 (U303 pin 3, USB D+, at H22).

| standoff | floor contact round the 2.2 hole |
|---|---|
| hex 3.0 AF | 4.0 mm2 |
| hex 3.2 AF | 5.1 mm2 |

The collar adds no contact area (the standoff's end face is the limit). 3.0 is sound if the screws are only snug: about 0.05 Nm (roughly 125 N clamp, 30 MPa on the PETG; estimate). A 2.2 printed hole comes out tight: run a 2.0 drill or the screw through once.

The switch's backing: standoff H2 is 0.72 behind SW700, so the four soldered pads take the button force alone (WARN `power switch backed`). A backstop rib would block the board's way in (it slides 2 mm onto the button).

## Remaining check warnings, default case (0 FAIL, 5 WARN)

| WARN | why it stays |
|---|---|
| power switch backed | see above; press the button gently the first time and watch SW700's pads |
| cell lead vs antenna, 8.2 of 10 mm | J700's position is fixed by the board; check radio range with the case closed |
| switch peg fit (line to line) | the holes are the drawing's, the board is locked |
| switch seat (replaces "upper spacer reading") | the build measures 3.60, the drawing gives 1.30: look under the board (stack-up section above) |
| screw tips if the plate is countersunk | head-extra screws sunk flush meet the bottom M2x4 inside the standoff: M2x3 below, or a plain plate |

## Dongle between two columns, hook latch (`src/latch.py`)

Post columns are 14.29 apart edge to edge; the column gap at CAD x 59.9 (between the keys at 50.2 and 69.5) has no standoff, post or tall part (also free: 21.3, 175.6, 194.9). The shell (13.3 x 4.6, `cad/receiver/shell.py`, board unchanged) lies on a floor recessed 0.8 (1.2 left), **no roof**. Nearest: posts 0.39 with the slot play taken up, underside parts 0.75; it can lift 0.4 before a peg stops it.

- **Latch:** a side arm printed as part of the case floor (1.4 thick, freed by 0.7 slits through the floor, passes under the post ends) with a raked hook into a 0.6 deep ledge near the dongle's tail (both sides: goes in either way up).
- **Release:** a 3 x 3 button (just beside the mouth, face 0.1 behind the wall, travel 0.8, about 1.9 N, calculated). Press with a fingernail: a 45 degree nose pushes the arm's flag, the hook leaves the ledge.
- **Eject:** a printed pusher with two prongs beside the plug, one small compression spring behind it (ballpoint-pen class: OD up to 4.5, about 18 free; **assumed**, 0.2 N/mm: 1.6 N latched, 0.6 N ejected). 5 mm out, then pull.
- **Arm:** strain 0.49 %, 0.7 N at the hook (PETG, calculated).

**Print first:** `stl/latch-test-piece.stl` (that corner of the case, open top), `latch-pusher`, `latch-button`, `latch-test-dongle` (solid, no plug), one spring. Try: click in, stays when pulled, button releases, button and arm spring back, 20 cycles.

**Assembly:** spring and pusher drop into the slot from above, button into the wall window (collar behind the wall), all before the board. Nothing holds them from above but the PCB's underside parts, 1 mm and more away; with the case open they can fall out.

**Untested:** all of it in plastic. Print tolerance on the 0.15 slot play, the 0.7 slits fusing, arm fatigue and creep, button feel, the spring you actually have, rattle (0.4 lift), dust through the open slits and mouth.

## Cell (304050, 3.0 x 40 x 50, JST PH; no part picked)

Bay right of J700 with side ribs, a 0.5 floor recess (floor 1.5 left, rounded corners) and **0.15 double-sided tape; nothing over the cell**. Swollen 10 % (3.30) it stays 0.55 under the switch post ends (0.40 with a standoff 0.15 short). **Thickest cell: 3.0 nominal** (3.04 by the 0.5 rule); the 4.0 mm 403450 does not fit. A 303450 also goes in (tape it, against either rib). `BATT_L/W/T` in `model.py`: rerun `make cad` when the real part is picked. Lead to J700: 45.5 of an assumed 50 mm (4.5 slack), bend radius 7.8; it comes 8.2 mm from the radio antenna against a wanted 10 (WARN, was 8.8).

## Foam between floor and switches

3.5 mm from the floor top to the switch post ends (4.2 to the pegs and small parts). Use a sheet of about 3 mm, **non-conductive** (no black or pink ESD foam). Keep out: cell bay and lead, the dongle slot with arm, button and pusher (moving), SW700 and J700 pockets, around the standoffs. It may cover the radio module (antenna) if non-conductive.

## Power button (redesigned 2026-12-29)

**What was wrong.** The old cap was a round 5.4 pin that touched the plunger with a 0.2 mm deep dimple and was held by a 0.55 flange with flats only 0.1 deep, in a pocket 0.34 deep. Nothing located it: it turned, tipped and came off the plunger. It was also drawn against a "fixed bushing" that is not fixed.

**The part** (drawing X-XKB5858-Z-F rev A1, LCSC C780036; the datasheet has one page): body 5.80 x 5.80 x 5.10; the actuator ("keystake") is one moving piece: a 3.60 x 3.00 stem that slides into the body, ending in a 2.0 x 2.0 tip, 5.10 from the body front to the tip end (stem about 2.45, tip about 2.65: scaled, not dimensioned), two grooves on the tip. Lock stroke 1.5 +-0.2, full stroke 2.0 +-0.2, 250 +-50 gf. The front view draws no tip and the detail view draws the tip's end about 2.4 wide over a 2.0 neck: the drawing is not consistent there, see the caliper list.

**The cap** (`wireless.button_cap`, 7.2 x 5.4 x 3.29 mm):

- **Carried by the switch.** A square socket 2.20 x 2.20 (2.0 + 0.10 per side), **2.45 deep** with a 0.3 lead-in, goes over 92 % of the tip. The tip end bottoms on the 0.84 face; if the real tip is shorter, the cap's rear sits on the stem's shoulder 0.2 later. Square on square: it cannot turn (free play +-6 degrees at the nominal fit, less when snug).
- **Floats in the case.** Round button 5.4 in a 5.9 bore through the plain 2.0 wall (0.25 radial play for board-to-case position error; the 8.0 x 1.0 finger counterbore is unchanged).
- **Key block behind the wall**, 7.2 wide, 1.5 thick, between two cheeks 7.8 apart that rise from the floor (0.3 per side). It cannot pass the bore: the cap cannot come out or stand proud (face 0.31 behind the wall face, 0.21 at the stop). With a loose socket the cheeks stop it turning (at 12 degrees it would cut them).
- **Travel:** cap and keystake move together, so nothing binds by construction. Face 0.31 released / 1.81 latched / 2.31 full; cap rear to the switch body 2.65 / 1.15 / 0.65, and 0.45 at stroke +0.2 with a plunger 0.2 short. Past 1.69 of travel the face is behind the wall's inner face (0.71 at the deepest); it comes back into the bore on its 0.5 edge fillet.
- **Print:** key block down (socket mouth on the bed), face up, no supports; the socket roof is a 2.2 to 2.6 bridge. PETG, 0.12 layers, 100 % infill. Three variants: `button-cap` (0.10 per side), `-plus0.1` (0.20), `-plus0.2` (0.30, also takes a 2.4 wide tip end). Use the tightest one that pushes on by hand.
- **Fitting:** push the cap onto the switch, then put the board in tilted about 9 degrees, back edge first and 1.8 forward: the cap comes down between the cheeks, then the board slides back and the cap enters the bore together with the USB-C. No glue; the cap stays on the switch when the board comes out.

**Caliper checks that settle the fit** (switch in hand, unpowered):

1. Tip across, at its very end and in a groove, both ways (drawing: 2.00 x 2.00; detail view suggests about 2.4 at the end). Decides the socket variant.
2. Tip length, end to the stem's shoulder (model 2.65) and stem length, shoulder to the body front, released (model 2.45; the sum is 5.10 +-0.2). Decides how far the face sits behind the wall.
3. With the board in the case: plunger tip to the wall's outer face through the bore (model 1.15). With 1 and 2 it fixes the recess; if it is under 0.95 the cap rests on its stop and preloads the switch.

**Not verified:** nothing is printed; the socket fit on a real tip, the feel, and that the tilted board goes in with the cap on are calculated only.

## USB-C and case walls (default case)

The USB-C opening, relief and funnel are where they were relative to the PCB; the wall above them is 2.35 taller (2.95 of wall over the relief). The 8 mm counterbore and the USB funnel end about 1.0 above the floor underside, so the bottom edge radius is 0.55: 0.55 of flat face under the counterbore, 0.43 under the funnel. The split plane and the halves' sizes: `params.json` `split`, `fab/print-6mm/README.md`.

## Assembly order, default case

(1) latch spring, pusher, button; (2) 6 mm standoffs into their floor sockets, bottom M2x4 screws from below (snug); (3) cell on tape, lead into the clips; (4) power button cap onto SW700; (5) board in, tilted, back edge first (USB-C and cap into the wall), plug J700 (meter red / black first); (6) plate with its switches, optional 3.6 rings on the posts, top M2x8 screws (snug); (7) dongle into its slot until it clicks. Opening: (6) backwards; nothing is bonded.

## The 8 mm variant (history)

The sections below up to "Current result", and "Dongle latch variants", were written for the 8 mm case and still describe `CASE_VARIANT=dongle8` (wired-only thinning history, standoff height study of 2026-12-17, USB and button numbers).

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
| **Bottom screws: M2x4 flat head in a 90 deg countersink in the floor** (`BOTTOM_SCREW_MODE="countersunk"`) APPLIED | 0 alone; it is what lets the feet shrink (button heads need feet >= 1.4) | flat head dk 3.8 / k 1.2 (ISO 7046 / DIN 965 class; check the supplier's drawing), cone dia 3.9, 0.75 deep, 0.85 floor left. Printed with the floor on the bed the cone needs no support. Alternative `"counterbore"`: ISO 7380 head sunk flat, leaves 0.50 floor (and a 3.0 standoff then needs a button top screw, countersunk top + counterbore fails the tip gap by 0.04) | no |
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

## The dongle in the assembly (2026-12-18)

`make cad` exports the dongle board (`pcb/receiver/receiver.kicad_pcb`, kicad-cli with the library's models and `pcb/receiver/3d`) and seats it with the two printed shell halves (`cad/receiver/receiver-shell-*.step`) in the back-wall pocket the way `shell.py` does (`wireless.dongle_pieces` / `dongle_in_pocket`): 20 named parts in the assembly STEP, in their own colours (shell black, board green, plug steel, parts natural). The checks keep the envelope (`receiver`) as the stand-in for the fit tests; `dongle eject path (real parts)` pulls the real shell halves, PCB and plug out of the pocket 0 to 45 mm in 1 mm steps (booleans solid by solid: a compound of touching solids gives false overlaps) and requires zero overlap with the walls, floor and roof. The 76 SK6812MINI-E LEDs are the real KiCad models now (the old size gate rejected them, so all 76 were courtyard boxes; `REAL_MAX_Z`). `params.json` records the dongle board's SHA-256 too.

## Standoff contact audit (2026-12-17, owner: "the stand offs are colliding into the pcb")

Looked for in every place the model exists (`cad/src/standoff_audit.py`, `make cad` check `standoff vs PCB contact`; SolidCraft `inspect.interference`; KiCad's 3D view):

| Where | What was tested | Result |
|---|---|---|
| CAD assembly STEP | every lower standoff, spacer, washer and screw (110 solids) against the PCB, plate, every underside part (KiCad 3D models, box stand-ins where there is none), rev C parts, switches, caps, case: any overlap, any gap under 0.05 mm | **no overlap, no near-contact.** The only contacts are the 88 designed face contacts (standoff top on the PCB bottom, spacer on the PCB top, washer under the plate, standoff on the floor): gap 0.0000, volume 0.0000 (exact coplanar faces, not an overlap). Screws are 0.10 mm clear of the PCB / plate holes |
| Old `no part overlaps` check | VOL_EPS 1e-3 mm3, ALLOWED = screw thread in the standoff bore | had hidden nothing: 0 real overlaps at 3.5 AF. With the **real 4.0 AF** it FAILED at once: **H22 hex vs U303 (SOT-23-6, USB D+ protector) 0.121 mm3** |
| Copper pads (`cad/src/pad_clearance.py`, reads the KiCad file) | hex outline vs every B.Cu pad within 7 mm of each hole, both flat orientations | **3.5 AF: nearest pad 0.20 mm (U303 pin 3 at H22). 4.0 AF hex: 0.00 mm, overlapping: the pad edge is 1.951 mm from the hole centre, the hex inradius is 2.00.** Every other hole is 0.84 mm or more away |
| SolidCraft `cad/lykboard.sc` | `inspect.interference` standoff / spacer / screw bodies against 220 other bodies (it checks one body per component, 7 candidate pairs, all intersect-free) | 0 interferences. The model there is the old 3.5 AF one |
| KiCad 3D viewer | `kicad-cli pcb render` of steno.kicad_pcb and the showcase board (bottom, front) | the standoff footprint models do not render below the board in the CLI (nothing hangs under the PCB), so nothing to see there; **not verified in the interactive viewer** |

Cause: not a model bug but a wrong size. The CAD (and the PCB's own courtyard, a 3.2 circle) assumed a 3.5 across-flats standoff; **no stocked M2 female-female hex has 3.5 AF**: Wurth WA-SBRII 9700x0244, Essentra 301108040050 and Accu Components HHTPS-M2 are all **4.0 AF** (corner radius 2.31 against 2.02). On the locked board that puts the standoff at H22 on the pad of U303 pin 3 and 0.14 mm from the power switch at H2 (switch body, intended backing). The standoffs also cannot collide with the dielectric: its top face is exactly the PCB bottom face (the board model is the dielectric re-extruded to 1.2, with no copper or mask layer on it).

Fix: the standard 4.0 AF hex everywhere except **H22, which takes a round M2 F-F standoff OD 3.0** (Mac 8 family, RS 500-6542 is the 3 mm long one; 8 mm length NOT verified in stock): nearest pad 0.45 mm. Alternatives if that part is not available: a nylon 4.0 hex at H22 (insulating, still sits on the pad's solder fillet), or a 0.1 mm polyimide disc under a hex. `make cad` now fails if any standoff, spacer, washer or screw overlaps or comes within 0.05 mm of a PCB, plate, part, switch or case solid (except the face contacts above, which must be exact), and if any standoff outline is under 0.2 mm from a copper pad.

## Standoff height and standard sizes (2026-12-17, owner: "why is it so tall?")

Cap top to feet 25.05 mm: caps 3.8 + seat 3.6 + housing 3.35 + plate 1.2 + stack 1.3 + PCB 1.2 are fixed by the keycap, switch and PCB (14.45 above the PCB bottom); the remaining **10.6 mm is under the PCB: standoff 8.0, floor 1.6, feet 1.0**. What sets the 8.0 (distances below the PCB bottom; the switch posts end 2.50 down, Z -3.70):

| Constraint | Needs standoff H of at least | Margin at 8.0 |
|---|---|---|
| Power switch SW700 5.80 + 0.5 air | 6.30 | 2.20 |
| Cell connector J700 5.60 + 0.5 | 6.10 | 2.40 |
| Cell 4.0 x 1.10 swell + 0.3 lip gap + 0.7 lip, under the post ends (2.50) + 0.1 | **8.00** | 0.10 (swollen top 1.10 under the posts) |
| Dongle slot 5.15 high + 0.75 under the post ends (floor recess 0.4 included) | **7.65 + 0.4 recess = 8.05** (slot top 0.75 under the posts) | 0.75 |
| Screws: top M2x6 2.30 thread, bottom M2x4 2.04, tips 0.2 apart | 3.94 | 4.26 |
| Floor under the slot / cell lips | recess at most 0.7 (floor 2.0, 1.3 left) | |

Stocked lengths of the 4.0 AF M2 F-F hex family (Wurth WA-SBRII 970050244 / 970080244 / 970100244 / 970120244, nickel brass, about 0.55 USD each at 25 on DigiKey; Essentra 301108040050 8 mm; Accu Components HHTPS-M2 from 4 mm; RS PRO stainless 15 mm): **5, 8, 10, 12 seen**; 3, 4, 6, 7 not seen as F-F 4.0 AF (7 mm exists only as the male-female 971070244).

| Length | Stocked | SW700 / J700 | Cell | Dongle | Saves vs 8.0 | Verdict |
|---|---|---|---|---|---|---|
| 5 | yes | fails (-0.8) | fails | fails | 3.0 | no |
| 6 | not seen | fails (0.2 / 0.4 air) | fails (-1.9) | fails (-1.25) | 2.0 | no |
| 7 | not seen | passes (1.2) | fails (-0.9; 0.0 with 0.7 floor recess + 0.5 lips) | fails (-0.25; +0.05 with a 0.7 recess = no margin) | 1.0 | no: two features at zero margin, unstocked |
| **8** | **yes** | passes | passes (0.10 to the lips) | passes (0.75) | 0 | **chosen** |
| 10 / 12 | yes | pass | pass | pass | -2.0 / -4.0 | taller, no gain |

Ways to lower the build, each with what it saves (none applied, the first two are one decision):

| Alternative | Saves | Cost / blocker |
|---|---|---|
| 7 mm standoff with 0.7 recess under the cell bay and the dongle slot (floor 0.9 left there), 0.5 thick cell lips, dongle margin to the posts 0.05 | 1.0 mm | a 4.0 AF 7 mm F-F is not a seen stock part; dongle slot at zero margin under the switch posts; thin floor under a 52 x 34 bay |
| ... plus a thinner dongle (button 2.0 -> 1.5, shell 5.0 -> 4.5): dongle margin 0.55 | 1.0 mm (same) | dongle board is locked / read-only: not touched |
| Cell 3.0 mm (YDL 303450, 500 mAh) instead of 4.0 (650): cell needs 6.9 instead of 8.0 | 0 alone (the dongle still needs 8); with the thin dongle and 7 mm it removes the recess | -23 % capacity (500 / 650) |
| Floor 1.6 -> 1.2 | 0.4 mm | warps on a 260 mm print; the USB pocket and the 0.9 floor rule fail |
| No feet (case floor on the desk) | 1.0 mm | slides, scratches; taste |
| Dongle outside the keys (a stretch without switch posts above) | 0 | none exists: the 38.85 mm deep slot always runs under key rows |
| Switch post ends 2.50 below the PCB | not ours | the Gateron part |

**Decision: 8.0 stays.** It is the smallest stocked length that clears the dongle and the cell with real margin; the next stocked size down (5) cannot hold the 5.8 mm power switch, and 6 / 7 are not seen as stocked 4.0 AF parts and would need two features at zero margin. The overall height stays **25.05 mm**.

### Upper stack (1.30 +- 0.08) (HISTORY: the build measures 3.60 and uses no spacer, see "Post stack")

The plate top must be 2.50 above the PCB top (Gateron drawing), the plate is 1.2, so the stack is 1.30. No 1.30 part exists; the stack is two standard parts: **1.0 mm round M2 spacer (bore 2.2, OD 4.0) + ISO 7092 M2 washer 0.3 x 4.5 OD** (small series). ISO 7089 (OD 5.0) overlaps the switch housing at H22 (-0.07 mm); the 4.5 washer leaves 0.18 mm (loose parts, centred by the 2.0 screw in the 2.2 hole: +-0.1). Tolerance: spacer +-0.05 + washer +-0.03; trim by adding or removing a washer after measuring a switch. Alternatives: 0.5 + 0.5 + 0.3 (three parts), or four 0.3 washers + shim (1.2, out of tolerance).

### Temporary assembly (stopgap, until the F-F standoffs arrive)

Used for the first assembly, NOT the design. Per post: **M2x16 countersunk bolt from below** through a printed **8 mm tube** (4.0 OD, 2.4 bore; **3.0 OD at H22**, where the 4.0 hex would reach the U303 pad), through the PCB, the upper stack and the plate, then a **washer and an M2 nut on top** (a thin **1.2 mm nut is preferred**: a regular 1.6 mm nut is taller above the plate; clearance at H22 is tight). The tube replaces the lower F-F standoff, the bolt replaces both screws, and the nut stands on the plate top instead of the button head. Replace with the real parts (8.0 mm F-F standoffs, M2x6 button top, M2x4 countersunk bottom, see `docs/order/hardware.csv`) as soon as they arrive; this stopgap is not modelled in the CAD and its height is not checked by `make cad`.

### Screws and feet

Top **ISO 7380-1 M2x6** black (stocked 4, 5, 6, 8, 10, 12 ...): 2.30 mm in the 8 mm standoff (3 threads = 1.2 needed). Bottom **ISO 7046-1 / DIN 965 M2x4** countersunk (stocked 3, 4, 5, 6 ...): 2.04 mm of thread (floor 2.0). Feet: 6 self-adhesive 10 mm x 0.6 mm pads, generic (part number not verified, UNVERIFIED). The hardware lines are in `docs/order/hardware.csv`.

## PCB model currency (2026-12-17)

`build.py` records in `cad/params.json` (`pcb_source`) the SHA-256 of `steno.kicad_pcb`, `plate.kicad_pcb` and `plate-outline.json` as `extract.py` read them (also in `out/board.json`), the footprint counts (704 = 606 underside parts + 22 standoffs + 76 switches) and the SHA-256 of `step/pcb.step`, `plate.step` and `lykboard-assembly.step`. `check.py` (`PCB model is current`) hashes the files on disk and FAILs if the board changed after the build, if the footprint counts or the modelled part count (600 fitted underside parts, DNP and the 3 rev C stand-ins excluded) differ, or if a STEP file is not the one the build wrote. Run `make cad` to clear it.

## Parts and where their geometry comes from

| Part | Count | Geometry | Checks |
|---|---|---|---|
| PCB | 1 | KiCad STEP of `steno.kicad_pcb` re-extruded to 1.2; outline 2.50 from the keycaps = 2.00 beyond the 19.29 key cells | `pcb outline bbox`, `PCB outline vs keycaps`, `pcb round holes vs KiCad pads` |
| Plate | 1 | KiCad STEP of `plate.kicad_pcb`; outline = `plate-outline.json` (PCB + 2.3); 76 windows 14.00 square (R 0.5); 22 M2 holes | `plate outline bbox`, `plate switch windows`, `plate holes = PCB holes` |
| Case tray | 1 (+2 halves) | floor 2.0 + walls 2.0 on the `plate-outline.json` outline; 0.3 from the PCB; 22 floor holes; USB-C cutout | `wall thickness`, `case walls clear the PCB`, `plate flush with the case outer face`, `case split`, `printable *` |
| Switches | 76 | Gateron LP Magnetic Jade [SPEC] dimensions. All 76 in the same way round (thumbs with their 20 deg tilt): logo / Hall sensor side SOUTH (toward you), LED window NORTH (toward the USB-C). Read from each key's Hall sensor position (4.30 from the centre) | `switch orientation (sensor side)`, `switch PCB holes = drawing`, `switch peg / post fit` |
| Keycaps + stems | 76 + 76 | F5 flat 18.29, 1.0 gaps | `cap gap`, `caps at bottom-out` |
| Lower standoffs / upper spacers / washers | 22 / 22 / 22 | hex AF 4.0 x 8.0 (H22 round OD 3.0) / round OD 4.0 x 1.0 / ISO 7092 OD 4.5 x 0.3 | `standoff reach`, `standoff vs PCB contact`, `lower standoffs vs copper pads`, `lower standoffs vs bottom parts`, `upper spacers vs switch housings` |
| Screws | 22 + 22 | top ISO 7380 M2x6; bottom ISO 7046 M2x4 flat head in a floor countersink | `screw lengths / thread`, `bottom screw heads vs the floor underside`, `top screw heads vs the plate top` |
| Bottom parts | 407 modelled (J1 + 406; the board has 409 footprints on the bottom, J2 and J400 are not-fitted pad rows) | courtyard - 0.25 x datasheet height (`PART_HEIGHT`; a footprint with no height FAILs `bottom part heights known`) | `PCB and bottom parts clear the case`, `rev B brain parts clear the case`, `bottom part heights known`, `no part overlaps` |
| SW700, J700, U800, cell, receiver, button cap | 1 each | envelopes (`wireless.py`); positions from `PWR_SW_AT`, `PCB_PENDING` / the board, `BATT_AT`, `RX_SLOT_FROM_BACK` | the `wireless_checks.py` lines |
| USB-C J1 | 1 | fab outline x 3.31; THT leads above the PCB per footprint (`USB_TOP_TAILS`) | `USB-C on the back edge centre`, `USB-C opening clears the connector`, `USB-C cutout parameter`, `USB-C leads above the PCB` |
| Tape, feet | 1, 6 | 0.15 film on the wall tops; 6 adhesive pads, 0.6 mm high | `plate sits on the wall tops`, `feet clear of screw heads` |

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
| `STANDOFF_LOW_H`, `STANDOFF_AF`, `STANDOFF_ROUND` | 8.0, 4.0, `{H22: 3.0}` | stocked sizes; round at H22 because of the U303 pin 3 pad |
| `STANDOFF_HEIGHT` = `PLATE_GAP` = `SPACER_H` (`WASHER_T` 0) | 3.60, optional printed ring OD 4.0 | measured 2026-12-29; the sections below that say 1.30, washers or M2x5 / M2x6 are history |
| `PWR_*`, `BATT_*`, `RX_*`, `RADIO_*` | see model.py | "Wireless case" above; `BATT_L/W/T` 52 / 34 / 4.0, `BATT_SWELL` 0.10, `BATT_AT` (108.5, 78.3), `BATT_BEND_R` 7.8, `BATT_LEAD_L` 50; `RX_*` from `cad/receiver/shell.json` |
| `USB_FLOOR_POCKET`, `USB_POCKET_MARGIN` | True, 0.5 | floor pocket under the USB-C |
| `TOP_SCREW_MODE`, `BOTTOM_SCREW_MODE` | button, countersunk | see "Thinner and flusher" |
| `CSK_HEAD_D/K`, `CSK_SINK_D`, `CSK_RECESS` | 3.8, 1.2, 3.9, 0.04 | M2 flat head and 90 deg countersink |
| `FOOT_H`, `FOOT_RECESS` | 1.0, 0.0 | pads (was 2.0) |
| `USB_CUTOUT_W`, `USB_CUTOUT_H`, `USB_CLEARANCE`, `USB_CUTOUT_R`, `USB_SHELL_FALLBACK` | None, None, 0.15, None, 8.94 x 3.16 R 1.28 | `None` = the shell outline (read from the receptacle's 3D model) grown by `USB_CLEARANCE`: 9.24 x 3.46, R 1.43; check needs >= `USB_CLEARANCE_MIN` 0.1 to the shell outline and to the real model |
| `USB_POCKET_D`, `USB_POCKET_FLUSH_GAP`, `USB_POCKET_CENTRED`, `USB_POCKET_BORDER`, `USB_POCKET_RIM`, `USB_POCKET_SKIN`, `USB_POCKET_OPEN_BOTTOM` | "flush", 0.1, True, 1.9, 0.35, 0.6, False | cable relief = the shell outline grown evenly by `USB_POCKET_BORDER` 1.9, depth to 0.1 in front of the mouth: 12.74 x 6.96 x 0.87, R 3.18, closed all round, skin 0.6 above and 1.13 behind (`USB_POCKET_W/H/R` only for the non-centred pocket); see "USB-C plug fit" |
| `USB_PLUG_FACE_MIN`, `USB_PLUG_CLEAR`, `USB_PLUGS` | 1.85, 0.2, 10x5 / 12x6.5 / 12.35x6.5 | GCT drawing "1.85 Min" (mated overmould face to receptacle mouth); plug sizes the check tries |
| `USB_RECEPTACLE`, `USB_TOP_TAILS` | USB4105-GF-A-060 (on the PCB); the USB4085 it replaced had 0.40 / 0.90, the USB4105 has 0 | leads out of the PCB top |
| `TAPE_T`, `PLATE_WALL_GAP`, `TAPE_INSET` | 0 (no tape), 0.10, 0.3 | 0.15 brings the tape back |
| `PLATE_GAP`, `SW_SEAT_LIFT` | 3.60 (measured), 2.30 (derived) | the drawing gives 1.30 / 0 |

## Current result (`cad/out/check-report.txt`, 2026-12-29)

Default: **0 FAIL, 5 WARN**: `power switch backed`, `cell lead vs antenna`, `switch peg / post fit`, `switch seat`, `screw tips if the plate is countersunk` (was 0 FAIL, 4 WARN on 2026-12-28). Lowest practical standoff and the old dongle checks: see above (the old pocket checks are skipped in this case and replaced by `latch *`).

## Dongle latch variants (`RX_LATCH`)

| | `arm` (older; `RX_LATCH=arm make cad`) | `pushpush` (default) |
|---|---|---|
| Position on the back wall | centre x 45.0 | centre x 209.8 |
| Slot depth | 37.65 | 49.90 (+12.25) |
| Latch | printed cantilever arm + dimple | heart-cam carrier, spring, follower wire |
| Extra parts | none | `pp carrier` (black, printed), `pp spring`, `pp pin` (steel) |
| Output | the committed STEP / STL / renders | same files plus `step/pushpush-carrier`, `step/pushpush-slot-piece` (+ STL), `renders/pp-*.png` |

Push-push geometry (frame of `cad/src/pp.py`; local x along the slot, 0 = wall face): shell nose face latched at -30.7; the carrier (13.4 x 4.9 x 11, prongs push the shell's nose face, an 8.65 x 2.9 x 8.8 window lets the plug through) sits behind it; the spring (generic 3.56 OD x 0.36 wire x 16 free, about 12 active coils, solid 5.04, 0.42 N/mm) runs from the carrier's rear boss to a seat on the end wall at -49.7; the follower wire (0.5 mm steel, 20 mm lever, tip bent 0.4 into the groove) lies in a tapered channel in the thickened +y wall and pivots at its far end. Strokes: 5.0 out (tail proud = grip), 1.5 push to release. The heart cam on the carrier's +y face: groove 0.69 wide, push legs flat 0.8 deep, end pockets A and B 1.2 deep, release legs ramp from 1.2 UP to 0.4 and stay at 0.4 for the last 0.9 mm, caps E and L 0.8 deep. Routing is geometric: every junction is a 0.4 mm wall for the wrong exit (at E and L the cap drops 0.4 below the end of the release leg, so the pin cannot enter it backwards; at A and B the pocket drops 0.4 below the push leg), and the follower wire is preloaded into the groove (y), so it can only ride the floor. `make cad` simulates the pin against the carrier solid (`push-push cam routing`). The spring runs on a 2.6 dia guide pin (4 mm, carrier) and a seat boss (2 mm, end wall): unguided span 7.0 / 2.0 / 0.5 mm at ejected / latched / pushed, stable. The carrier is asymmetric (cam and wire on +y, snap arm on -y, pocket wider on the arm side), but the dongle is not: the only things that decide the route are in the case and the carrier. The mouth still passes only the 13.8 shell.

In SolidCraft (`cad/lykboard.sc`): slider `Push-push carrier` (-1.5 to +5.0 mm along +Y, 0 = latched), the dongle rides on the carrier through the slider `Pull dongle out` (0 to 45.2 mm), spring and follower pin are static; study `Push-push eject`.

| State | Carrier | Spring length / force / shear | Follower |
|---|---|---|---|
| ejected | +5.0 (tail 5.0 proud) | 13.0 / 1.27 N / 9 % of 2000 MPa | E (height 0) |
| pushed in (1st and 2nd push) | -1.5 | 6.5 / 4.0 N / 40 % (1.46 above solid) | A +1.6 / B -1.6 |
| latched | 0 (tail flush) | 8.0 / 3.4 N / 34 % | L (0) |

Not tested: whether the printed groove, the 0.1 mm play per side and the ledge really make the pin go round the heart one way (kinematics are reasoned and checked as geometry only), cam and rib friction, the spring catalog part (family Lee Spring LC 014: part number not verified), spring set after days latched (stress 34 % of the wire's tensile: margin 1.3x to the 45 % rule of thumb), print tolerance on the 0.68 groove and the 0.5 mm islands (MJF), the +y wall channel (0.95 left, under the 1.2 rule: local relief). Print the carrier on its side, cam face up; the test print is `fab/pushpush/` (carrier + a 39 mm slot piece with the end seat, ridge and channel).

## DFM pass for print services and the dongle either way up (2026-12-18, branch `wireless-dfm`)

Rules and sources: `docs/manufacturing.md` 3d (vendor rules read), 3e (audit table, before / after). Package for the services: `docs/manufacturing-package/`. Audit tool: `cad/src/dfm.py` (voxel walls, trapped cavities, overhangs; no closed cavity anywhere, so no powder escape holes).

- **Floor 2.0** (was 1.6; JLC3DP asks 2.0 for areas of 100 x 100 mm and up), thickened downward: floor top, the 8 mm standoffs and the PCB do not move; feet 1.0 -> 0.6 so the overall height with feet is unchanged. `wireless case height` now expects `10.35 + CASE_FLOOR_T`.
- **Clearances to what a bureau holds (+-0.3 mm)**: lap 0.15 -> 0.20, dongle collar 0.08 -> 0.20 per side (0.10 below, 0.40 above), shell tongue gap 0.05 -> 0.15, location pins 1.2 in 1.3 -> **2.0 in 2.3**, case slot for the dongle 0.10 / 0.15 / 0.15 -> **0.15 each**, crush ribs 0.15 -> 0.30, latch slit 0.6 -> 0.8, button socket 0.05 -> 0.10 per side, flange fit 0.15 -> 0.20. The two 0.9 mm nose tongues of the shell are gone.
- **Roof over the whole dongle slot** (`rx_roof_t`, check `receiver slot roof`): 1.05 thick, from Z -4.85 to -3.80, 0.10 under the switch post ends (Z -3.70); the slot floor recess 0.4 -> 0.8 (1.2 of floor left) gives the thickness. Vertical play 0.15, side play 0.15 per side with the crush ribs taking one side. In the arm variant the roof stops at the arm's edge over the arm's length (the arm bends there). Section: `renders/section-pocket-roof.png`.
- **Button**: flange 0.55, web 0.55 (cannot grow: 0.15 left to the switch body at full push; marginal against JLC3DP's 0.8, fine for a 0.5 mm rule).
- **Push-push cam**: groove 0.7 wide, 0.4 / 0.8 / 1.2 deep, A at +-1.6: islands and edge wall both 0.5, which is the limit of the carrier's 4.9 mm height; not printable on JLC3DP rules (0.8 / 1.0): SLA or a 0.5 mm service, or use the click arm. The carrier's plug window is 3.4 tall, centred on the shell's mid-plane.
- **Dongle either way up** (owner 2026-12-18): the shell's outer shape is mirror-symmetric about its mid-plane: latch dimple on BOTH side walls at mid height (r 1.0, 0.45 deep, in the solid tail, so no wall is thinned) and, for push-push, a full-height snap notch (0.55 deep, 2.4 wide, 45 deg flanks) on BOTH side walls 2.2 behind the nose in the solid collar (2.0 of wall left), fingernail groove on BOTH faces. The pair-button hole and the LED hole are on the PCB-top half only (the button and the LED sit on the PCB's top face; a mirrored blind mark on the underside would be 0.3 deep, below the 0.8 engrave minimum, so it is not made). **Flipped, the LED is hidden and the pair button is not reachable: pull the dongle, turn it, push it back.** The plug sits 0.36 off the mid-plane, so flipped it sits 0.36 on the other side; the mouth, roof and carrier window (3.4) allow it. `make cad` inserts the REAL shell halves + PCB flipped 180 deg and runs seated overlap, latch engagement (the other dimple takes the bump), the 0 to 45 mm sweep (`dongle eject path (real parts, FLIPPED 180 deg)`) and, for push-push, the carrier at ejected / latched / pushed (`receiver shell flipped`). Drop-in of the board into the bottom half is a property of the shell alone (shell.py), unchanged by the flip.
