# steno-board

A custom one-piece ortholinear keyboard for steno and gaming. 76 keys, Hall-effect analog switches, Rust firmware, 8 kHz USB target. Everything is designed and scripted in this repository (layout, KiCad PCB, firmware, case CAD). **Nothing has been ordered, built or run on hardware yet.** The design is routed and checked (0 DRC violations, 0 unconnected); `docs/STATUS.md` says what is verified, what is open, and what the owner still has to decide.

## Features

- 76 keys on a flat, straight ortholinear grid, 19.29 mm pitch, no stagger. The four thumb keys (two pairs) are tilted 20 degrees. Flat black F5 caps (18.29 mm square, about 3.8 mm tall) with a uniform 1.0 mm gap.
- Gateron Low Profile Magnetic Jade switches (linear, 30 gf, 3.5 mm travel) read by one linear Hall sensor per key (Semiment SC4702SO-N-TR, PJSEMI AH49HSC as a fallback). Analog readout with per-key calibration and rapid trigger. Firmware features (all host-tested, none run on hardware): four live profiles (gaming, typing, steno, spare) with per-key actuation, release point and rapid trigger, changed over vendor HID without reflashing; SOCD resolution per key pair (neutral, last input wins, first input wins, depth wins); a read-only measurement mode and the `steno-bench` host tool for rest noise, travel sweeps, repeatability and polling checks; a USB DFU bootloader that asks the host for 500 mA; unused GPIOs parked in analog mode. Protocol: `firmware/docs/hid-profiles.md`; measuring: `firmware/docs/benchmarking.md`.
- STM32F723VET6 (Cortex-M7, 216 MHz, on-chip USB High-Speed PHY) running Rust firmware (embassy), 10 x 8:1 analog muxes into three ADCs, one full scan calculated at 48 us (not measured), NKRO, USB High-Speed with an 8 kHz polling target. The first flash and recovery without a working bootloader go through the chip's ROM loader: USB on the FS+ / FS- test pads TP13 / TP14 with a cut USB cable (not the USB-C, which is wired to the HS pins), or the ROM UART loader (TP15 / TP16), or SWD (J2).
- 4-layer PCB, 1.2 mm, black mask, all electronics on the underside (under the keys), only switches and standoffs on top. The board outline is a true offset of the keys: 2.5 mm to the nearest keycap, 2.0 mm beyond the key cells. USB-C (GCT USB4105-GF-A-060, LCSC C3025063, SMT contacts and 0.6 mm shield stakes that stay inside the board) at the back centre.
- Steno: the standard 22-key layout with the vowels on the four tilted thumb keys. Bottom row, left to right: `Ctrl  Super  Alt | Space  Enter | Del  Bksp | Alt  Fn  Ctrl  PgDn`. The Fn layer is grouped by hand and position: media and system keys stay on the F row, F13 to F24 on the number row; right hand: arrows on `H J K L` with Home and End above them and the browser toolbar (Back, Forward, Reload, Search, Web) directly below on `N M , . /`, zoom out and in on `[ ]`; left hand: transport (Rewind, Stop, Fast-forward, Eject, Record) on `Q` to `T`, apps (Mail, Files, Calculator, Task manager) on `Z` to `V`, and the modifiers on the home row (`A S D F` = Super Alt Ctrl Shift, `;` = Super: plain modifiers under Fn with no tap role), so any misc key can take any modifier from either hand. Tab, Esc, Space and the other keys stay transparent so combinations such as Alt+Tab keep working.
- No LEDs, no RGB, no hot-swap. Hand-solderable (0603/0805 passives, LQFP-100, SOIC-16, SOT-23); a partial JLC assembly is an open option (see `docs/shopping-list.md`).
- Case: a printable one-piece tray (two halves for a 180 mm bed) with an FR4 top plate that sits flush on the wall tops; 22 M2 posts through the plate, PCB and floor (two of them hidden in the gaps between the thumb keys). Overall height 20.05 mm with feet. Printed or machined: the CAD is built for printing; machining is a later option (`cad/README.md`).

## Specs

| Item | Value | Source |
|---|---|---|
| Keys, pitch | 76, 19.29 x 19.29 mm | `pcb/layout.json` |
| Key area | about 250.8 x 128.3 mm | `pcb/PLAN.md` |
| PCB | about 254.8 x 132.8 mm, 4 copper layers, 1.2 mm, 2.5 mm outline margin to the keycaps | `cad/out/summary.json`, `docs/STATUS.md` |
| Case | 259.4 x 137.4 x 6.95 mm tray, floor 1.6 mm, walls 2.0 mm | `cad/out/summary.json`, `cad/README.md` |
| Overall height | 20.05 mm cap top to the underside of the 1.0 mm feet (19.05 mm without feet) | `cad/ASSEMBLY.md` |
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
| `pcb/` | everything electrical; read `HANDOFF.md` first (current state, how to re-route), then `PLAN.md`; `BUILD-REPORT.md` is the design record (its 2-layer phase sections are history) |
| `pcb/layout.json` | every key position in mm, generated from `layout/layout.html` |
| `pcb/kicad/` | the KiCad 10 project: `steno.kicad_pcb` (routed 4-layer board), `steno.kicad_sch` (generated schematic), `plate.kicad_pcb`, `plate-outline.json`, `bom.csv` (source of truth for parts), `netlist.md`, `libhmk-analog.json` (mux and ADC table read by the firmware), DRC/ERC reports (may be older than the board: `make check` is current), `assembly-bottom.pdf`, `renders/`, `steno_fp.pretty/` (footprints) |
| `pcb/tools/` | Python generator, routing pipeline and checks: `generate.py` (placement), `route_all.sh` (the whole routing pipeline), `route.py`, `repair.py`, `strip_pad_vias.py`, `gnd_pad_vias.py`, `gnd_islands.py`, `finalize.py`, `plate.py`, `check_*.py`, `check_all.sh` (what `make check` runs) |
| `pcb/router/` | the Rust maze router (`steno-router`) used in the routing pipeline; build once with `cargo build --release` |
| `pcb/*.md` | `HANDOFF.md`, `PLAN.md`, `BUILD-REPORT.md` (design record, partly superseded), `design-review.md`, `review-2.md`, `sensor-alternatives.md`, `flush-back-notes.md` (historical records), `flush-back.patch` |
| `cad/` | 3D model of the keyboard and case: `src/` (build123d scripts), `step/`, `stl/`, `renders/`, `params.json`, `README.md`, `ASSEMBLY.md` (stack-up and open questions), `requirements.txt`; `out/` is scratch (git-ignored); `fab/` is the generated ready-to-send manufacturing folder from `make fabpack` (git-ignored, regenerate before use) |
| `firmware/` | Rust workspace: `common/` (host-tested logic), `board/` (STM32F723 glue, USB HS PHY), `app/` (keyboard firmware), `bootloader/` (USB DFU), `calib/` (the `steno-calib` host CLI: calibration, profiles, SOCD), `bench/` (the `steno-bench` measurement CLI), `tools/` (flash runner, udev rules), `docs/` (`hid-profiles.md`, `benchmarking.md`), `README.md`, `research.md`, `rust-feasibility.md` |
| `docs/` | `STATUS.md` (done, open, owner decisions, next commands), `shopping-list.md` (priced BOM, tiers, alternatives), `order/` (one ready-to-import CSV per shop: `lcsc.csv`, `mouser.csv`, `maxgaming.csv`, `spkeyboards.csv`, `st.csv`, `hardware.csv`; made by `pcb/tools/make_order_lists.py`), `bringup.md` (first power-up and measurements), `manufacturing.md` (what to request, from whom, in what order), `research-hardware-gates.md` (switch footprint, USB-C), `keycaps.md`, `SETUP.md` (tools) |
| `tests/` | repository-level tests that tie the PCB, CAD and firmware tables together: `make test` (52 tests, about 25 s) and `make test-all` (slow); see `tests/README.md` |
| `.github/workflows/` | `check.yml`: 5 jobs (`test`, `pcb`, `cad`, `firmware`, `slow`); the repository is private, the commits after `78e64fe` (2026-11-28, the last one on `origin`) are local and not pushed, and the workflow has not run on a real runner |
| `notes-private/`, `.claude/` | untracked local notes and tool state; not part of the repository |

## Quick start

Tools are listed in `docs/SETUP.md`. Run from the repository root.

```
make help        # list targets
make test        # 52 fast tests (about 25 s): layout, plate, BOM, key table, CAD report, pad wiring
make test-all    # adds check_all.sh, a full make cad rebuild and the firmware cargo test (many minutes)
make check       # every PCB check: DRC, ERC, plate DRC, USB pair, holes, nothing through the top, standoffs, outline margin, BOM vs board
make layout      # regenerate pcb/layout.json from layout/layout.html (node)
make fab         # write Gerbers and drills to pcb/fab/ (not committed; do not upload without a decision)
make fabpack     # the ready-to-send folder cad/fab/ with MANIFEST.md (needs make cad first; docs/manufacturing.md)
make cad         # build the 3D model and run its geometry checks (needs the venv in cad/README.md)
make print       # 1:1 layout print PDF
make outline     # outline drawing
make pcb         # WARNING: regenerates an UNROUTED board over pcb/kicad/steno.kicad_pcb; commit first, then pcb/tools/route_all.sh (pcb/HANDOFF.md)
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
cargo run -p steno-calib -- info          # calibrate | status | reset | bootloader | profile ... | socd ...
cargo run -p steno-bench -- --selftest    # measurement tool against a simulated board
```

## Build guide, in order

1. **Read the gates** (below) and `docs/bringup.md`. Do not order the PCB before the sample checks pass.
2. **Order the samples and the discovery board** (`docs/shopping-list.md`, "Quick answer"): about 20 Jade switches, 20 SC4702 sensors, 5 F5 caps, an STM32F723E-DISCO (no probe needed: the first flash goes over a cut USB cable on the FS+ / FS- pads).
3. **Run the checks in `docs/bringup.md` section A**: caliper the switch, spacer height and peg fit, cap fit, sensor swing and polarity, USB High-Speed on the discovery board. Fix `pcb/tools/generate.py` and rerun `make check` if the footprint needs to change.
4. **Re-read `pcb/kicad/bom.csv`** (the USB-C part is the GCT USB4105-GF-A-060, LCSC C3025063, 0 stock there). Re-run `make check`, `make cad` and `make fabpack`. The silk label must name a real commit: after committing any board change run `python3 pcb/tools/relabel.py`, `make check`, and commit the board (`docs/STATUS.md` 2.3).
5. **Order** (`docs/manufacturing.md`; nothing is uploaded without the owner's yes): `make fabpack` for `cad/fab/` (or `make fab` for the bare Gerbers), then the PCB (4 layers, 1.2 mm, green, stackup JLC04121H-7628, 0.3 mm vias) and the plate (2 layers, 1.2 mm, black) at JLCPCB in one cart, and the electronics (LCSC for almost everything, Mouser for the MCU and the USB-C): upload the files in `docs/order/`. Quote the unpriced items first.
6. **Solder order** (everything on the underside, then the switches from the top):
   1. Hot plate or hot air with paste: the STM32F723VET6 (LQFP-100), the USB-C receptacle (0.5 mm pitch), the 10 muxes. Check bridges under magnification.
   2. Power chain (PTC, TVS, LDO, ferrite, bulk caps), crystal and its caps, USBLC6, the MCU decoupling. Power up on a current-limited bench supply and run `docs/bringup.md` B1 to B5 **before** soldering the 76 sensor stages.
   3. The 76 SOT-23 sensors, their 2.2 k and 22 nF parts and 100 nF caps (per-key refs under each part on the silk).
   4. Switches last, from the top, with the plate fitted so the pegs and posts align.
7. **Flash**: first flash of the bootloader over a cut USB cable on TP1 / TP4 / TP13 / TP14 with PP1 bridged (no probe needed; `firmware/README.md`, "First time, over USB"; SWD on J2 also works), then `cargo fw-flash` over the USB-C for the app and every update after that.
8. **Calibrate**: `steno-calib info`, `calibrate`, `status` (a clipping margin near 0 means the sensor saturates at bottom-out).
9. **Assemble the case**: print the two halves (`cad/stl/`), glue the lap joint, fit the posts (22 x 3.0 mm M2 female-female standoffs, 22 x 1.30 mm spacers, M2x5 button head screws from the top, M2x3 countersunk screws from underneath), put the plate on with 0.15 mm film tape on the wall tops, add the 1.0 mm feet. `cad/ASSEMBLY.md` has the stack-up and the open questions.
10. **Keycaps**: start with a cheap blank set, move to F5 flat caps later (`docs/shopping-list.md`, "Alternatives").

## Where to buy (links)

One ready-to-import CSV per shop is in `docs/order/` (`lcsc.csv`, `mouser.csv`, `maxgaming.csv`, `spkeyboards.csv`, `st.csv`, `hardware.csv`; made by `pcb/tools/make_order_lists.py`). Prices and stock change daily: check them at the shop. Nothing is ordered for you.

| What | Where |
|---|---|
| Passives, regulator, ESD chip, TVS, PTC fuse, crystal, Hall sensors | LCSC, any part: `https://www.lcsc.com/product-detail/<C-number>.html` (numbers in `docs/order/lcsc.csv`) |
| Hall sensor SC4702SO-N-TR | https://www.lcsc.com/product-detail/C52993621.html |
| PTC fuse MF-NSMF075-2 (0.75 A, 6 V) | https://www.lcsc.com/product-detail/C89653.html |
| 25 MHz crystal YL 3S25000068 | https://www.lcsc.com/product-detail/C516567.html |
| STM32F723VET6 (Mouser) | https://www.mouser.com/c/?q=STM32F723VET6 |
| SN74LV4051ADR mux (LCSC; Mouser has none until 2027) | https://www.lcsc.com/product-detail/C128414.html |
| USB-C receptacle USB4105-GF-A-060 (Mouser) | https://www.mouser.com/c/?q=USB4105-GF-A-060 |
| Gateron Low Profile Magnetic Jade switches | https://us.maxgaming.com/us/switches/jade-low-profile-switch |
| The switch on the maker's site | https://www.gateron.com/products/gateron-low-profile-magnetic-jade-switch |
| Keycaps, design cap: SP Keyboards F15 flat (18.29 mm, thin) | https://spkeyboards.com/products/f15-profile-flat-keycaps |
| Keycaps, alternative: SP Keyboards F10 flat (taller, 8.4 mm) | https://spkeyboards.com/products/f10-profile-flat-keycaps |
| Keycaps, free: caps from your own old boards, only if 76 match: Cherry MX cross stem, 1u, base 18.29 mm or less, skirt that clears the switch housing, one uniform profile | none |
| Keycaps, cheapest: print your own (the flat cap model is part of the CAD; ask for the STL) | `cad/` |
| USB High-Speed test board STM32F723E-DISCO | https://estore.st.com |
| Fasteners, standoffs, spacers, feet | no verified source: see `docs/order/hardware.csv` |
| PCB and plate | JLCPCB: `cad/fab/pcb-gerbers.zip` and `cad/fab/plate-fr4-gerbers.zip` (see `docs/manufacturing.md`) |

## Tools you need

Fine-tip temperature-controlled soldering iron, thin solder, flux, solder wick, tweezers and a magnifier or microscope; a hot plate or hot-air station and a paste stencil are strongly advised for the MCU and USB-C. A multimeter, an oscilloscope (the VDD/VDDA check needs a scope), calipers, a spare USB cable to cut for the first flash (an SWD probe is optional), a USB-C cable, hex keys. On the computer: KiCad 10 (`kicad-cli`, python `pcbnew`), Python 3, Node.js, Rust (`thumbv7em-none-eabihf` target), `dfu-util`, `arm-none-eabi-objcopy` (or `llvm-objcopy`), `probe-rs` or `stm32flash` (optional), `rsvg-convert`, `uv` for the CAD venv. Full list: `docs/SETUP.md`.

## Open hardware gates

Each of these is untested. The measurement is in `docs/bringup.md` (A = before ordering, B = first board).

| Gate | Risk | How to verify |
|---|---|---|
| USB High-Speed on the F723 internal PHY, 8 kHz polling | The whole MCU choice depends on it; embassy's HS setup was bypassed with hand-written PHY code | DISCO board: `lsusb -t` shows 480M, report spacing 125 us (A7); again on the real board (B7, B8) |
| VDD vs VDDA at plug-in | VDDA (also the sensor supply) comes through a 0.47 ohm resistor and a ferrite; the ramp and ripple are modelled, not measured | Scope TP2 and TP3 together (B3) |
| Sensor range, clipping and polarity | SC4702 linear range about +/-72.5 mT vs a 68 mT (up to 75 mT) magnet; datasheet polarity wording is unclear | Bench a sample sensor under a Jade magnet through 1.2 mm FR4 (A5), then `steno-calib status` (B10) |
| Switch footprint and stack | Spacer height 1.30 (one reading) vs unknown (the other); peg holes 1.70 for 1.70 pegs (zero clearance); window press fit; stem margin only 0.10 mm | Caliper and fit tests (A1 to A4, `cad/ASSEMBLY.md` open questions 2, 3, 4, 6) |
| USB-C part and stock | USB4105-GF-A-060 has 0 stock at LCSC; 0.5 mm pitch is hard to hand-solder; the 0.6 mm shield stake length and the 3.31 mm height are unverified (nothing may poke out of the top: `pcb/tools/check_tht_tops.py`); the CAD cutout is sized for it | Order from a distributor with stock; measure a sample; `make cad` (C2) |
| MCU, mux and ferrite supply | STM32F723VET6 has 0 stock at LCSC (buy at Mouser); the SN74LV4051ADR is at LCSC but not at Mouser; the ferrite C1017 is listed on a 2026-11-29 search (check stock at upload) | Distributor stock check before ordering (`docs/shopping-list.md`) |
| LDO heat | +46 C at 0.65 W is a model | Touch and thermometer test after 10 minutes (B4) |
| Crystal load | 12 pF load caps are estimates | Probe start-up and frequency (B5) |
| Scan time | 48 us is arithmetic | Measure TP11 (B9) |
| Case | Plate edge held by tape only (farthest point 40 mm from a screw); bottom part heights are datasheet maxima | Test-fit (C3) |
| USB-C plug fit | The mouth sits 1.72 mm behind the wall face and a spec plug mates by 0.125 mm only; the board edge is 0.575 mm more overhung than GCT's drawing | Test your own cables on the first print (C2, `cad/ASSEMBLY.md` "USB-C plug fit") |
| Datasheet audit items | PTC F1 derates to 0.35 A at 60 C against about 250 mA load; crystal ESR 30 ohm (datasheet) vs 40 ohm (listing); the board draws about 250 mA before enumeration (USB 2.0: 100 mA) | Measure current and start-up on the first board (B2, B4, B5, B7) |

Other firmware items not run on hardware are in `firmware/README.md` under "Hardware gate". The full list of open numbers (the -060 stake length, the spacer reading, the 0.50 mm post clearance, the vias in pads, the +3V3 feed width, the datasheet-audit items, the firmware items and more), the owner decisions and the exact next commands are in `docs/STATUS.md`; each open item is listed there once.

## Documentation index

| Where | What |
|---|---|
| `docs/STATUS.md` | start here: done and verified (with the command), open items, owner decisions, next commands |
| `docs/CHANGELOG.md` | what changed from the first routed board to now, by day |
| `docs/SETUP.md` | tools to install |
| `docs/shopping-list.md` | priced parts list, tiers, alternatives |
| `docs/bringup.md` | validation plan: before ordering (A), first board (B), mechanical (C), stop conditions |
| `docs/manufacturing.md` | what to request from which vendor, file formats, inspection, risks |
| `docs/research-hardware-gates.md` | switch footprint and USB-C part research |
| `docs/keycaps.md` | keycap research and decision |
| `tests/README.md` | what `make test` and `make test-all` check |
| `pcb/HANDOFF.md` | PCB current state, commands, how to re-route, lessons |
| `pcb/PLAN.md` | settled decisions and open questions |
| `pcb/BUILD-REPORT.md` | design record with sources and numbers (partly superseded: 2-layer phases) |
| `pcb/design-review.md`, `pcb/review-2.md`, `pcb/sensor-alternatives.md`, `pcb/flush-back-notes.md` | historical records |
| `pcb/kicad/netlist.md` | generated netlist |
| `pcb/router/README.md` | the Rust maze router |
| `cad/README.md` | the 3D model and case: how to run, design |
| `cad/ASSEMBLY.md` | stack-up, parameters, options, open questions |
| `cad/fab/MANIFEST.md`, `cad/fab/BOM-CPL-NOTE.md` | generated by `make fabpack`; not in git |
| `firmware/README.md` | firmware layout, build, flash, recovery, calibrate, hardware gate |
| `firmware/docs/hid-profiles.md` | vendor HID protocol: profiles, SOCD |
| `firmware/docs/benchmarking.md` | measurement mode, `steno-bench`, test protocols |
| `firmware/rust-feasibility.md` | why STM32F723 + Rust (the earlier vendor research notes are kept in the untracked `notes-private/`) |

## License

GPL-3.0-or-later. See `LICENSE` and `NOTICE`.
