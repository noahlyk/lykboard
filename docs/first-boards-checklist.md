# First boards: what to do in what order

For the owner, when the parts and the boards arrive (boards and plate due 2026-12-21; the first day is `docs/MONDAY.md`). This page only orders the steps and says what "working" looks like at each one; the details stay where they are (linked). Nothing here has been done on hardware yet. Stop at the first step that fails, write the number down, and fix it before the next step.

**In hand (2026-12-19):** Mouser parts (12-11), LCSC parcel of 47 lines (12-17), 10 Jade samples (12-16). **Not bought:** two E73-2G4M08S1C (keyboard U800 and a spare), the YDL 403450 cell, the SWD probe (Raspberry Pi Pico H; optional since 12-20, see section 3), the 70 switches, the keycaps, the M2 hardware, the print order, the dongle PCB and its parts (`docs/order/SHOPPING.md`, `docs/solder-groups.md`). Steps 3 and 4 cannot start until the E73 and the dongle parts are bought (and the probe, if you take the probe path).

## 0. Before soldering anything: inspect the boards and measure (an evening, calipers and a sample switch)

Inspect the 5 boards and 5 plates first: `docs/bringup.md` A0 (numbers: `docs/manufacturing.md` section 5). Then the measurements, full list `docs/bringup.md` section A. The boards are already ordered and locked, so a failure here means rework (reamed holes, sanded windows, clipped stakes: options, not tested) or a new board, not a file edit first. The three that matter most:

| Measure | Pass | If it fails | Where |
|---|---|---|---|
| USB-C sample: shield stake length below the seating plane | under about 1 mm (assumed 0.6 mm; it must not poke through the 1.2 mm board under the R1C7 switch) | clip the stakes short, or change the part (a new footprint means a new board) | `docs/bringup.md` A9, `docs/STATUS.md` (USB-C rows) |
| Peg-hole fit: sample Jade switch pegs (1.70 +-0.05) in a 1.70 mm hole (drill or spare board) | drops in by hand, no forcing, no wobble | open the holes with a 1.75 mm drill (option); the footprint change in `pcb/tools/generate.py` would need a new board | `docs/bringup.md` A3 |
| Plate windows 14.00 +0.05 / -0.02 against the switch body (14.00 +-0.05) | switch drops in with a light press and does not rock; measure every window you get | tell JLCPCB; sand the tight windows or re-cut one plate (option) | `docs/bringup.md` A3, `docs/manufacturing.md` section 3 and its incoming-parts checks |

Also while the samples are in hand: Jade housing, shoulder and standoff spacer height (A1, A2), cap fit (A4), and the XKB5858 power button (5 delivered): plunger projection and body against `cad/ASSEMBLY.md` "Power button range of motion" before anything is printed. The first printed parts are also the test of your USB-C cables and of the dongle fit (`cad/ASSEMBLY.md`, `docs/manufacturing.md` 3D print section).

## 1. Minimum build: one key and its LED over USB-C

Guide: `docs/minimal-bringup.md` (what to fit in solder order: section 3; which bag each of the 62 parts comes from: section 3a; steps and meter checks: section 4; `make minimal-view` shows only that population in KiCad). The charger parts come from bag I of `docs/solder-groups.md` although the sheet calls that bag "later": VBUS reaches SYS only through U700.

Working looks like (section 5 of that page): `lsusb` shows `1209:0001` at 480M; `lykboard-calib status` shows key 1 (R1C1) moving when a small magnet is held to U1; holding the magnet while plugging in keeps the board in the bootloader (`1209:0002`); LED1 lights. Power from a current-limited bench supply first (5 V, 100 mA), never the PC port first.

## 2. Full build

Order = the bag order of `docs/solder-groups.md` (A to H now, I and J later), with the exceptions and the test after each step in `docs/bringup.md` B0; per-step pass criteria in section B (continuity, first power, flash, the other 75 sensor stages, LEDs, switches, caps). Brain chips first on the bare board if you like (BB1); the rev C radio parts (`docs/wireless.md` section 9) last.

Working looks like: all 76 keys read and calibrate, wired typing with no missed or extra keys, LEDs follow the firmware. Calibrate = `lykboard-calib calibrate`: hands off for the rest step, press every key to the bottom and lean on it for about a second, optional flicks for the spring speed; then `lykboard-calib status` must show no key `CLIPPING`, `noisy`, `held-noise-unmeasured` or `held-noise-large` (what each flag and both noise columns mean: `docs/bringup.md` B10).

## 3. Radio and dongle: first flash (the F723 flashes the keyboard's module; an SWD probe is the fallback)

The keyboard's E73 (U800) and the dongle's BC840M (board v3) ship blank, so the dongle does nothing over USB until flashed. The E73 and the dongle parts are not bought yet. Procedure: `docs/wireless.md` section 7 "First flash"; numbered steps with pass criteria: `firmware/tools/first-flash-checklist.md` section 3 (3A: the F723 does it, 3B: probe); design and limits: `firmware/docs/swd-flash.md`. **Written 2026-12-20 and tested against a software model of the chip only: nothing of it has run on a chip or a board.**

1. Keyboard module, no probe: with the wireless F723 firmware flashed and USB-C plugged in, run `lykboard-calib radio swd-flash --dry-run --khz 250` first (hold `Fn+Space` 2 s when asked; it changes nothing and prints the debug port ID, part, flash size and lock state), then `radio swd-flash --bootloader ... --app ...` (full erase, write, read back everything, reset). `radio swd-recover` unlocks a locked chip.
2. Dongle: it has the same five pads and no F723. Either wire it to the keyboard's J800 pads 2, 3, 4, 5 (DIO, CLK, RST, GND) **before U800 is soldered** and flash with `--kind dongle`, powering the dongle from its own USB only (`firmware/docs/swd-flash.md`, "Flashing a dongle"), or use a probe: a Raspberry Pi Pico running probe firmware on the dongle's pads (3V3, DIO, CLK, RST, GND) with `probe-rs`; erase-all if the chip is locked (APPROTECT), then flash bootloader, app and the shared 2.4 GHz key. Do the dongle on the bare board, before the shell goes on.
3. Dongle into a PC: it should enumerate as a USB device; the LED shows through the 1.5 mm shell hole and the pair button works with a pin through the 2.0 mm hole. Then close the shell (`cad/receiver/`): the board drops into the bottom half, the plug is clamped by the collar.
4. Dongle into the keyboard's back-wall pocket: push-push, it goes in either way up, latches on the first push and the spring ejects it on the second (`cad/ASSEMBLY.md` "Dongle latch variants"; tests: `docs/bringup.md` E2). The older click arm and the fingernail groove remain as the fallback.
5. After this first flash, both nRF52840 images update without the probe (signed images, `lykboard-calib radio update keyboard | dongle`): `docs/wireless.md` section 7 "First flash". Not run on a chip.

Working looks like: the dry run (or the probe) reads the chip, flashing ends without error and reads back, the dongle shows up on the PC, a paired keyboard types over 2.4 GHz. The firmware for this is on branch `wireless-firmware` and has not run on hardware.

## 4. Noise bench test

Plan, states A to H and pass numbers: `docs/wireless-noise-study.md` section 4 (needs the firmware switch noted there, 20 fixed keys, a scope on TP2 / TP3 / TP11).

Working looks like: against state A (radio held in reset) the mean shift is at most 2 counts, p2p noise at most 12 counts and at most 4 above A, TP3 ripple with the radio streaming at most 3 mV p2p, and no phantom presses in one hour untouched. If it fails, "Reading the result" in the study says which fix to try first (TX power and firmware blanking before any hardware change).

## 5. Depth strokes (optional, off by default)

Only after steps 2 and 3 work and plain steno types correctly. Turn on, look at every steno key's reference frame, record a capture, write a targets file, score it against the plain rule: commands, file formats and a worked example in `docs/bringup.md` section D. Working looks like: `stroke get steno` flags no key; `stroke score` shows no more errors and no more latency than the plain rule on your own strokes. Never run on a board.

## 6. First printed parts

Order the first-article kit before the big print order: `docs/manufacturing-package/test-kit/README.md` (pass criteria per piece). Push-push latch tests and the power button cap (hot glue on the rim only, never near the plunger gap): `docs/bringup.md` section E. Case fit and the dongle against your own cables: `docs/bringup.md` section C.
