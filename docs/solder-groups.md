# Solder groups and parts counts

Sorting list for hand-assembling the keyboard board (rev C, 76 keys). One bag or cup per group below, soldered in this order (A to H), with I and J left for the wireless work.

**How to read the counts**

- **Need** is the quantity on the board in this group, counted from `pcb/kicad/bom.csv` by reference designator.
- **Bought** is the quantity actually ordered on that line (`docs/order/lcsc.csv`, `docs/order/purchased.md`, the Mouser order). It is the whole line: several groups share one line, so the totals table at the end shows what is left.
- **Status** is what the order records say. The LCSC parcel (47 lines, ordered 12-13) and the Mouser parts are received (Mouser 12-11, LCSC 12-17). Count each bag against its Bought column as you open it.
- **MPN**, **Mouser PN** and **Match** come from `docs/order/mouser-map.csv` (notes, product links and how each was checked are there). `exact` is the same MPN on Mouser, `equivalent` a same-spec part (see the note in the CSV), `not found` means no Mouser listing was found. A Mouser PN in brackets means it was not recorded (page exists but the number was not read, or no listing). All were read from search results, none from an opened product page, and nothing was bought or put in a cart: check the page before ordering.

## A. USB-C entry

Build and test this first with no other chip fitted.

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| FSUSB42MUX | MSOP-10 | U304 | 1 | 3 | Mouser | FSUSB42MUX | 512-FSUSB42MUX | bought at Mouser | received 12-11 |
| USB4105-GF-A-060 | USB-C receptacle | J1 | 1 | 3 | Mouser | USB4105-GF-A-060 | 640-USB4105-GF-A-060 | bought at Mouser | received 12-11 |
| USBLC6-2SC6 | SOT-23-6 | U303 | 1 | 5 | LCSC C7519 | USBLC6-2SC6 | (not recorded) | exact | received 12-17 |
| 100 n (CL10B104KB8NNNC) | 0603 | C331 | 1 | 200 | LCSC C14663 | CL10B104KB8NNNC | 187-CL10B104KB8NNNC | exact | received 12-17 |
| 5.1 k | 0603 | R301 R302 | 2 | 100 | LCSC C23186 | 0603WAF5101T5E | 303-0603WAF5101T5E | exact | received 12-17 |
| MF-NSMF075-2 | fuse 1206 | F1 | 1 | 20 | LCSC C89653 | MF-NSMF075-2 | (not recorded) | not found | received 12-17 |
| 1 u | 0805 | C330 | 1 | 20 | LCSC C91186 | CC0805KKX7R8BB105 | (not recorded) | not found | received 12-17 |
| SMF5.0A | SOD-123F | D300 | 1 | 10 | LCSC C151296 | SMF5.0A | (not recorded) | equivalent | received 12-17 |

## B. 3.3 V power and analog filter

Main 3.3 V LDO and the filter cluster that makes the F723 analog supply (they sit together at the top-left of the board).

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| 4.7 u | 0805 | C301 C323 | 2 | 20 | LCSC C1779 | CL21A475KAQNNNE | 187-CL21A475KAQNNNE | exact | received 12-17 |
| 10 u | 0805 | C303 C304 | 2 | 20 | LCSC C15850 | CL21A106KAYNNNE | 187-CL21A106KAYNNNE | exact | received 12-17 |
| 0.47 R | 0805 | R333 | 1 | 100 | LCSC C25040 | 0805W8F470LT5E | (not recorded) | not found | received 12-17 |
| 100 n | 0805 | C305 | 1 | 120 | LCSC C49678 | CC0805KRX7R9BB104 | 603-CC805KRX7R9BB104 | exact | received 12-17 |
| 600R@100MHz ferrite | 0805 | FB1 | 1 | 10 | LCSC C85837 | BLM21AG601SN1D | (not recorded) | exact | received 12-17 |
| AP2114H-3.3TRG1 | SOT-223 | U301 | 1 | 5 | LCSC C150716 | AP2114H-3.3TRG1 | (not recorded) | exact | received 12-17 |

## C. F723 core

STM32F723, its crystal, decoupling and the sense resistors. J2 (SWD) is a pad row; a 1x5 1.27 mm header is optional.

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| STM32F723VET6 | LQFP-100 | U300 | 1 | 1 | Mouser | STM32F723VET6 | 511-STM32F723VET6 | bought at Mouser | received 12-11 |
| 12 p | 0603 | C327 C328 | 2 | 100 | LCSC C1642 | 0603CG120J500NT | (not recorded) | not found | received 12-17 |
| 4.7 u | 0603 | C319 | 1 | 20 | LCSC C1705 | CL10A475KP8NNNC | 187-CL10A475KP8NNNC | exact | received 12-17 |
| 100 n (CL10B104KB8NNNC) | 0603 | C310 C311 C313 C320 C321 C322 C324 C325 C326 | 9 | 200 | LCSC C14663 | CL10B104KB8NNNC | 187-CL10B104KB8NNNC | exact | received 12-17 |
| 1 u | 0603 | C312 C317 C318 | 3 | 50 | LCSC C15849 | CL10A105KB8NNNC | 187-CL10A105KB8NNNC | exact | received 12-17 |
| 470 R | 0603 | R332 | 1 | 100 | LCSC C23179 | 0603WAF4700T5E | 303-0603WAF4700T5E | exact | received 12-17 |
| 5.1 k | 0603 | R331 | 1 | 100 | LCSC C23186 | 0603WAF5101T5E | 303-0603WAF5101T5E | exact | received 12-17 |
| 2.2 u | 0603 | C314 C315 C316 | 3 | 50 | LCSC C23630 | CL10A225KO8NNNC | (not recorded) | equivalent | received 12-17 |
| 100 k | 0603 | R340 R341 R342 | 3 | 100 | LCSC C25803 | 0603WAF1003T5E | (not recorded) | not found | received 12-17 |
| 3 k 0.1 % | 0603 | R330 | 1 | 20 | LCSC C136963 | RT0603BRD073KL | (not recorded) | not found | received 12-17 |
| 25 MHz crystal | 3225, 4-pin | Y1 | 1 | 10 | LCSC C403946 | TAXM25M4RDBCCT2T | (not recorded) | not found | received 12-17 |

## D. Muxes

Ten 8:1 analog muxes between the sensor array and the F723.

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| SN74LV4051APWR | TSSOP-16 | U201-U210 | 10 | 10 | LCSC C7793 | SN74LV4051APWR | (not recorded) | exact | received 12-17 |
| 100 n | 0805 | C201-C210 | 10 | 120 | LCSC C49678 | CC0805KRX7R9BB104 | 603-CC805KRX7R9BB104 | exact | received 12-17 |

## E. ESP32 brain

ESP32-S3, its flash, crystal, decoupling and its own 3.3 V LDO (U402).

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| W25Q01JVZEIQ | WSON-8 | U401 | 1 | 1 | Mouser | W25Q01JVZEIQ | (Mouser, number not recorded) | bought at Mouser | received 12-11 |
| 100 n (CL05B104KO5NNNC) | 0402 | C401 C402 C404 C405 C407 C410 | 6 | 100 | LCSC C1525 | CL05B104KO5NNNC | 187-CL05B104KO5NNNC | exact | received 12-17 |
| 22 p | 0402 | C430 C431 | 2 | 100 | LCSC C1555 | 0402CG220J500NT | (not recorded) | not found | received 12-17 |
| 10 u (CL05A106MQ5NUNC) | 0402 | C400 | 1 | 100 | LCSC C15525 | CL05A106MQ5NUNC | 187-CL05A106MQ5NUNC | exact | received 12-17 |
| 10 u | 0805 | C421 | 1 | 20 | LCSC C15850 | CL21A106KAYNNNE | 187-CL21A106KAYNNNE | exact | received 12-17 |
| 100 k | 0603 | R400 | 1 | 100 | LCSC C25803 | 0603WAF1003T5E | (not recorded) | not found | received 12-17 |
| 1 u | 0402 | C403 C406 | 2 | 100 | LCSC C52923 | CL05A105KA5NQNC | 187-CL05A105KA5NQNC | exact | received 12-17 |
| 1 u | 0805 | C420 | 1 | 20 | LCSC C91186 | CC0805KKX7R8BB105 | (not recorded) | not found | received 12-17 |
| 10 k | 0603 | R402 R403 | 2 | 100 | LCSC C98220 | RC0603FR-0710KL | 603-RC0603FR-0710KL | exact | received 12-17 |
| AP2114H-3.3TRG1 | SOT-223 | U402 | 1 | 5 | LCSC C150716 | AP2114H-3.3TRG1 | (not recorded) | exact | received 12-17 |
| ESP32-S3R8 | QFN-56 (hand/hot air) | U400 | 1 | 1 | LCSC C2913194 | ESP32-S3R8 | 356-ESP32-S3R8 | exact | received 12-17 |
| 40 MHz crystal | 3225, 4-pin | Y400 | 1 | 5 | LCSC C5444549 | XL2EL89CPI-111YLC-40M | (not recorded) | not found | received 12-17 |

## F. Sensor array

One sensor, one resistor and two caps per key. Bag by row.

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| 2.2 k | 0805 | R1-R76 | 76 | 100 | LCSC C17520 | 0805W8F2201T5E | (not recorded) | not found | received 12-17 |
| 100 n | 0805 | C1-C76 | 76 | 120 | LCSC C49678 | CC0805KRX7R9BB104 | 603-CC805KRX7R9BB104 | exact | received 12-17 |
| 22 n | 0805 | C101-C176 | 76 | 100 | LCSC C107147 | CC0805KRX7R9BB223 | (not recorded) | not found | received 12-17 |
| SC4702SO-N-TR | SOT-23 | U1-U76 | 76 | 80 | LCSC C52993621 | SC4702SO-N-TR | (not recorded) | not found | received 12-17 |

## G. LED supply

Power switch and level shifter for the LED chain.

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| 100 n (CL10B104KB8NNNC) | 0603 | C500 C502 | 2 | 200 | LCSC C14663 | CL10B104KB8NNNC | 187-CL10B104KB8NNNC | exact | received 12-17 |
| 75 k | 0603 | R500 | 1 | 100 | LCSC C23242 | 0603WAF7502T5E | (not recorded) | not found | received 12-17 |
| 100 k | 0603 | R501 R503 | 2 | 100 | LCSC C25803 | 0603WAF1003T5E | (not recorded) | not found | received 12-17 |
| TPS2553DBVR | SOT-23-6 | U500 | 1 | 3 | LCSC C55266 | TPS2553DBVR | (not recorded) | exact | received 12-17 |
| 47 u | 1206 | C501 | 1 | 10 | LCSC C96123 | CL31A476MPHNNNE | 187-CL31A476MPHNNNE | exact | received 12-17 |
| SN74LV1T34DBVR | SOT-23-5 | U501 | 1 | 5 | LCSC C100024 | SN74LV1T34DBVR | 595-SN74LV1T34DBVR | exact | received 12-17 |
| 330 R | 0603 | R504 | 1 | 100 | LCSC C105881 | RC0603FR-07330RL | (not recorded) | exact | received 12-17 |

## H. LEDs

Keep sealed until used (moisture-sensitive).

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| 100 n (CL10B104KB8NNNC) | 0603 | C601-C676 | 76 | 200 | LCSC C14663 | CL10B104KB8NNNC | 187-CL10B104KB8NNNC | exact | received 12-17 |
| SK6812MINI-E | through-board | LED1-LED76 | 76 | 85 | LCSC C5149201 | SK6812MINI-E | (not recorded) | not found | received 12-17 |

## I. Later: battery and charger

Rev C wireless power. Not before the radio work.

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| 4.7 n | 0603 | C704 | 1 | 50 | LCSC C1621 | CL10B472KB8NNNC | (not recorded) | equivalent | received 12-17 |
| 2.2 k | 0603 | R700 R701 | 2 | 100 | LCSC C4190 | 0603WAF2201T5E | (not recorded) | exact | received 12-17 |
| 2N7002 | SOT-23 | Q701 Q702 | 2 | 50 | LCSC C8545 | 2N7002 | 512-2N7002 | equivalent | received 12-17 |
| 100 n (CL10B104KB8NNNC) | 0603 | C703 | 1 | 200 | LCSC C14663 | CL10B104KB8NNNC | 187-CL10B104KB8NNNC | exact | received 12-17 |
| AO3401A | SOT-23 | Q700 Q703 | 2 | 5 | LCSC C15127 | AO3401A | (not recorded) | not found | received 12-17 |
| BQ24075RGTR | VQFN-16 | U700 | 1 | 6 | LCSC C15464 | BQ24075RGTR | 595-BQ24075RGTR | exact | received 12-17 |
| 10 u | 0805 | C701 C702 | 2 | 20 | LCSC C15850 | CL21A106KAYNNNE | 187-CL21A106KAYNNNE | exact | received 12-17 |
| 1 M | 0603 | R706 R709 R710 R714 | 4 | 100 | LCSC C22935 | 0603WAF1004T5E | (not recorded) | not found | received 12-17 |
| 68 k | 0603 | R707 | 1 | 100 | LCSC C23231 | 0603WAF6802T5E | (not recorded) | not found | received 12-17 |
| 100 k | 0603 | R703 R705 R708 | 3 | 100 | LCSC C25803 | 0603WAF1003T5E | (not recorded) | not found | received 12-17 |
| JST PH 2-pin SMD socket (no cell) | S2B-PH-SM4-TB | J700 | 1 | 12 | LCSC C47647 | S2B-PH-SM4-TB | (not recorded) | equivalent | received 12-17 |
| 1 u | 0805 | C700 | 1 | 20 | LCSC C91186 | CC0805KKX7R8BB105 | (not recorded) | not found | received 12-17 |
| 10 k | 0603 | R702 R713 | 2 | 100 | LCSC C98220 | RC0603FR-0710KL | 603-RC0603FR-0710KL | exact | received 12-17 |
| XKB5858-Z-F latching button (not on bom.csv) | SMD | SW700 | 1 | 5 | LCSC C780036 | XKB5858-Z-F | (not recorded) | not found | received 12-17 |
| LiPo YDL 403450 650 mAh, protected, JST PH | cell | (cell) | 1 | 0 | - | - | - | not bought | NOT BOUGHT (1 in cart: YDL) |

## J. Later: radio

Needs the E73 module.

| Part | Package | Refs | Need | Bought | Source | MPN | Mouser PN | Match | Status |
|---|---|---|---:|---:|---|---|---|---|---|
| 12 p | 0603 | C802 C803 | 2 | 100 | LCSC C1642 | 0603CG120J500NT | (not recorded) | not found | received 12-17 |
| 100 n (CL10B104KB8NNNC) | 0603 | C801 | 1 | 200 | LCSC C14663 | CL10B104KB8NNNC | 187-CL10B104KB8NNNC | exact | received 12-17 |
| 10 u | 0805 | C800 | 1 | 20 | LCSC C15850 | CL21A106KAYNNNE | 187-CL21A106KAYNNNE | exact | received 12-17 |
| 32.768 kHz crystal | 3215, 2-pin | Y800 | 1 | 5 | LCSC C99010 | Q13FC13500003 | (not recorded) | not found | received 12-17 |
| E73-2G4M08S1C | module | U800 | 1 | 0 | - | - | - | not bought | NOT BOUGHT (2 in cart: Ebyte or RobotShop) |

## Totals per order line (whole board)

| Line | Part | Need (all groups) | Bought | Spare | Note |
|---|---|---:|---:|---:|---|
| Mouser | FSUSB42MUX (MSOP-10) | 1 | 3 | 2 |  |
| Mouser | STM32F723VET6 (LQFP-100) | 1 | 1 | 0 | no spare |
| Mouser | USB4105-GF-A-060 (USB-C receptacle) | 1 | 3 | 2 |  |
| Mouser | W25Q01JVZEIQ (WSON-8) | 1 | 1 | 0 | no spare |
| LCSC C1525 | 100 n (CL05B104KO5NNNC) (0402) | 6 | 100 | 94 |  |
| LCSC C1555 | 22 p (0402) | 2 | 100 | 98 |  |
| LCSC C1621 | 4.7 n (0603) | 1 | 50 | 49 |  |
| LCSC C1642 | 12 p (0603) | 4 | 100 | 96 |  |
| LCSC C1705 | 4.7 u (0603) | 1 | 20 | 19 |  |
| LCSC C1779 | 4.7 u (0805) | 2 | 20 | 18 |  |
| LCSC C4190 | 2.2 k (0603) | 2 | 100 | 98 |  |
| LCSC C7519 | USBLC6-2SC6 (SOT-23-6) | 1 | 5 | 4 |  |
| LCSC C7793 | SN74LV4051APWR (TSSOP-16) | 10 | 10 | 0 | no spare |
| LCSC C8545 | 2N7002 (SOT-23) | 2 | 50 | 48 |  |
| LCSC C14663 | 100 n (CL10B104KB8NNNC) (0603) | 90 | 200 | 110 |  |
| LCSC C15127 | AO3401A (SOT-23) | 2 | 5 | 3 |  |
| LCSC C15464 | BQ24075RGTR (VQFN-16) | 1 | 6 | 5 |  |
| LCSC C15525 | 10 u (CL05A106MQ5NUNC) (0402) | 1 | 100 | 99 |  |
| LCSC C15849 | 1 u (0603) | 3 | 50 | 47 |  |
| LCSC C15850 | 10 u (0805) | 6 | 20 | 14 |  |
| LCSC C17520 | 2.2 k (0805) | 76 | 100 | 24 |  |
| LCSC C22935 | 1 M (0603) | 4 | 100 | 96 |  |
| LCSC C23179 | 470 R (0603) | 1 | 100 | 99 |  |
| LCSC C23186 | 5.1 k (0603) | 3 | 100 | 97 |  |
| LCSC C23231 | 68 k (0603) | 1 | 100 | 99 |  |
| LCSC C23242 | 75 k (0603) | 1 | 100 | 99 |  |
| LCSC C23630 | 2.2 u (0603) | 3 | 50 | 47 |  |
| LCSC C25040 | 0.47 R (0805) | 1 | 100 | 99 |  |
| LCSC C25803 | 100 k (0603) | 9 | 100 | 91 |  |
| LCSC C47647 | JST PH 2-pin SMD socket (no cell) (S2B-PH-SM4-TB) | 1 | 12 | 11 |  |
| LCSC C49678 | 100 n (0805) | 87 | 120 | 33 |  |
| LCSC C52923 | 1 u (0402) | 2 | 100 | 98 |  |
| LCSC C55266 | TPS2553DBVR (SOT-23-6) | 1 | 3 | 2 |  |
| LCSC C85837 | 600R@100MHz ferrite (0805) | 1 | 10 | 9 |  |
| LCSC C89653 | MF-NSMF075-2 (fuse 1206) | 1 | 20 | 19 |  |
| LCSC C91186 | 1 u (0805) | 3 | 20 | 17 |  |
| LCSC C96123 | 47 u (1206) | 1 | 10 | 9 |  |
| LCSC C98220 | 10 k (0603) | 4 | 100 | 96 |  |
| LCSC C99010 | 32.768 kHz crystal (3215, 2-pin) | 1 | 5 | 4 |  |
| LCSC C100024 | SN74LV1T34DBVR (SOT-23-5) | 1 | 5 | 4 |  |
| LCSC C105881 | 330 R (0603) | 1 | 100 | 99 |  |
| LCSC C107147 | 22 n (0805) | 76 | 100 | 24 |  |
| LCSC C136963 | 3 k 0.1 % (0603) | 1 | 20 | 19 |  |
| LCSC C150716 | AP2114H-3.3TRG1 (SOT-223) | 2 | 5 | 3 |  |
| LCSC C151296 | SMF5.0A (SOD-123F) | 1 | 10 | 9 |  |
| LCSC C403946 | 25 MHz crystal (3225, 4-pin) | 1 | 10 | 9 |  |
| LCSC C780036 | XKB5858-Z-F latching button (not on bom.csv) (SMD) | 1 | 5 | 4 |  |
| LCSC C2913194 | ESP32-S3R8 (QFN-56 (hand/hot air)) | 1 | 1 | 0 | no spare |
| LCSC C5149201 | SK6812MINI-E (through-board) | 76 | 85 | 9 |  |
| LCSC C5444549 | 40 MHz crystal (3225, 4-pin) | 1 | 5 | 4 |  |
| LCSC C52993621 | SC4702SO-N-TR (SOT-23) | 76 | 80 | 4 |  |
| - | E73-2G4M08S1C (module) | 1 | 0 | -1 | SHORT |
| - | LiPo YDL 403450 650 mAh, protected, JST PH (cell) | 1 | 0 | -1 | SHORT |

## Mechanical and other (not soldered)

From `docs/order/tracker.csv`, as of the last update. Nothing here is bought yet except the 10 sample switches.

| Item | Need | Have | Still to buy | Status |
|---|---:|---:|---:|---|
| E73-2G4M08S1C radio module | 2 | 0 | 2 | IN CART |
| LiPo cell YDL 403450, 650 mAh, 4 x 34 x 52 mm, protected, JST PH2.0 | 1 | 0 | 1 | IN CART |
| Raspberry Pi Pico H (SWD probe running probe firmware) | 1 | confirm | 1 | TO BUY |
| Jade switch 70-pack (80 with the 10 samples) | 70 | 10 | 70 | HOLD |
| F5 flat 1u keycaps, sample | 5 | 0 | 5 | HOLD |
| F5 flat 1u keycaps, rest to 76 | 71 | 0 | 71 | HOLD |
| Case + 15 button caps + 5 dongle shell sets, MJF PA12 black smooth | 27 parts | 0 | 27 | HOLD |
| M2 F-F hex standoff, lower, 4.0 mm across flats x 8.0 mm (standard stocked size) | 25 | 0 | 25 | TO BUY |
| M2 F-F ROUND standoff, OD 3.0 x 8.0 mm (hole H22 only) | 2 | 0 | 2 | TO BUY |
| Upper spacer: plain round M2 spacer 1.0 mm, bore 2.2, OD 4.0 | 25 | 0 | 25 | TO BUY |
| Upper washer: ISO 7092 M2, 2.2 x 4.5 x 0.3 mm, A2 stainless | 50 | 0 | 50 | TO BUY |
| Top screw M2 x 6, button head ISO 7380-1, black | 25 | 0 | 25 | TO BUY |
| Bottom screw M2 x 3, countersunk 90 deg ISO 7046-1 / DIN 965, black | 25 | 0 | 25 | TO BUY |
| Double-sided film tape 0.15 mm, about 1.4 mm wide | 1 roll | 0 | 1 | TO BUY |
| Adhesive feet, black, 1.0 mm high, about 10 mm dia. | 6 | 0 | 6 | TO BUY |
| Black matte paint pen or acrylic paint | 1 | 0 | 1 | TO BUY |
| Spring + pin for push-push eject (OPTIONAL) | 1 + 1 | 0 | 2 | OPTIONAL |

Generated by `pcb/tools/make_solder_groups.py` from `pcb/kicad/bom.csv`, `docs/order/lcsc.csv`, `docs/order/purchased.md`, `docs/order/mouser-map.csv` and `docs/order/tracker.csv`.
