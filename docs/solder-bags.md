# Bag sheet: one bag per group

Pull exactly the **Take** count of each part into the group's bag, tick the box, and leave the rest of every line in its original LCSC or Mouser bag (that is your stock). Solder A to H now; I and J wait for the wireless work.
Full detail (MPNs, Mouser numbers, totals): `docs/solder-groups.md`.

## Bag A: USB-C entry

Build and test this first with no other chip fitted.

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 1 | FSUSB42MUX | MSOP-10 | U304 | Mouser parts |
| ☐ | 1 | USB4105-GF-A-060 | USB-C receptacle | J1 | Mouser parts |
| ☐ | 1 | USBLC6-2SC6 | SOT-23-6 | U303 | LCSC C7519 |
| ☐ | 1 | 100 n (CL10B104KB8NNNC) | 0603 | C331 | LCSC C14663 (shared, see split table) |
| ☐ | 2 | 5.1 k | 0603 | R301 R302 | LCSC C23186 (shared, see split table) |
| ☐ | 1 | MF-NSMF075-2 | fuse 1206 | F1 | LCSC C89653 |
| ☐ | 1 | 1 u | 0805 | C330 | LCSC C91186 (shared, see split table) |
| ☐ | 1 | SMF5.0A | SOD-123F | D300 | LCSC C151296 |

## Bag B: 3.3 V power and analog filter

Main 3.3 V LDO and the filter cluster that makes the F723 analog supply (they sit together at the top-left of the board).

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 2 | 4.7 u | 0805 | C301 C323 | LCSC C1779 |
| ☐ | 2 | 10 u | 0805 | C303 C304 | LCSC C15850 (shared, see split table) |
| ☐ | 1 | 0.47 R | 0805 | R333 | LCSC C25040 |
| ☐ | 1 | 100 n | 0805 | C305 | LCSC C49678 (shared, see split table) |
| ☐ | 1 | 600R@100MHz ferrite | 0805 | FB1 | LCSC C85837 |
| ☐ | 1 | AP2114H-3.3TRG1 | SOT-223 | U301 | LCSC C150716 (shared, see split table) |

## Bag C: F723 core

STM32F723, its crystal, decoupling and the sense resistors. J2 (SWD) is a pad row; a 1x5 1.27 mm header is optional.

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 1 | STM32F723VET6 | LQFP-100 | U300 | Mouser parts |
| ☐ | 2 | 12 p | 0603 | C327 C328 | LCSC C1642 (shared, see split table) |
| ☐ | 1 | 4.7 u | 0603 | C319 | LCSC C1705 |
| ☐ | 9 | 100 n (CL10B104KB8NNNC) | 0603 | C310 C311 C313 C320 C321 C322 C324 C325 C326 | LCSC C14663 (shared, see split table) |
| ☐ | 3 | 1 u | 0603 | C312 C317 C318 | LCSC C15849 |
| ☐ | 1 | 470 R | 0603 | R332 | LCSC C23179 |
| ☐ | 1 | 5.1 k | 0603 | R331 | LCSC C23186 (shared, see split table) |
| ☐ | 3 | 2.2 u | 0603 | C314 C315 C316 | LCSC C23630 |
| ☐ | 3 | 100 k | 0603 | R340 R341 R342 | LCSC C25803 (shared, see split table) |
| ☐ | 1 | 3 k 0.1 % | 0603 | R330 | LCSC C136963 |
| ☐ | 1 | 25 MHz crystal | 3225, 4-pin | Y1 | LCSC C403946 |

## Bag D: Muxes

Ten 8:1 analog muxes between the sensor array and the F723.

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 10 | SN74LV4051APWR | TSSOP-16 | U201-U210 | LCSC C7793 |
| ☐ | 10 | 100 n | 0805 | C201-C210 | LCSC C49678 (shared, see split table) |

## Bag E: ESP32 brain

ESP32-S3, its flash, crystal, decoupling and its own 3.3 V LDO (U402).

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 1 | W25Q01JVZEIQ | WSON-8 | U401 | Mouser parts |
| ☐ | 6 | 100 n (CL05B104KO5NNNC) | 0402 | C401 C402 C404 C405 C407 C410 | LCSC C1525 |
| ☐ | 2 | 22 p | 0402 | C430 C431 | LCSC C1555 |
| ☐ | 1 | 10 u (CL05A106MQ5NUNC) | 0402 | C400 | LCSC C15525 |
| ☐ | 1 | 10 u | 0805 | C421 | LCSC C15850 (shared, see split table) |
| ☐ | 1 | 100 k | 0603 | R400 | LCSC C25803 (shared, see split table) |
| ☐ | 2 | 1 u | 0402 | C403 C406 | LCSC C52923 |
| ☐ | 1 | 1 u | 0805 | C420 | LCSC C91186 (shared, see split table) |
| ☐ | 2 | 10 k | 0603 | R402 R403 | LCSC C98220 (shared, see split table) |
| ☐ | 1 | AP2114H-3.3TRG1 | SOT-223 | U402 | LCSC C150716 (shared, see split table) |
| ☐ | 1 | ESP32-S3R8 | QFN-56 (hand/hot air) | U400 | LCSC C2913194 |
| ☐ | 1 | 40 MHz crystal | 3225, 4-pin | Y400 | LCSC C5444549 |

## Bag F: Sensor array

One sensor, one resistor and two caps per key. Bag by row.

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 76 | 2.2 k | 0805 | R1-R76 | LCSC C17520 |
| ☐ | 76 | 100 n | 0805 | C1-C76 | LCSC C49678 (shared, see split table) |
| ☐ | 76 | 22 n | 0805 | C101-C176 | LCSC C107147 |
| ☐ | 76 | SC4702SO-N-TR | SOT-23 | U1-U76 | LCSC C52993621 |

## Bag G: LED supply

Power switch and level shifter for the LED chain.

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 2 | 100 n (CL10B104KB8NNNC) | 0603 | C500 C502 | LCSC C14663 (shared, see split table) |
| ☐ | 1 | 75 k | 0603 | R500 | LCSC C23242 |
| ☐ | 2 | 100 k | 0603 | R501 R503 | LCSC C25803 (shared, see split table) |
| ☐ | 1 | TPS2553DBVR | SOT-23-6 | U500 | LCSC C55266 |
| ☐ | 1 | 47 u | 1206 | C501 | LCSC C96123 |
| ☐ | 1 | SN74LV1T34DBVR | SOT-23-5 | U501 | LCSC C100024 |
| ☐ | 1 | 330 R | 0603 | R504 | LCSC C105881 |

## Bag H: LEDs

Keep sealed until used (moisture-sensitive).

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 76 | 100 n (CL10B104KB8NNNC) | 0603 | C601-C676 | LCSC C14663 (shared, see split table) |
| ☐ | 76 | SK6812MINI-E | through-board | LED1-LED76 | LCSC C5149201 |

## Bag I: Later: battery and charger

Rev C wireless power. Not before the radio work.

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 1 | 4.7 n | 0603 | C704 | LCSC C1621 |
| ☐ | 2 | 2.2 k | 0603 | R700 R701 | LCSC C4190 |
| ☐ | 2 | 2N7002 | SOT-23 | Q701 Q702 | LCSC C8545 |
| ☐ | 1 | 100 n (CL10B104KB8NNNC) | 0603 | C703 | LCSC C14663 (shared, see split table) |
| ☐ | 2 | AO3401A | SOT-23 | Q700 Q703 | LCSC C15127 |
| ☐ | 1 | BQ24075RGTR | VQFN-16 | U700 | LCSC C15464 |
| ☐ | 2 | 10 u | 0805 | C701 C702 | LCSC C15850 (shared, see split table) |
| ☐ | 4 | 1 M | 0603 | R706 R709 R710 R714 | LCSC C22935 |
| ☐ | 1 | 68 k | 0603 | R707 | LCSC C23231 |
| ☐ | 3 | 100 k | 0603 | R703 R705 R708 | LCSC C25803 (shared, see split table) |
| ☐ | 1 | JST PH 2-pin SMD socket (no cell) | S2B-PH-SM4-TB | J700 | LCSC C47647 |
| ☐ | 1 | 1 u | 0805 | C700 | LCSC C91186 (shared, see split table) |
| ☐ | 2 | 10 k | 0603 | R702 R713 | LCSC C98220 (shared, see split table) |
| ☐ | 1 | XKB5858-Z-F latching button (not on bom.csv) | SMD | SW700 | LCSC C780036 |
| ☐ | 1 | LiPo YDL 403450 650 mAh, protected, JST PH | cell | (cell) | NOT BOUGHT |

## Bag J: Later: radio

Needs the E73 module.

| Done | Take | Part | Package | Refs | Pull from |
|:---:|---:|---|---|---|---|
| ☐ | 2 | 12 p | 0603 | C802 C803 | LCSC C1642 (shared, see split table) |
| ☐ | 1 | 100 n (CL10B104KB8NNNC) | 0603 | C801 | LCSC C14663 (shared, see split table) |
| ☐ | 1 | 10 u | 0805 | C800 | LCSC C15850 (shared, see split table) |
| ☐ | 1 | 32.768 kHz crystal | 3215, 2-pin | Y800 | LCSC C99010 |
| ☐ | 1 | E73-2G4M08S1C | module | U800 | NOT BOUGHT |

## Shared parts: one stock bag feeds several group bags

These lines are needed in more than one group. Pull each bag's share from the same stock bag, then put the rest back.

| Stock bag | Part | Split across bags | Total need | Bought | Left in stock |
|---|---|---|---:|---:|---:|
| LCSC C1642 | 12 p (0603) | C 2, J 2 | 4 | 100 | 96 |
| LCSC C14663 | 100 n (CL10B104KB8NNNC) (0603) | A 1, C 9, G 2, H 76, I 1, J 1 | 90 | 200 | 110 |
| LCSC C15850 | 10 u (0805) | B 2, E 1, I 2, J 1 | 6 | 20 | 14 |
| LCSC C23186 | 5.1 k (0603) | A 2, C 1 | 3 | 100 | 97 |
| LCSC C25803 | 100 k (0603) | C 3, E 1, G 2, I 3 | 9 | 100 | 91 |
| LCSC C49678 | 100 n (0805) | B 1, D 10, F 76 | 87 | 120 | 33 |
| LCSC C91186 | 1 u (0805) | A 1, E 1, I 1 | 3 | 20 | 17 |
| LCSC C98220 | 10 k (0603) | E 2, I 2 | 4 | 100 | 96 |
| LCSC C150716 | AP2114H-3.3TRG1 (SOT-223) | B 1, E 1 | 2 | 5 | 3 |
