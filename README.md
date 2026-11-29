# steno-board

A custom one-piece ortholinear keyboard for steno and gaming. 76 keys, Hall-effect analog switches, Rust firmware, 8 kHz USB target. Everything is designed and scripted in this repository (layout, KiCad PCB, firmware, case CAD). **Nothing has been ordered, built or run on hardware yet.** The open hardware gates are listed below with how to verify each.

## Features

- 76 keys on a flat, straight ortholinear grid, 19.29 mm pitch, no stagger. The four thumb keys (two pairs) are tilted 20 degrees. Flat black F5 caps (18.29 mm square, about 3.8 mm tall) with a uniform 1.0 mm gap.
- Gateron Low Profile Magnetic Jade switches (linear, 30 gf, 3.5 mm travel) read by one linear Hall sensor per key (Semiment SC4702SO-N-TR, PJSEMI AH49HSC as a fallback). Analog readout with per-key calibration and rapid trigger (static, compiled-in settings in the firmware as of this writing, `firmware/README.md`). Live sensitivity profiles and SOCD handling over vendor HID are the stated target; they are not in the firmware tree yet and `firmware/docs/` does not exist yet, so treat them as planned until that lands.
- STM32F723VET6 (Cortex-M7, 216 MHz, on-chip USB High-Speed PHY) running Rust firmware (embassy), 10 x 8:1 analog muxes into three ADCs, one full scan calculated at 64 us (not measured), NKRO, USB High-Speed with an 8 kHz polling target.
- 4-layer PCB, 1.2 mm, black mask, all electronics on the underside, only switches and standoffs on top. The board outline is a true offset of the keys with a 2.5 mm margin to the nearest keycap. USB-C (GCT USB4105-GF-A-060) at the back centre.
- Steno: the standard 22-key layout with the vowels on the four tilted thumb keys. Bottom row, left to right: `Ctrl  Super  Alt | Space  Enter | Del  Bksp | Alt  Fn  Ctrl  PgDn`. The Fn layer has only what has no other key (arrows on `H J K L`, Home/End/Insert, media and system keys on `F1` to `F12`, F13 to F24 on the number row, launch keys, a bootloader key).
- No LEDs, no RGB, no hot-swap. Hand-solderable (0603/0805 passives, LQFP-100, SOIC-16, SOT-23); a partial JLC assembly is an open option (see `docs/shopping-list.md`).
- Case: a printable one-piece tray (two halves for a 180 mm bed) with an FR4 top plate that sits flush on the wall tops; 21 M2 posts through the plate, PCB and floor. Printed or machined: the CAD is built for printing; machining is a later option (`cad/README.md`).

## Specs

| Item | Value | Source |
|---|---|---|
| Keys, pitch | 76, 19.29 x 19.29 mm | `pcb/layout.json` |
| Key area | about 250.8 x 128.3 mm | `pcb/PLAN.md` |
| PCB | about 254.8 x 132.8 mm, 4 copper layers, 1.2 mm, 2.5 mm outline margin to the keycaps | `cad/out/summary.json`, `cad/README.md` (routing still being finished) |
| Case | 259.4 x 137.4 x 7.95 mm tray, floor 1.6 mm, walls 2.0 mm | `cad/README.md` |
| Overall height | 20.05 mm (22.05 mm with feet), cap top to floor | `cad/README.md` |
| Plate | 1.2 mm FR4 (or metal), 14.00 mm switch windows, 4 rotated 20 degrees | `pcb/tools/plate.py` |
| Switch | Gateron LP Magnetic Jade, spec KS-33CF10B030NW-D272 v2 | `docs/research-hardware-gates.md` |
| MCU | STM32F723VET6, USB HS internal PHY, 25 MHz crystal | `pcb/BUILD-REPORT.md`, `firmware/README.md` |
| Firmware | Rust, embassy, host-tested; never run on hardware | `firmware/README.md` |
| License | GPL-3.0-or-later | `LICENSE`, `NOTICE` |

## Repo map

| Path | What |
|---|---|
| `README.md`, `Makefile`, `LICENSE`, `NOTICE`, `.gitignore` | this file; the `make` entry points; GPL-3.0-or-later text; credits |
| `layout/` | `layout.html` (the locked key layout page: positions, tilt solver, Fn layer, steno overlay; open in a browser); `print/` (1:1 print: `make-print.py`, PDF and SVG) |
| `pcb/` | everything electrical; read `HANDOFF.md` first, then `PLAN.md`, `BUILD-REPORT.md` |
| `pcb/layout.json` | every key position in mm, generated from `layout/layout.html` |
| `pcb/kicad/` | the KiCad 10 project: `steno.kicad_pcb` (board), `steno.kicad_sch` (generated schematic), `plate.kicad_pcb`, `plate-outline.json`, `bom.csv` (source of truth for parts), `netlist.md`, `libhmk-analog.json` (mux and ADC table read by the firmware), DRC/ERC reports, `assembly-bottom.pdf`, `renders/`, `steno_fp.pretty/` (footprints) |
| `pcb/tools/` | Python generator and checks: `generate.py` (placement), `route.py` (routing), `plate.py`, `check_*.py`, `check_all.sh` |
| `pcb/router/` | the Rust maze router (`steno-router`) used to finish routing |
| `pcb/*.md` | `HANDOFF.md`, `PLAN.md`, `BUILD-REPORT.md` (current facts), `research.md`, `design-review.md`, `review-2.md`, `sensor-alternatives.md`, `flush-back-notes.md` (historical records), `flush-back.patch` |
| `cad/` | 3D model of the keyboard and case: `src/` (build123d scripts), `step/`, `stl/`, `renders/`, `params.json`, `README.md`, `ASSEMBLY.md` (stack-up and open questions), `requirements.txt`; `out/` is scratch |
| `firmware/` | Rust workspace: `common/` (host-tested logic), `board/` (STM32F723 glue, USB HS PHY), `app/` (keyboard firmware), `bootloader/` (USB DFU), `calib/` (the `steno-calib` host CLI), `tools/` (flash runner, udev rules), `README.md`, `research.md`, `rust-feasibility.md` |
| `docs/` | `shopping-list.md` (priced BOM, tiers, alternatives), `bringup.md` (first power-up and measurements), `research-hardware-gates.md` (switch footprint, USB-C), `keycaps.md`, `SETUP.md` (tools) |
| `notes-private/`, `.claude/` | untracked local notes and tool state; not part of the repository |

## Quick start

Tools are listed in `docs/SETUP.md`. Run from the repository root.

```
make help        # list targets
make check       # every PCB check: DRC, ERC, plate DRC, USB pair, holes, standoffs, outline margin, BOM vs board
make layout      # regenerate pcb/layout.json from layout/layout.html (node)
make fab         # write Gerbers and drills to pcb/fab/ (not committed; do not upload without a decision)
make cad         # build the 3D model and run its geometry checks (needs the venv in cad/README.md)
make print       # 1:1 layout print PDF
make outline     # outline drawing
make pcb         # WARNING: regenerates an UNROUTED board over pcb/kicad/steno.kicad_pcb; commit first
```

Firmware (run from `firmware/`; the commands are from `firmware/README.md`, with `nice -n 10` and `CARGO_BUILD_JOBS=4` if you share the machine):

```
rustup target add thumbv7em-none-eabihf   # once
cargo test                                # host tests (common + calib)
cargo clippy --all-targets -- -D warnings # host crates
cargo fw-build                            # app + bootloader, release, thumbv7em-none-eabihf
cargo fw-clippy                           # board + app + bootloader, -D warnings
cargo fmt --all --check
cargo fw-flash                            # build and flash the app over USB DFU (after the first SWD flash)
cargo run -p steno-calib -- info          # calibrate | status | reset | bootloader
```

## Build guide, in order

1. **Read the gates** (below) and `docs/bringup.md`. Do not order the PCB before the sample checks pass.
2. **Order the samples and the discovery board** (`docs/shopping-list.md`, "Quick answer"): about 20 Jade switches, 20 SC4702 sensors, 5 F5 caps, an STM32F723E-DISCO, an SWD probe.
3. **Run the checks in `docs/bringup.md` section A**: caliper the switch, spacer height and peg fit, cap fit, sensor swing and polarity, USB High-Speed on the discovery board. Fix `pcb/tools/generate.py` and rerun `make check` if the footprint needs to change.
4. **Re-read `pcb/kicad/bom.csv`** (the USB-C part is being changed to the GCT USB4105-GF-A-060; the ferrite C1017 is not listed at LCSC). Re-run `make check` and `make cad`; the `pcb/HANDOFF.md` section on the board label says to commit the tools and the board and relabel before ordering, so the silk names a real commit.
5. **Order**: `make fab` for the Gerbers, then the PCB and plate at a fab (JLCPCB is the working assumption: 4 layers, 1.2 mm, black), and the electronics (LCSC plus Mouser or DigiKey for the MCU, mux and USB-C, which are out of stock at LCSC). Quote the unpriced items first.
6. **Solder order** (everything on the underside, then the switches from the top):
   1. Hot plate or hot air with paste: the STM32F723VET6 (LQFP-100), the USB-C receptacle (0.5 mm pitch), the 10 muxes. Check bridges under magnification.
   2. Power chain (PTC, TVS, LDO, ferrite, bulk caps), crystal and its caps, USBLC6, the MCU decoupling. Power up on a current-limited bench supply and run `docs/bringup.md` B1 to B5 **before** soldering the 76 sensor stages.
   3. The 76 SOT-23 sensors, their 2.2 k and 22 nF parts and 100 nF caps (per-key refs under each part on the silk).
   4. Switches last, from the top, with the plate fitted so the pegs and posts align.
7. **Flash**: SWD first flash for the bootloader and the app (J2, `firmware/README.md`), then `cargo fw-flash` over USB for every update after that.
8. **Calibrate**: `steno-calib info`, `calibrate`, `status` (a clipping margin near 0 means the sensor saturates at bottom-out).
9. **Assemble the case**: print the two halves (`cad/stl/`), glue the lap joint, fit the posts (21 x 4.0 mm M2 female-female standoffs, 21 x 1.30 mm spacers, M2x6 button head screws from the top, M2x3 from underneath), put the plate on with 0.15 mm film tape on the wall tops, add the feet. `cad/ASSEMBLY.md` has the stack-up and the open questions.
10. **Keycaps**: start with a cheap blank set, move to F5 flat caps later (`docs/shopping-list.md`, "Alternatives").

## Tools you need

Fine-tip temperature-controlled soldering iron, thin solder, flux, solder wick, tweezers and a magnifier or microscope; a hot plate or hot-air station and a paste stencil are strongly advised for the MCU and USB-C. A multimeter, an oscilloscope (the VDD/VDDA check needs a scope), calipers, an SWD probe (CMSIS-DAP or ST-Link), a USB-C cable, hex keys. On the computer: KiCad 10 (`kicad-cli`, python `pcbnew`), Python 3, Node.js, Rust (`thumbv7em-none-eabihf` target), `dfu-util`, `probe-rs` (optional), `rsvg-convert`, `uv` for the CAD venv. Full list: `docs/SETUP.md`.

## Open hardware gates

Each of these is untested. The measurement is in `docs/bringup.md` (A = before ordering, B = first board).

| Gate | Risk | How to verify |
|---|---|---|
| USB High-Speed on the F723 internal PHY, 8 kHz polling | The whole MCU choice depends on it; embassy's HS setup was bypassed with hand-written PHY code | DISCO board: `lsusb -t` shows 480M, report spacing 125 us (A7); again on the real board (B7, B8) |
| VDD vs VDDA at plug-in | VDDA (also the sensor supply) comes through a 0.47 ohm resistor and a ferrite; the ramp and ripple are modelled, not measured | Scope TP2 and TP3 together (B3) |
| Sensor range, clipping and polarity | SC4702 linear range about +/-72.5 mT vs a 68 mT (up to 75 mT) magnet; datasheet polarity wording is unclear | Bench a sample sensor under a Jade magnet through 1.2 mm FR4 (A5), then `steno-calib status` (B10) |
| Switch footprint and stack | Spacer height 1.30 (one reading) vs unknown (the other); peg holes 1.70 for 1.70 pegs (zero clearance); window press fit; stem margin only 0.10 mm | Caliper and fit tests (A1 to A4, `cad/ASSEMBLY.md` open questions 2, 3, 4, 6) |
| USB-C part and stock | USB4105-GF-A-060 has 0 stock at LCSC; 0.5 mm pitch is hard to hand-solder; the CAD cutout is sized for it | Order from a distributor with stock; `make cad` after the BOM change (C2) |
| MCU, mux and ferrite supply | STM32F723VET6 and SN74LV4051ADR have 0 stock at LCSC; C1017 returns no product at LCSC | Distributor stock check before ordering (`docs/shopping-list.md`) |
| LDO heat | +46 C at 0.65 W is a model | Touch and thermometer test after 10 minutes (B4) |
| Crystal load | 12 pF load caps are estimates | Probe start-up and frequency (B5) |
| Scan time | 64 us is arithmetic | Measure TP11 (B9) |
| Case | Plate edge held by tape only (farthest point 40 mm from a screw); bottom part heights are datasheet maxima | Test-fit (C3) |

Other firmware items not run on hardware are in `firmware/README.md` under "Hardware gate".

## License

GPL-3.0-or-later. See `LICENSE` and `NOTICE`.
