# Steno board PCB plan

Source of truth for key positions: `layout.json` (generated from `../layout/layout.html` by `node tools/export-layout.js`; rerun after any layout change).

## Settled
- 76 keys, 19.29 x 19.29 mm pitch (from `layout.json`; SP Keyboards F5 caps 18.29 mm, 1 mm gap), 250.8 x 128.3 mm key area, flat, 4 thumb keys rotated 20 degrees (T1..T4 in layout.json).
- Analog magnetic sensing with a linear Hall sensor (Semiment SC4702SO, fallback PJSEMI AH49HSC), no diode matrix. No RGB, no LEDs. All-black PCB.
- One piece, USB-C, 8 kHz polling target (needs USB High-Speed), full NKRO.
- Switch force 30 g target, 35 g acceptable.
- MCU STM32F723VET6 (LQFP100, on-chip USB HS PHY) with Rust firmware (embassy); 10 x SN74LV4051A 8:1 muxes (SOIC-16), 3 shared selects (BUILD-REPORT sections 1-2).
- Whole board hand-soldered: all parts on the bottom, switches only on top, leaded packages, 0805/0603 passives.
- Board: outline = true offset of the key silhouette, 3.5 mm from the nearest keycap (rim 3.0 mm beyond the key cells, arcs round the cap corners, 1 mm fillets in the inside corners, pockets beside the thumb pairs and the V between the middle thumbs cut out; straight back edge and sides) plus a 13.74 mm back strip with all the electronics (256.8 x 145.5 mm, 341.7 cm2), USB-C centred on the back edge. 2 copper layers by default (1.2 mm; 1.6 mm and 4 layers selectable).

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

## Routing tools (updated 2026-11-25)
- Freerouting 2.5.0 JAR (sha256 f6f51bb0..., GitHub digest) at `~/.local/share/freerouting/2.5.0/freerouting-2.5.0.jar`, run with the user-space Temurin JRE 25 in `~/.local/share/freerouting/jre25` (jre21 is too old; the native `freerouting-cli` crashes in `BoardSnapshotManager.serialize`). Headless flags `-Djava.awt.headless=true --gui.enabled=false`.
- `python3 tools/fr_roundtrip.py` = board copy -> Specctra DSN (GND released) -> jar -> SES import -> refill -> ratsnest; output in `~/.cache/steno-fr/`, never into `kicad/` unless `--out`.
- `tools/route.py` (4c): scripts the key area, the planar mux fan-in, the strip buses, the MCU escape and the USB pair; Freerouting does the local rest. **Routed on 2 layers, DRC 0 unconnected / 0 errors** (HANDOFF 2c).
