# lykboard

**How to use it (keys, profiles, steno, updates): [`docs/USAGE.md`](docs/USAGE.md).**

76-key Hall-effect ortholinear keyboard for steno and gaming. Rust firmware, USB High-Speed (8 kHz target). Layout,
PCB, firmware and case are all generated and checked from this repo. **Nothing has been ordered, built or run on
hardware yet.** State and open items: `docs/STATUS.md`. Design: `docs/ARCHITECTURE.md`.

## Specs

| | |
|---|---|
| Keys | 76, flat ortholinear, 19.29 mm pitch, 4 thumb keys tilted 20° |
| Switches | Gateron LP Magnetic Jade (30 gf, 3.5 mm) + one SC4702 linear Hall sensor per key |
| MCU | STM32F723VET6 ("hands"): internal USB HS PHY, 10 × 8:1 muxes into 3 ADCs, 48 µs scan (calculated) |
| Steno brain | ESP32-S3R8 + 128 MB flash (64 MB works too) ("brain", rev B): dictionaries + solver over SPI; the F723 types the result (`docs/ARCHITECTURE.md` §5) |
| PCB | 4 layers, 1.2 mm, about 254.8 × 132.8 mm, all parts on the underside, USB-C at the back |
| Case | printed tray + 1.2 mm FR4 plate, 22 M2 posts, 23.05 mm tall with caps and feet |
| Firmware | profiles, rapid trigger, SOCD, runtime keymaps and layers, mod-tap, mouse keys, analog WASD, depth binds, steno link, DFU (`firmware/README.md`) |
| License | GPL-3.0-or-later |

## Commands

```
make test        # fast repo tests
make check       # all PCB checks
make cad         # 3D model + geometry checks (venv: cad/README.md)
make fabpack     # ready-to-send fab folder cad/fab/ (after make cad)
make pcb         # WARNING: regenerates an UNROUTED board; commit first (pcb/README.md)
cd firmware && cargo test && cargo fw-build && cargo fw-flash
```

## Build order

1. Samples first: 20 switches, 20 sensors, 5 caps, an STM32F723E-DISCO. Run `docs/bringup.md` section A.
2. Only if they pass: order from `docs/order/SHOPPING.md` (CSV per shop in `docs/order/`; `docs/shopping-list.md` is the old list).
3. Solder the underside, hot air for the fine parts, in this order (`docs/bringup.md` B0 and `docs/solder-groups.md`): the brain chips U400 (QFN-56,
   0.4 mm) and U401 (WSON-8) with their 0402s while the board is bare; then the STM32 (LQFP-100), USB-C, the USB switch
   U304 and ESD part, crystals, power chain, muxes, decoupling and the R1C1 sensor stage. Check bridges under
   magnification, power up on a current-limited supply, run `docs/bringup.md` B2-B4 **before** the other 75 sensor
   stages (SOT-23 sensor, 2.2 k, 22 nF, 100 nF each). Switches last and not soldered (magnetic, two
   pegs): clip all 76 **into the plate from above first**, all the same way round, then plate and switches together onto the
   board (`cad/ASSEMBLY.md` "Assembly order").
4. First flash (`firmware/README.md` "Flash"): install the udev rule, bridge PP1, plug in the USB-C, `dfu-util` the
   bootloader, remove the bridge, `cargo fw-flash`. Needs Y1 and U304; SWD (J2) and the ROM UART are the fallbacks.
5. `lykboard-calib info`, `calibrate`, `status` (clipping margin near 0 = the sensor saturates).
6. Case: print from `fab/print-6mm/` (its README has the settings), glue the lap joint, posts, 22 printed 1.30 rings and
   screws per `cad/ASSEMBLY.md`, 0.6 mm feet. No tape.

## Repo

| Path | What |
|---|---|
| `layout/` | the key layout page (`layout.html`) and 1:1 print |
| `pcb/` | KiCad project (`kicad/`), generator, routing and checks (`tools/`), Rust router (`router/`); start at `README.md` (history: `HISTORY.md`) |
| `firmware/` | Rust workspace; `firmware/docs/hid-profiles.md` (vendor protocol), `firmware/docs/benchmarking.md` |
| `cad/` | build123d model, STEP / STL / renders; `ASSEMBLY.md` for the stack-up |
| `docs/` | `USAGE.md`, `STATUS.md`, `ARCHITECTURE.md`, `shopping-list.md` (superseded by `order/SHOPPING.md`), `bringup.md`, `manufacturing.md`, `CHANGELOG.md`, `SETUP.md`, `keycaps.md`, `research-hardware-gates.md` |
| `tests/` | repo-level tests tying PCB, CAD and firmware together (`tests/README.md`) |
