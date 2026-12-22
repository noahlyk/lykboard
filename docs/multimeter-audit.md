# Multimeter audit: nothing powered until every line here is ticked

Purpose: find the mistakes that kill a board (a short on a supply, a diode on backwards, 5 V on a data pin, a cell the wrong way round) with a meter, **before** power. Do the section for the zone you just soldered (zones as in `docs/assembly-plan.md`), write the reading down, stop at the first line that fails. Probe points come from `pcb/kicad/netlist.md`; any part's pins and nets: `python3 pcb/tools/part.py D300`.

**How to read the numbers**

- Source of each expected value is in the last column: **repo** (from `docs/bringup.md` or the part's note), **derived** (arithmetic from the netlist, not measured) or **rule of thumb** (general practice, not measured on this board). None of it was measured on a real board.
- A powered-off rail with decoupling capacitors reads **low and climbs** while the meter charges them. That is normal. A **short stays at a few ohms and does not climb**. Rule of thumb: stop if a rail to GND sits under about 10 Ω, or under about 100 Ω and not rising.
- Zero the meter first (touch the probes together, note the lead resistance, about 0.2 to 0.5 Ω, subtract it from low readings).
- Diode mode (about 1 mA, a few volts) is safe on unpowered chips. Use it for polarity and for the pin-to-GND checks. Red probe = the + side.
- GND test points: `TP4`, `TP5`, `TP12`. Always use one of these for GND.

## Probe points

| Net | Where | Net | Where |
|---|---|---|---|
| `VBUS_RAW` (before the fuse) | F1 pad 1 (no test point) | `+3V3` | `TP2` |
| `VBUS` (after the fuse) | `TP1` | `+3V3A` (analog) | `TP3` |
| `SYS` (charger output) | `TP21` | `+3V3S` (sensor supply) | `TP23` |
| `VBAT` | `TP22` | `+3V3B` (brain) | U402 pin 2 (no test point) |
| `LED_5V` | `TP19` | `LED_DATA5V` | `TP20` |
| brain USB D- / D+ | `TP17` / `TP18` | full-speed USB D+ / D- | `TP13` / `TP14` |
| cell connector J700 | pin 1 = `VBAT_CELL` (+), pin 2 = GND (-) | CC lines | R301 pad 1 (CC1), R302 pad 1 (CC2) |

## The ten things that kill a board (each one is checked below)

| # | Failure | What it does | Check |
|---|---|---|---|
| 1 | `D300` (TVS diode) fitted backwards | clamps `VBUS` to about 0.6 V: the fuse trips and the supply sags | Z2.6 |
| 2 | Solder bridge on the USB-C connector (0.5 mm pitch) from a `VBUS_RAW` pin onto CC, D+ or D- | 5 V on the data or CC pins: can damage `U303`, `U304` and the F723 | Z2.3 to Z2.5 |
| 3 | Short from `VBUS`, `SYS` or `VBAT` to GND | the supply current-limits or the fuse trips; a bad solder blob can burn | Z1, Z2.1, Z3.1 |
| 4 | `+3V3`, `+3V3A`, `+3V3S` or `+3V3B` shorted to GND or to each other | the F723, sensors or brain never start; the LDO runs hot | Z4, Z5, Z7, Z9 |
| 5 | `SYS` or `VBUS` connected to a 3.3 V net | 5 V on 3.3 V parts: the F723 is dead | Z3.2, Z4.3 |
| 6 | A bridge between the sensor-supply net and a mux or sensor output | analog readings wrong, parts stressed | Z7 |
| 7 | `LED_5V` shorted | the LED switch (`U500`) limits or overheats | Z10 |
| 8 | Brain pins bridged on the 0.4 mm QFN | the brain never boots, or damages itself | Z9 |
| 9 | A cell plugged in the wrong way round | destroys the charger and anything on `VBAT` | Z11 |
| 10 | First power from a PC port | no current limit: a short can burn a trace | Z12 (use the bench supply) |

## Z1. Bare board, before any part (once per board)

| # | Measure | Expect | Source |
|---|---|---|---|
| 1 | `TP1` (`VBUS`), `TP2` (`+3V3`), `TP3` (`+3V3A`), `TP21` (`SYS`) each to GND | not a short (nothing under 1 Ω) | repo (`MONDAY.md` step 7) |
| 2 | each of those to each other | not a short | rule of thumb |

## Z2. After bag A and the power-path parts (J1, F1, D300, U303, U304, R301, R302, C330, C331)

Do this with magnification and the meter **before** the first power-up. USB-C pads are the most likely mistake on the whole board (`docs/bringup.md` 1a).

| # | Measure | Expect | If not | Source |
|---|---|---|---|---|
| 2.1 | `VBUS_RAW` (F1 pad 1) to GND; `VBUS` (`TP1`) to GND | not a short; rising | bridge on a J1 power pin (A4, A9, B4, B9) or `D300` backwards | rule of thumb |
| 2.2 | F1 pad 1 to pad 2 | well under 1 Ω | F1 not wetted | derived (a PTC, listing 0.1 to 0.4 Ω) |
| 2.3 | `CC1` (R301 pad 1) to GND, `CC2` (R302 pad 1) to GND | about 5.1 kΩ each | open: bad R or J1 pin; low: a bridge to GND | derived (R301, R302 = 5.1 kΩ) |
| 2.4 | `CC1` to `CC2` | about 10 kΩ (the two 5.1 kΩ resistors in series through GND), not a short | bridge between J1 A5 and B5 | rule of thumb |
| 2.5 | `VBUS_RAW` to each of: CC1, CC2, `USB_DP_J` (U303 pin 3), `USB_DM_J` (U303 pin 1) | high or open, never near 0 Ω | a bridge from a power pin onto a signal pin. Look first at U303: pin 5 (`VBUS_RAW`) sits between pin 4 (`USB_DP_J`) and pin 6 (`USB_DM_J`). Then look at J1. Suspected cause of the first board never enumerating: D- read 5 V powered, and Linux logged `Cannot enable. Maybe the USB cable is bad?` | rule of thumb; first board 2026-12-22 |
| 2.6 | **`D300`, diode mode**: red on GND, black on `VBUS` (`TP1`) | about 0.4 to 0.8 V; reversed leads read OL | OL both ways = not soldered; about 0.6 V with black on GND = **fitted backwards: take it off now** | derived (pin 1 = `VBUS`, pin 2 = GND; pad 1 is the cathode on this footprint, check the silk) |
| 2.7 | `USB_DP_J` and `USB_DM_J` (U303 pins 3 and 1) to GND | not a short | bridge on J1 or U303 | rule of thumb |
| 2.8 | U304 pin 2 (`BOOT0`) to GND | not a short unless PP1 is bridged | stray solder at PP1 | repo (PP1 is the BOOT0 pad pair) |
| 2.9 | J1 shell (`SH`) to GND | under 1 Ω | shell stakes not soldered | derived |

## Z3. After the charger path (U700, C700 to C702, R700 to R703, Q701; R706, Q702, J700 and the cell **empty**)

`VBUS` reaches `SYS` only through U700 (`docs/bringup.md` section B).

| # | Measure | Expect | If not | Source |
|---|---|---|---|---|
| 3.1 | `SYS` (`TP21`) to GND; `VBAT` (`TP22`) to GND | not a short | bridge on U700 (VQFN-16, pads underneath), C700 to C702 | rule of thumb |
| 3.2 | `VBUS` to `SYS`; `VBUS` to `VBAT`; `SYS` to `VBAT` | none near 0 Ω | U700 pins 10/11 (`SYS`) bridged to pin 13 (`VBUS`) or to pins 2/3 (`VBAT`) | rule of thumb |
| 3.3 | U700 pin 1 (`BQ_TS`) to GND | not a short | stray solder | rule of thumb |
| 3.4 | J700 pin 1 (`VBAT_CELL`) to GND | not a short (no cell fitted) | Q700 area bridged | rule of thumb |
| 3.5 | **First power**: bench supply 5 V, limit 100 mA on `TP1` and GND | current settles low (tens of mA), nothing warm; `SYS` near 5 V (estimate 4.7 to 5.0, unverified) | supply hits its limit: switch off at once and go back to 3.1 and 3.2 | repo (`MONDAY.md` 8 and 9) |

## Z4. After bag B (U301, C301, C303 to C305, C323, R333, FB1)

| # | Measure | Expect | If not | Source |
|---|---|---|---|---|
| 4.1 | `+3V3` (`TP2`) to GND; `+3V3A` (`TP3`) to GND | not a short; rising | U301 or a cap bridged | rule of thumb |
| 4.2 | `TP2` to `TP3` | about 0.7 Ω (R333 0.47 Ω plus FB1 DCR 0.21 Ω, in series) | open: R333 or FB1 not wetted; a near-zero reading: bridged around them | derived |
| 4.3 | `SYS` (`TP21`) to `+3V3` (`TP2`) | not a short | 5 V into a 3.3 V net: find the bridge before power | rule of thumb |
| 4.4 | **Power** again at 100 mA: `TP2` | 3.20 to 3.40 V (3.3 V ±3 %); `TP3` a few mV under `TP2` | LDO or filter | repo (`MONDAY.md` 10) |

## Z5. After bag C (U300, Y1, C310 to C328, R330 to R332, R340 to R342)

| # | Measure | Expect | If not | Source |
|---|---|---|---|---|
| 5.1 | `+3V3` (`TP2`) to GND, `+3V3A` (`TP3`) to GND | not a short | a U300 pin bridged (0.5 mm LQFP) | rule of thumb |
| 5.2 | `VCAP1` and `VCAP2` (their caps) each to GND | capacitor behaviour (rises), not a short | bridge on U300 | rule of thumb |
| 5.3 | `Y1` pad 1 (`HSE_IN`) and pad 3 (`HSE_OUT`) to GND, and to each other | not a short | solder under the crystal; reflow it | repo (`Y1` pads 2, 4 = GND) |
| 5.4 | `NRST` pad pair PP2 and `BOOT0` pair PP1 | open (unless you bridged PP1 on purpose for the first flash) | stray solder | repo |
| 5.5 | `USB_DP` / `USB_DM` (U304 pins 6 and 7) to GND | not a short | bridge on U304 or U300 | rule of thumb |
| 5.6 | Diode mode on U300 pins: red on GND, black on each pin | most read a diode drop (about 0.4 to 0.7 V); OL means the pin is not connected | reflow that pin | rule of thumb |

## Z6. After the muxes (U201 to U210, C201 to C210)

| # | Measure | Expect | If not |
|---|---|---|---|
| 6.1 | `MUX_S0`, `MUX_S1`, `MUX_S2` (`TP6`, `TP7`, `TP8`) to GND | not a short | one mux pin bridged (TSSOP-16) |
| 6.2 | `MUX0_OUT` (`TP9`), `MUX9_OUT` (`TP10`) to GND and to `+3V3S` | not a short | bridge on that mux |
| 6.3 | After each mux: `+3V3S` (`TP23`) to GND again (the muxes and sensors sit on `+3V3S`, which has no power until Q703 is fitted or bridged) | not a short; rising (each mux has a 100 n cap) | the mux you just added |

## Z7. Sensor array (bag F), after **each row**

`+3V3S` is `+3V3A` through Q703. Check it **before** you bridge Q703 pads 2 and 3 or fit Q703 (`docs/bringup.md`).

| # | Measure | Expect | If not |
|---|---|---|---|
| 7.1 | `+3V3S` (`TP23`) to GND | not a short; rises (each sensor has two caps) | a sensor or capacitor in that row |
| 7.2 | `+3V3S` to `+3V3A` (Q703 pads 3 and 2), before bridging | not a short | a sensor output tied to supply |
| 7.3 | after the row: `+3V3S` to GND again | not a short | the row you just added |

## Z8. Radio, battery connector and cell (bag J and the rest of bag I)

Not bought yet (E73 module, LiPo cell). Skip until they arrive.

## Z9. After the brain (bag E: U400, U401, U402, Y400, C400 to C431, R400, R402, R403)

Measure at U402 pin 2 for `+3V3B` (no test point).

| # | Measure | Expect | If not | Source |
|---|---|---|---|---|
| 9.1 | `+3V3B` (U402 pin 2) to GND | not a short | a 0.4 mm U400 pin bridged to its neighbour, or the exposed pad | repo |
| 9.2 | `BRAIN_EN` (U400 pin 4) to GND | about 100 kΩ (R400) | bridge or missing R400 | repo |
| 9.3 | `BRAIN_GPIO45` (pin 51) to GND | about 10 kΩ (R403) | bridge or missing R403 | repo |
| 9.4 | `BRAIN_BOOT` (pin 5) to `+3V3B` | about 10 kΩ (R402) | bridge or missing R402 | repo |
| 9.5 | pin 57 (exposed pad) to GND | under 1 Ω | exposed pad not soldered (the nine vias take solder from the top) | repo |
| 9.6 | the QSPI nets (U400 pins 30 to 35) to each other and to `+3V3B` | not a short | bridge on the QFN or on U401 (WSON) | rule of thumb |
| 9.7 | `TP17` / `TP18` (brain USB) to GND and to each other | not a short | bridge on pins 25 and 26 | rule of thumb |
| 9.8 | Diode mode on each U400 pin: red on GND, black on the pin | a diode drop on connected pins; OL means not connected | reflow that pin | rule of thumb |
| 9.9 | Power with EN held low (R400); `calib brain status` or ROM bootloader over `TP17` / `TP18` | the chip answers | `docs/bringup.md` section BB | repo |

## Z10. LED supply and LEDs (bags G and H)

LEDs are the biggest load on the board; bring them up last, on the bench supply with the current limit set low, and read `docs/leds.md` first.

| # | Measure | Expect | If not |
|---|---|---|---|
| 10.1 | `LED_5V` (`TP19`) to GND | low then rising (about 76 caps and a 47 µF); a reading that stays near 0 Ω is a short | bridge on U500, C501 or an LED |
| 10.2 | `LED_DATA5V` (`TP20`) to GND | not a short | U501 or the first LED |
| 10.3 | `SYS` to `LED_5V` with the switch off | not near 0 Ω | U500 bridged |
| 10.4 | After each row of LEDs: `LED_5V` to GND again | not a short, same behaviour | the row just added |

## Z11. Before any cell is connected

| # | Check | Pass |
|---|---|---|
| 11.1 | The cell's plug against J700: J700 pin 1 = `VBAT_CELL` (+), pin 2 = GND (-) | the plug's red wire (or the cell's marked +) is on pin 1. **Measure the plug with the meter first**: cells from other makers are often wired the opposite way |
| 11.2 | No cell is plugged in until the board has run from the bench supply at 5 V with every earlier check ticked | yes |

## Z12. Before the first PC USB port

| # | Check | Pass |
|---|---|---|
| 12.1 | The bench-supply run: current steady, no part warm for 10 minutes, `TP2` 3.2 to 3.4 V | yes |
| 12.2 | Z2 to Z5 ticked | yes |
| 12.3 | Only then plug the board into a PC | `lsusb` shows `1209:0001` or the ROM loader |

## Record

| Zone | Check | Reading | Pass / fail | Date |
|---|---|---|---|---|
| | | | | |

Source of the pins, nets and test points: `pcb/kicad/netlist.md`. Expected values marked "repo" come from `docs/bringup.md`, `docs/MONDAY.md` or the part notes in `pcb/kicad/bom.csv`.
