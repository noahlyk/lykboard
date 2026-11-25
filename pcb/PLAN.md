# Steno board PCB plan

Source of truth for key positions: `layout.json` (generated from `../layout/layout.html` by `node tools/export-layout.js`; rerun after any layout change).

## Settled
- 76 keys, 18 x 18 mm pitch, 234 x 119.6 mm key area, flat, 4 thumb keys rotated 20 degrees (T1..T4 in layout.json).
- Analog magnetic sensing with a linear Hall sensor (Semiment SC4702SO, fallback PJSEMI AH49HSC), no diode matrix. No RGB, no LEDs. All-black PCB.
- One piece, USB-C, 8 kHz polling target (needs USB High-Speed), full NKRO.
- Switch force 30 g target, 35 g acceptable.
- MCU AT32F405RCT7 (LQFP64) with libhmk firmware; 10 x SN74LV4051A 8:1 muxes (SOIC-16), 3 shared selects (BUILD-REPORT sections 1-2).
- Whole board hand-soldered: all parts on the bottom, switches only on top, leaded packages, 0805/0603 passives.
- Board: tight rectangle around the key area (rim 1.5 mm) plus a back strip with all the electronics (237.0 x 136.7 mm), USB-C centred on the back edge. 2 copper layers by default (1.2 mm; 1.6 mm and 4 layers selectable).

## Open (research.md decides)
1. Switch: exact part, footprint, stem, black blank keycaps. Lead: Gateron Low Profile Magnetic Jade.
2. Confirm the Hall sensor (SC4702SO) against that switch's magnet (field, clipping, polarity).
3. MCU with USB High-Speed (STM32F723/F733 class) and firmware stack.
4. Scan: analog muxes plus ADC, sized for the whole board per 125 us.
5. USB-C, HS-rated ESD, 2-layer stackup (4 selectable), JLCPCB parts.

## Build steps (agent)
1. Read `research.md`, write a BOM with LCSC/JLC part numbers and datasheet links, and a block diagram. Stop for approval if a part is unverified.
2. Create the KiCad project in `kicad/` with a Python generator (`tools/generate.py`) so the layout can be regenerated: footprints for 76 switches+sensors at the layout.json positions (negate rotation for KiCad), muxes, MCU, USB-C, ESD, regulator, decoupling.
3. Route, then run `kicad-cli pcb drc` until clean; run `kicad-cli` ERC on the schematic.
4. Export gerbers, drill, pick-and-place and BOM for JLCPCB; render top/bottom images and a 3D view to check by eye.
5. Report what was verified (DRC, ERC) and what was only read (datasheet pin maps, footprint dimensions).

## Needs from the human
- KiCad installed (`sudo pacman -S kicad kicad-library`), once.
- Approval before anything is ordered. Nothing is ordered or paid for by the agent.

## Routing tools (installed 2026-11-25)
- Freerouting CLI 2.5.0 (native binary, sha256 checked against the release checksums): `~/.local/share/freerouting/2.5.0/freerouting-cli`. Round trip: export Specctra DSN from pcbnew, `freerouting-cli -de board.dsn -do board.ses -mp <passes>`, import the SES back with pcbnew.
- Java 21 runtime (`jre21-openjdk`) is installed too, in case the jar build is ever needed.
- Plan: scripted routing in `tools/generate.py` for the regular key area and the USB pair, Freerouting for what is left (mainly the MCU fan-out), then DRC until 0 unrouted.
