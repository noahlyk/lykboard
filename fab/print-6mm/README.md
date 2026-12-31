# lykboard 6 mm case, print set

Regenerated 2026-12-31 by `make cad` and `cad/src/print_set.py` (case, button caps, spacer plate; the latch parts and the dongle shell are the files of 2026-12-28, unchanged). Units mm. STL files are in print orientation: load, do not rotate, do not scale.

**This is the set to print from.** `cad/fab/` is a git-ignored vendor pack and is stale unless `make fabpack` was just run.

**Full wireless build** (cell bay, power button, dongle pocket and latch), plate **1.30 above the PCB**. The files of 2026-12-29 (case 12.70 high, spacer-3.60) were made for a plate laid on top of the switch rims by mistake: **do not print them**.

## Already printed a case? Which one is it

Measure the height of the case wall, floor underside to wall top:

| height | print set | with the switches seated properly |
|---|---|---|
| **10.35**, hex collars on the floor | 2026-12-28 afternoon (commit 964fdce) | **fits, no reprint.** The current case is the same solid everywhere except the power button area. Keep its **old** cap: it works but sits loosely on the switch. The new caps do **not** go in (they meet the old button guide and would hold the switch pressed) |
| 12.35, no collars | 2026-12-28 morning (8 mm case, commit 33e8c36) | not with 6.0 standoffs: it needs 8.0 ones and the older dongle latch |
| 12.70 | 2026-12-29 | walls 2.35 too high: reprint |

To get the new cap (it stays on the switch): reprint the case, or the half with the power button. Do not mix halves of different dates: the split moved from X 143.0 to 143.7.

## Print the latch test first

latch-test/latch-test-piece + parts/latch-pusher + parts/latch-button + latch-test/latch-test-dongle, and a ballpoint-pen spring (outer diameter up to 4.5, about 18 long). Print the case only after it works.

## Parts

| file (.stl) | qty | size | orientation | supports |
|---|---|---|---|---|
| one-piece/case | 1 | 259.4 x 137.4 x 10.4 | floor down | none (slicer bridges the 13.6 dongle mouth and the 5.9 button bore) |
| two-half/case-left + case-right | 1 + 1 | 154.0 x 137.4 and 113.2 x 129.4, 10.4 high | floor down | none |
| latch-test/latch-test-piece | 1 | 29 x 55.7 x 6.7 | floor down | none |
| latch-test/latch-test-dongle | 1 | 30.9 x 13.3 x 4.6 | flat | none |
| parts/latch-pusher | 1 | 14.6 x 15.3 x 4 | top face down | none |
| parts/latch-button | 1 | 7.8 x 4 x 3.8 | flat | none |
| parts/dongle-shell-bottom + top | 1 + 1 | 13.3 x 30.9 | flat side down | none |
| parts/button-cap, -plus0.1, -plus0.2 | 2 each, keep the tightest that pushes onto the switch by hand | 7.2 x 5.4 x 3.3 | **key block down, round face up** | none |
| **parts/spacer-1.30-plate** | 1 plate (30 rings: 22 needed + 8 spare) | 34 x 28 x 1.3; ring OD 4.0, bore 2.3 | flat | none |

Case: one-piece OR two halves, not both. One piece needs a bed larger than 260 (does not fit 256, not even turned). The halves fit 180 x 180. .step files of the case are beside the STLs.

## Material and settings (black)

- Case and latch parts: PETG (the latch arm's numbers assume PETG; PLA only for a fit check). 0.4 nozzle, 0.2 layers, 4 walls, 20 % infill, 5 bottom layers, brim if it warps. Lap joint of the halves: solid. Do not use elephant-foot compensation beyond 0.1; if the floor slits beside the latch arm (0.7) fuse, cut them open with a knife.
- Dongle shell, button caps: PETG, 0.12 layers, 100 % infill. Button cap sockets: 2.2 / 2.4 / 2.6 square, 2.45 deep, opening on the bed with a 0.3 lead-in.
- Spacer rings: 0.1 layers (first layer 0.1 too), 100 % infill, one batch. Calipers: 1.30 +-0.05 and all equal.

## Hardware and assembly

- 22 x M2 x 6 F-F hex brass standoffs, 3.0 to 3.2 across flats, drop into hex sockets on the floor. A 4.0 one will not fit.
- 22 x top **M2x5** and 22 x bottom M2x4 countersunk (length without the head). **Not M2x8 on top**: it hits the bottom screw. M2x6 only if its head stays proud on a plain plate. Snug only.
- No washers, no tape, no glue (except the halves' lap joint, once). The case opens with the 22 top screws; every thread is brass.
- Rings not printed yet? Usable without them if the top screws are only snug: stop as soon as the head touches the plate.
- Cell: 3.0 thick max (304050 or 303450), taped to the floor, nothing on top. The old 4 mm cell does not fit.
- Order: spring, pusher, latch button; standoffs + bottom screws; cell; **button cap onto the power switch**; board in tilted about 9 degrees, back edge first (USB-C and cap go into the wall together), plug J700 (check polarity with the meter first); **all 76 switches clipped into the plate from above, all the same way round**; 22 rings on the board round the screw holes; plate and switches together onto the board (pegs only, nothing soldered); top screws; dongle until it clicks. Details: `cad/ASSEMBLY.md` "Assembly order".

## Checks passed

- make cad: 0 FAIL, 3 WARN (power switch backing 0.72, cell lead 8.2 of 10 mm from the antenna, switch peg hole line-to-line). Reasons: cad/ASSEMBLY.md.
- Every STL written on 2026-12-31 (case x 3, caps x 3, spacer plate): closed mesh.

## Not checked

None of these files has been printed as far as the repo knows. Calculated only: the cap's fit on a real XKB5858 tip (the drawing is unclear whether the tip end is 2.0 or about 2.4 wide: hence three sockets), that the board tilts in with the cap on, latch feel, arm creep, print tolerance.
