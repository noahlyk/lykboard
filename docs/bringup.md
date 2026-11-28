# Bring-up and validation plan (what to do when parts arrive)

Nothing here has been done yet. Each step has a pass criterion; stop and report at the first failure.
Order matters: the cheap checks come before anything is soldered onto the real board.

## A. Before ordering the PCB (samples + discovery board; see docs/shopping-list.md)
1. **Measure the Jade switch** with calipers: housing size, plate cutout size, height from the foot to the plate seat, peg/pin
   positions and diameters, stem shape, magnet position. Put the numbers in `cad/model.py` (`SW_BELOW_PLATE_TOP` etc.) and
   run `make cad`; fix the footprint in `pcb/tools/generate.py` (placeholder today) and the 14 mm plate cutout if needed.
2. **Cap fit:** press an F5 cap on the Jade stem. Pass: seats firmly; cap skirt does not hit the housing at full travel;
   measured cap width is 18.29 mm or less (gap 1.0 mm at 19.29 mm pitch).
3. **Sensor range:** SC4702SO (and AH49HSC) under a Jade magnet through 1.2 mm of FR4 (a scrap board or a 1.2 mm spacer), read
   the output with a multimeter or the discovery board's ADC across the full travel. Pass: output swings at least 200 ADC
   counts (12-bit) peak to peak, and never clips at bottom-out (SC4702 range is about +/-72.5 mT vs about 68 mT magnet).
   If it clips, use the AH49HSC or change the sensor offset.
4. **Sensor filter:** 2.2 k + 22 nF per key with the SC4702's load limit (470 pF on the pin; the pin sees about 2 pF
   before the 2.2 k). Scope it. Pass: no ringing or oscillation, step settles in well under 10 us.
5. **USB High-Speed on the STM32F723E-DISCO** with `firmware/` board crate: enumerates at 480 Mbit/s (`lsusb -t` shows
   480M), 8 kHz HID polling (`evtest`/`usbmon` timestamps 125 us apart). If this fails, reopen the MCU choice before
   ordering boards.
6. **ADC scan time** on the DISCO: toggle a pin around one full scan. Pass: under 125 us for all 10 mux outputs (calculated 64 us).

## B. First board
1. Visual check against `pcb/kicad/assembly-bottom.pdf`; ohm out +3V3/GND, USB VBUS/GND, no shorts.
2. Power from a bench supply at 5 V with a current limit (100 mA), then USB. Pass: +3V3 = 3.3 V +/- 3 %, regulator
   case under about 60 C after 10 minutes (modelled +46 C open air at 0.65 W, not measured).
3. Flash the bootloader over SWD (pads J2), then the app with `cargo fw-flash`. Check the 25 MHz crystal start and the
   HS USB enumeration on the real board. Measure the HS eye or at least check no packet errors under load.
4. `steno-calib info`, `calibrate`, `status`: every key shows a swing and no key clips. Pass criteria as in A3.
5. Hold R1C1 while plugging in: board stays in the bootloader; `dfu-util -l` lists it.
6. Soak: type for an hour with all keys, check 8 kHz stays steady and no key chatters.

## C. Mechanical
1. Standoff height = distance from PCB top to plate underside with switches seated; update `STANDOFF_HEIGHT`, buy standoffs
   and screws (aim for 3 mm or more thread engagement), rebuild with `make cad`.
2. Print the case (two halves for a 180 mm bed), check the USB-C opening and screw bosses against the real board.

## Stop conditions (do not order boards if)
- USB HS does not enumerate at high speed on the DISCO, or the sensor clips on every Jade, or the Jade footprint differs from
  the placeholder in a way that needs a PCB redesign (then change `generate.py`, re-route, re-run `make check`).
