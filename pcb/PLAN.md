# Steno board PCB plan

Source of truth for key positions: `layout.json` (generated from `../layout/layout.html` by `node tools/export-layout.js`, `make layout`; rerun after any layout change). Current state and commands: `HANDOFF.md`. What is verified and open: `../docs/STATUS.md`.

## Settled
- 76 keys, 19.29 x 19.29 mm pitch (from `layout.json`; F5 caps 18.29 mm, 1.0 mm gap), 250.8 x 128.3 mm key area, flat, 4 thumb keys rotated 20 degrees (T1..T4 in `layout.json`).
- Analog magnetic sensing with a linear Hall sensor (Semiment SC4702SO, fallback PJSEMI AH49HSC), no diode matrix. No RGB, no LEDs. All-black PCB (black mask, ENIG).
- One piece, USB-C, 8 kHz polling target (needs USB High-Speed), full NKRO.
- Switch: Gateron Low Profile Magnetic Jade (30 gf, 3.5 mm travel), real footprint from the spec sheet.
- MCU STM32F723VET6 (LQFP-100, on-chip USB HS PHY) with Rust firmware (embassy); 10 x SN74LV4051A 8:1 muxes (SOIC-16), 3 shared selects (`BUILD-REPORT.md` sections 1-2).
- **4 copper layers, 1.2 mm** (F.Cu, In1 GND, In2 +3V3A, B.Cu). 2 layers were routable only with the electronics in a back strip; with the electronics under the keys 4 layers are needed.
- **All electronics under the keys, on the underside** (0603/0805 passives, SOT-23, SOIC-16, SOT-223, LQFP-100, hand-solderable), only the 76 switches and the standoffs on top. Nothing may protrude through the top (`tools/check_tht_tops.py`).
- **Outline**: a true offset of the key silhouette, 2.5 mm from the nearest keycap (2.0 mm beyond the key cells), about 254.8 x 132.8 mm; pockets beside the thumb pairs and the V between the middle thumbs filled in; USB-C centred on the back edge.
- **USB-C**: GCT USB4105-GF-A-060 (LCSC C3025063): 16 SMT contacts and 0.6 mm shield stakes that stay inside the board (the USB4085 it replaced pushed its tails up under the R1C7 switch).
- **Mounting**: 21 M2 holes (two hidden in the T1/T2 and T3/T4 gaps), plate and PCB share them.
- **Flashing**: the first flash and recovery use the chip's ROM USB loader on the FS+ / FS- test pads TP13 / TP14 (PA12 / PA11) with a cut USB cable and PP1 bridged (the USB-C is on the HS pins, so it cannot do this); alternatives are the SWD pad row J2 and the ROM UART loader on TP15 / TP16. BOOT0 and NRST pad pairs are PP1 and PP2.

## Open
Tracked with how to verify in `../docs/STATUS.md` (section 2) and `../docs/bringup.md`. In short:
1. Switch dimensions from a sample: spacer 1.30 vs the other drawing reading, peg-hole fit, stem height, window fit.
2. Hall sensor against that switch's magnet: field, clipping, polarity.
3. USB High-Speed on the F723 internal PHY at 8 kHz (discovery board first).
4. USB4105-GF-A-060 stake length and height, stock, hand-soldering.
5. Via-in-pad on the 0603/0805 pads (plugged or not), +3V3 feed width, VDDA ramp, pin-100 decoupling, crystal surroundings.
6. Fab choice, JLC DFM and impedance check, assembly split: owner decisions, `../docs/STATUS.md` section 3.

## Build steps (history, all done except the order)
1. Research, BOM with LCSC part numbers and datasheet links, block diagram (`research.md`, `BUILD-REPORT.md`).
2. KiCad project from a Python generator (`tools/generate.py`) so the layout can be regenerated.
3. Route (`tools/route_all.sh`), then `kicad-cli pcb drc` to 0 violations / 0 unconnected and ERC to 0: done.
4. Gerbers, drill, renders: `make fab`, `make fabpack` (`../docs/manufacturing.md`). BOM: `kicad/bom.csv`; a pick-and-place file is not generated yet (`cad/fab/BOM-CPL-NOTE.md`).
5. Report what was verified (DRC, ERC, the check scripts) and what was only read (datasheet pin maps, footprint dimensions): `../docs/STATUS.md`.

## Needs from the human
- KiCad 10 installed (`sudo pacman -S kicad`), once.
- Approval before anything is ordered or uploaded. Nothing is ordered or paid for by an agent.

## Routing tools
- `tools/route_all.sh` is the whole pipeline (scripted copper, Rust router, Freerouting for the bulk, repair, plane fix, finalize, DRC); how to run it and how to set up the Freerouting jar and Java 25 runtime: `HANDOFF.md` section 3. The Rust router: `router/README.md`.
