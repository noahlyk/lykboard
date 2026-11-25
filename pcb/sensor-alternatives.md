> **Historical record (phase 4 note):** written before the decisions to use a linear Hall sensor (SC4702SO, no TMR), to drop the LEDs, to use 2 copper layers and to move all electronics into a back strip. Findings about the TMR2617, the LEDs, 4 layers and old positions are superseded; see `BUILD-REPORT.md` and `HANDOFF.md`.

# Linear Hall sensor alternatives for the TMR2617S-AAC SOT-23-3 footprint

**Answer: Semiment SC4702SO-N-TR (LCSC C52993621)** is a drop-in with pins 1 VDD, 2 OUT, 3 GND. It gives 20 mV/mT at 3.3 V with a ±72.5 mT linear range, draws 0.7 mA, and costs $0.14 at 100 pcs with 2106 in stock. The fit at 68 mT is tight; see below.
**Low-current fallback: PJSEMI AH49HSC (C510723)**, specified at 3.3 V: 2 mA, ±300 mT, never saturates, but only 3.3 mV/mT.
**Correction to the brief:** the **TI DRV5055/DRV5056 in SOT-23 (DBZ) are pins 1 VCC, 2 OUT, 3 GND, so they DO match.** VCC/GND/OUT is the TO-92 (LPG) order. Source: SBAS640 p.3, §5 "Pin Functions", checked on the rendered page. They work electrically, but at 6 mA typ each they do not fit the 76-sensor USB budget.

Stock and prices checked **2026-11-25** through the JLCPCB parts API (LCSC stock, USD). Mouser and DigiKey were not checked: every site I tried blocks scripted access, and most of the Chinese parts are not listed there anyway.

Footprint: 1 VCC, 2 VOUT, 3 GND (SOT-23-3, pin 3 alone on one side).
Target: 68 mT (680 G) at bottom-out, VCC = 3.3 V, 76 sensors, and a sensor budget of about 400 mA (5.26 mA each).

## Comparison: parts with the matching pinout (seen in the datasheet)

Swing = |S × 68 mT| at 3.3 V. Headroom = the room left between VQ and the linear output limit on that side.

| Part (variant) | LCSC | Pinout source | VCC | Icc typ / max | S @3.3 V | Swing @68 mT | Linear limit @3.3 V | Fits 68 mT? | 76× Icc typ / max | Stock | $ @100 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| **Semiment SC4702SO-N-TR** | C52993621 | p.3 Fig.2 | 2.5–5.5 V | **0.7 mA** / n.s. | 20 mV/mT (typ only) | 1.36 V → 3.01 V | 0.2–3.1 V, BL ±72.5 mT | yes, tight (94 % of BL) | **53 mA** / n.s. | 2106 | 0.140 |
| **PJSEMI AH49HSC** | C510723 | p.2 "Functional Pin Description" | 3–8 V | 2 / 3.2 mA | 3.3 mV/mT | 0.22 V | span 0.85–2.6 V, ±300 mT | yes, huge margin, low resolution | 152 / 243 mA | 2840 | 0.096 |
| TI DRV5053OAQDBZR | C165150 | p.3 Pin Functions | 2.5–38 V | 2.7 / 3.6 mA | −11 (−17.5…−5) mV/mT | 0.75 V (max 1.19 V) | 0.2–1.8 V, VQ 1.02 V, BSAT 73 mT typ | typ yes; worst-case sensitivity saturates | 205 / 274 mA | 133 | 0.480 |
| Semiment SC4101SE-TR | C49363173 | p.3 Fig.2 | 2.5–3.6 / 4.5–5.5 V | 3 mA / n.s. | 10 mV/mT | 0.68 V | 0.2–3.1 V, ±120 mT | yes | 228 mA | **17** | 0.131 |
| HUAXIN HX6659ISO-B | C495742 | p.2 §5 (SOT-23 table) | 2.8–6 V | 3.3 / 5 mA (@5 V) | ≈13.2 mV/mT (ratiometric from 20 @5 V) | 0.90 V → 2.55 V | ~0.1–3.2 V (rail-to-rail; 0.1/4.9 V @5 V) | yes (3.3 V figure derived) | 251 / 380 mA | 2409 | 0.326 |
| HUAXIN HX6659ISO-D | C2762618 | p.2 §5 | 2.8–6 V | 3.3 / 5 mA (@5 V) | ≈19.8 mV/mT (derived) | 1.35 V → 3.0 V | ~0.1–3.2 V | yes, tight (derived) | 251 / 380 mA | 2138 | 0.357 |
| CONNTEK KTH3102-SS3 | C52164313 | p.2 §5 | 3–5.5 V | 4.5 / 5.5 mA @3.3 V | 16.5 (15.3–17.6) mV/mT | 1.12 V (max 1.20) → 2.85 V | 0.25–3.05 V, ±84 mT | yes | 342 / **418** mA | 2739 | 0.156 |
| CONNTEK KTH3101-SS3 | C52164310 | same datasheet | 3–5.5 V | 4.5 / 5.5 mA | 10 mV/mT | 0.68 V | ±140 mT | yes | 342 / 418 mA | 3105 | 0.152 |
| Slkor SL3102-3 (KTH3102 clone) | C50087579 | p.2 §5 | 3–5.5 V | 4.5 mA @3.3 V | 16.5 mV/mT | 1.12 V | 0.25–3.05 V, ±84 mT | yes | 342 mA | 2915 | 0.134 |
| Cosemitech CH604ASR | C2830877 | p.2 §2 (SOT-23-3L column) | 3–15 V | 4 / 8 mA (@5 V) | ≈16.5 mV/mT (ratiometric from 25 @5 V) | 1.12 V | ~0.4–2.9 V (derived from the 5 V limits) | yes (derived) | 304 / 608 mA | 4459 | 0.233 |
| Diodes AH49ENTR-G1 | C314698 | p.2 Pin Description | 3–6.5 V | 3.5 / 4.5 mA (@5 V) | ≈10.6 mV/mT (derived from 16 @5 V) | 0.72 V | span 1.0…VCC−1.0 min → ±0.65 V | marginal; may clip | 266 / 342 mA | 2956 | 0.541 |
| Honeywell SS39ET | C126669 | p.5 Fig.4 | 2.7–6.5 V | 6 / 10 mA | ≈9.2 mV/mT (derived) | 0.63 V | span 1.05…VCC−1.05 min → ±0.6 V | marginal | 456 / 760 mA | 7033 | 0.300 |
| TI DRV5055A3QDBZR | C266128 | p.3 §5 | 3–3.63 / 4.5–5.5 V | 6 / 10 mA | 15 (14.3–15.8) mV/mT | 1.02 V (max 1.07) | 0.2–3.1 V, BL ±88 mT | yes | 456 / 760 mA | 6270 | 0.306 |
| TI DRV5055A4QDBZR | C266123 | p.3 §5 | same | 6 / 10 mA | 7.5 mV/mT | 0.51 V | BL ±176 mT | yes | 456 / 760 mA | 9958 | 0.529 |
| TI DRV5056A3/A4QDBZR (unipolar) | C2866615 / C2152902 | p.3 §5 (SBAS644) | same | 6 / 10 mA | 30 / 15 mV/mT, VQ 0.6 V | 2.04 / 1.02 V | BL 78 / 155 mT | yes (one pole only) | 456 / 760 mA | 0 / 1049 | — / 0.58 |
| Magn-Tek/Novosense MT9102ET | C5447698 | p.1 §5 | 3–5.5 V | 6.0 / 7.0 mA @3.3 V | 16 (14.9–17.1) mV/mT | 1.09 V | rail-to-rail, ±85 mT | yes | 456 / 532 mA | 3103 | 0.275 |
| MT9101ET | C2977713 | same | same | same | 10 mV/mT | 0.68 V | ±135 mT | yes | 456 / 532 mA | 3863 | 0.275 |
| Allegro A1315LLHLX-1-T / A1318LLHLT-1-T | C17661488 / C17502670 | p.3 Terminal List (LH) | 3–3.63 V | 7.7 / 10 mA | 13.5 mV/mT | 0.92 V (max 0.96) | clamp 0.33–2.97 V | yes | 585 / 760 mA | 18 / 117 | 1.71 / 2.04 |
| Melexis MLX90290LSE-AAA-300 (TSOT-3) | C17573642 | p.6 Table 3 | 3.15–5.5 V | 5 / 8 mA | 12.4 mV/mT | 0.84 V | ~0.25–3.05 V | yes | 380 / 608 mA | 0 | — |
| SL3552 (Slkor) | C55121407 | p.1 引脚配置 | 1.8–5.5 V | 2.55 / 2.75 mA @3.3 V | −18 mV/mT | 1.22 V | listing ±90 mT; datasheet gives no output limits | likely (UNVERIFIED range) | 194 / 209 mA | **0** | — |
| Innosen ES4904SO | C5223694 | p.1 §5 (SOT-23 column) | 2.5–6.5 V | ≈1.4 mA (garbled table, UNVERIFIED) | 15 (12–18) mV/mT @3.3 V | 1.02 V (max 1.22) | rail-to-rail (0.1/4.9 V @5 V) | yes | ≈106 mA (UNVERIFIED) | **0** | — |
| Diodes AH49HNTR-G1 (AH49HSC equivalent) | C842147 | p.2 | 3–8 V | 2 / 3.2 mA | 3.3 mV/mT | 0.22 V | ±300 mT | yes | 152 / 243 mA | 0 | — |

n.s. = not specified. "Derived" = the datasheet gives only 5 V figures, so I scaled them by 3.3/5 because the part is stated to be ratiometric. That is not a datasheet number.

## Per-candidate details

### 1. Semiment SC4702SO-N-TR (best fit)
- Datasheet: SC470X Rev.A1.2, LCSC/JLC copy (https://www.lcsc.com/product-detail/C52993621.html). **Pinout: p.3, §4 引脚定义, Fig.2 (SOT23-3L top view): VDD 1, OUT 2, GND 3.** I checked the rendered page.
- Supply 2.5–5.5 V (3.3 V nominal 2.5–3.6 V). Icc 0.7 mA at 3.3 V, 0.9 mA at 5 V (typ; no max given).
- Sensitivity at 3.3 V: **2.0 mV/G = 20 mV/mT** (typ only, no min/max). At 5 V: 3.0 mV/G. Ratiometric error ±2 % over 3.0–3.6 V.
- Linear range BL ±725 G (±72.5 mT) typ; output linear range 0.2 V … VCC−0.2 V. VQ 1.58–1.72 V at 3.3 V. Bipolar (VQ = VCC/2).
- Arithmetic: 20 mV/mT × 68 mT = 1.36 V. Worst-case VQ 1.72 + 1.36 = 3.08 V, against a limit of 3.1 V. Only about 1.5 % of sensitivity tolerance is left, and the datasheet gives no sensitivity tolerance. Face the magnet so the field drives the output **down**, or confirm on a sample that 68 mT at the sensor stays under 72 mT. Either way, check it on a prototype.
- Noise 6 mVpp with an RC filter (about 0.3 mT pp). Bandwidth 250 kHz, power-on time 5 µs.
- Sister part SC4703 (3 mV/G, ±48 mT) has the same pinout and **saturates**.

### 2. PJSEMI AH49HSC (safe, low-current, low resolution)
- Datasheet Rev 2.0 Jun-2023 (https://www.lcsc.com/datasheet/lcsc_datasheet_2004231002_PJSEMI-AH49HSC_C510723.pdf). **Pinout: p.2 "Functional Pin Description": 1 VCC, 2 OUT, 3 GND.** The table calls pin 2 "Open Drain Output", but the features say "Single Current Sourcing Output". Treat that label as a typo (UNVERIFIED).
- Specified **at 3.3 V**: Icc 1.2/2/3.2 mA, VQ 1.45–1.85 V, S 0.33 mV/G = 3.3 mV/mT, span 0.85–2.6 V, ±300 mT linear range.
- Arithmetic: 3.3 × 68 = 0.224 V of travel, which is about 280 counts on a 12-bit 3.3 V ADC. It cannot saturate. Noise is not stated.

### 3. TI DRV5053OAQDBZR (low current, poor stock)
- SLIS153C. **Pinout p.3, Pin Functions: VCC 1 (DBZ), OUT 2, GND 3.**
- 2.5–38 V; Icc 2.7 mA typ, 3.6 mA max. Not ratiometric: VQ 1.02 V, output 0.2–1.8 V.
- S −11 mV/mT typ (−17.5 to −5). BSAT 73 mT typ. 68 mT × 11 = 0.75 V. VQ 1.02 V leaves 0.82 V downward and 0.78 V upward, so the typical part fits. A part at max sensitivity (17.5 mV/mT → 1.19 V) saturates, and a part at min sensitivity gives only 0.34 V. Noise 5 mVpp. Only 133 in stock.

### 4. Matching but over budget or marginal
- **KTH3102-SS3 / SL3102-3**: best accuracy per dollar. Specified at 3.3 V; 4.5 mA typ gives 342 mA for 76, but 5.5 mA max gives 418 mA, over the ~400 mA budget. Use only with power switching or fewer powered at once.
- **HX6659ISO-B**: 3.3 mA typ / 5 mA max, given at 5 V only. 76 × 5 = 380 mA, inside the budget only at the worst-case limit. The current at 3.3 V is not stated (likely lower). Output noise is up to 40–50 mV (max, at 5 V), poor for analog actuation-point sensing.
- **CH604ASR**: datasheet REV 0.8 "advanced information", 5 V figures only, and 8 mA max. Not budget-safe.
- **AH49E**: 5 V figures only. At 3.3 V the guaranteed span of about ±0.65 V is below the ≈0.72 V needed, so it can clip.
- **DRV5055A3/A4 and DRV5056A3/A4**: fully specified at 3.3 V, with good noise (A3 3 mVpp) and good stock, but 6 mA typ each, about 456 mA for 76. Fine for a board with sensor power switching.

## Rejected (checked so nobody re-checks)

Wrong pin order means SOT-23 pin 2 = GND, pin 3 = OUT (1 VDD, 2 GND, 3 OUT) unless noted otherwise.

| Part (LCSC) | Reason |
|---|---|
| Hallwee HAL49ESO (C7420984), HAL4901SO (C7420986), HAL4903SO (C7420990), HAL4904SO (C7420992), HAL403SO (C42387470), HAL9303SO (C19089525) | wrong pin order (1 VDD, 2 GND, 3 Out). HAL403/HAL9303/HAL93D also saturate (±50 / ±39 / ±18.5 mT) |
| Hallwee HAL9303RSO (C42387471) | pin table digits garbled (UNVERIFIED order, same family layout); saturates anyway (4.1 mV/G, ±39 mT) |
| Semiment SC4011SO-N (C18198955), SC4012SO-N (C50199407), SC4015SO-N (C49363171), SC4923SO-N (C49363178), SC4001SE (C496748) | wrong pin order. SC4001 is also 4.5–5.5 V only |
| JSMSEMI JSM601 (C2900634) | wrong pin order (SOT23: VDD 1, GND 2) |
| JSMSEMI OH49E (C49021369) | wrong pin order (image datasheet p.2: 1 VCC, 2 GND, 3 VOUT) |
| HXY HSS39ET (C41364879) | wrong pin order (1 VCC, 2 GND, 3 VOUT) |
| Slkor SLSS49E-3 (C2904393) | wrong pin order (SOT23: 1 VDD, 2 GND, 3 Vout) |
| Slkor SL1321LSW (C55141886) | wrong pin order (1 Vcc, 2 Gnd, 3 Vout) and 3.8–7.5 V |
| Semiment SC4703SO (C50199405), SC4723SO-N (C50199406) | pins OK; saturate (3.0 / 4.5 mV/G at 3.3 V, ±48 mT) |
| Semiment SC4103/SC4104 (SE/SO) | pins OK; saturate (±48 / ±40 mT). SC4102SE (1.5 mV/G, ±80 mT, 3 mA) would fit but 0 stock |
| Cosemitech CH605ASR (C455296) | pins OK; 5 mV/G at 5 V → ~33 mV/mT at 3.3 V → 2.2 V, saturates (±44 mT) |
| Cross-chip CC6503ST3/RST3 (C22391861/2), CC6511ST3 (C22391865) | pins OK; 5 / 4.5 mV/G → saturate; 6 / 4.5 mA |
| HUAXIN HX6639ISO-D (C558886), HAL93DSO, KTH5643A4 | 13 mV/G, ±18.5 mT, saturate |
| KTH3103/3105/3110/3113, SL3103/3105/3110/3113 | pins OK; ±62 / 42 / 21 / 15 mT at 3.3 V, saturate |
| MT9103ET, MT9105ET | pins OK; ±63 / ±43 mT at 3.3 V, saturate; 6 mA |
| Slkor SL3554 (C55121249) | pins OK, 1.65 mA; 4 mV/G, ±38.7 mT, saturates |
| DRV5055A1/A2, DRV5056A1/A2, DRV5053PA/RA/EA/VA | ranges ≤ ±44 mT (or BSAT ≤ 35 mT), saturate |
| DRV5057 (all) | PWM output, not analog |
| GoChip GH39FKSW (C266230) | pins OK (SOT23-3L column: VDD 1, VOUT 2, GND 3); 5 V spec only, span 1.05…VCC−1.05 → ±0.6 V at 3.3 V vs ≈0.8 V needed; 6–9 mA |
| XLSEMI XL592 (C48031625) | pins OK; 6.5 mA (budget); sensitivity condition not stated. XL594/596: no datasheet (UNVERIFIED) |
| Diodes AH49FNTR-G1 (SC-59, C176936) | SC59 pins OK (1 VCC, 2 OUT, 3 GND); 2.1 mV/G at 5 V → ~0.94 V needed vs ~0.85 V span at 3.3 V; 30 in stock |
| Allegro A1308 (all), A1309, A1324/A1325/A1326, A1388/A1389, ALS31000 | LH pinout matches (1 VCC, 2 VOUT, 3 GND), but **4.5–5.5 V only** |
| Allegro A1304 | 3.3 V, pins OK; 4 mV/G, ±37.5 mT, saturates |
| Allegro A1315/A1318/A1319 -2/-5 variants | 2.5 / 5 mV/G at 3.3 V → 1.7 / 3.4 V swing, saturate; -1 variants are in the table (7.7 mA) |
| Melexis MLX90290 5 V variants (-5xx), MLX90242 | 5 V only |
| Melexis MLX92292, MLX92211, Infineon TLE/TLI/TLV49xx, Diodes AH3563/AH376/AH3767/AH920/AH9250, MDT TMR13xx/TMR12xx/TMR11xx, AMR1320S, Yspring TMR1xxx | switches/latches (digital), not linear, though LCSC lists them as linear |
| Silicon Labs Si7210/7211 | SOT-23-5 (and I²C on Si7210) |
| MDT TMR2503S, TMR2584, TMR2083, TMR2001, TMR2108 | SOT-23-5 or other packages; TMR2615/TMR2623/TMR265x are DFN only |
| Honeywell SS49E, SS59ET | TO-92 / SOT-89 (SS39ET is the SOT-23 member, in the table) |
| Alfa AH602SU (C5378282) | pins OK (SOT23-3L: Vcc 1, Vout 2, GND 3); 5 mA, 2.5 mV/G at 5 V; 0 stock |
| Innosen ES49ESSO, ES491SO, ES4903SO | ES4903: pins OK but 3.7 mV/G at 3.3 V → saturates; ES491: 15 mV/G. ES49ES pinout not checked (UNVERIFIED), 0 stock |
| DDF49E (C53199178), HX491ISO-B (C55502951), HAL4902SO, HAL4391–4397NSO, SC4015SO-N-A, AH3601, EST248L | **no datasheet obtainable** via the JLC API: pinout UNVERIFIED, not listed as candidates |

Rejected count: about 95 part numbers (≈30 linear parts on pin order or saturation, the rest 5 V-only, digital, wrong package or no datasheet).

## 76-sensor USB current budget

Budget: 500 mA (USB) − MCU ~57 mA − 10 muxes (µA–low mA) − ME6211 quiescent ≈ **~400 mA for sensors, < 5.26 mA each**.

| Part | 76 × typ | 76 × max | Headroom vs 400 mA (typ) | Verdict |
|---|---|---|---|---|
| SC4702 | 53 mA | n.s. | ~347 mA | fits easily, no power switching |
| ES4904SO | ≈106 mA (UNVERIFIED) | — | — | 0 stock |
| AH49HSC / AH49H | 152 mA | 243 mA | 248 mA | fits |
| SL3552 | 194 mA | 209 mA | 206 mA | fits, 0 stock |
| DRV5053OA | 205 mA | 274 mA | 195 mA | fits; 133 in stock |
| SC4101SE | 228 mA | n.s. | 172 mA | fits; 17 in stock |
| HX6659ISO-B/D | 251 mA (5 V figure) | 380 mA | 149 mA | fits, no margin at max |
| AH49ENTR | 266 mA (5 V figure) | 342 mA | 134 mA | fits; may clip at 68 mT |
| CH604ASR | 304 mA | 608 mA | 96 mA | fails at max |
| KTH3102 / SL3102 | 342 mA | 418 mA | 58 mA | fails at max |
| MLX90290-300 | 380 mA | 608 mA | — | fails |
| DRV5055/5056, MT910x, SS39ET | 456 mA | 532–760 mA | — | fails; needs power switching |
| A1315/A1318 | 585 mA | 760 mA | — | fails |

Only the SC4702 leaves real margin (about 7× below the budget). AH49HSC and DRV5053OA fit at their max ratings.

## Unverified / open items
- SC4702: no min/max on sensitivity or BL, so the margin at 68 mT is unknown. Measure on samples before ordering 76+.
- AH49HSC: the "Open Drain Output" label in the pin table conflicts with "current sourcing" in the features (UNVERIFIED); noise is not stated.
- The 3.3 V figures for HX6659, CH604, AH49E and SS39ET are derived by ratiometric scaling, not taken from the datasheets.
- ES4904SO current: the table is garbled in text extraction.
- HAL9303RSO pin order: digits garbled.
- Parts with no datasheet: DDF49E, HX491ISO-B, HAL4902SO, HAL439xNSO, XL594/596, ES49ESSO.
- Mouser and DigiKey prices and stock: not checked.
