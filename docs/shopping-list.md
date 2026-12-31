# Shopping list

> **SUPERSEDED (2026-12-17) by `docs/order/SHOPPING.md`** (the living tracker: phases, quantities, vendors, order sequence). This file is kept for the history of the part choices and the JLC assembly numbers; its prices and the hardware lines (3.0 mm standoffs) are stale; current stack: M2x5 top screws, printed 1.30 upper spacers (`cad/ASSEMBLY.md`).

Prices from 2026-11-28/29, USD, not quotes: re-check at the shop. Parts source of truth: `pcb/kicad/bom.csv`.
Ready-to-import files per shop: `docs/order/`. Nothing is ordered for you.

## 1. Buy first (gate before the PCB)

| Item | Qty | Price | Where |
|---|---|---|---|
| Gateron LP Magnetic Jade switches | 20 | $17.80 | [Max Gaming](https://us.maxgaming.com/us/switches/jade-low-profile-switch) |
| SC4702SO-N-TR Hall sensors | 20 | $3.40 | [LCSC C52993621](https://www.lcsc.com/product-detail/C52993621.html) |
| SP Keyboards F5 flat caps (sample) | 5 | $7.50 | [SP Keyboards](https://spkeyboards.com/products/f15-profile-flat-keycaps) |
| STM32F723E-DISCO (proves USB HS) | 1 | $39.46 | [ST estore](https://estore.st.com) |
| Old USB cable to cut (brain USB on TP17/18; flash fallback) | 1 | $0 | - |

Then `docs/bringup.md` section A. Order the rest only if it passes.

## 2. Board

| Item | Qty | Price | Where |
|---|---|---|---|
| PCB, 4 layers, 1.2 mm, JLC04121H-7628 | 5 | $45.90 | JLCPCB, `cad/fab/pcb-gerbers.zip` |
| Plate, FR4 1.2 mm, black, no copper | 5 | $21.20 | JLCPCB, same cart, `cad/fab/plate-fr4-gerbers.zip` |
| STM32F723VET6 (U300) | 1 | $16.68 | [Mouser](https://www.mouser.com/c/?q=STM32F723VET6) (0 stock at LCSC) |
| USB4105-GF-A-060 USB-C (J1) | 1 (+1) | $1.01 | [Mouser](https://www.mouser.com/c/?q=USB4105-GF-A-060) (0 stock at LCSC) |
| SN74LV4051APWR mux, TSSOP-16 (U201-U210) | 10 | see `lcsc.csv` | LCSC C7793 |
| LEDs: SK6812MINI-E (76 + 5 spares) | 85 | $5.56 (2026-12-10) | LCSC C5149201 |
| LED load switch TPS2553DBVR (U500), shifter SN74AHCT1G125 (U501) | 3, 5 | $2.28 | LCSC C55266, C7484 |
| LED reservoir 47 uF 1206, 330 R, 75 k | 10, 100, 100 | $1.35 | LCSC C96123, C105881, C23242 |
| SC4702SO-N-TR Hall sensors | 80 | $0.13 | [LCSC C52993621](https://www.lcsc.com/product-detail/C52993621.html) |
| AP2114H-3.3 LDO (U301, rev B U402) | 2 (+3) | $0.25 | LCSC C150716 |
| Rev B: ESP32-S3R8 (U400) | 1 | $3.08 | LCSC C2913194 |
| Rev B: W25Q01JVZEIQ 128 MB flash (U401) | 1 | not checked | [Mouser](https://www.mouser.com/c/?q=W25Q01JVZEIQ) (`mouser.csv`; no LCSC number, so JLC does not place it; fallback W25Q512JVEIQ, 64 MB, same land) |
| Rev B: 40 MHz crystal XL2EL89CPI-111YLC-40M (Y400) | 1 (min 5) | about $0.09 | LCSC C5444549 |
| USBLC6-2SC6 ESD (U303) | 1 (+4) | $0.15 | LCSC C7519 |
| FSUSB42MUX USB switch (U304) | 1 (+1) | about $0.80 (distributor listing, not a quote) | [Mouser 512-FSUSB42MUX](https://www.mouser.com/c/?q=FSUSB42MUX) (`mouser.csv`; no LCSC stock) |
| SMF5.0A TVS (D300) | 1 (+9) | $0.12 | LCSC C151296 |
| MF-NSMF075-2 PTC 0.75 A (F1) | 1 (min 20) | about $0.05 | [LCSC C89653](https://www.lcsc.com/product-detail/C89653.html) |
| 25 MHz crystal TAXM25M4RDBCCT2T (Y1) | 1 (min 10) | about $0.08 | [LCSC C403946](https://www.lcsc.com/product-detail/C403946.html) |
| Ferrite 600 Ω 0805 BLM21AG601SN1D (FB1) | 1 (min 10) | about $0.07 | LCSC C85837 |
| Passives (0402/0603/0805 caps and resistors) | per `lcsc.csv` | $9.22 + about $1 rev B | LCSC |

Passives (LCSC, quantities rounded up to LCSC minimums; also in `docs/order/lcsc.csv`):

| Value | LCSC | Need | Buy | Line |
|---|---|---|---|---|
| Rev B 100 nF 0402 X7R | C1525 | 6 | 100 | about $0.21 (JLC price 2026-12-05) |
| Rev B 1 uF 0402 X5R | C52923 | 2 | 100 | about $0.56 (JLC) |
| Rev B 10 uF 0402 X5R 6.3 V | C15525 | 1 | 100 | about $1.90 (JLC) |
| Rev B 22 pF C0G 0402 | C1555 | 2 | 100 | about $0.17 (JLC) |
| 100 nF 0603 | C14663 | 10 | 100 | $0.48 |
| 12 pF C0G 0603 | C1642 | 2 | 100 | $0.66 |
| 1 uF 0603 | C15849 | 3 | 50 | $0.69 |
| 2.2 uF 0603 | C23630 | 3 | 50 | $0.40 |
| 4.7 uF 0603 10 V | C1705 | 1 | 50 | not priced (C19666 was out of stock) |
| 100 nF 0805 | C49678 | 87 | 120 | $1.39 |
| 10 uF 0805 | C15850 | 3 | 20 | $0.62 |
| 1 uF 0805 | C91186 | 2 | 20 | $1.11 |
| 22 nF X7R 0805 | C107147 | 76 | 100 | $0.62 |
| 4.7 uF 0805 | C1779 | 2 | 20 | $0.45 |
| 2.2 k 0805 | C17520 | 76 | 100 | $0.50 |
| 100 k 0603 | C25803 | 4 | 100 | $0.26 |
| Rev B 10 k 0603 (R402, R403) | C98220 | 2 | 100 | about $0.23 (JLC) |
| 3 k 0.1 % 0603 | C136963 | 1 | 20 | $0.66 |
| 470 R 0603 | C23179 | 1 | 100 | $0.19 |
| 5.1 k 0603 (R301, R302, R331) | C23186 | 3 | 100 | $0.15 |
| 0.47 R 0805 | C25040 | 1 | 100 | $0.70 |

### Alternatives and notes

- **Sensor fallback:** PJSEMI AH49HSC, LCSC C510723, about $0.12. SC4702 range (about ±72.5 mT) vs a 68-75 mT magnet may
  clip: bench test first.
- **MCU:** also DigiKey (about 12.73 EUR, long lead) or ST estore (about $17.10). Authorised distributors only; stock is
  the biggest supply risk.
- **Mux:** DigiKey about $0.38; Nexperia 74LV4051D is the same function (not checked).
- **USB-C:** XKB U262-161N-4BVC11 (LCSC C319148, $0.41, in stock) has the same footprint, stake length unknown. The
  older through-hole USB4085 is out: its legs poke through under a switch.
- **PTC:** rated 6 V; the old 0.5 A part derates to 0.35 A at 60 °C against about 250 mA load. **Crystal:** ESR 40 Ω on the listing (30 in the datasheet),
  -20 to 70 °C; load caps (12 pF) are estimates. **R331 (BOOT0):** now 5.1 k, same part as the CC resistors.
- **Switches:** buy 20 first (the shop showed "20+ left"); Jade Pro (40 gf) only if 30 gf is too light.
- **Keycaps:** no small blank sets (too few matching 1u). F10 flat (18.16 mm, 8.4 mm tall, about $1.25-2) also fits.
  `docs/keycaps.md`.
- **Plate:** FR4 from the PCB fab is the default (fab tolerance ±10 % vs the switch spec +0.01/-0.05 mm: measure).
  Aluminium is stiffer but unpriced and untested near the sensors; **no steel** (magnetic).
- **Case:** home FDM (two halves fit a 180 mm bed), MJF nylon about $16.50 (ask for 100 % solid; thin lap joint), CNC
  aluminium unpriced and would need a CAD review.
- **Assembly:** by hand (iron + hot air). JLC assembly is not planned (section 6 keeps the numbers).
- **Standoffs:** the M2 kits found carry no 3.0 mm female-female part: buy those separately (hex 3.5 mm across flats
  assumed by the CAD).

## 3. Mechanical

| Item | Qty | Price | Where |
|---|---|---|---|
| Jade switches (rest of the set) | 56 (76 total, no spares) | $0.89 each | Max Gaming |
| Flat 1u caps, MX stem, ≤ 18.29 mm | 76 | $1.50 each | SP Keyboards F5, or reuse / print (`docs/keycaps.md`) |
| Case tray (2 halves) | 1 | about $16.50 MJF, or home FDM | `cad/stl/` |
| M2 female-female hex standoff, 3.0 mm | 22 (+3) | - | any; not priced |
| Spacer 1.30 mm, M2 | 22 (+8) | - | printed: `cad/stl/spacer-1.30-plate.stl` |
| M2x5 countersunk screws (top) | 22 (+3) | $9.99 kit | any M2 kit; not M2x8 (`cad/ASSEMBLY.md` "Screws") |
| M2x4 countersunk screws (bottom) | 22 (+3) | - | not in the kit, buy separately |
| Adhesive feet, 1.0 mm | 6 | - | any |

## 4. Tools

Temperature-controlled iron (Pinecil V2 about $26), fine solder, flux, wick, tweezers, magnifier, hot plate or hot air,
paste stencil, multimeter, oscilloscope (VDD/VDDA check), calipers. SWD probe optional (about $13). Software:
`docs/SETUP.md`.

## 5. Totals (priced lines only)

| | Budget | Recommended |
|---|---|---|
| Core: JLC PCB + plate + shipping (about $85), 76 switches, MCU, muxes, sensors, USB-C, other electronics | $203 | $203 |
| Case print (MJF) + M2 kits | $37 | $37 |
| Keycaps (76 F5) | reused / printed | $114 |
| Spare MCU, STM32F723E-DISCO, Pinecil | - | $82 |
| **Total** | **about $240** | **about $436** |

Not priced: LCSC / Mouser / Max Gaming shipping, standoffs, spacers, bottom screws, feet. SWD probe optional
(+$13).

## 6. JLC assembly (**not planned**: the owner hand-builds)

Kept as a reference, checked 2026-12-06 (before the USB switch and R331 changes: figures not rechecked); nothing uploaded or ordered.

Files: `make jlcasm` (also in `make fabpack`) writes `cad/fab/jlc/bom-jlcpcb.csv`, `cpl-jlcpcb.csv`, `CPL-CHECK.md`. Numbers: `python3 pcb/tools/jlc_cost.py`.
Part status: `pcb/jlc_parts.json` (refresh: `pcb/tools/jlc_parts_lookup.py`).

**Facts (published, jlcpcb.com assembly price + capabilities pages):**

| | Economic | Standard |
|---|---|---|
| Boards per order | **2 to 50: one board is not possible** | 2 to 80000 |
| Limits met | 4 layers, 1.2 mm (0.8-1.6), one side, 0.4 mm pitch, single board up to 470 x 500 (ours 254.8 x 132.8; panel limit 250 x 250 is stated for panels: confirm in the quote) | all |
| Setup / stencil | $8.18 / $1.53 | $25.56 / $8.21 (+ fixtures $16.42) |
| Extended part | $3.07 each (Preferred exempt) | $1.53 loading for every unique part |
| SMT joint | $0.0016 | $0.0016 |
| Optional | X-ray $1.64/pc (1-10 pcs): U400 on 2 boards = 2 pcs = $3.28 | same |

Economic wins (Standard A, 2 boards: $179 vs $145). The flash (U401) is not in these figures: the owner buys it at Mouser and solders it. Stencil size surcharge, shipping, tax: not found / not included. The PCB order is unchanged ($45.90, 5 pcs; assemble 2 of them).

**Parts (33 LCSC numbers: 14 Basic, 19 Extended, 0 Preferred; part swaps of 2026-12-07 included). Extended ones:**

| LCSC | Part | JLC stock | Swap to Basic (saves $3.07) |
|---|---|---|---|
| C5270022 | STM32F723VET6 | **0** (C6103859 also 0) | none |
| C403946 | 25 MHz crystal Y1 | 15824 | C9006 (CL 12 pF, ESR 50 ohm: not a drop-in) |
| C2913194 | ESP32-S3R8 | 16680 | none |
| C3025063 | USB4105-GF-A-060 | 3199 | none |
| C128414 | SN74LV4051 (x10) | 800 | none |
| C52993621 | SC4702 sensor (x76) | 2001 (5 boards = 380) | none |
| C150716 / C7519 / C151296 / C89653 | AP2114 / USBLC6 / SMF5.0A / PTC | 17k / 24k / 95k / 5k | none found |
| C5444549 | 40 MHz crystal | 248k | none |
| C85837 / C98220 | ferrite / 10 k | 68k / 9.6M | none looked for (C25804, the Basic 10 k, is fine for JLC assembly) |
| C136963 / C25040 | 3k 0.1 % / 0.47 R | 247k / 10.5k | none |
| C107147 | 22 nF 0805 (x76) | 306k | **C1729** (50 V X7R) |
| C91186 | 1 uF 0805 | 55k | **C28323** (50 V X7R) |
| C1705 | 4.7 uF 0603 | 766k | **C19666** (16 V) |
| C1642 | 12 pF 0603 C0G | 157k | **C38523** (50 V C0G) |

Basic (no fee): all other caps and resistors. The 4 swaps change the bom.csv part numbers (same value and package); the owner decides.
Not sourceable from JLC stock: **STM32F723VET6** (stock moves daily). Options: JLC global sourcing (no price or availability found without a quote), consignment (owner ships the part; fee not found), or the owner solders it afterwards (iron drag soldering, LQFP-100 0.5 mm).

**Options (Economic; all boards the JLC placed; the owner hand-solders one board's worth of the rest, bought with spares):**

| | JLC places | Owner solders | Difficulty | Fees, 2 boards | Total 2 / 3 / 5 boards |
|---|---|---|---|---|---|
| A | all it can source | U300, U401 | iron + hot air for U401 | $75.08 (18 ext) | $145 / $168 / $221 |
| A2 | A + 4 Basic swaps | U300, U401 | iron + hot air for U401 | $62.96 (14 ext) | $133 / $157 / $210 |
| B | A2 minus USB-C | U300, U401, J1 | iron + hot air for U401 (J1 0.5 mm pitch) | $59.83 (13 ext) | $132 / $154 / $204 |
| E | passives, 76 sensors, 10 muxes | U400, U401, U300, J1, U301, U402, U303, D300, F1, Y1, Y400, R330, R333 | hot air or hot plate (QFN, WSON) | $21.64 (2 ext) | $92 / $110 / $152 |
| C | Basic passives only (+4 swaps) | all ICs including 76 SOT-23, sensors | hot air + a long day | $14.25 (0 ext) | $67 / $69 / $75 (only 1 board gets parts) |
| D | nothing | everything | hot air or hot plate | - | $52 (1 board, flash not included) |

"Fees" = setup + stencil + extended fees + joints + JLC's extra parts (overage). Totals = fees + parts JLC buys for all boards + what the owner buys for the rest, electronics only, no shipping, no PCB. The second assembled board costs about $33 more (parts + joints) and is a spare.
Premium of A2 over hand-soldering, 2 boards: **+$82** ($63 fees + $19 for the second board's parts); E: +$40.

**Itemised, A2 (Economic):**

| | 2 boards | 3 | 5 | Kind |
|---|---|---|---|---|
| Setup | 8.18 | 8.18 | 8.18 | published |
| Stencil | 1.53 | 1.53 | 1.53 | published (size surcharge unknown) |
| 14 Extended parts x 3.07 | 42.98 | 42.98 | 42.98 | published |
| SMT joints (1068 per board x 0.0016) | 3.42 | 5.13 | 8.54 | published rate, joints counted from footprints |
| Parts JLC buys (incl. overage 6.86 / 6.11 / 5.51) | 60.41 | 82.19 | 132.31 | estimate: need + loss as the parts API reports, list prices |
| Owner buys U300 (1 board) | 16.68 | 16.68 | 16.68 | STM32 at the Mouser price above |
| **Total** | **133.20** | **156.68** | **210.23** | |

Overage rule is an estimate (min qty and loss count per part from JLC's parts API; JLC's rule page was not found). Joint count: 1168 per board if every part with an LCSC number is placed; 4 through-hole shield stakes of J1 may be billed as manual joints.

**Still the owner's (as in section 3):** switches, caps, standoffs, spacers, screws, plate, case, feet. JLC does not place the switches (not in the BOM). J400 and J2 are not fitted.

**Check before paying:** the rotation of each footprint family in JLC's 3D viewer (`CPL-CHECK.md`: QFN-56, WSON-8, SOT-23 x76, SOT-223, LQFP-100, TSSOP-16, USB-C, crystals). The community rotation tables disagree on QFN-56 and SOT-23; a wrong SOT-23 turn would swap VDD and GND on all 76 sensors.
