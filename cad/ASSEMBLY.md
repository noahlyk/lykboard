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
| -10.80 | case floor bottom (floor 2.0); bottom screw heads flush with it | `bottom screw heads vs the floor underside` |
| -11.80 | feet bottom (1.0 pads) | UNVERIFIED |

Post at each of the 22 M2 holes (`pcb/tools/place_standoffs.py`), from the floor up: lower M2 F-F hex standoff **8.0 mm, 4.0 across flats** (standard part, see "Standoff height and standard sizes"; **H22 is a round OD 3.0 one**) / PCB 1.2 / upper stack **1.0 spacer + 0.3 ISO 7092 washer = 1.30** / plate 1.2. Top screw M2x6 button head from the plate top (2.30 mm thread in the lower standoff). Bottom screw M2x4 **countersunk** from under the floor, flush (2.04 mm thread in the standoff). The floor never touches the PCB. Checks: `standoff reach`, `post stack`, `screw lengths / thread`, `standoff vs PCB contact`, `lower standoffs vs copper pads`, `hardware is standard sizes`.

**Upper spacer, printed alternative (2026-12-28):** `cad/stl/spacer-1.30-plate.stl` = 30 one-piece rings (22 + 8 spares), 1.30 thick, OD 4.0, bore 2.3, replacing the 1.0 spacer + 0.3 washer at every post (OD 4.0 clears every switch housing by 0.43 mm or more; H22 is the tightest). Print all in one batch, 0.1 mm layers (13 layers, first layer 0.1 too), 100 % infill; calipers: 1.30 +-0.05 and matching each other (sand or reprint otherwise). Ring wall 0.85 (two 0.4 lines).
**3.0 mm standoffs (round OD 3.0 or hex AF 3.0):** contact on the floor round the 2.4 hole is 2.5 mm2 (round) / 3.3 mm2 (hex) against 9.3 mm2 for AF 4.0: tighten very gently or PETG creeps. A washer UNDER the standoff raises PCB and plate by its thickness (button, USB and wall tops no longer line up) unless the floor gets a recess or `STANDOFF_LOW_H` is changed and the case rebuilt.

Overall height (cap top to feet bottom) **25.05 mm** (the wired-only case was 20.05); without feet 24.05. Case 259.37 x 137.36 x 11.95.

## Wireless case (rev C, `src/wireless.py`)

Renders: `back-wall`, `inside`, `inside-iso`, `pocket`, `pocket-latch`, `section-switch`, `section-pocket`, `section-cell`.

| Feature | What | Check |
|---|---|---|
| Height | 8 mm stock standoffs, case 5 mm taller | `wireless case height` |
| Power button | round, in the back wall at board x 136.5, 5.4 mm of solid wall to the USB-C relief. Printed `button-cap` dia 5.4: **0.31 behind the wall face when off** (the flange stops it at 0.21: never proud), **1.81 when on** (+1.5), **2.31 at full push** (+2.0), in a **straight** round counterbore dia 8.0 x 1.0 deep with the straight 5.8 bore below it down to **2.61** (= recess + full push + 0.3: the cap face at full push stays 0.3 above the web; a relation in `model.py`). No funnel and no ceiling step: nothing of the case hangs over the cap (the old dish had a flat 1.5-deep ceiling above the PCB line that left a 0.5 mm lip over the cap; owner 2026-12-28); above the bore the boss is cut as a U channel up to its top, so the bore does not nick the boss. The cap is LONGER: face plate 0.84 in front of the plunger tip (was 0.6), so it sits 0.31 behind the wall instead of 0.55. The switch is bought and its plunger tip is only 1.15 mm behind the wall face. Strokes from the XKB drawing: lock 1.5 +-0.2, full 2.0 +-0.2. Pushed from behind into its boss before the board goes in; flange flats stop it turning; the plunger tip meets the cap's rear face (0.2 mm socket). Standoff H2 sits 0.43 behind the switch body and backs it. Printed in three socket sizes, 5 of each (`button-cap-socket-*.stl`, in `make fabpack`) | `power button *`, `fingertip reaches the button`, `switch slides into place`, `power switch backed`, `printable button cap` |
| Cell | **YDL 403450**, 4.0 x 34 x 52 mm with its protection board, 650 mAh, 50 mm leads (seller's figures). Bay right of J700 (key-area x 90.3 to 126.7, y 51.2 to 105.4), inner 34.8 x 52.6, ribs 0.8 x 2.5, two lips over the west long edge **0.3 above the cell swollen by 10 % (4.40)**; slide in tilted, lay down; the west rib is open in the middle. Margins: 3.60 to the PCB underside, **1.10 to the switch post ends** (the standoff-height limit), 1.10 to the nearest part / post. Lead out of the front end, two quarter turns (R 7.8, inner lead 5.07 x its diameter) into J700's mouth: **42.7 of 50 mm, 7.3 slack**, one clip pair. J700 pin 1 (+) is the right pin seen from the front: red on the right, meter it first. Details and the 5 mm (503450) change: `docs/wireless.md` 3.7 | `cell bay fits and holds`, `cell swell margin`, `cell goes in and out`, `cell lead route`, `cell lead clear of standoffs` |
| Receiver | **BACK wall (USB-C side), centre x 208.8** (default push-push; the click-arm fallback `RX_LATCH=arm` sits at x 45.0, see "Dongle latch variants"), mouth in the back wall face, slot running inward (-Y), **14.1 x 5.15 x 49.9, 19.7 wide over the arm zone (end wall to x -21.4 from the wall face)** (arm: 13.8 x 5.15 x 37.65). Free stretches of the back wall (`python cad/src/rx_search.py`): centre x 22.2 to 68.3 (standoff H5 / H1), 89.7 to 103.2 (H1 / USB-C relief), 167.2 to 174.8 (H3 / H6), 196.2 to 222.8 (H6 / H4); push-push (v2, wider on its arm side) sits at x 208.8, the arm the widest (x 45.0). The dongle goes in plug first and **either way up** (the shell is mirror-symmetric, latch dimple on both side walls; flipped, the LED is hidden and the pair button is not reachable). Mouth dish: elliptical countersink 13.6 x 3.0 x 1.6 over the mouth. Dongle shell (dongle shell for board v3, 13.6 x 5.0 x 37.5, walls 0.8 to 1.0; 1.2 of floor left under the slot), plug first, tail flush; scoop over the mouth for a fingernail; two 0.15 crush ribs. The shell's numbers come from `cad/receiver/shell.json` (written by `cad/receiver/shell.py` from the board's STEP: rerun both after any placement change) | `receiver pocket`, `receiver pocket clear of the board`, `receiver shell STEP` (the real shell halves) |
| Latch | **push-push (default, v2 2026-12-28)**: the WHOLE mechanism is a permanent part of the case pocket (carrier, spring with guide pin and seat, follower wire, heart cam); the dongle only has a 0.55 deep, 2.4 wide vertical notch on both side walls 2.2 behind its nose (symmetric: either way up, nothing sticks out). Heart-cam carrier 11 x 13.4 x 4.9 + a snap arm on its -y side (1.6 thick, 4.2 high, 0.8 bump into the notch: 3.5 N to push in, 4.0 N to pull out) on a 0.36 mm music-wire spring (16 free, 0.42 N/mm), 0.5 mm steel follower; 5.0 out + 1.5 push to release (6.5 stroke); loads 1.27 N ejected / 3.39 N latched / 4.0 N pushed (`python3 cad/src/pushpush.py`); details under "Dongle latch variants". Fallback `RX_LATCH=arm`: arm 11 x 1.2 x 6.1 cut free by 0.6 slits (visible in the floor and beside the mouth), 0.4 bump into the shell dimple, about 1.2 N, 0.45 % strain (calculated) | push-push: `receiver shell flipped`, carrier states; arm: `receiver latch clicks and releases` |
| Antenna | no screw, standoff, cell, receiver or switch within 10 mm (nearest 11.9, J700). **The cell lead comes within 8.8 mm** (it must leave J700's plug towards the module side; the bend rule and the keep-out cannot both be met): WARN, owner decision, `docs/wireless.md` 3.7 | `radio antenna free of metal`, `OPEN: cell lead vs antenna keep-out` |

**Charge only at room temperature (0-45 C): there is no temperature protection.**

**Assembly order:** (1) put the button cap in its boss from inside, flat side up (it is only held by the flange pocket until the plunger is in it: stand the case on its back wall or hold it with a dab of tape), (2) lay the cell in its bay (tilted under the lips, lead out of the front end, into the clip pair, plug end loose), (3) lower the board in tilted, USB first, and slide it back: the plunger enters the cap, (4) plug the cell into J700 (meter red / black first), (5) the receiver goes into its pocket plug first.

Print floor down, no supports (bridges: 13.8 mm over the receiver mouth, 1.6 mm under the cell lips). Print the cap face down. The dongle goes in either way up (push-push default). With the click-arm fallback (`RX_LATCH=arm`) it clicks only one way up (dimple towards the back).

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

### Upper stack (1.30 +- 0.08)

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
| `STANDOFF_HEIGHT` = `SPACER_H` + `WASHER_T` | 1.30 = 1.0 + 0.3 (= 2.50 - 1.20), OD 4.0 / 4.5 | see open question 2 |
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

**0 FAIL, 4 WARN** (2026-12-17, `make cad`, default push-push latch; the older arm variant gives the same): the two below, the power-button worst-case stack (reported, not a margin) plus `OPEN: cell lead vs antenna keep-out` (8.8 mm against 10: the lead has to leave J700's plug towards the antenna; owner decision, `docs/wireless.md` 3.7).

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

Per state (`make cad`, `power button state: *`): released face 0.31 behind the wall / latched 1.81 / full 2.31, always 0.3 or more above the bore bottom (2.61), flange rear 2.4 / 0.9 / 0.4 from the switch body; worst stack of the drawing's tolerances (stroke +0.2, plunger 0.2 short): the cap face reaches 2.95 (0.10 below the dish bottom) and the flange touches the switch body: WARN, the cap becomes the end stop 0.1 mm before the plunger's. **Still needs a real sample** (5 XKB5858 arrive 2026-12-17): the plunger length and the bushing / plunger split decide the cap's rear cavity, the real latch point and feel.

Anti-toggle: a flat plate or any surface with curvature radius over 30 mm cannot touch the cap; a radius over 8 mm cannot push it to the latch point; a 6 mm ball or a 3 mm rod that enters the counterbore reaches the cap (by design: the counterbore is the finger opening). Recess 0.31 (face plate 0.84), never proud by 0.2 even with the plunger long.

## Colours (owner: everything we design is black)

Black: case and halves, button cap, dongle shell, spacers, standoffs, screws, feet, tape, cell-bay ribs / lips / clips (part of the case), plate (black FR4). Natural: green PCB, Gateron switches (clear top, teal base, white stem), cell (blue-grey), connectors, chips. The white glue guide line on the plate underside stays white (a marking).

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
