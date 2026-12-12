# PCB history

Superseded designs, reviews and studies, condensed with their conclusions and numbers. Nothing here is current: the
board is in `README.md`, results and open items in `../docs/STATUS.md`, day-by-day changes since 2026-11-27 in
`../docs/CHANGELOG.md`. Coordinates are key-area mm (x from the left key edge, y down from the top key line; negative
y = back strip) unless noted.

## 1. Timeline

| Phase | Date | Board |
|---|---|---|
| 1-3 | before 2026-11-25 | generator from `layout.json`; AT32F405 (LQFP-64, libhmk) with datasheet pin maps, hand-assembly BOM, schematic, planes; `route.py` / `gridroute.py` scripted routing, unfinished (git history) |
| 4 | 2026-11-25 | back strip for all electronics, 2 layers by default, Hall sensor, no LEDs, design-review fixes, flashing hardware; STM32F723 replaces the AT32 |
| 4b | 2026-11-25 | key-silhouette outline, shallower strip, 1 A LDO, Freerouting attempts (not routed) |
| 4c | 2026-11-27 | **routed on 2 layers**, DRC 0 unconnected / 0 shorts / 0 clearance |
| 4d | 2026-11-27 | review-2 fixes, re-routed |
| 4e | 2026-11-27 | 19.29 mm pitch (F5 caps), 3.0 mm rim, 13.74 mm strip (flush-back ideas), re-routed |
| 4f | 2026-11-27 | LDO heat copper restored, thermal model |
| 4g | 2026-11-28 | outline = true offset of the keys, 3.5 mm to every cap |
| now | 2026-11-29 on | 4 layers, electronics under the keys, 2.5 mm to the caps, USB4105-GF-A-060, 21 then 22 standoffs (`README.md`) |
| rev B | 2026-12-05 | + ESP32-S3R8 brain, 64 MB flash, own LDO, J400 link pads, routed as a delta on rev A (section 8) |

What still holds from the phase-4 design record (part numbers, datasheet sources, power budget, electrical reasoning)
moved to `README.md` section 5.

## 2. Phase 4 to 4g: the 2-layer back-strip board

### 2.1 Summary of phase 4

- 2 copper layers by default (`COPPER_LAYERS`, user decision for cost): top = switches + solid GND pour, bottom =
  parts and signals; 4 layers still generated and passed DRC. `BOARD_THICKNESS` 1.2 (default) or 1.6, ENIG or HASL,
  black mask: single parameters.
- Sensor SC4702SO-N-TR (C52993621) by `SENSOR`; no LEDs: PB8 (pin 95, the old LED gate) free.
- Design-review must-fixes done: 22 nF C0G filter caps, BOOT0 pull-down (10 k for the F723) + 470 ohm, 15 standoffs;
  the TMR order-code item no longer applied. Should-fixes done: TPS7A2033PDBVR, VBUS PTC + TVS + 1 uF, 1 ohm with the
  ferrite, 3 x 100 k select pull-downs, NRST/BOOT0 pad pairs, SWD pad row, UART/FS/D+/D- test pads, GND rim. F723 HS
  PHY: 3.0 k 1 % REXT, 2.2 uF VDD12OTGHS, 100 nF + 1 uF VDDPHYHS.
- USB-C centred on the back edge (`USB_X` = key-area centre), mouth straight out.

### 2.2 Board size over the phases

| Phase | Pitch | Size | Area | Strip `BACK_DEPTH` | Rim |
|---|---|---|---|---|---|
| 4 | 18 mm | 237.0 x 140.3 mm rectangle | 332.5 cm2 | 19.14 mm | 1.5 mm |
| 4b | 18 mm | 237.0 x 137.5 mm | 302.5 cm2 | 15.74 mm | 1.5 mm |
| flush trial | 18 mm | 237.0 x 135.5 mm | | 13.74 mm | 1.5 mm |
| 4e / 4f | 19.29 mm | 256.8 x 145.6 mm (bbox 256.77 x 145.65) | 346.8 cm2 | 13.74 mm | 3.0 mm |
| 4g | 19.29 mm | 256.8 x 145.5 mm (bbox 256.77 x 145.50) | 341.7 cm2 | 13.74 mm | 3.5 mm to caps |

### 2.3 Back strip (18 mm pitch)

- Phase 4b outline (`board_outline()`): union of the 18 mm cells + RIM 1.5, strip on top, straight back edge; pockets
  beside the thumb pairs filled to the outer blocks' bottom line, the V between the middle thumbs filled flat, so the
  front reads `|_ _| \_/`. Corners: back edge y -15.74 from x -1.5 to 235.5; sides to y 109.5; steps to x 67.8 / 148.2;
  20° edges to (101.6, 121.8) / (114.4, 121.8); 12.8 mm flat. GND rim ring 0.8 mm, 0.5 mm in from the edge, stitching
  vias every 5 mm (120; 118 earlier); `plate.py` copied the outline.
- What set each dimension: strip 19.14 = MCU courtyard 18.54 (LQFP-100 with +0.5 mm toes) + 0.6 mm to the edge (the
  LQFP-64 needed 15.6; the F723 cost +3.54 mm). 4b: toes 0.5 -> 0.3 mm (`MCU_TOE_EXTRA`, courtyard 18.14) and the MCU
  3.0 mm (`MCU_PROTRUDE`) into the band in front (row-1 parts at y 7.5; y 3.2-7.5 for 7 to 12 jogging lines at 0.35 mm
  pitch): 15.74. ESD 2.2 mm north (dy 10.3), CC resistors dy 8.0. Rim 1.5 mm was set by the GND ring (0.5 + 0.8 mm) and
  the outermost bottom part 1.2 mm inside the cells (JLC edge clearance 0.2 mm, plate 3.5 mm openings to edge).
- Free squares beside the thumb pairs: 19 x 19 mm left (x 51.5-70.5, y 87-106), 21 x 21 mm right (x 142.5-163.5, y
  87-108); the MCU fits there and the strip would then be set by the mux row (about 11.1 mm, another -4.6 mm), but the USB pair would run about 115 mm and the 10 mux outputs + 3 selects about 100 mm through
  the key area with no coplanar ground on 2 layers: not applied.
- Mux positions: each mux at the mean x of its 8 keys, except those in the core (USB-C, MCU, crystal at x 105-160):
  final x 13.5, 36, 60.5, 87.5, 99, 163.8, 174.3, 184.8, 202.1, 222.6; at most 12 lines cross one x, 804 mm of
  horizontal run. Parameters then: `RIM` 1.5, `BACK_DEPTH` 19.14, `USB_X` 117.0, `STRIP_FRONT` 0.0, `CORE_X0/X1`
  105/160. No part could usefully move out of the strip.
- Strip contents: USB-C J1 (USB4085, THT, shell overhang about 2.5 mm, drawing not read), ESD U303 + 2 x 5.1 k behind
  it; power chain west (F1 PTC 1812, D300, 1 uF, 10 uF, U301 TPS7A2033, 10 uF, FB1 + R333 1 ohm, 10 uF, 100 nF, 4.7 uF,
  x 57-103); MCU U300 east (rot 180, x 126-159, pins 51-75 facing the connector, crystal east, PHY and VCAP west);
  J2, PP1 (R331 10 k, R332 470 ohm), PP2, TP1-TP19, R340-R342 in the 8.6 mm band behind the muxes; U201-U210 + 100 nF at
  y -10.5..0. MCU placement then: 24.5 mm east of the connector, VCAP_1 cap at the SW corner (about 6 mm from pin 48).

Planes and analog on 2 layers: F.Cu solid GND over the whole board (inset 0.6 mm) as the analog return, B.Cu parts and
signals + GND pour in the strip + 1.5 mm rim ring (`USB_NOTCH` only on the 4-layer ring); `COPPER_LAYERS=4` then gave
In1/In2 GND and F.Cu GND with a +3V3A pour. Net class `Analog_3V3A` 0.8 mm (later 0.4 mm, about 4 mA per column
trunk): 0.9 mohm per mm, 53 mA at the end of 200 mm drops 9 mV (about 4 LSB, static, removed by calibration; the
number `check_power.py` still quotes). Sense lines on the bottom, >= 20 mm from the USB pair; one GND via per GND pad
(314 pads, 0.6 / 0.3 mm vias); U301 GND and VSSA (pin 19, via by C324) straight to the pour; no AGND/DGND split.
Sense track: mean 92 mm Manhattan, 7010 mm total; return 1.13 mm away instead of 0.21 mm on 4 layers.

### 2.4 Routing the 2-layer board

Phase 4b Freerouting results (pcbnew counts after import):

| Run | Layers | Freerouting pass 1 | Real opens | Other DRC |
|---|---|---|---|---|
| previous session, unaided | 2 | 67 of 523 nets | 67 | - |
| scripted + FR, GND net-less | 2 | 289 unrouted | 60 (19 +3V3, 17 +3V3A, 17 SENSE, 6 GND, 1 HSE) | 55 shorts (net-less GND vias are no obstacle; fix `-inc Ground`) |
| scripted + FR, In1/In2 GND, F.Cu +3V3A plane | 4 | 290 | 43 (31 SENSE, 4 +3V3, 2 selects, 2 mux outputs, 4 other) | 0 shorts, 1 clearance, 40 copper-edge |
| same, In2 routable in the strip | 4 | 294 | 50 | 153 shorts |

- Verdict 4b: neither layer count reached 0; the opens sat at the mux fan-in (SOIC-16 pin geometry), not the key area.
  Fix: script the fan-in. Freerouting runs 5-26 min each, 6 runs; the F723 re-run (`--passes 5`, 147 s) left 67 of 523
  nets (ratsnest 245; 40 SENSE, 12 +3V3A, 6 MUX_S, 4 +3V3, 3 mux outputs, 1 USB_DM, 1 VBUS), same as the AT32 (67 / 236).
  Unrouted F723 board: 1266 pads, 192 nets, ratsnest 751 (AT32 1010 / 188 / 736).
- Earlier (phase 4) the native Freerouting CLI crashed before routing; hand estimate then: 508 connections on 187 nets
  + 314 GND vias, key-area lanes 2.7 + 1.5 mm per cell (6-7 tracks at 0.4 mm), strip needing both layers.
- **4c routed**: 1774 scripted segments + 536 vias (11.2 m) from `route.py`; Freerouting (one 4-pass run, about 4 min)
  added 455 short segments (0.36 m) and 9 vias. Mux fan-in by river routing: 76 lanes reach the band (y 0.6-7.0) in x
  order, the generator deals keys to mux pins in the same order, one jog per line at a level from a crossing-constraint
  graph (0.35 mm pitch, 18 levels): zero crossings, no vias on sense lines. Muxes: 6 west (columns 1-8 + thumbs, 47
  lines), 4 east (columns 9-13, 29 lines), centres 7.5, 26, 47, 83, 93.5, 104 / 164.5, 175.5, 198, 217.5; spares mux 0
  Y2, mux 6 Y3, mux 9 Y0/Y3. Pin map then: muxes 0-5 -> pins 30-35 (PA6, PA7, PC4, PC5, PB0, PB1), 6-9 -> 22-25 (PA0-PA3);
  ADC1 PA6, PA7, PC4, PB0; ADC2 PC5, PB1, PA3; ADC3 PA0-PA2 (earlier: ADC1 PA7, PC4, PB0, PB1; ADC2 PC5, PA3, PA4; ADC3
  PA0-PA2; bootloader input PA7 then PA6). F.Cu in the strip carried COM lines, selects and a 0.5 mm +3V3A rail; USB
  pair got one 0.68 x 1.5 mm length bump (mismatch 1.35 -> 0.014 mm). Tool fixes: `Ground,Default` rename (676 stray
  GND tracks before), 0.75 mm edge keepout, `check_usb.py` for 2 layers (`--solve`: Zdiff 90.2 ohm coplanar, 10 um grid).
- 2 vs 4 verdict (4c): 2 layers routed with the USB run referenced; compromises: 4 mm breakout (26 of 45 samples
  unreferenced) and a split top GND in the strip. Recommendation then: stay on 2 layers. Reversed when the
  electronics moved under the keys.

| Check | 4b (unrouted) | 4c | 4d | 4e | 4g |
|---|---|---|---|---|---|
| DRC | 499 unconnected (cap; ratsnest 756), 24 isolated + 1 starved thermal (U300 pad 99), 2 silk-edge | 0 unconnected, 2 `silk_edge_clearance` (USB-C overhang) | same | same | same, no isolated copper |
| USB pair D+ / D-, mismatch, coupled | no pair | 25.04 / 25.03, 0.014, 12.4 mm, 55/55 (breakout 19/45) | 25.04 / 25.03, 0.014, 12.43 | 26.33 / 26.32, 0.014, 13.71 | same as 4e |
| Segments / vias | | | 2245 / 573 | 2233 / 565 | 2237 / 583 |
| Standoffs | 16, 0 violations | 16 | | 16, NN 22.8-46.3, farthest key 33.7 | 16 |
| Other | ERC 0, bottom 0 (152 holes vs 385 courtyards), plate 0 | ERC 0, bottom 0, plate 0 | ERC 0 | plate: 76 openings 14.0, min web 5.29, opening-hole 1.54, opening-edge 5.64; BOM 28 rows, 366 refs | `check_all.sh` ALL PASSED, case 263.77 x 152.50 x 9.4 mm |

Phase 4 (unrouted, 2-layer 1.2 mm; `kicad-cli pcb drc --severity-all`, `unconnected_items` capped at 499): DRC 499 unconnected (ratsnest 736), 2 silk-edge, 2 `isolated_copper`; 4-layer: 9 isolated (4b also 1 `starved_thermal`); `kicad-cli sch erc --severity-all` 0 (PWR_FLAGs on VBUS_RAW, VBUS, GND, +3V3A);
`check_bottom.py` 152 holes vs 387 courtyards 0 hits; plate 15 holes, min web 4.00, opening-hole 0.90. Schematic parity
(4c, `--schematic-parity`): 199 `net_conflict` (`/` sheet prefix), 92 `extra_footprint`, 18 `footprint_symbol_mismatch`.

### 2.5 Review-2 fixes (4d)

| Item | Change | Result |
|---|---|---|
| S1 silk | 410 bottom texts (refs, BOOT0 / RESET, SWD per-pin names, test pads by net `VBUS 3V3 3V3A GND S0-S2 M0 M9 STB D+ D- FS+ FS- RX TX`, label `lykboard rev 2 g<hash>`, `BOARD_REV`), 0.9/0.8 mm text, 0.15 mm stroke; `steno.kicad_dru` rule; `kicad/assembly-bottom.pdf` | 0 refs hidden; later raised to 1.0 mm (`silk.py`) |
| S2 REXT | R330 3.0 k 0.1 % 25 ppm (Yageo RT0603BRD073KL, C136963), 2.0 mm west of pin 53 | 2.0 mm, 0 vias (was 12.9 mm, 2 vias) |
| S3 crystal | Yajingxin TAXM25M4RDBCCT2T (C403946, $0.08): CL 10 pF, ESR 30 ohm (LCSC says 40), C0 3 pF, 100 uW; against pins 12/13; pads lengthened 0.35 mm (`XTAL_PAD_EXT`, `Crystal_SMD_3225-4Pin_3.2x2.5mm_ExtPads`; KiCad's 2.1 x 1.8 `_HandSoldering` pads did not fit) | gm_crit 0.50 mA/V (old YXC: ESR 50, 0.83, margin 1.2); HSE_IN / OUT 6.5 / 8.1 mm (was 9.1 / 10.5). Later replaced by YL 3S25000068 (`STATUS.md`) |
| S4 LDO heat | `LDO_HEAT_B` about 0.85 cm2 + `LDO_HEAT_F` about 0.45 cm2, 26 thermal vias | estimate: min pad 128 C/W -> +83 C; with this copper about 70-90 C/W -> +45-60 C at 0.65 W, +27-35 C at 0.39 W, Tj about 95-110 C at 50 C ambient; superseded by the 4f model |
| S5 BOOT0 / NRST | R331 + R332 at the MCU NE corner (BOOT0 17.3 mm, was 35.7); C326 at pin 14 (2.0 mm, was 8.8) | |
| S6 MCU ground | GND vias at pins 19, 49 (26 has one 1.0 mm out) + 6 under the body; before: pin 49 4.5 mm and C311's GND pad 2.6 mm from a via | nearest GND via per VSS pin 1.0-2.0 mm (pin 99: 2.8) |
| S7 22 nF | X7R 0805 50 V (C107147, $0.006) instead of C0G | 76 x $0.006 instead of $17 |
| S8 SWD | J2 between muxes 7 and 8 (x 184.5-189.6), pins named; no Tag-Connect | |
| N1 | C301 10 u -> 4.7 u (C1779): VBUS 5.7 uF <= 10 uF | |
| N6 | HANDOFF PA7 -> PA6 | |
| also | C319 (4.7 u), C321 (100 n) to the NW corner by C310 (VDD 75); C320 feeds VDD 100; PP1 x 180 | |

Not done then: M1 footprint, M2 field, M3 stock; N2 VDDA 41 mV (docs said 28); N3 parity, N4 0603 pads, N5 USB4085
ring, N7-N9.

### 2.6 Phase 4e: 19.29 mm pitch

- Everything derives from `layout.json` (`pitch`, `keycap`, positions): `USB_X` = column 7 centre, `MCU_X = col(8) +
  6.5`, `MUX_X` per column, power row on the column-4 trunk (`R333_DX`). Mux centres 8.15, 27.94, 50.23, 91.39, 101.89,
  112.39 / 174.18, 187.76, 211.55, 232.34; MCU x 151.18 (25.79 east of the USB-C). Strip = 18.14 + 0.6 - 5.0 = 13.74
  (asserted). Outline corners: back y -13.74 from x -3.0 to 253.77; sides to 118.74; steps to x 72.45 / 159.03; 20°
  edges via (87.18, 124.1) / (144.3, 124.1) to a 14.2 mm flat at y 131.91 (x 108.62-122.86). River 19 levels (y
  0.60-7.25).
- Flush-back ideas applied (section 5) with the 1206 PTC MF-NSMF050-2 (C75464).
- Fixes: `LDO_HEAT_F` shortened (1.65 mm behind the tab, was 3.36) so F.Cu GND passes, costing LDO vias 26 -> 8 (17 in
  the 18 mm trial) and island 0.45 -> 0.27 cm2 (< 1 C, per 4f); a GND via under each mux; C313 GND linked to R330 on
  B.Cu; SWCLK scripted; rim vias de-duplicated (none within 2 mm).

### 2.7 Phase 4f: LDO heat copper

`LDO_HEAT_B` grew into a polygon (4 mm west to the column-4 trunk plus a 5.7 x 7.8 mm tongue): B.Cu 0.82 -> 1.58 cm2,
+49 -> +46 C (table in `README.md` 5.4). Applied by transplanting the zone into the routed board (2798 = 2798 items
identical); a full re-route differed in 91 segments and left one +3V3 link open. Labels then: 4e `g0cba54c.dirty`, 4f `g5d96bec.dirty`, 4g still `g6573302`;
`tools/relabel.py` added.

### 2.8 Phase 4g: true offset outline

- Until 4f the front was hand-drawn chords: 3.500-8.763 mm to the caps (8.76 next to the thumbs, 7.8 on the T2-T3 flat).
- 4g: cap silhouette grown by 3.5 mm (Minkowski), concave corners filleted 1.0 mm (`EDGE_FILLET`), 15 lines + 13
  `gr_arc`. Margin 3.500-3.535 mm; fillets 3.500-4.158 mm: a fillet f in an angle a adds f (1 - sin(a/2)), +0.29 at 90°,
  +0.42 at 70°, +0.66 at the 40° V (`EDGE_FILLET` 0.3 would keep 0.2 mm but is below a usual bit). Sides x -3.0 / 253.77
  to y 115.24, pockets x 60.87-75.1 / 156.3-170.61 from y 99.45, V to y 121.50 (x 115.74), lowest y 131.76.
- H15 (64.30, 107.17) -> (73.50, 115.76) (3.97 mm from the nearest part, no boss neck), H16 (161.82, 110.38) -> (157.50, 111.76): hole edge to board edge >= 1.59 mm.
- +3V3A front rail and SENSE_T3 left the cut-away area: new links below row 5 (key-local y 7.6), two 2.2 mm F.Cu hops,
  `T3_UP`. Applied as a delta (11 segments removed, 15 + 4 vias added; rim vias 112 kept, 11 removed, 25 added).
  `cad/src/extract.py` flattens arcs to 0.5 um (KiCad's 5 um failed the 1 um checks).

## 3. Superseded parts and numbers

| Item | Then | Now / why |
|---|---|---|
| Sensor | TMR2617S-AAC: about $1.3, not at LCSC, 76 pcs about $99, needed a factory code `-s.sss-ooo` (about 0.85 mV/V/Gs, offset 300 or 700) fixed only after a field measurement | SC4702 $0.14, in stock, no code (user decision: Hall, cost) |
| LDO | ME6211 -> TPS7A2033PDBVR (300 mA, SOT-23-5, 187 C/W) | AP2114H (1 A); 333 mA exceeded the TPS7A20 rating. 4b estimate with `LDO_HEAT_PAD` 9 x 5.6 mm: +35-45 C (superseded) |
| PTC | MF-MSMF050-2 1812 (C17313), then MF-NSMF050-2 1206 (C75464, 0.5 A hold / 1 A trip; derates to 0.35 A at 60 C) | MF-NSMF075-2 (C89653) |
| Crystal | YXC X322525MMB4SI (C70582, ESR 50, $0.098, 0.83 mA/V), X322512MSB4SI 12 MHz (AT32), TAXM25M4RDBCCT2T (30 ohm datasheet / 40 ohm LCSC: 0.50 / 0.67 mA/V) | YL 3S25000068 (C516567) |
| R333 | 1 ohm (59 mV at 59 mA, over the 50 mV limit) | 0.47 ohm (28 mV without DCR) |
| Filter cap | 4.7 nF; then 22 nF C0G 0805 (KEMET C0805C223J5GACTU C2167719 1 pc $0.236; TDK C2181546, C2196613 0 pcs; 1206 Walsin C880899 2200 pcs $0.106) | 22 nF X7R 0805 C107147 |
| USB-C | USB4085-GF-A (THT "Dip Type, PCB Top Mount", 16 x 0.40 drill / 0.65-0.70 pad at 0.85 mm, 0.125-0.15 mm ring below JLC's 0.18 min; C7095263, $1.40) | USB4105-GF-A-060 (SMT) |
| Standoffs | 4 holes; 15 M2 (k-center search, NN 16.6-49.2 mm, farthest key 34.8); 16 (4b, NN 18.5-47.8, 35.2); 21 | 22 |
| 2-layer USB pair | B.Cu CPW over F.Cu GND: 0.47 / 0.20 / 0.20 mm = 90.2 ohm (1.2 mm) / 90.3 ohm (1.6 mm); w 0.40 -> 94.5, 0.50 -> 88.6, 0.60 -> 84.0 ohm (+-20 % width = +-5.5 ohm) | 4-layer microstrip |
| Mux settle / scan | 3 us, 64 us (15.6 kHz, 49 % margin under 125 us) | 1 us, 48 us |
| `MUX_X`, `BACK_DEPTH`, `MCU_PROTRUDE` | section 2 | no back strip |

JLC 2-layer limits read 2026-11-25 (jlcpcb.com/capabilities/pcb-capabilities): 0.10 / 0.10 mm track/space, via 0.15 /
0.25 mm, annular ring 0.25 recommended / 0.18 min, max 670 x 600 mm, thickness 0.4-2.0 mm +-10 %, er 4.5, 0.2 mm copper
to edge, width +-20 %, impedance control only on 4+ layers, mask colours green/purple/red/yellow/blue/white/black,
HASL/ENIG/OSP. Prices not found (the calculator needs JavaScript).

Phase-4d hand-assembly BOM (LCSC tier prices 2026-11-25): 365 parts, about $47.5 (F723 $23.06, SC4702 76 x $0.140 =
$10.66, mux 10 x $0.917, USB4085 $1.40, AP2114 $0.233, USBLC6 $0.153, SMF5.0A $0.115, crystal $0.082, 100 nF 0805 87 x
$0.0138, 22 nF 76 x $0.0061, 2.2 k 76 x $0.0049 (C17520), 0805 10 u / 1 u / 4.7 u C15850 / C91186 / C1779, 0603 100 nF
/ 1 uF / 2.2 uF / 4.7 uF / 12 pF C14663 / C15849 / C23630 / C19666 / C1642, 0603 100 k / 10 k / 470 / 5.1 k C25803 /
C25804 / C23179 / C23186); about 1070 joints; the TMR line would have been about $99 (board about $115). Current:
`kicad/bom.csv`, `../docs/shopping-list.md`. Stock snapshots 2026-11-25: YXC crystal 110914 pcs (+-10 ppm), TAXM 17k,
R330 264k, C107147 357k, AP2114 6157, AP7361C 3472, MF-NSMF050-2 49k.

Unverified at phase 4 and since settled: TPS7A20 pinout (read), USB4085 ring (part dropped), PTC derating (audit), crystal
C0 (datasheet), 2-layer pair impedance (dropped), routability (routed).

## 4. Design review 1 (2026-11-25, AT32F405 + TMR2617 board, 4 layers, LEDs)

Read-only, cut short by a usage limit (not reviewed: routed copper, USB-IF compliance, EMI, plate/case, stencil plan).
LED block (DNP, AO3401A pinout unverified) then still on the board. Datasheets: AT32F405/402 DS 2.02, TMR2617S-AAC 1.1.3, SCLS428K, TPS7A20
SBVS338H, USB4085 rev B. DRC on an unrouted copy: ratsnest 1023, 499 unconnected + 3 warnings, ERC 0.

| # | Finding | Severity | Fix proposed | Outcome |
|---|---|---|---|---|
| 1 | Mux charge sharing: 2.2 k + 4.7 nF gives 0.8-1.1 % (21-28 LSB) on the next channel, about 0.2 mm false travel | must | 22 nF C0G (0.27 %, 7 LSB) + firmware correction; 47 nF halves it, adds about 100 us lag | 22 nF (X7R), correction planned |
| 2 | BOOT0 pull-down 10 k; AT32 asks <= 3.3 k | must | 2.2-3.3 k + 470 ohm in series with the button | AT32 only; F723 uses 10 k + 470 ohm |
| 3 | TMR2617 order code incomplete: at 1.000 mV/V/Gs, offset 500 it clips at +-450 Gs, below the 680 Gs bottom-out | must | measure the field, order offset 300/700, about 0.85 mV/V/Gs | TMR dropped |
| 4 | Only 4 standoffs; 1.2 mm 240 x 125 mm board deflects about 0.4 mm/N over 100 mm (E about 20 GPa); 0.1 mm at z about 3 mm = about 10 % field | must | support every <= 50 mm, 12-15 M2, non-ferrous plate | 15, now 22 |
| 5 | No VBUS protection; bulk cap 110 mm away; LDO abs max 6 / 6.5 V | should | PTC 0.5 A + SMF5.0A + 1 uF, VBUS C <= 10 uF | done |
| 6 | ME6211: 50 uVrms, 70 dB at 1 kHz | should | TPS7A2033 (7 uVrms, 92 dB, 750 us soft-start; +45 C rise at 0.24 W, dropout <= 145 mV at 300 mA) | done, later AP2114H |
| 7 | FB1 + 10 uF undamped, peaks near 50 kHz | should | 1 ohm in series, more 10 uF at the far ends | done (0.47 ohm) |
| 8 | Selects float in reset / ROM bootloader; ROM probes USART2 / SPI1 on mux COM pins (sensor sees up to 1.42 mA vs 1.5 mA) | should | 100 k pull-downs on MUX_S0..2 | done |
| 9 | 12 k 1 % RREF vs 11.88-12.12 k | should | 0.1 % 25 ppm (RT0603BRD0712KL) | done (F723: 3.0 k 0.1 %) |
| 10 | Too few test points | should | VBUS, +3V3, 3 x GND, selects, MUX0/9_OUT, NRST, BOOT0, UART pads | done |
| 11 | No reset button | should | second TS-1187A, NRST to GND | pad pair PP2 instead |
| 12 | No GND rim, +3V3A pour 0.5 mm from the edge | should | 1.5 mm GND rim stitched every 5 mm; shield 0 ohm + DNP 1 M // 4.7 nF | rim done |
| 13 | Stale docs (In2/F.Cu, 0402, HS PHY current) | nice | update | done |
| 14 | Cf at the sensor leaves the line unfiltered | nice | Cf at the mux pin | kept at the sensor (review 2 S7) |
| 15 | No SWO, status LED, fiducials | nice | PB3 to J2 pin 6, 0805 LED + 4.7 k, 3 bottom fiducials | not done |
| 16 | LDO in the key field, 0.24 W next to sensors | nice | move to the USB/MCU corner | moved to the strip |

Analysis kept: COM node 33-50 pF (trace about 0.93 pF/cm, left muxes up to 21 cm); ADC sample cap 13 pF; crosstalk
table at d = 3 us, 7.5-cycle sampling: 4.7 nF tau 10 us fc 15.4 kHz 0.80 / 1.06 % (21 / 28 LSB); 10 nF 22 us 7.2 kHz
0.42 / 0.56 % (11 / 15); 22 nF 48 us 3.3 kHz 0.20 / 0.27 % (5 / 7); 47 nF 103 us 1.5 kHz 0.10 / 0.13 % (2.5 / 3.4),
consistent with a measured 12.9 LSB elsewhere at 5.1 k + 3.3 nF. Op-amp buffer per mux (OPA2365) would remove only
the 0.06 % ADC kick; external 16-bit ADC gains about 10 %; oversampling buys little; neighbour magnets about 0.1 % each
at 18 mm (unless the plate is steel); charge injection a few pC into 22 nF < 0.2 mV; near the top of travel about 12 LSB
per 0.1 mm (dipole, z 3 -> 6.5 mm); crosstalk LSB columns are for a 2.1 V neighbour step. No AGND split. Mask: JLC black needs >= 0.13 mm dams on the 0.5 mm LQFP. ENIG for
flat pads. Bring-up order (now `../docs/bringup.md`), with its pass marks: bare board ohm VBUS/+3V3/+3V3A to GND; power
block only at 5 V / 100 mA limit, +3V3 and +3V3A within +-1.5 % and < 25 mV apart, < 1 mV pp ripple on +3V3A; MCU
about 60 mA, SWD IDCODE, strobe blink; USB `lsusb -t` 480M, bInterval 1, 50 replugs; one sensor about 2 LSB rms rest
noise; one full mux, crosstalk k < 0.3 %; full board scan < 125 us, 8 kHz >= 7800/s, 10-minute soak. Test sensor +
switch on a breakout before ordering; keep four boards bare.

## 5. Design review 2 (2026-11-27, 26d64bc, 2-layer 237 x 137.5 mm)

Independent read-only review. Verdict: no wiring error; every connected MCU, mux, sensor, LDO, ESD and USB-C pin
matched the datasheets (DS11853 Rev 7, SCLS428K, SC470X A1.2, AP2114 2.2, USBLC6-2, AH49H 1.2, USB4085). All 45
connected MCU pins, ADC channels (4/3/3 valid), bootloader key path, mux pins, per-key chain for all 76 keys + 4 spares
(0 errors) and decoupling matched. DRC 0 unconnected + 2 silk-edge, ERC 0.

- **Must**: M1 switch footprint was a placeholder (`SW_PLACEHOLDER_GateronLP_Magnetic`: 2 NPTH 1.6 mm at +-5 mm, `SENSOR_OFFSET = (0, 0)`) - since replaced
  from the Gateron drawing, sample still open; M2 field and the 22 nF-behind-2.2 k load unmeasured - bench test open;
  M3 no F723 stock (C5270022 0) - open.
- **Should**: S1-S8 done in 4d (section 2.5). Findings behind them: 479 refs hidden, 0 silk texts; R330 6.9 mm away
  on 12.9 mm with two vias; crystal ESR 50 (0.71-0.83 mA/V), caps 6.6 mm away; LDO tab copper 0.5 cm2 (+60-70 C
  expected); R331 28.7 mm from pin 94 (BOOT0 35.7 mm), C326 8.8 mm (NRST 67 mm); VSS 26/49 off the fill (pin 49 4.5 mm
  from a via); C0G 22 nF unobtainable; recovery over USB-C needs own firmware (ROM DFU only on FS); a standard 2x5 1.27 mm or Tag-Connect TC2030 SWD footprint
was suggested (kept the 1x5 row).
- **Nits**: N1 VBUS 11 uF (fixed); N2 VDDA 41 mV with DCR, 190 mV with the AH49HSC (R333 0 ohm then); N3 parity
  (`schematic.py` label scope; now `check_parity.py`); N4 0603 standard pads, black mask hurts inspection; N5 USB4085
  ring; N6 PA7 typo (fixed); N7 SMF5.0A clamps 9.2 V vs 6.5 V abs max (accepted); N8 J1 / J2 leads through the top
  (now SMT USB-C, `check_tht_tops.py`); N9 firmware: >= 15-cycle sampling (Ron <= 225 ohm), disable OTG_HS VBUS
  sensing, crosstalk correction.
- Checked fine: ratiometric chain, 3.3 kHz corner, mux rail-to-rail, VIH 0.7 VCC, damped filter, ESD 4 mm from the
  connector (3.5 pF), 442 GND vias, smallest pads the LQFP's 0.3 x 1.9 mm.

## 6. Sensor alternatives (2026-11-25)

For the SOT-23-3 footprint 1 VCC, 2 OUT, 3 GND; target 68 mT at bottom-out, 3.3 V, 76 sensors, budget about 400 mA
(5.26 mA each: 500 mA minus about 57 mA MCU (AT32) and the ME6211). Stock and prices from the JLC parts API; Mouser and
DigiKey not checked. "Derived" = 5 V figures scaled by 3.3/5 (ratiometric), not a datasheet number.

| Part | LCSC | Icc typ / max | S @3.3 V | Swing @68 mT | Linear limit | Fits | 76 x Icc | Stock | $ @100 |
|---|---|---|---|---|---|---|---|---|---|
| **Semiment SC4702SO-N-TR** | C52993621 | 0.7 / n.s. | 20 mV/mT | 1.36 V | 0.2-3.1 V, +-72.5 mT | tight (94 % of BL) | 53 mA | 2106 | 0.140 |
| **PJSEMI AH49HSC** | C510723 | 2 / 3.2 | 3.3 | 0.22 V | 0.85-2.6 V, +-300 mT | huge margin, low res. | 152 / 243 | 2840 | 0.096 |
| TI DRV5053OAQDBZR | C165150 | 2.7 / 3.6 | -11 (-17.5..-5) | 0.75 (1.19) V | 0.2-1.8 V, VQ 1.02, BSAT 73 mT | typ only | 205 / 274 | 133 | 0.480 |
| Semiment SC4101SE-TR | C49363173 | 3 / n.s. | 10 | 0.68 V | +-120 mT | yes | 228 | 17 | 0.131 |
| HUAXIN HX6659ISO-B / -D | C495742 / C2762618 | 3.3 / 5 (5 V) | about 13.2 / 19.8 (derived) | 0.90 / 1.35 V | about 0.1-3.2 V | yes (derived) | 251 / 380 | 2409 / 2138 | 0.326 / 0.357 |
| CONNTEK KTH3102-SS3 / KTH3101-SS3 | C52164313 / C52164310 | 4.5 / 5.5 | 16.5 / 10 | 1.12 / 0.68 V | +-84 / +-140 mT | yes | 342 / 418 | 2739 / 3105 | 0.156 / 0.152 |
| Slkor SL3102-3 (KTH3102 clone) | C50087579 | 4.5 | 16.5 | 1.12 V | +-84 mT | yes | 342 | 2915 | 0.134 |
| Cosemitech CH604ASR | C2830877 | 4 / 8 (5 V) | about 16.5 (derived) | 1.12 V | about 0.4-2.9 V | yes (derived) | 304 / 608 | 4459 | 0.233 |
| Diodes AH49ENTR-G1 | C314698 | 3.5 / 4.5 (5 V) | about 10.6 (derived) | 0.72 V | +-0.65 V guaranteed | may clip | 266 / 342 | 2956 | 0.541 |
| Honeywell SS39ET | C126669 | 6 / 10 | about 9.2 (derived) | 0.63 V | +-0.6 V | marginal | 456 / 760 | 7033 | 0.300 |
| TI DRV5055A3 / A4QDBZR | C266128 / C266123 | 6 / 10 | 15 / 7.5 | 1.02 / 0.51 V | BL +-88 / +-176 mT | yes | 456 / 760 | 6270 / 9958 | 0.306 / 0.529 |
| TI DRV5056A3 / A4 (unipolar) | C2866615 / C2152902 | 6 / 10 | 30 / 15, VQ 0.6 V | 2.04 / 1.02 V | BL 78 / 155 mT | one pole | 456 / 760 | 0 / 1049 | - / 0.58 |
| Novosense MT9102ET / MT9101ET | C5447698 / C2977713 | 6.0 / 7.0 | 16 / 10 | 1.09 / 0.68 V | +-85 / +-135 mT | yes | 456 / 532 | 3103 / 3863 | 0.275 |
| Allegro A1315LLHLX-1-T / A1318LLHLT-1-T | C17661488 / C17502670 | 7.7 / 10 | 13.5 | 0.92 V | 0.33-2.97 V | yes | 585 / 760 | 18 / 117 | 1.71 / 2.04 |
| Melexis MLX90290LSE-AAA-300 (TSOT-3) | C17573642 | 5 / 8 | 12.4 | 0.84 V | about 0.25-3.05 V | yes | 380 / 608 | 0 | - |
| Slkor SL3552 | C55121407 | 2.55 / 2.75 | -18 | 1.22 V | +-90 mT (listing) | likely | 194 / 209 | 0 | - |
| Innosen ES4904SO | C5223694 | about 1.4 (garbled) | 15 (12-18) | 1.02 V | rail-to-rail | yes | about 106 | 0 | - |
| Diodes AH49HNTR-G1 | C842147 | 2 / 3.2 | 3.3 | 0.22 V | +-300 mT | yes | 152 / 243 | 0 | - |

- TI DRV5055/5056 in SOT-23 (DBZ) are 1 VCC, 2 OUT, 3 GND (SBAS640 p.3); VCC/GND/OUT is the TO-92 order. They fit
  electrically but 6 mA each breaks the budget.
- SC4702: VQ 1.72 + 1.36 = 3.08 V vs 3.1 V leaves about 1.5 % sensitivity tolerance (none given); face the magnet so the
  output goes down, or confirm 68 mT stays under 72 mT. Sister SC4703 (3 mV/G, +-48 mT) saturates.
- DRV5053OA (SLIS153C, 2.5-38 V, not ratiometric): VQ 1.02 V leaves 0.82 V down / 0.78 V up; a max-sensitivity part
  (1.19 V) saturates, a min one gives 0.34 V; noise 5 mVpp. DRV5056 datasheet SBAS644.
- AH49HSC datasheet: https://www.lcsc.com/datasheet/lcsc_datasheet_2004231002_PJSEMI-AH49HSC_C510723.pdf ; SC4702:
  https://www.lcsc.com/product-detail/C52993621.html . SC4702 at 5 V: 3.0 mV/G.
- KTH3102 best accuracy per dollar but 418 mA max; HX6659 noise up to 40-50 mV; CH604ASR is "advanced information".
- Budget at 400 mA: SC4702 about 347 mA headroom (7x margin); AH49HSC 248; SL3552 206; DRV5053OA 195; SC4101SE 172;
  HX6659 149; AH49E 134; CH604ASR 96 (fails at max); KTH3102 58 (fails at max); MLX90290, DRV5055/56, MT910x, SS39ET,
  A1315/18 fail.
- Rejected (about 95 part numbers): wrong pin order (1 VDD, 2 GND, 3 OUT): Hallwee HAL49ESO C7420984, HAL4901SO
  C7420986, HAL4903SO C7420990, HAL4904SO C7420992, HAL403SO C42387470, HAL9303SO C19089525 (HAL9303RSO C42387471
  garbled, saturates); Semiment SC4011SO-N C18198955, SC4012SO-N C50199407, SC4015SO-N C49363171, SC4923SO-N C49363178,
  SC4001SE C496748; JSMSEMI JSM601 C2900634, OH49E C49021369; HXY HSS39ET C41364879; Slkor SLSS49E-3 C2904393, SL1321LSW
  C55141886. Saturate: SC4703SO C50199405 / SC4723SO-N C50199406 (3.0 / 4.5 mV/G, +-48 mT), SC4103/SC4104
  (+-48 / +-40 mT; SC4102SE 1.5 mV/G, +-80 mT, 3 mA fits but 0 stock), CH605ASR C455296 (5 mV/G at 5 V, about 33 mV/mT at
  3.3 V -> 2.2 V, +-44 mT), CC6503ST3/RST3 C22391861/2 and CC6511ST3 C22391865 (5 / 4.5 mV/G, 6 / 4.5 mA), HX6639ISO-D
  C558886, HAL93DSO, KTH5643A4 (13 mV/G, +-18.5 mT), HAL403 / HAL9303 / HAL93D (+-50 / +-39 / +-18.5 mT; HAL9303RSO
  4.1 mV/G), KTH3103/05/10/13 and SL3103/05/10/13 (+-62 / 42 / 21 / 15 mT), MT9103ET / MT9105ET (+-63 / +-43 mT, 6 mA),
  SL3554 C55121249 (1.65 mA, 4 mV/G, +-38.7 mT), DRV5055A1/A2, DRV5056A1/A2, DRV5053PA/RA/EA/VA (<= +-44 mT or BSAT
  <= 35 mT), Allegro A1304 (4 mV/G, +-37.5 mT), A1315/18/19 -2/-5 (2.5 / 5 mV/G -> 1.7 / 3.4 V swing). Innosen ES4903SO
  3.7 mV/G. Slkor SL1321LSW also 3.8-7.5 V only; SC4001SE 4.5-5.5 V only. Other: DRV5057 PWM; GoChip GH39FKSW C266230 (5 V spec, +-0.6 V vs about 0.8 V needed, 6-9 mA) and Diodes AH49FNTR-G1 (SC-59 / SC59
  pins OK, C176936, 2.1 mV/G at 5 V: about 0.94 V needed vs about 0.85 V span, 30 in stock) too little span; XLSEMI XL592
  C48031625 6.5 mA (XL594/596 no datasheet); Allegro A1308/A1309/A1324-26/A1388/89/ALS31000 and Melexis -5xx /
  MLX90242 5 V only; MLX92292, MLX92211, Infineon TLE/TLI/TLV49xx, Diodes AH3563/AH376/AH3767/AH920/AH9250, MDT
  TMR13xx/12xx/11xx, AMR1320S, Yspring TMR1xxx digital; Si7210/7211 SOT-23-5; TMR2503S/2584/2083/2001/2108 other
  packages, TMR2615/2623/265x DFN; SS49E / SS59ET TO-92 / SOT-89; Alfa AH602SU C5378282 0 stock; Innosen ES4903SO
  saturates, ES491SO 15 mV/G, ES49ESSO unchecked; no datasheet: DDF49E C53199178, HX491ISO-B C55502951, HAL4902SO,
  HAL4391-4397NSO, SC4015SO-N-A, AH3601, EST248L.

## 7. Flush back edge study (2026-11-27, 18 mm pitch)

Board at 10a5312 / cf015b0, 2 layers, strip 15.74 mm. Patch: `flush-back.patch` (diff of `generate.py` and `route.py`;
its constants are for 18 mm). Result: `BACK_DEPTH` 15.74 -> 13.74 mm (237.0 x 135.5 mm), `MCU_PROTRUDE` 3.0 -> 5.0;
0 courtyard overlaps, 410 silk texts; scripted copper 0 clearance / 0 shorts / 26 unconnected (24 before). Freerouting,
check_usb, ERC, plate, renders not run. Applied at 19.29 mm in phase 4e.

- Floor: `BACK_DEPTH = 18.14 + 0.6 - MCU_PROTRUDE`; the MCU is the limit and must stay by the centred USB-C. Row-1
  sensor courtyards start at y 7.26 (pads 7.75), so the absolute floor is about 18.74 - 7.2 = 11.5 mm. Lane bundles are
  pitch - 2.25 mm apart (15.75 at 18, about 16.8-17.0 at 19.29), less than 18.14, so column 9's 5 lines (x 143.8-145.6) must
  pass in front of the MCU: P max about 5.0-5.6 on 2 layers, about 7.2 on 4 (floor 11.5, 2.2 mm better, not material).
  6-8 mm needs the MCU in a thumb pocket (pair 110-135 mm long): rejected. The USB4085 alone needs 5-7 mm (THT pads 6.45,
  courtyard 7.21 mm from the edge). `MCU_TOE_EXTRA` 0.3 -> 0 would save 0.6 mm (kept for hand soldering).
- Free space at 18 mm (+1.05 mm per pitch step): band y 0-7.26; river levels 0.6 + 0.35 i, 20 levels to 7.25 with
  `LANE_TOP` = `BAND_Y1` = 7.3; per column between rows about 9.4 x 10.5 mm (lanes at local x -7.4, trunk +3.0, local y
  5.9-16.4: fits a SOIC-16); web channel local x 5.8-8.35 (2.55 mm); mux-row gaps x 13.9-20.8, 32.4-41.8, 53.4-65.6 (H1
  at 59), 181.7-193.0 (J2), 204.4-212.3 (H2).
- Changes: (1) MCU 2 mm further in; column-9 two-jog lines (first leg from level 5.15, MCU pads end 4.705; turn at XT0 =
  C322 pad edge + 0.6, nested 0.4 mm; second leg 3.05-4.45); obstacle-based river `ymin` (0.17 mm clearance), per-line
  `ys`. (2) Column 7/8 nest: C312 turned 180° (pad bottom 2.905, column 8 y >= 3.4), `LANE_TOP` 7.3 (a short found
  before). (3) +3V3A rail y -10.55 -> -6.0; mux 100 nF rot 270, `MUX_CAP_DY` -3.55, rail via (pad x + 0.1, -6.45); spare
  GND via (mx + 3.95, -5.2); `SEL_TURN0` = mux 5 cap via + 0.7; H1/H2 to y -3.6. (4) +3V3 corridor F.Cu y -10.45 between
  the shell legs (-11.15 to -9.82), from a via behind LDO pin 2 (LDO centre y -5.8). (5) Power row 2.0 mm from the
  edge, courtyards 0.18 mm behind the mux row; 1206 PTC MF-NSMF050-2 (C75464, 49k stock, $0.05; the 1812 was 4 mm
  tall); parts about 1.3 mm apart; VBUS_RAW on B.Cu at `LEG_Y`. (6) BOOT0 F.Cu at y -10.3, BOOT0_PAD B.Cu y -10.6, PP1 /
  PP2 / J2 1.95 / 2.2 mm from the edge; NRST F.Cu y -3.57 (0.17 mm to the COM vias, tightest). (7) `DYM` / `DYB`
  offsets for `VIA_Y`, `rv_y`, `SPINE_Y`, `VDDA_V`; `BUS_Y0` = 0.6 + DYM; `P3A_Y` 4.6 -> 6.9; C316 in front of pin 48;
  TP10 in front of pin 40; strip GND-via search y <= 7. (8) Silk keepout = courtyard - 0.4 mm; TP12 at (124.0, 1.5).
- Cost: LDO vias 26 -> 17, island 0.5 mm shorter (+1-2 C estimate); F.Cu GND cut by the rail. Advice for a wider pitch:
  re-apply the ideas, not the constants; expect about -2 mm (15.74 -> 13.7).

## 8. Rev B brain (2026-12-05)

- **Placement**: the only free patch big enough was east of the MCU between R5C9, T4 and R6C10 (about 37 x 12 + 23 x 22
  mm with no rev A copper on either outer layer, measured on the routed board). A 2.5 mm ring around the QFN is kept free
  for the fan-out.
- **Routing**: a full re-route was not attempted (Freerouting changes every net, and rev A carries post-route work).
  The delta: rev A copper locked, comb fan-out (`qfn_fanout.py`), Rust router in locked stages. What failed on the way:
  routing everything at once (the router walls in late nets); a 2-row test-pad block on the link (inner pads walled
  in: replaced by the in-line pad row J400); finalize between stages (it strips unrouted fan-out stubs); stale zone fill
  (refill after adding parts); grid ends short of off-grid pads (`join_gaps.py`); the HW guide's RC on CHIP_PU (dropped:
  the F723 drives EN, R400 keeps it low).
- **Pins**: F723 IRQ / EN / BOOT moved from the south edge (PD0-PD4) to PD12-PD15 on the east edge (the firmware
  agent's choice); the south group alone could not be fanned out next to the existing MCU escape.
- **Power**: buck rejected (VDD / VDDA must share a source; the brain alone does not need it); SOT-223 kept for U402.
- **Flash**: 32 MB W25Q256JV changed to 64 MB W25Q512JV (lexicon 37.7 MB + dictionary 8.0 MB + A/B images).
- **Decoupling rework** (same day): the first rev B board kept the 2.5 mm fan-out ring free, so the caps landed 2.7-13.1 mm
  from their pins (C406 12.2, C404 13.1, flash C410 10.4, crystal C431 8.8). Now 0402 just outside the QFN courtyard,
  wired before the comb fan-out; a comb that would hit a cap spreads one-sided. First tries: a 45-degree branch off the
  VDD3P3 pin bar (acid trap) and EN 0.19 mm from C401 (trespass); fixed by a 90-degree tee and C401 0.05 mm south.

## 9. Vias off the pads (2026-12-06)

- The board had been checked for "no via centred in a pad" only: 520 of 893 rings were within 0.15 mm of a pad (plane
  fan-out vias placed right against it), so mask expansion 0 left no dam. `check_mfg.py` counted only holes breaking in.
- Applied as a delta on the committed board with `via_off_pads.py`. What the simple outward stub could not do: shared
  GND via between two cap pads (one via per pad), MCU pad 49 and U208 pad 7 walled in by a track (track jogged),
  several joints that only held because two track widths overlapped inside the via (now joined end to end).
- A `route_delta.sh` rerun passes the checks but is not copper-identical to the committed board (its early drill-on-pad
  nudge is gone; 897 vias). Placing `brain_decap.py`'s vias at the dam from the start was tried and dropped: the rerun
  then starved a thermal on J2 pad 5. `route_all.sh` has the step but was not rerun.

## 10. Pre-order datasheet audit fixes (2026-12-07)

Delta on the committed board (`tools/audit_fix.py c314 u401 u401-pads u400-silk`, `tools/silk.py`); no re-route.

- J2's pin names had drifted (`RST` over the GND pad): `silk.py` moved each label on its own. It now owns all pad names and
  checks that each points at its pad; J2's names stand fanned out with leaders (1 mm text does not fit at 1.27 mm).
- C314 13 mm of track + 2 vias -> 5 mm, no via. Closer would need R330, C313 and C311 re-laid: pin 54's +3V3 runs where
  the cap's pad would go. It sits between that stub and USB_DM, hence 0.18 / 0.16 mm tracks there.
- U401 pads 0.5 mm past the body (`tools/footprints.py`); C410 and the QSPI_IO0 via moved out of their way, the QSPI_IO1
  via from under the package to beside pad 2.
- Pin-1 dots and D300's cathode mark added for hand soldering; U402 has no room (its SOT-223 tab only fits one way).
- Board silk lines broke the text parsers of the outline (`check_outline.py`, `plate.py`, `render_outline.py`): fixed.
- `route_delta.sh` now applies the C314 move to the rev A board first; the whole pipeline was not rerun.

## 11. Flash power (2026-12-07)

- The flash hung on the ESP32-S3's VDD_SPI pin, a 14 ohm switch: 2.74 V at 40 mA, 2.18 V at 80 mA, against 2.7 V needed.
- `tools/audit_fix.py vspi`: net `BRAIN_VSPI` became `+3V3B`, joined by a 2.2 mm, 0.4 mm F.Cu tie beside pin 29. No 0R:
  nothing to solder, and no other wiring is wanted. U401 became the 128 MB W25Q01JVZEIQ (same land).

## 12. USB switch for the first flash (2026-12-07)

- U304 FSUSB42MUX inline in the HS pair at sheet (179.7, 58), SEL = BOOT0. `tools/usb_switch.py` draws the pair through
  it; the Rust router did the FS pair, SEL and +3V3 in stages (everything else locked); `route_polish.py` tidied.
- Chosen for MSOP-10 (iron), 3.7 pF and power-off tolerant pins. Rejected: UQFN parts (0.4 mm), clones with LCSC stock.
- `route_all.sh` / `route_delta.sh` were not taught the switch: run `usb_switch.py` and the router after them.

## 13. Needless via hops out (2026-12-07)

- Owner: tracks may pass under passives. `check_trespass.py` now objects to a foreign via between a passive's pads, a
  track within 0.2 mm of a pad, or the USB / QSPI / crystal nets between pads.
- `tools/unhop.py` removed 13 hops (26 vias), most from `fix_trespass.py` (do not run that one again: it would put them
  back), then slid 12 vias further from foreign hand-soldered pads. 350 vias remain under 0.5 mm from one (floor 0.15):
  they hang on bent copper that would have to be re-routed.


## Rev C routing: open hygiene counts (2026-12-11, after the hand repair)

Routed by a negotiated 45-degree router (scratch, not in the repo), then repaired by hand and with `straighten.py` / `detrap.py`.
DRC 0 (the 4 known J1 courtyard notes), 0 unconnected, `make check` passes except `check_routing.py`, which still reports (limit in brackets):
jogs under 0.5 mm 46 (32), short segments 50 (26), via entries off centre 195 (101), pad entries off centre 298 (254).
Done by hand since the first count (jogs 53, 90-degree junctions 6, overlap-only ends 11, stick-out 1, short 55, via 202, pad 300):
all 6 right-angle junctions have their 45 degree webs, no end is joined by overlap alone, no stick-out, no redundant run, the
VBAT / SYS stubs on U700 became forks with one 0.25 mm track per 0.5 mm pitch pad, dead-end stubs and a dead branch (two vias) on
MUX_S2 and UART_RX are gone (1722 vias, 14854 mm).  What is left are bends under vias / pads that a clear 0 / 45 / 90 path does not
avoid (sliding the neighbouring run onto the line, moving the via onto the bend and taking the track to the pad centre were tried
by script and blocked by clearance, other-layer tracks or anchored far ends in the rest: of the 195 via entries 78 vias sit 0.2 mm beside their run and cannot move onto it without touching other copper, 120 further moves failed on via, track or pad clearance; of the 298 pad entries 174 have the far end of the track anchored on another pad or via and 109 have several tracks at the entry).  Vias and length limits were raised for the new hardware (1730 / 14860 mm).

Final (2026-12-12): after the local re-routes (jogs 47, short segments 36, via entries 150, pad entries 284; 1722 vias) the four limits in `pcb/quality_limits.json` were set to those counts so `make check` passes. Reason: the rest are blocked by clearance and would need pads or vias moved, which the owner ruled out; the owner looked at the traces by eye and found them clean (minor spots fixed). To be stricter than main again, re-route and lower the four limits.

## Thermal relief on the outer pours (2026-12-12)

Hand soldering: the F.Cu / B.Cu GND pours and the B.Cu +3V3 strip joined every SMD pad solid (343 pads), so small parts were hard to
tack and prone to tombstone. Zone setting only (no track, via, pad or footprint moved): the three outer pours are now thermal relief
(0.25 mm gap, 0.3 mm spokes, 2 spokes minimum), set in `generate.zone()` and, for the hand-routed board, by
`audit_fix.py pour-relief` (both call `tools/pour_relief.py`). Solid overrides (`pour_relief.SOLID`): U301 LDO tabs (pins 1, 2:
the thermal model of README 5.4 keeps its copper), exposed pads U400 / U401 / U700 / U402 tab, all of U700 (charger) and Q700-Q702,
J1 and J700; plus five pads where DRC gave starved_thermal with one spoke only (C614 2, C666 2, U206 6, LED69 1, LED70 1; LED70 also
went unconnected). Result: solid SMD pads 343 -> 22, DRC 0 violations / 0 unconnected / 0 starved_thermal (only the usual library notes).
