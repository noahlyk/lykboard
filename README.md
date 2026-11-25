# steno-board

A custom one-piece ortholinear keyboard for steno and gaming. 76 keys on an 18 x 18 mm pitch, flat, no stagger, no RGB, all black, low-profile magnetic (TMR) switches, 8 kHz polling target.

The two thumb pairs are tilted 20 degrees on a flat PCB. Every other key is on a straight grid. The bottom row, left to right:

`Ctrl  Super  Alt | Space  Enter | Del  Bksp | Alt  Fn  Ctrl  PgDn`

Steno is the standard 22-key layout, with the vowels on the four tilted thumb keys.

## Layout

- `layout/layout.html` is the design page: key positions, the solver that places the tilted pairs, the Fn layer and the steno overlay. Open it in a browser. It is published as a private artifact; to update that, publish the same file path with the artifact's `url`.
- The Fn layer holds only what has no other key: arrows on `H J K L`, Home/End/Insert, media and system keys on `F1` to `F12`, F13 to F24 on the number row, launch keys, and a bootloader key. Board settings are fixed in firmware.

## PCB

- `pcb/layout.json` holds every key position in millimetres. It is generated from the layout page: `node pcb/tools/export-layout.js`. Re-run it after any layout change.
- `pcb/research.md` is the parts research (switch, sensor, MCU, scan, USB-C, manufacturing). Items marked UNVERIFIED need confirming from samples or datasheets before the board is ordered.
- `pcb/PLAN.md` is the build plan. The KiCad project is generated from `layout.json` by a script, not drawn by hand.
- A black top plate (1.2 mm, 14 mm switch cutouts, four of them rotated) is part of the design. A case is optional and can be added later on the same mounting holes.

## Status

Layout locked at 20 degrees. PCB phase 1 (placement and nets) is in progress. Nothing is ordered. The switch footprint and the sensor-to-magnet fit are unverified.

## License

GPL-3.0-or-later. See `LICENSE` and `NOTICE`.
