# lykboard 6 mm case, print set

From commit 964fdce (branch worktree-agent-ace484eb96e9fae58, rebased on main 2c9b97b). Units mm. STL files are already turned into print orientation: load, do not rotate, do not scale.

**This is the print set for the 6 mm case. The older 8 mm print files (push-push dongle, tubes) are superseded: do not print them.**

## Print the latch test first

latch-test/latch-test-piece + parts/latch-pusher + parts/latch-button + latch-test/latch-test-dongle, and a ballpoint-pen spring (outer diameter up to 4.5, about 18 long). Print the case only after it works.

## Parts

| file (.stl) | qty | size | orientation | supports |
|---|---|---|---|---|
| one-piece/case | 1 | 259.4 x 137.4 x 10.4 | floor down | none (slicer bridges the 13.6 dongle mouth) |
| two-half/case-left + case-right | 1 + 1 | 153.3 x 137.4 and 113.9 x 129.6 | floor down | none |
| latch-test/latch-test-piece | 1 | 29 x 55.7 x 6.7 | floor down | none |
| latch-test/latch-test-dongle | 1 | 30.9 x 13.3 x 4.6 | flat | none |
| parts/latch-pusher | 1 | 14.6 x 15.3 x 4 | top face down | none |
| parts/latch-button | 1 | 7.8 x 4 x 3.8 | flat | none |
| parts/dongle-shell-bottom + top | 1 + 1 | 13.3 x 30.9 | flat side down | none |
| parts/button-cap, -plus0.1, -plus0.2 | 2 each, keep the one that fits | 6.8 x 6.2 x 3.5 | flat face down | none |
| parts/spacer-1.30-plate | 1 plate (30 rings) | 34 x 28 x 1.3 | flat | none |

Case: one-piece OR two halves, not both. One piece needs a bed larger than 260 (does not fit 256, not even turned). The halves fit 180 x 180. .step files of the case are beside the STLs.

## Material and settings (black)

- Case and latch parts: PETG (the latch arm's numbers assume PETG; PLA only for a fit check). 0.4 nozzle, 0.2 layers, 4 walls, 20 % infill, 5 bottom layers, brim if it warps. Lap joint of the halves: solid. Do not use elephant-foot compensation beyond 0.1; if the floor slits beside the latch arm (0.7) fuse, cut them open with a knife.
- Dongle shell, button caps: PETG, 0.12 layers, 100 % infill.
- Spacer rings: 0.1 layers (first layer 0.1 too), 100 % infill, one batch. Calipers: 1.30 +-0.05 and all equal.

## Hardware and assembly

- 22 x M2 x 6 F-F hex standoffs, 3.0 to 3.2 across flats, drop into hex sockets on the floor. A 4.0 one will not fit.
- 22 x top M2x5 and 22 x bottom M2x4 countersunk. Check one with calipers first (ASSEMBLY.md: both length readings are OK; no M2x6 on top, no M2x5 below). Snug only.
- Countersink the FR4 plate by hand: 90 degrees, 3.8 to 3.9 across, stop when the head is flush.
- Cell: 3.0 thick max (304050 or 303450), taped, nothing on top. The old 4 mm cell does not fit.
- Order: button cap; spring, pusher, button; standoffs + bottom screws; cell; board (USB first, slide onto the button), plug J700 (check polarity with the meter first); spacers, plate, top screws; dongle until it clicks.

## Checks passed

- make cad: 0 FAIL, 4 WARN (power switch backing 0.72, cell lead 8.2 of 10 mm from the antenna, switch peg hole line-to-line, spacer height datasheet reading). Reasons: cad/ASSEMBLY.md.
- CASE_VARIANT=dongle8 make cad: 0 FAIL, 3 WARN; 8 mm case and button cap STLs byte-identical to main.
- Every STL here: closed mesh, one body (spacer plate: 30).

## Not checked

Nothing is printed. No real part is measured (standoffs, screws, cell, spring). Latch feel, arm creep, socket fit, print tolerance: unknown.
