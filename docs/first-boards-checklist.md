# First boards: what to do in what order

For the owner, when the parts and the boards arrive. This page only orders the steps and says what "working" looks like at each one; the details stay where they are (linked). Nothing here has been done on hardware yet. Stop at the first step that fails, write the number down, and fix it before the next step.

## 0. Before soldering anything: measure (an evening, calipers and a sample switch)

Full list: `docs/bringup.md` section A. The three that can change a file before the boards are built:

| Measure | Pass | If it fails | Where |
|---|---|---|---|
| USB-C sample: shield stake length below the seating plane | under about 1 mm (assumed 0.6 mm; it must not poke through the 1.2 mm board under the R1C7 switch) | change the part or the footprint, rerun `make check` and `make cad` | `docs/bringup.md` A9, `docs/STATUS.md` (USB-C rows) |
| Peg-hole fit: sample Jade switch pegs (1.70 +-0.05) in a 1.70 mm hole (drill or spare board) | drops in by hand, no forcing, no wobble | NPTH holes to 1.75 in `pcb/tools/generate.py`, rerun `make check` (a board change: ask first) | `docs/bringup.md` A3 |
| Plate windows 14.00 +0.05 / -0.02 against the switch body (14.00 +-0.05) | switch drops in with a light press and does not rock; measure every window you get | tell the plate vendor; sand or re-cut | `docs/bringup.md` A3, `docs/manufacturing.md` section 3 and its incoming-parts checks |

Also while the samples are in hand: Jade housing, shoulder and standoff spacer height (A1, A2), cap fit (A4). The first printed parts are also the test of your USB-C cables and of the dongle fit (`cad/ASSEMBLY.md`, `docs/manufacturing.md` 3D print section).

## 1. Minimum build: one key and its LED over USB-C

Guide: `docs/minimal-bringup.md` (what to fit in solder order: section 3; steps and meter checks: section 4; `make minimal-view` shows only that population in KiCad).

Working looks like (section 5 of that page): `lsusb` shows `1209:0001` at 480M; `lykboard-calib status` shows key 1 (R1C1) moving when a small magnet is held to U1; holding the magnet while plugging in keeps the board in the bootloader (`1209:0002`); LED1 lights. Power from a current-limited bench supply first (5 V, 100 mA), never the PC port first.

## 2. Full build

Order and per-step pass criteria: `docs/bringup.md` section B (continuity, first power, flash, the other 75 sensor stages, LEDs, switches, caps). Brain chips first on the bare board (BB1); the rev C radio parts (`docs/wireless.md` section 9) last.

Working looks like: all 76 keys read and calibrate (`lykboard-calib calibrate`), wired typing with no missed or extra keys, LEDs follow the firmware.

## 3. Radio and dongle: first flash with an SWD probe

Both E73 modules (keyboard U800 and the dongle) ship blank, so the dongle does nothing over USB until flashed. Procedure: `docs/wireless.md` section 7 "First flash".

1. Probe: a Raspberry Pi Pico running probe firmware, wired to the SWD pads (3V3, DIO, CLK, RST, GND): J800 on the keyboard, the pads on the dongle (`pcb/receiver/`). Do the dongle on the bare board, before the shell goes on.
2. Software: `probe-rs` on the PC. Check that it sees the target first; erase-all if the chip is locked (APPROTECT); then flash bootloader, app and the shared 2.4 GHz key.
3. Dongle into a PC: it should enumerate as a USB device; the LED shows through the 1.5 mm shell hole and the pair button works with a pin through the 2.0 mm hole. Then close the shell (`cad/receiver/`): the board drops into the bottom half, the plug is clamped by the collar.
4. Dongle into the keyboard's right-side pocket: it clicks into the latch and pulls out by the fingernail groove (`cad/ASSEMBLY.md`).

Working looks like: the probe reads the chip, flashing ends without error, the dongle shows up on the PC, a paired keyboard types over 2.4 GHz. The firmware for this is on branch `wireless-firmware` and has not run on hardware.

## 4. Noise bench test

Plan, states A to H and pass numbers: `docs/wireless-noise-study.md` section 4 (needs the firmware switch noted there, 20 fixed keys, a scope on TP2 / TP3 / TP11).

Working looks like: against state A (radio held in reset) the mean shift is at most 2 counts, p2p noise at most 12 counts and at most 4 above A, TP3 ripple with the radio streaming at most 3 mV p2p, and no phantom presses in one hour untouched. If it fails, "Reading the result" in the study says which fix to try first (TX power and firmware blanking before any hardware change).
