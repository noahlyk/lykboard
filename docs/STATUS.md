# Status: what is done, what is open, what the owner decides

Last full re-verification: 2026-11-29 on commit `a6c8d90` (later commits that only touch docs do not change these results). Nothing is ordered, uploaded or built. The board has never been powered and the firmware has never run on hardware. Everything marked "verified" below means a script or tool run on this checkout; "read" means taken from a datasheet or drawing and not measured.

Run from the repository root unless a path says otherwise. `TMPDIR=~/.cache/tmp` keeps scratch off the RAM-backed `/tmp`.

## 1. Done and verified

| Claim | Verify with | Result on this commit |
|---|---|---|
| 4 copper layers (F.Cu, In1 GND plane, In2 +3V3A plane with GND islands under the USB pair, B.Cu), 1.2 mm, about 254.8 x 132.8 mm, 76 keys, 21 standoff holes | `make check` (prints `DRC`, `Outline margin`, `Standoffs`), `cad/out/summary.json` | DRC 0 violations / 0 unconnected (4 USB-C pad-under-switch notes allowed by the checker), ERC 0, plate DRC 0 |
| Outline is 2.50 mm from every keycap (2.00 mm beyond the key cells) | `python3 -I pcb/tools/check_outline.py` | `outline margin ok: 2.50-2.74 mm` (the upper end is inside the 1 mm fillets) |
| All electronics on the underside, only switches and standoffs on top | `make cad` (check `PCB layers / parts on the underside`) | 384 parts on the bottom, 0 on the top (top side = 76 switches + 21 standoffs) |
| Nothing pokes out of the PCB top (USB-C stakes included) | `python3 -I pcb/tools/check_tht_tops.py`, `make cad` (`USB-C leads above the PCB`) | 0 protrusion; J1 is allowed only with the stated 0.6 mm stake length, see 2.1 |
| USB pair length match and coupling | `python3 -I pcb/tools/check_usb.py` | `all USB pair checks passed` (length match, coupling, reference plane); the 90 ohm figure is calculated, not measured |
| No bottom part sits under a switch hole, standoffs spaced and clear | `check_bottom.py`, `check_standoffs.py` (both in `make check`) | 0 hits, 0 violations (nearest-neighbour 19.5 to 40.7 mm) |
| BOM matches the board | `python3 -I pcb/tools/check_bom.py` | passed. Known gap: ferrite FB1 `C1017` is not listed at LCSC, pick another part before ordering |
| Case and stack: 21 posts, thinner stack (3.0 mm lower standoff + 1.30 spacer, M2x5 button top screws, countersunk M2x3 bottom screws, 1.0 mm feet), 20.05 mm total | `make cad` (needs the venv in `cad/README.md`; writes `cad/out/check-report.txt`) | 48 PASS, 0 FAIL, 2 WARN, 6 INFO (WARN: peg fit, spacer reading; both listed in 2) |
| Routing pipeline is reproducible | see 4 (route_all.sh); the committed board was produced by it | board has 2580 track segments and 715 vias, ratsnest 0 |
| Fab pack | `make fabpack` after `make cad` | writes `cad/fab/` (git-ignored) with `MANIFEST.md` (SHA-256 of every file). The `MANIFEST.md` of a pack records the commit it was made from and says `+ uncommitted changes` if the tree was dirty: **regenerate on a clean tree at the commit you order from** |
| Firmware host tests and lints | `cd firmware && cargo test && cargo clippy --all-targets -- -D warnings && cargo fw-clippy` | 2026-11-29: `cargo test` 196 passed / 0 failed, host clippy and `cargo fw-clippy` clean, `cargo fmt --all --check` clean, release build of app and bootloader links |
| Firmware features merged: live profiles (4 slots), SOCD (8 pairs per slot), measurement mode (protocol 3), `steno-bench`, bootloader asks for 500 mA, unused GPIOs parked in analog mode, recovery by SWD or the ROM UART bootloader | `firmware/README.md`, `firmware/docs/hid-profiles.md`, `firmware/docs/benchmarking.md`; `cargo run -p steno-bench -- --selftest` | host-tested against a simulated board only |
| First flash and recovery over a plain USB cable (the chip's ROM USB loader only listens on PA11/PA12, so FS+ / FS- test pads TP13 / TP14 carry them; the USB-C is on the HS pins PB14/PB15) | `firmware/README.md` "First time, over USB" | cut USB cable on TP1 / TP4 / TP13 / TP14 with PP1 bridged, `dfu-util`; also SWD via J2 or the ROM UART loader (TP15 RX, TP16 TX); none run on a board |

Counts that depend on the counting method (read this before quoting them): vias placed inside SMD pads are **39** of the 715 by a pcbnew hit test of the via centre against SMD pad shapes (this count was 31 on the previous board; a looser rule such as any via within 0.25 mm of a pad's bounding box gives more, so the number depends on the definition: recount with the rule you care about before quoting it). The board setup does not ask for plugged, filled or capped vias; see the via-in-pad row in 2.2.

## 2. Open: unverified numbers and hardware gates

### 2.1 Mechanical and part numbers (cheap, do first; none needs the PCB)

| Item | Why it is open | How to verify |
|---|---|---|
| USB4105-GF-A-060 shield stake length 0.6 mm | Taken from a distributor listing; the GCT drawing for the -060 was not confirmed. If longer than the 1.2 mm board minus mask, a stake would poke through the top under the R1C7 switch | Read GCT's drawing; with a sample measure the stake with calipers. `python3 -I pcb/tools/check_tht_tops.py` has the number in `ALLOWED` |
| USB-C height 3.31 mm | Datasheet maximum, no 3D model | Caliper the sample; rerun `make cad`. The floor pocket leaves only 0.79 mm of floor under it |
| Peg holes 1.70 for 1.70 +-0.05 pegs | Line to line, up to 0.025 mm interference per side | Test-fit a sample switch (`docs/bringup.md` A3); if tight, set the NPTH holes to 1.75 in the footprint (`pcb/tools/generate.py`) and rerun `make check` |
| Spacer 1.30 mm vs the other drawing reading | 1.30 = 2.50 - 1.20 assumes the 1.20 board in Gateron's section is the PCB and the case bottom rests on it; the sheet also gives 1.20 as latch to shoulder | Switch clipped into a 1.2 mm plate on a 1.2 mm scrap board; measure board top to plate top (`docs/bringup.md` A2). Trim with 0.3 mm washers |
| 0.50 mm post clearance under a 3.0 mm standoff | The switch post ends 2.50 below the PCB; 0.50 mm air is the minimum, 0.45 mm worst case with +0.05 post tolerance | Caliper the post length on a sample; if short, use a 3.5 mm standoff (costs 0.5 mm of height) |
| Stem height 3.6 mm, bottom-out margin 0.10 mm | Scaled off a drawing, +-0.2 mm; the margin may be negative | Measure stem top to housing on a sample (`docs/bringup.md` A4) |
| Switch body 14.00 +-0.05 in a 14.00 +0.05 / -0.02 window | Possible 0.035 mm press fit per side; an FR4 plate is routed to +-0.2 mm | Fit all samples in the plate before ordering more (`docs/manufacturing.md` section 3) |
| Plate edge held by tape only | Farthest edge point is 40.2 mm from a screw | Test-fit with real tape (`docs/bringup.md` C) |
| Sensor side of the switch | The Hall sensor sits 4.30 mm from the switch centre; which side (logo side or the other) is read from the drawing, so 71 switches are modelled turned 180 degrees and 5 (R1C7, T1 to T4) not | Look at a sample switch against a board (`docs/bringup.md` A1) |
| Case and part assumptions | Bottom part heights are datasheet maxima (no 3D models); standoff hex size 3.5 mm across flats (tightest 0.43 mm to the PP1 pads); feet are 6 pads 1.0 mm high; the film tape product and bond; the 0.8 / 1.0 mm lap joint printing | Test-fit print with real standoffs, tape and feet (`docs/bringup.md` C, `cad/ASSEMBLY.md` open question 8) |
| F5 cap: black blank availability, price, stem fit, skirt clearance | Not seen on a real Jade; SP Keyboards pages could not be fetched | Order 5 caps with the samples (`docs/bringup.md` A4, `docs/keycaps.md`) |

### 2.2 Electrical gates (need the board or the discovery board)

| Gate | How to verify |
|---|---|
| USB High-Speed on the F723 internal PHY, 8 kHz | STM32F723E-DISCO: `lsusb -t` shows 480M, reports 125 us apart (`docs/bringup.md` A7), again on the board (B7, B8). The whole MCU choice depends on it |
| VDDA ramp | Scope TP2 (VDD) and TP3 (VDDA) together at plug-in; VDDA must not exceed VDD by more than a diode drop (B3). VDDA is also the sensor supply, behind 0.47 ohm and a ferrite; the ramp is modelled, not measured |
| Pin-100 decoupling | VDD pin 100 is fed by C320 (100 nF) in the NE corner through a short +3V3 link; check the supply at that pin on the scope during the first scan, and for resets under load (B3, B9) |
| +3V3 feed width 0.2 mm | The +3V3 routing to the MCU is 0.15 to 0.2 mm wide tracks (counted from the board; +3V3A tracks are 0.25 to 0.4 mm) because In2 is the +3V3A plane, not +3V3. Estimated drop is small at about 0.23 A typical, not measured: compare TP2 against the MCU VDD pins under full scan load (B2, B9) |
| No In2 GND island under the crystal | In2 is the +3V3A plane with GND islands only under the USB pair; the crystal area has no GND island on In2 (In1 is the solid GND reference). Not simulated. Check start-up, amplitude and frequency (B5); the 12 pF load caps are estimates |
| Vias in SMD pads (39 by the hit test in section 1; more by looser rules), no plugged vias | On bottom-side 0603/0805 pads, solder can wick down an open via. Ask the fab whether via-in-pad needs filled and capped vias (extra cost) or tented; inspect the first board's pads under magnification. Count method: see the note in section 1 |
| Sensor range, clipping, polarity | SC4702 (+-72.5 mT linear) under a Jade magnet through 1.2 mm FR4 (`docs/bringup.md` A5), then `steno-calib status` (B10) |
| LDO heat | +46 C open air at 0.65 W is a model; thermometer after 10 minutes at full scan (B4) |
| Scan time 64 us | Arithmetic; measure TP11 (B9) |
| Firmware items | The list in `firmware/README.md` "Hardware gate" (12 items, including flash stall, profile page, measurement mode). Also unverified there: the `probe-rs` chip name `STM32F723VETx`, and the flash sector sizes against the RM0431 PDF (taken from stm32-metapac) |

### 2.3 Board bookkeeping

- The silkscreen label is `steno-board rev 2 g<hash>`; it must name a real commit without `.dirty` (read it with pcbnew or on the silk). After committing any board change run `python3 pcb/tools/relabel.py`, `make check`, and commit the board.
- `pcb/kicad/drc-report.txt` is from the current board; it lists 5 raw notes (4 USB-C pad-under-switch notes and 1 library-footprint mismatch warning), which `check_drc.py` allows by design, so it differs from the "0 violations" that `make check` prints. `pcb/kicad/erc-report.txt` is older (2026-11-28, before the FS+ / FS- pads); `make check` is the current ERC.
- `cad/fab/` is generated and git-ignored: run `make cad` then `make fabpack` after the final board commit and check its `MANIFEST.md` before any upload.

### 2.4 Prices, stock and vendor facts

None of these are verified live except the LCSC lines marked LIVE in `docs/shopping-list.md`: Mouser, DigiKey, SP Keyboards, kit and Pinecil prices are snapshots; there is no price at all for the PCB, plate, shipping, duty, print services or feet. The vendor limits in `docs/manufacturing.md` were read from vendor pages on 2026-11-28. Get live quotes before treating any total as a budget.

## 3. Owner decisions

| Decision | Recommendation |
|---|---|
| May the Gerber pack go to JLCPCB (quote and order)? | Yes, but only after the sample checks in `docs/bringup.md` A1 to A9 pass and the label is refreshed; upload exactly the files in `cad/fab/MANIFEST.md` and record the SHA-256 |
| Partial assembly at the fab (SMT only: MCU, muxes, passives), switches and USB-C by hand? | No for board 1: a hand-built first board lets you power the chain and check B1 to B5 before 76 sensors are on it. Revisit for a second board (`cad/fab/BOM-CPL-NOTE.md`) |
| Case process: home FDM two halves, MJF nylon, or CNC? | Home FDM fit print of one half first, then MJF PA12 for the final; MJF shrink (+-0.4 %) is the risk for the 0.3 mm PCB gap (`docs/manufacturing.md` 3b) |
| Plate material: FR4 from the PCB fab or metal? | FR4 as a fit test first (cheapest, same order as the PCB); go to laser-cut metal only if the 14.00 windows fail the fit |
| Keycaps: F5 flat caps now or a cheap blank set first? | Cheap blank set first; the F5 stem fit on the Jade is unverified until a sample cap is pressed on (`docs/keycaps.md`) |
| Flash-save stall: `SaveProfile` erases a 128 KB sector, USB and keys are dead for up to about 2 s | Accept it (saving is rare, only on an explicit command); measure it on the board before deciding on a smaller profile sector |
| Boot-slot semantics: the slot active at `SaveProfile` becomes the boot slot (`firmware/docs/hid-profiles.md`) | Keep it (no separate boot-slot command); `typing` stays the fallback when the page is invalid |
| USB-C part: GCT USB4105-GF-A-060 has 0 stock at LCSC | Buy 3 from Mouser or DigiKey; the XKB clone is the cheap fallback only after measuring its stakes |

## 4. Exact next commands

```
# 1. Sample checks, no PCB needed: order the parts in docs/shopping-list.md "Quick answer", then follow docs/bringup.md section A.

# 2. Re-verify everything on the commit you are about to send (from the repo root)
TMPDIR=~/.cache/tmp make check
make cad                      # venv: cad/README.md; writes cad/out/check-report.txt
make fabpack                  # writes cad/fab/ and MANIFEST.md; nothing is uploaded

# 3. Only if the board must be regenerated and re-routed (make pcb overwrites the routed board: commit first)
make pcb
(cd pcb/router && cargo build --release)
nice -n 10 pcb/tools/route_all.sh ~/.cache/steno-route    # result: ~/.cache/steno-route/final.kicad_pcb, DRC summary in drc.log (several minutes; needs the Freerouting jar and JRE 25, see `pcb/HANDOFF.md`)
# copy final.kicad_pcb to pcb/kicad/steno.kicad_pcb, then:
python3 pcb/tools/relabel.py && TMPDIR=~/.cache/tmp make check

# 4. Firmware (from firmware/)
CARGO_BUILD_JOBS=4 nice -n 10 cargo test
CARGO_BUILD_JOBS=4 nice -n 10 cargo fw-clippy
```
