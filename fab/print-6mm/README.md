# lykboard 6 mm case, print set

Regenerated 2026-12-29 by `make cad` and `cad/src/print_set.py` (case, button caps, spacer plate; the latch parts and the dongle shell are the files of 2026-12-28, unchanged). Units mm. STL files are in print orientation: load, do not rotate, do not scale.

**This is the full wireless build** (cell bay, power button, dongle pocket and latch) **for the plate height as built: 3.6 mm between PCB and plate.** A case printed from the files before 2026-12-29 is 2.35 too low: the plate stands above its walls.

## What changed on 2026-12-29 (reprint list)

| part | reprint | why |
|---|---|---|
| one-piece/case OR two-half/case-left + case-right | **yes** | walls 2.35 taller (case 12.70 high, was 10.35); power button guide redone (plain wall with a 5.9 bore, two cheeks behind it); no tape gap. Floor, standoff sockets, USB-C opening, cell bay, floor pockets, dongle slot and latch: same geometry |
| parts/button-cap, -plus0.1, -plus0.2 | **yes** | new cap: square socket 2.45 deep over the switch tip, key block behind the wall. The old caps do not fit the new case |
| parts/spacer-3.60-plate | optional | replaces spacer-1.30-plate (**renamed**, 3.60 high). Not needed: the switches hold the plate |
| latch-test/*, parts/latch-pusher, parts/latch-button, parts/dongle-shell-* | no | unchanged (same files) |

## Print the latch test first

latch-test/latch-test-piece + parts/latch-pusher + parts/latch-button + latch-test/latch-test-dongle, and a ballpoint-pen spring (outer diameter up to 4.5, about 18 long). Print the case only after it works.

## Parts

| file (.stl) | qty | size | orientation | supports |
|---|---|---|---|---|
| one-piece/case | 1 | 259.4 x 137.4 x 12.7 | floor down | none (slicer bridges the 13.6 dongle mouth and the 5.9 button bore) |
| two-half/case-left + case-right | 1 + 1 | 154.0 x 137.4 and 113.2 x 129.4, 12.7 high | floor down | none |
| latch-test/latch-test-piece | 1 | 29 x 55.7 x 6.7 | floor down | none |
| latch-test/latch-test-dongle | 1 | 30.9 x 13.3 x 4.6 | flat | none |
| parts/latch-pusher | 1 | 14.6 x 15.3 x 4 | top face down | none |
| parts/latch-button | 1 | 7.8 x 4 x 3.8 | flat | none |
| parts/dongle-shell-bottom + top | 1 + 1 | 13.3 x 30.9 | flat side down | none |
| parts/button-cap, -plus0.1, -plus0.2 | 2 each, keep the tightest that pushes onto the switch by hand | 7.2 x 5.4 x 3.3 | **key block down, round face up** | none |
| parts/spacer-3.60-plate (optional) | 1 plate (30 rings) | 34 x 28 x 3.6 | flat | none |

Case: one-piece OR two halves, not both. One piece needs a bed larger than 260 (does not fit 256, not even turned). The halves fit 180 x 180. .step files of the case are beside the STLs.

## Material and settings (black)

- Case and latch parts: PETG (the latch arm's numbers assume PETG; PLA only for a fit check). 0.4 nozzle, 0.2 layers, 4 walls, 20 % infill, 5 bottom layers, brim if it warps. Lap joint of the halves: solid. Do not use elephant-foot compensation beyond 0.1; if the floor slits beside the latch arm (0.7) fuse, cut them open with a knife.
- Dongle shell, button caps: PETG, 0.12 layers, 100 % infill. Button cap sockets: 2.2 / 2.4 / 2.6 square, 2.45 deep, opening on the bed with a 0.3 lead-in.
- Spacer rings (optional): 0.1 layers, 100 % infill, one batch. Calipers: 3.60 +-0.05 and all equal.

## Hardware and assembly

- 22 x M2 x 6 F-F hex brass standoffs, 3.0 to 3.2 across flats, drop into hex sockets on the floor. A 4.0 one will not fit.
- 22 x top **M2x8** and 22 x bottom M2x4 countersunk. The stack under the top screw is 6.0 (plate 1.2 + 3.6 + PCB 1.2): M2x5 and M2x6 do not reach the standoff. Caliper one M2x8 overall: if it is about 8.9 **and** the plate is countersunk flush, use M2x3 below or leave the plate plain (cad/ASSEMBLY.md "Screws"). Snug only.
- **No upper spacers, no washers, no tape, no glue** (except the halves' lap joint, once). The case opens with the 22 top screws; every thread is brass, so it can be opened as often as needed.
- Cell: 3.0 thick max (304050 or 303450), taped to the floor, nothing on top. The old 4 mm cell does not fit.
- Order: spring, pusher, latch button; standoffs + bottom screws; cell; **button cap onto the power switch**; board in tilted about 9 degrees, back edge first (USB-C and cap go into the wall together), plug J700 (check polarity with the meter first); plate with switches, top screws; dongle until it clicks.

## Checks passed

- make cad: 0 FAIL, 5 WARN (power switch backing 0.72, cell lead 8.2 of 10 mm from the antenna, switch peg hole line-to-line, switch seat 3.60 measured against the drawing's 1.30, screw tips if head-extra screws are sunk flush). Reasons: cad/ASSEMBLY.md. Before this change: 0 FAIL, 4 WARN.
- Every STL written on 2026-12-29 (case x 3, caps x 3, spacer plate): closed mesh.
- Not rebuilt: `CASE_VARIANT=dongle8` (the old 8 mm case) and `cad/lykboard.sc`.

## Not checked

None of the 2026-12-29 parts is printed. Calculated only: the cap's fit on a real XKB5858 tip (the drawing is unclear whether the tip end is 2.0 or about 2.4 wide: hence three sockets), that the board tilts in with the cap on, the taller walls' fit to the plate edge, latch feel, arm creep, print tolerance.
