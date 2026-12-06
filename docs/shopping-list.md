# Shopping list

Prices from 2026-11-28/29, USD, not quotes: re-check at the shop. Parts source of truth: `pcb/kicad/bom.csv`.
Ready-to-import files per shop: `docs/order/`. Nothing is ordered for you.

## 1. Buy first (gate before the PCB)

| Item | Qty | Price | Where |
|---|---|---|---|
| Gateron LP Magnetic Jade switches | 20 | $17.80 | [Max Gaming](https://us.maxgaming.com/us/switches/jade-low-profile-switch) |
| SC4702SO-N-TR Hall sensors | 20 | $3.40 | [LCSC C52993621](https://www.lcsc.com/product-detail/C52993621.html) |
| SP Keyboards F5 flat caps (sample) | 5 | $7.50 | [SP Keyboards](https://spkeyboards.com/products/f15-profile-flat-keycaps) |
| STM32F723E-DISCO (proves USB HS) | 1 | $39.46 | [ST estore](https://estore.st.com) |
| Old USB cable to cut (first flash) | 1 | $0 | - |

Then `docs/bringup.md` section A. Order the rest only if it passes.

## 2. Board

| Item | Qty | Price | Where |
|---|---|---|---|
| PCB, 4 layers, 1.2 mm, JLC04121H-7628 | 5 | $45.90 | JLCPCB, `cad/fab/pcb-gerbers.zip` |
| Plate, FR4 1.2 mm, black, no copper | 5 | $21.20 | JLCPCB, same cart, `cad/fab/plate-fr4-gerbers.zip` |
| STM32F723VET6 (U300) | 1 | $16.68 | [Mouser](https://www.mouser.com/c/?q=STM32F723VET6) (0 stock at LCSC) |
| USB4105-GF-A-060 USB-C (J1) | 1 (+2) | $1.01 | [Mouser](https://www.mouser.com/c/?q=USB4105-GF-A-060) (0 stock at LCSC) |
| SN74LV4051ADR mux (U201-U210) | 10 (+2) | $0.93 | [LCSC C128414](https://www.lcsc.com/product-detail/C128414.html) or DigiKey |
| SC4702SO-N-TR Hall sensors | 80 | $0.13 | [LCSC C52993621](https://www.lcsc.com/product-detail/C52993621.html) |
| AP2114H-3.3 LDO (U301, rev B U402) | 2 (+2) | $0.25 | LCSC C150716 |
| Rev B: ESP32-S3R8 (U400) | 1 | $3.08 | LCSC C2913194 |
| Rev B: W25Q512JVEIQ 64 MB flash (U401) | 1 | $9.34 | LCSC C7389628 (fallback W25Q256JVEIQ C97522, 32 MB) |
| Rev B: 40 MHz crystal X322540MPB4SI (Y400) | 1 (min 3) | $0.11 | LCSC C9010 |
| USBLC6-2SC6 ESD (U303) | 1 (+4) | $0.15 | LCSC C7519 |
| SMF5.0A TVS (D300) | 1 (+4) | $0.12 | LCSC C151296 |
| MF-NSMF075-2 PTC 0.75 A (F1) | 1 (min 20) | about $0.05 | [LCSC C89653](https://www.lcsc.com/product-detail/C89653.html) |
| 25 MHz crystal 3S25000068 (Y1) | 1 (min 5) | about $0.09 | [LCSC C516567](https://www.lcsc.com/product-detail/C516567.html) |
| Ferrite 600 Ω 0805 (FB1) | 1 | about $0.01 | LCSC C1017 |
| Passives (0402/0603/0805 caps and resistors) | per `lcsc.csv` | $9.22 + about $1 rev B | LCSC |

Passives (LCSC, quantities rounded up to LCSC minimums; also in `docs/order/lcsc.csv`):

| Value | LCSC | Need | Buy | Line |
|---|---|---|---|---|
| Rev B 100 nF 0402 X7R | C1525 | 6 | 100 | about $0.21 (JLC price 2026-12-05) |
| Rev B 1 uF 0402 X5R | C52923 | 2 | 100 | about $0.56 (JLC) |
| Rev B 10 uF 0402 X5R 6.3 V | C15525 | 1 | 100 | about $1.90 (JLC) |
| Rev B 22 pF C0G 0402 | C1555 | 2 | 100 | about $0.17 (JLC) |
| 100 nF 0603 | C14663 | 9 | 100 | $0.48 |
| 12 pF C0G 0603 | C1642 | 2 | 100 | $0.66 |
| 1 uF 0603 | C15849 | 3 | 50 | $0.69 |
| 2.2 uF 0603 | C23630 | 3 | 50 | $0.40 |
| 4.7 uF 0603 10 V | C1705 | 1 | 10 | not priced (C19666 was out of stock) |
| 100 nF 0805 | C49678 | 87 | 100 | $1.39 |
| 10 uF 0805 | C15850 | 3 | 20 | $0.62 |
| 1 uF 0805 | C91186 | 2 | 20 | $1.11 |
| 22 nF X7R 0805 | C107147 | 76 | 100 | $0.62 |
| 4.7 uF 0805 | C1779 | 2 | 20 | $0.45 |
| 2.2 k 0805 | C17520 | 76 | 100 | $0.50 |
| 100 k 0603 | C25803 | 4 | 100 | $0.26 |
| Rev B 10 k 0603 (R402, R403) | C25804 | 2 | 100 | not priced |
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
- **PTC:** rated 6 V; the old 0.5 A part derates to 0.35 A at 60 °C against about 250 mA load. **Crystal:** ESR 30 Ω,
  -20 to 70 °C; load caps (12 pF) are estimates. **R331 (BOOT0):** now 5.1 k, same part as the CC resistors.
- **Switches:** buy 20 first (the shop showed "20+ left"); Jade Pro (40 gf) only if 30 gf is too light.
- **Keycaps:** no small blank sets (too few matching 1u). F10 flat (18.16 mm, 8.4 mm tall, about $1.25-2) also fits.
  `docs/keycaps.md`.
- **Plate:** FR4 from the PCB fab is the default (fab tolerance ±10 % vs the switch spec +0.01/-0.05 mm: measure).
  Aluminium is stiffer but unpriced and untested near the sensors; **no steel** (magnetic).
- **Case:** home FDM (two halves fit a 180 mm bed), MJF nylon about $16.50 (ask for 100 % solid; thin lap joint), CNC
  aluminium unpriced and would need a CAD review.
- **Assembly:** hand-solder is the default (about a day). JLC partial assembly of the 76 sensors and passives is
  possible, but the MCU, muxes and USB-C are 0 stock at LCSC and would have to be consigned; fees not checked.
- **Standoffs:** the M2 kits found carry no 3.0 mm female-female part: buy those separately (hex 3.5 mm across flats
  assumed by the CAD).

## 3. Mechanical

| Item | Qty | Price | Where |
|---|---|---|---|
| Jade switches (rest of the set) | 60 (80 total) | $0.89 each | Max Gaming |
| Flat 1u caps, MX stem, ≤ 18.29 mm | 76 | $1.50 each | SP Keyboards F5, or reuse / print (`docs/keycaps.md`) |
| Case tray (2 halves) | 1 | about $16.50 MJF, or home FDM | `cad/stl/` |
| M2 female-female hex standoff, 3.0 mm | 22 (+3) | - | any; not priced |
| Spacer 1.30 mm, M2 | 22 | - | washers or printed |
| M2x5 button head screws (top) | 22 | $9.99 kit | any M2 kit |
| M2x3 countersunk screws (bottom) | 22 | - | not in the kit, buy separately |
| Film tape 0.15 mm (plate edge) | about 0.7 m | - | any |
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

Not priced: LCSC / Mouser / Max Gaming shipping, standoffs, spacers, bottom screws, tape, feet. SWD probe optional
(+$13).
