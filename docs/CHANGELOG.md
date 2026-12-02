# Changelog

From the first routed board (2026-11-27) to now, by day, newest first. Numbers are from the commits and from re-running the checks on 2026-11-29; current status and open items are in `STATUS.md`. Nothing has been ordered or built. The commits after `78e64fe` (2026-11-28) are local only; the repository is private and nothing is pushed without the owner's yes.

## 2026-12-01

- Fewer bends: the polish pass now re-chooses every run of segments between fixed points (`route_polish.py` `rechain`) for the fewest segments (a shortest-path search over the run's own vertices, 0/45/90 only, roomy 0.2 mm clearance, clear of holes and own-net vias, T-junctions and pad crossings pinned); a `weld` step joins overlapping ends first. 3260 -> 2769 segments (-15 %), acute bends 1 -> 0 off-pad aside, 0 odd angles. Two latent bugs fixed on the way: pcbnew's `GetStart()/GetEnd()/GetPosition()` return live references (saved values followed the move, so "revert" did nothing; `spec_fix.cp()` copies), and `spec_fix.centre_dir` pushed two too-close tracks toward each other.
- Tiny segments: `rechain` re-checked even the segments it keeps at 0.2 mm, so a pad-side segment that already sat closer than that (a pinned one) walled off the whole run: the staircases of 0.1 mm steps next to pads stayed. Kept segments now always count (their copper is already there), and two-segment runs with a jog are looked at too; the USB pair is skipped (it is length-matched by `route_usb.py`). 2769 -> 2428 segments, segments under 0.2 mm 359 -> 137 (the rest are pad-to-via stubs and dodges around other copper), DRC 0, spec 0, `check_all.sh` passes; gates in `tests/test_route_polish.py` tightened (new metric `segments_0.01_to_0.2mm`). Tried 0.15 mm in non-analog nets: 16 fewer jogs but two clearance errors next to the analog net, dropped.
- Pre-route order: mux outputs, then NRST on its own, then +3V3, then the crystal and the rest (with the crystal first the Rust router never closed NRST).
- 3D models: `pcb/tools/fetch_3d_models.sh` downloads the ~15 KiCad library models the board uses (no 3 GB package); `attach_3d_models.py` gives the switch (from Gateron's datasheet drawing: no manufacturer STEP exists) and the standoffs a model, so KiCad's 3D viewer shows the whole board. The CAD swaps the box stand-ins of the underside parts for the real models in the assembly STEP.
- Silkscreen: `pcb/tools/silk.py` (+ `tests/test_silk.py`, in `check_all.sh`). The fab says text under 1.0 mm high is unidentifiable; the board had 0.8 / 0.9 mm labels. All bottom labels are now 1.0 mm / 0.16 mm, placed on the nearest free spot (not on pads, holes, outlines, the edge or each other), every switch has its key name (R3C8 ...), every test pad its net name, top silk (under the plate) is off. 8 crowded MCU-cluster passives stay unlabelled (named in the assembly drawing). DRC silk rule raised to 1.0 mm (`pcb/fab_spec.json` "silkscreen").
- KiCad 3D viewer: `kicad-library-3d` installed (the standard parts show), the switch is coloured (clear top over teal base), every switch carries its white stem and black keycap, and `make showcase` writes `pcb/kicad/steno-showcase.kicad_pcb` (git-ignored copy, not for the fab) with the top plate, the case (off by default) and the hardware as extra 3D-only footprints. The coloured models in `pcb/kicad/3d/` are made from the assembly STEP by `cad/src/kicad_models.py` (20 s; the full CAD rebuild needs 7.5 GB, which a low-memory guard on this machine kills). `tests/test_3d_models.py`.
- CAD: underside parts and the USB-C in `steno-board-assembly.step` are KiCad's real models (365 placed, 0 rejected, each checked against its footprint box); `cad/steno-board.sc` regenerated headless from it (152 joints, study, colours).
- Pipeline (`route_all.sh`), tried from a freshly generated unrouted board (`IN=...`): pre-route order is now mux outputs, NRST, crystal, +3V3, the rest (every local net closes); the Freerouting retry works (it died with exit 127 after the `cd`); `generate.py` writes the house 0.15 mm Default clearance into the project (it wrote 0.16 mm, so KiCad flagged clean routing and `repair.py` tore it up). Result of two from-scratch runs: spec 0 violations in one and 2 in the other, 1 and 5 nets left open, 2708-2780 segments: Freerouting is not deterministic, so a from-scratch run is not guaranteed clean and the committed board (hand-closed, polished) stays the reference.
- Gerbers changed again: re-upload the PCB zip.

## 2026-11-30

- PCB: the copper was re-routed to a stated spec. `pcb/fab_spec.json` holds the fab's minimum (0.09 mm track/space, source in the file) and the house spec used for this board (0.15 mm clearance and track width, via pad 0.5 mm, copper to hole 0.25 mm, edge 0.30 mm), with one documented exception: 0.127 mm inside the named rule area `mcu_escape` around the LQFP-100 (the pins are 0.2 mm apart). The old routing broke the house spec in 139 places (130 clearance); the new one has 0.
- New `pcb/tools/check_spec.py` (in `check_all.sh`), `pcb/tools/spec_fix.py` (nudges violations out), `pcb/tools/route_quality.py` (numbers for comparing routings). Tests: `tests/test_fab_spec.py` (synthetic boards with copper far too close must fail: negative controls; fixer; real board) and `tests/test_router_import.py` (router import regressions: dangling vias, open ends, kept rules). Router fixes: single-layer vias no longer cascade-delete, DRC rules carry through every stage, pre-route order MUX outputs, +3V3, then crystal/reset.
- Polish pass `pcb/tools/route_polish.py` (also the last routing step): 127 odd-angle segments straightened to 0/45/90, 70 stubs and 2 duplicate segments deleted, 3 vias moved out of SMD pads, tiny jogs collapsed; every change is checked against the spec and refused if it would put copper too close. Tests: `tests/test_route_polish.py` (negative control: blocked bends stay), `tests/test_pcb_performance.py` (decoupling-cap GND vias within 1.5 mm, no via in a pad, house widths and via sizes, GND plane above 80 % coverage).
- Gerbers changed: re-upload the PCB files to the fab; the quote and cart need the new zip.

## 2026-11-29 (evening)

- PCB: the last two vias that sat in SMD pads (LDO GND, MCU pin 49) moved beside their pads with short stubs; DRC 0/0.
- 22nd standoff (H22, beside the USB-C, mirrors H2): the connector sits between two holes about 13 mm either side (was 12.8 mm to one side and 48 mm to the other). Plate, CAD, order lists (22 standoffs / spacers / screws) and docs updated. Branch `upgrades`.
- Plate: white guide line on the underside at the inner face of the case wall (`pcb/tools/plate.py`), for aiming glue.
- Order lists (`docs/order/`): one CSV per shop, no backups, extras only on cheap parts; `digikey.csv` removed; mux on LCSC (Mouser has none until 2027).
- BOM: PTC 0.75 A MF-NSMF075-2 (C89653), crystal YL 3S25000068 (C516567).
- PCB: every via is 0.3 mm drill or larger (JLC standard option, no precision-via surcharge): `pcb/tools/upsize_small_vias.py`.
- JLCPCB cart set up: PCB (green, 1.2 mm, stackup 7628) + plate (black, 1.2 mm) together.

## 2026-11-29

- **Board, final**: no vias inside SMD pads (router rule, `strip_pad_vias.py`; vias centred in a pad 39 -> 3, all GND: U301 pad 1, MCU pads 49 and 99). `route_all.sh` strips pad vias, adds GND stubs (`gnd_pad_vias.py`), builds the In2 GND islands (`gnd_islands.py`) and retries Freerouting up to 3 times when nets stay open. Standoff keep-out: tracks and vias 1.6 mm from each hole centre. 2669 track segments, 723 vias, 0 DRC / 0 unconnected, ERC 0. Label `gec366e2`.
- **Flashing**: FS+ / FS- pads (TP13 / TP14, PA12 / PA11) are back, so the first flash and recovery go over a cut USB cable with the chip's ROM loader; no probe needed. Pad, net and pin wiring is tested (`tests/test_pcb_pads.py`).
- **Firmware fixes** (audit; 200 host tests, was 196): the Fn media key no longer freezes keyboard reports, instruction cache on, boot-key read waits 500 us for the key's RC filter, remote wakeup, mux settle 3 -> 1 us (scan 64 -> 48 us calculated), ADC DMA buffer in SRAM1, `flash.sh` accepts only the 320 KB app region, firmware key numbers follow `layout.json` order (10 thumb and bottom-row keys were on the wrong sensor). Still open: scan not tied to USB SOF, the 128 KB profile sector stalls a save for up to about 2 s, suspend current cannot meet 2.5 mA, bring-up checks.
- **Datasheet audit** (ST DS11853 Rev 8, TI SCLS428K, GCT USB4105, AP2114, Bourns, SC4702): no blockers; eight items to verify on the first board (PTC derating, crystal ESR, HS PHY, USB4105 board edge, decoupling distances, TVS clamp, filter-cap text, pre-enumeration current). See `STATUS.md` 2.1, 2.2.
- **CAD**: USB-C plug pocket in the back wall (12.6 x 5.75 x 1.4 mm, on by default), plug mating checks, `USB_POCKET_OPEN_BOTTOM` option; the mouth is 1.72 mm behind the wall face and a spec plug mates by 0.125 mm. Report: 49 PASS, 0 FAIL, 3 WARN, 6 INFO. Generated plate, STEP, STL, renders, PDF and print outputs are byte-identical on rerun (checked with `git status` after each).
- **Tests and CI**: `make test` (52 tests, about 25 s) and `make test-all`; `check.yml` has 5 jobs (`test`, `pcb`, `cad`, `firmware`, `slow`), not run anywhere yet.
- **Docs**: every count re-derived from the files; `STATUS.md` lists each open item once with how to verify it.

## 2026-11-28

- **Board**: 4 copper layers, electronics moved under the keys (underside), outline a true offset of the keys (now 2.5 mm to the caps), 21 standoffs, USB-C changed to the GCT USB4105-GF-A-060 so nothing pokes through the top, real Gateron Jade footprint (71 switches turned 180 degrees, 5 not). Routed with the new Rust maze router and `route_all.sh`: 0 DRC / 0 unconnected.
- **CAD**: parametric model in `cad/src`, tray case on the plate outline with a flush plate, thinner stack (3.0 mm standoffs, countersunk bottom screws, 1.0 mm feet: 22.05 -> 20.05 mm), fab pack export (`make fabpack`).
- **Firmware**: live profiles (4 slots) and SOCD, measurement mode (protocol 3), `steno-bench`, bootloader asks for 500 mA, unused GPIOs parked in analog mode.
- **Docs**: README, shopping list with prices, bring-up plan, manufacturing guide, `STATUS.md`.

## 2026-11-27

- First routed board: 2 layers, 256.8 x 145.6 mm with a back strip for the electronics, 19.29 mm pitch for the F5 flat caps, STM32F723 with the internal HS PHY, review-2 fixes (REXT, crystal, LDO copper, BOOT0 / NRST, X7R filter caps, SWD row), LDO thermal model.
- Rust firmware workspace (`common`, `board`, `app`, `bootloader`, `calib`) with host tests; first parametric CAD.
- Keycap research and decision (SP Keyboards F5), `make check`, BOM check, setup docs.
