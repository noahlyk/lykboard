# Minimum-population bring-up: one key and its LED over USB-C

**Nothing here is verified on hardware.** Every statement is one of three kinds, marked where it matters:

- **Derived**: read from the routed board (`pcb/kicad/steno.kicad_pcb`, rev C; the ordered board is commit `0c3fa01`) by tracing nets, with `pcb/tools/min_population.py list` (it prints the rail and pin checks behind this page). Re-run 2026-12-19: it still lists 62 parts and `pcb/kicad/netlist.md` and `bom.csv` are byte-identical to commit `203cabe` that this page was derived from.
- **Firmware**: read from the repository (`firmware/`, branch `wireless-final`), not run on a board.
- **Unverified datasheet behaviour**: BQ24075 without a cell and its pin defaults. The TI datasheet was not available offline; these are flagged "unverified" and are the first things to check if the first power-up misbehaves.

Companion to `docs/bringup.md` (section B steps are reused, not repeated). This page changes neither the board nor the order files.

## 1. What this builds

Plan **b** (the fewest parts, this page's default): key **R1C1** with its own **LED1**, power from USB-C only. No cell, no radio, no ESP32 brain, no flash chip.

| | Plan b (default) | Plan a (no wire) |
|---|---|---|
| Key | R1C1 (it is also the bootloader key) | T3 (+ R1C1 stage still fitted as the boot key) |
| LED | LED1, chain index 63 | LED71, chain index 0 (next to the shifter) |
| Parts to solder | **62** | 68 (the 62 minus LED1 and C601, plus U207 C207 U71 C71 R71 C171 LED71 C671) |
| Extra | PP1 solder blob (first flash), one flying wire R504.2 to LED1.2 (about 170 mm), one bridge or Q703 | PP1 blob, one bridge or Q703 |

Full board for comparison: `bom.csv` adds up to 580 parts (3 of them pad-only rows, J2 J400 J800) and the board file has 704 footprints (76 switch placeholders, 22 standoffs, 23 test pads). The 575 you quoted I could not reproduce: 580 is the sum of the `qty` column.

### Why R1C1

- **Derived:** the bootloader reads R1C1 through U201 channel Y0 into PA0 before anything else runs (`firmware/board/src/bootkey.rs`). With no sensor stage there, PA0 floats and the decision "key held" is a coin flip. The only way to keep it defined is to fit that stage, so the boot key is fitted in every plan; the cheapest "one key" is therefore R1C1 itself, one mux (U201), no second stage.
- **Cost of that choice, derived:** `pcb/led-chain.json` puts LED1 at index 63 of 76. SK6812 data goes through all LEDs in order, so LED1 cannot see data unless the 63 LEDs before it are fitted or bypassed. Bypass = one wire from the data output (R504 pad 2, net `LED_DIN0`) to LED1 pad 2 (net `LED_LINK62`). **Consequence (firmware, not verified):** LED1 then shows the pixel the firmware assigns to chain index 0 (key T3), not "R1C1's" colour; an effect that follows key presses lights it when T3 is pressed, not R1C1. A static or animated colour shows normally.
- **Plan a** avoids the wire and has LED and key matching (T3, LED71, index 0), at 6 more parts. Take plan a if the 170 mm wire or the pixel mismatch bothers you. `python3 pcb/tools/min_population.py list --plan a` prints that list.

## 2. What the board needs, and the findings that change the list

All derived unless marked.

1. **Power path, no cell.** J1 (via PTC F1) gives VBUS; U700 (BQ24075) passes VBUS to OUT = `SYS`. `SYS` feeds U301 (3.3 V LDO) and U500 (LED switch) and nothing else needed here. There is **no boost converter**: the LED rail `LED_5V` is `SYS` through the load switch U500 (TPS2553), so about 5 V minus the PTC and the charger's drop.
2. **BQ24075 pins (derived from the nets):** CE (pin 4) and EN2 (pin 5) go straight to GND, EN1 (pin 6) goes to VBUS through **R703**, TS (1) to GND through R702, ISET (16) R700, ILIM (12) R701, SYSOFF (15) to Q701 / Q702 / R706, PGOOD (7) and CHG (9) go to MCU pins.
   - **R703 cannot be left off:** EN2 EN1 = 0 1 is USB500, which is what the board is designed for; both pins have internal pull-downs (wireless.md 9.2), so without R703 the charger runs in USB100 (100 mA), too little for the MCU. Derived plus the doc's statement of the TI table.
   - **SYSOFF.** R706 pulls SYSOFF up to VBAT; Q701 (gate = VBUS) pulls it down; Q702 only follows the switch SW700. With no cell and no switch, **fit Q701, leave R706 and Q702 empty.** R706 alone would pull SYSOFF high while VBAT sits at the charger's BAT voltage, which disables charging and the battery FET: not harmful here but not "normal operation". Whether SYSOFF has an internal pull-up is **unverified**, which is why Q701 is fitted.
   - **No cell works only if the BQ24075 powers OUT from IN with BAT open: unverified.** The charger will regulate its BAT pin with nothing to charge. **C702 (BAT cap) is fitted for that reason** (it was not on your list). Expect CHG to toggle or stay off: no part of the minimal firmware depends on it.
   - **R700, R701, R702 stay:** they define pins that are fault inputs if open; cheap and unverified, so fit them.
3. **3.3 V and the analog rail.** U301 gives `+3V3`. `+3V3A` (VDDA, VREF+) is made from `+3V3` through **FB1 then R333 (0.47 ohm)** with C304 and C305 after it. **FB1 and R333 cannot be left off** (they are the only path to VDDA) and were not on your list.
4. **MCU.** Every supply pin of U300 has a fitted cap within 4 mm (list below, derived by distance on the board file). Beyond the 100 nF ones it needs VCAP1 / VCAP2 (C316, C315, 2.2 uF, mandatory for the core regulator) and VDD12OTGHS (C314). That is **13 capacitors** (5 x 100 nF on VDD: C310 C311 C320 C321 C322; the 4.7 uF C319; C314 C315 C316; C324 C325 C317 on VDDA; C326 on NRST), not 11.
   - R330 (USB_REXT 3 k) is the HS PHY reference. R331 holds BOOT0 low. R332 and the PP1 pads exist only for the first flash. R340 R341 R342 hold the mux selects low at reset so the boot key is read on Y0.
5. **USB.** J1, R301 and R302 (5.1 k on CC1 / CC2: **without them a USB-C to USB-C cable gives no VBUS**; not on your list), U304 (the only path from J1 to the MCU; D+ and D- run from J1 to U304 pins 3 and 4, and from U304 pins 6 and 7 to the HS PHY, or pins 8 and 9 to PA11 / PA12 for the ROM loader) and its decoupling C331. **U303 (ESD) and D300 (TVS) are protection only**: D+ / D- are joined to J1 and U304 by copper, not through U303. Leave both off for the first board, fit them when it works.
6. **Sensor rail `+3V3S`.** U1 and U201 are powered from `+3V3S`, which on the real board is `+3V3A` through **Q703** (gate `SENS_GATE`, R713 10 k from `SENS_OFF` (PB11), R714 1 M pull-down on `SENS_OFF`, C704 4.7 nF).
   - **A bridge is safe (derived):** `+3V3S` is not connected to anything else, and the only thing PB11 can do is turn Q703 off; with Q703 absent that has no effect. So the minimum is one short wire across Q703 pads 2 (`+3V3A`) and 3 (`+3V3S`), about 2.1 mm apart (105.19, 60.20 and 103.31, 59.25 on the board, mm). It saves four parts (Q703, R713, R714, C704).
   - If you would rather exercise the real circuit: fit **Q703, R713 and R714** (C704 optional; it is only the gate soft-start). **R714 is needed whenever Q703 is fitted** (your list had R713 and C704 but not R714): before the firmware drives PB11 the pin floats, and only R714 keeps the gate low (sensors on) for the bootloader's key read.
7. **LED supply and data (derived).** `SYS` -> U500 (EN = `LED_EN` = PB8 with R501 pull-down, ILIM R500 75 k, FAULT open to PE13) -> `LED_5V`. Data: PB5 (`LED_DATA3V3`, R503 pull-down) -> U501 SN74LV1T34 (powered from `LED_5V`) -> `LED_DATA5V` -> R504 330 ohm -> `LED_DIN0` = DIN of LED71 (index 0). R501 and R503 are fitted so the LED supply and the data line are defined at reset (a floating data pin can light random pixels).
8. **Flash chip U401, ESP32 U400, its LDO U402, radio U800, cell connector J700, switch SW700: not needed.** Firmware: the F723 never touches U401 (it is the ESP32's flash); the brain feature without a brain fitted "types as a plain keyboard, no hang" (`docs/bringup.md` BB7a); the radio is held in reset by firmware only in the wireless build. For this build use the **plain wired firmware** (below), which does not read PGOOD, the switch or the cell.

### Firmware choice matters (read before powering from a bench supply)

- **Use the default wired build**, `cargo fw-flash --no-default-features` (no `brain`, no `wireless`). It keeps the brain's pins parked and does not look at PGOOD / the switch / the cell.
- **Firmware, from `firmware/common/src/power.rs`:** the `wireless` build decides "Wired" only while a host has configured the USB device. After the grace period without enumeration (a bench supply or a charger) it treats the power as "Charger", and with the latching switch absent (`PWR_SENSE` floating) the tier can be Off: sensors gated, slow scan, LEDs off. So **a key and LED demo needs a real USB host (or the default build)**, not a bench supply alone.

## 3. What to fit, in solder order

Order follows `docs/bringup.md` section B 1: smallest and hot-air parts first in each group, then iron parts; meter checks after each group before the next. Values and LCSC numbers are from `pcb/kicad/bom.csv`; x, y are board coordinates (mm, KiCad, top left origin). **Pictures:** `docs/img/min-overview.svg` (everything), `min-power.svg`, `min-mcu.svg`, `min-key.svg` (key stage, mux and LED1). The pictures are the bottom view: the board is mirrored, because every part is on the underside.

![overview](img/min-overview.svg)


**1. USB-C 5 V to SYS (power path, no cell)**

| Ref | Value | Package | LCSC | x, y (mm) | Why |
|---|---|---|---|---|---|
| U700 | BQ24075RGTR | VQFN-16-1EP_3x3mm | C15464 | 121.5, 80.0 | BQ24075 charger / power path: IN=VBUS, OUT=SYS (the 5 V rail); QFN-16 3x3, hot air |
| C700 | 1u | 0805 | C91186 | 122.4, 85.0 | IN pin decoupling (VBUS) |
| C701 | 10u | 0805 | C15850 | 127.2, 79.4 | OUT pin (SYS) bulk |
| C702 | 10u | 0805 | C15850 | 116.2, 79.8 | BAT pin cap: with no cell this is the only thing on BAT (unverified: TI wants a cap on BAT) |
| R700 | 2.2k | 0603 | C4190 | 118.4, 85.2 | ISET 2.2 k (charge current; no cell, but an open ISET is a fault input: unverified, so fit) |
| R701 | 2.2k | 0603 | C4190 | 131.7, 81.5 | ILIM 2.2 k (input current limit; pin must not float: unverified) |
| R702 | 10k | 0603 | C98220 | 111.8, 78.9 | TS 10 k to GND = 'TS not used' (TI), else TS is a fault input |
| R703 | 100k | 0603 | C25803 | 118.8, 75.4 | EN1 to VBUS: EN2 EN1 = 0 1 is USB500; without it both are 0 = USB100 (100 mA, the board needs more) |
| Q701 | 2N7002 | SOT-23 | C8545 | 126.0, 99.3 | 2N7002: VBUS pulls SYSOFF low (normal operation); without a pull SYSOFF is undefined (unverified internal pull) |
| F1 | MF-NSMF075-2 | Fuse_1206_3216Metric | C89653 | 141.2, 43.5 | PTC 0.75 A, 1206, in series with VBUS |
| C330 | 1u | 0805 | C91186 | 136.7, 47.5 | VBUS 1 uF at the connector side of F1 |

**2. SYS to +3V3 and +3V3A**

| Ref | Value | Package | LCSC | x, y (mm) | Why |
|---|---|---|---|---|---|
| U301 | AP2114H-3.3TRG1 | SOT-223-3_TabPin2 | C150716 | 136.7, 63.5 | AP2114H-3.3 LDO: SYS -> +3V3 (SOT-223) |
| C301 | 4.7u | 0805 | C1779 | 137.0, 57.0 | LDO input 4.7 uF (SYS) |
| C303 | 10u | 0805 | C15850 | 104.2, 45.0 | LDO output 10 uF (+3V3; AP2114 needs a cap here for stability) |
| FB1 | 600R@100MHz | 0805 | C85837 | 107.7, 43.5 | ferrite +3V3 -> FB_MID (first half of the VDDA filter: without it VDDA has no supply) |
| R333 | 0.47R | 0805 | C25040 | 101.7, 45.0 | 0.47 ohm FB_MID -> +3V3A (second half of the VDDA filter) |
| C304 | 10u | 0805 | C15850 | 98.7, 45.0 | +3V3A 10 uF (filter) |
| C305 | 100n | 0805 | C49678 | 98.2, 49.0 | +3V3A 100 nF |

**3. MCU, clock, boot straps**

| Ref | Value | Package | LCSC | x, y (mm) | Why |
|---|---|---|---|---|---|
| U300 | STM32F723VET6 | LQFP-100_14x14mm | C5270022 (see note) | 157.7, 144.8 | STM32F723VET6 LQFP-100 (hot air or drag) |
| C310 | 100n | 0603 | C14663 | 169.0, 147.8 | VDD 100 nF, nearest to pin 75 |
| C311 | 100n | 0603 | C14663 | 166.6, 137.5 | VDD 100 nF, nearest to pins 50 and 54 |
| C320 | 100n | 0603 | C14663 | 152.7, 155.0 | VDD 100 nF, nearest to pin 100 |
| C321 | 100n | 0603 | C14663 | 147.2, 149.1 | VDD 100 nF, nearest to pins 6 and 11 |
| C322 | 100n | 0603 | C14663 | 149.6, 136.2 | VDD 100 nF, nearest to pin 27 |
| C319 | 4.7u | 0603 | C1705 | 171.4, 148.8 | VDD bulk 4.7 uF |
| C314 | 2.2u | 0603 | C23630 | 168.7, 139.2 | VDD12OTGHS 2.2 uF (HS USB PHY core supply) |
| C315 | 2.2u | 0603 | C23630 | 169.0, 149.7 | VCAP2 2.2 uF (required: core regulator) |
| C316 | 2.2u | 0603 | C23630 | 166.2, 136.1 | VCAP1 2.2 uF (required: core regulator) |
| C324 | 100n | 0603 | C14663 | 146.5, 139.8 | VDDA 100 nF (pins 20 and 21) |
| C325 | 100n | 0603 | C14663 | 146.5, 137.8 | VDDA 100 nF |
| C317 | 1u | 0603 | C15849 | 143.1, 138.3 | VDDA 1 uF |
| C326 | 100n | 0603 | C14663 | 143.5, 144.3 | NRST 100 nF |
| Y1 | 25 MHz | Crystal_SMD_3225-4Pin_3.2x2.5mm | C403946 | 146.3, 145.1 | 25 MHz crystal (HSE: the ROM loader and the HS PHY need it) |
| C327 | 12p | 0603 | C1642 | 145.7, 141.5 | HSE load 12 pF |
| C328 | 12p | 0603 | C1642 | 144.0, 148.6 | HSE load 12 pF |
| R330 | 3k 0.1% | 0603 | C136963 | 169.0, 136.9 | USB_REXT 3 k 0.1 % (HS PHY reference resistor) |
| R331 | 5.1k | 0603 | C23186 | 154.7, 158.1 | BOOT0 pull-down 5.1 k (BOOT0 must not float; also drives the U304 select) |
| R332 | 470R | 0603 | C23179 | 154.7, 160.1 | BOOT0 470 ohm to the PP1 pad (the first flash bridges PP1) |
| R340 | 100k | 0603 | C25803 | 157.2, 128.0 | mux select S0 pull-down: holds every mux on Y0 at reset (the bootloader reads R1C1 on Y0) |
| R341 | 100k | 0603 | C25803 | 157.7, 126.0 | mux select S1 pull-down |
| R342 | 100k | 0603 | C25803 | 161.2, 126.0 | mux select S2 pull-down |

**4. USB-C and the D+/D- switch**

| Ref | Value | Package | LCSC | x, y (mm) | Why |
|---|---|---|---|---|---|
| J1 | USB4105-GF-A-060 | USB_C_Receptacle_GCT_USB4105-xx-A_ | C3025063 | 157.7, 42.4 | USB-C receptacle USB4105-GF-A-060 |
| R301 | 5.1k | 0603 | C23186 | 149.7, 43.5 | CC1 5.1 k (without CC pull-downs a C-to-C cable gives no VBUS) |
| R302 | 5.1k | 0603 | C23186 | 146.2, 43.5 | CC2 5.1 k |
| U304 | FSUSB42MUX | MSOP-10_3x3mm | (not LCSC: Mouser 512-FSUSB42MUX) | 159.6, 61.8 | FSUSB42MUX: routes J1 D+/D- to the HS PHY (BOOT0 low) or PA11/PA12 for the ROM DFU (BOOT0 high); MSOP-10, iron |
| C331 | 100n | 0603 | C14663 | 157.0, 61.5 | U304 VCC 100 nF |

**5. Key R1C1 (boot key) sensor stage and mux**

| Ref | Value | Package | LCSC | x, y (mm) | Why |
|---|---|---|---|---|---|
| U201 | SN74LV4051APWR | TSSOP-16_4.4x5mm | C7793 | 73.0, 80.2 | SN74LV4051A mux: Y0 = R1C1 -> MUX0_OUT -> PA0 (the boot key is read here) |
| C201 | 100n | 0805 | C49678 | 78.9, 82.5 | U201 VCC 100 nF |
| U1 | SC4702SO-N-TR | SOT-23 | C52993621 | 51.6, 55.9 | SC4702 Hall sensor of R1C1 (SOT-23) |
| C1 | 100n | 0805 | C49678 | 55.6, 55.9 | U1 VDD 100 nF |
| R1 | 2.2k | 0805 | C17520 | 47.6, 55.9 | 2.2 k sensor output filter |
| C101 | 22n | 0805 | C107147 | 44.1, 55.9 | 22 nF sensor filter cap (SENSE_R1C1) |

**6. LED supply, data shifter, LED1**

| Ref | Value | Package | LCSC | x, y (mm) | Why |
|---|---|---|---|---|---|
| U500 | TPS2553DBVR | SOT-23-6 | C55266 | 167.5, 61.5 | TPS2553 load switch: SYS -> LED_5V (no boost: 5 V minus the PTC and charger drop); SOT-23-6 |
| R500 | 75k | 0603 | C23242 | 162.0, 68.5 | ILIM 75 k (about 350 mA limit) |
| R501 | 100k | 0603 | C25803 | 172.0, 66.0 | EN pull-down 100 k (the LED supply stays off until the firmware drives PB8) |
| C500 | 100n | 0603 | C14663 | 170.5, 62.0 | SYS side 100 nF |
| C502 | 100n | 0603 | C14663 | 162.5, 161.0 | LED_5V 100 nF |
| U501 | SN74LV1T34DBVR | SOT-23-5 | C100024 | 160.0, 167.5 | SN74LV1T34: 3.3 V data from PB5 -> 5 V data (powered from LED_5V) |
| R503 | 100k | 0603 | C25803 | 156.5, 165.5 | shifter input pull-down 100 k (PB5 floats at reset) |
| R504 | 330R | 0603 | C105881 | 167.5, 168.0 | 330 ohm series into the first LED |
| LED1 | SK6812MINI-E | LED_SK6812MINI-E | C5149201 | 51.6, 46.7 | SK6812MINI-E of R1C1 (chain index 63; reverse mounted, lens through the window) |
| C601 | 100n | 0603 | C14663 | 56.6, 47.4 | LED1 5 V 100 nF |


### 3a. Which bag of `docs/solder-groups.md` each part comes from (2026-12-19)

The 62 parts above, matched to the bags of the sorting sheet by reference (computed from the sheet, checked against `min_population.py list`; "K" = the shared-passives stock bag, which each block draws from). **Bag I is "later" on the sheet, but its power-path parts are needed first**: VBUS reaches SYS only through U700 (netlist: VBUS on U700 pin 13, SYS on pins 10 and 11, U301 and U500 on SYS).

| Bag | Parts of the minimum build | Count |
|---|---|---:|
| A | J1 U304 F1 (+ K: C330 R301 R302 C331) | 3 + 4 |
| B | C301 FB1 R333 (+ K: U301 C303 C304 C305) | 3 + 4 |
| C | U300 Y1 C314 C315 C316 C317 C319 R330 R332 (+ K: C310 C311 C320 C321 C322 C324 C325 C326 C327 C328 R331 R340 R341 R342) | 9 + 14 |
| D | U201 (+ K: C201) | 1 + 1 |
| F | U1 R1 C101 (+ K: C1) | 3 + 1 |
| G | U500 R500 U501 R504 (+ K: R501 C500 C502 R503) | 4 + 4 |
| H | LED1 (+ K: C601) | 1 + 1 |
| I | U700 R700 R701 Q701 (+ K: C700 C701 C702 R702 R703) | 4 + 5 |
| **Total** | | **62** |

Not in the minimum: bag E (brain), J (radio), the rest of D and F, U303 and D300 (bag A, protection only), Q703 R713 R714 C704 (bag I; a wire across Q703 pads 2 and 3 replaces them). Both the full build and this one follow the bag order A, B, C, D, F, G, H with the bag I power path first: `docs/bringup.md` B0.

### Bridges, wires, left empty on purpose

| Item | What | Why |
|---|---|---|
| **PP1** | solder blob across the two pads (153.47, 162.62) / (156.01, 162.62), for the whole first flash; remove after | BOOT0 = +3V3 through R332 (about 3.0 V) -> ROM DFU on PA11/PA12 via U304 |
| **Q703 pads 2-3** | short tinned wire (about 2 mm), or fit Q703 R713 R714 | `+3V3S` = `+3V3A` |
| **Flying wire** (plan b) | R504 pad 2 (168.32, 168.00) to LED1 pad 2 (48.92, 47.45), thin wire, along the board edge; LED1 pad 1 is GND | data to LED1; LED data 800 kbit/s through 330 ohm: unverified signal quality over 170 mm |
| Left empty (optional, `Stage = min-optional`) | D300 U303 R705 R706 Q703 R713 R714 C704 C323 C313 C312 C318 C501 PP2 J2 | reasons in `min_population.py` `OPTIONAL` |
| Left empty (not needed) | U400 U401 U402 Y400 and all 4xx parts, U800 Y800 C802 C803 J800, J700 Q700 Q702 SW700 R707-R710 C703, U202-U210, 75 sensor stages, 75 LEDs, 76 switches | no path to anything fitted |

**Cannot be left empty, although it looks optional:** R703, C702, Q701, FB1, R333, R301, R302, R330, R331, R332 (+PP1 for the flash), R340-R342, C314-C316, Y1 and C327 C328, U304 and C331, R501, R503, C201, and Q703 or its bridge.

## 4. Steps and meter checks

Power from a current-limited bench supply (5 V) on **TP1 (VBUS, 140.0, 53.5)** and **TP4 (GND, 142.7, 48.5)** until J1 is fitted. Other pads: **TP2 +3V3** (142.2, 62.9), **TP3 +3V3A** (95.2, 45.0), **TP21 SYS** (119.8, 99.3), **TP22 VBAT** (104.5, 99.0), **TP23 +3V3S** (111.0, 43.2), **TP19 LED_5V** (176.0, 62.0), **TP20 LED_DATA5V** (154.5, 165.0), **TP9 MUX0_OUT** (67.1, 81.2). Each step has a pass criterion; stop at the first failure.

**Group 1 (charger).** Meter, unpowered: VBUS (TP1), SYS (TP21), VBAT (TP22), each to GND: not a short (no number is derived; compare with an empty board). Bench 5 V, limit **100 mA**: pass if current settles low (tens of mA at most) and nothing warms. SYS (TP21): close to 5 V (BQ24075 OUT is VIN minus its drop: estimate 4.7 to 5.0 V, unverified). VBAT (TP22) should be regulated by the charger with no cell: expect a voltage near the charge voltage, **unverified**; **never connect a cell to this board with this minimal population.** If SYS is low and the current limit is hit: check R703 (EN1 about 3.7 V), SYSOFF (U700 pin 15, should be low, Q701 on).

**Group 2 (3.3 V).** Unpowered: +3V3 (TP2) and +3V3A (TP3) to GND not a short. Powered at 100 mA: TP2 = 3.3 V +/-3 % (`docs/bringup.md` B2), TP3 = TP2 minus a few mV (the 0.47 ohm). U301 warms only slightly with no MCU.

**Group 3 and 4 (MCU, USB).** Unpowered: +3V3 and +3V3A to GND again after U300; resistance BOOT0 (U300 pin 94) to GND = R331 5.1 k; NRST not a short. Raise the supply limit to **250 mA** (estimate; the full board draws 229 mA typical with 76 sensors, this one much less: unverified) and check TP2, TP3. Meter on Y1 not meaningful until firmware runs (B6). Look under magnification at U300, U304 (0.5 mm pitch) and J1 for bridges (B1a).

**Group 5 (key).** Unpowered: SENSE of R1C1 (R1 pad 2) to GND: not a short; with the sensor not yet fitted it reads as the 22 nF cap. Powered: TP23 (+3V3S) = TP3 within the bridge's resistance; U1 pin 1 = +3V3S. U1 output (R1 pad 1) sits near mid-supply with no magnet (SC4702 zero-field output: not measured on this board), TP9 follows it once the MCU selects channel 0.

**Flash (after groups 1 to 4; fit group 5 first if you can, `docs/bringup.md` B0 says so):** as `firmware/README.md` "Flash" (all from `firmware/`; the udev rule once):
1. `cargo fw-build`
2. **Bridge PP1.** Plug in the USB-C (a host; bench supply cannot enumerate).
3. `dfu-util -d 0483:df11 -a 0 -s 0x08000000 -D lykboard-bootloader.bin` (the ROM loader appears as `0483:df11`; no such device: check PP1, then Y1, then U304).
4. Unplug, remove the PP1 blob, plug in: `1209:0002` (bootloader). Then `cargo fw-flash --no-default-features`. If it stays `1209:0002` after the app is in, R1C1's chain reads as held: check U1, C1, R1, C101, U201, C201, R340-R342 (group 5 not fitted yet gives the same sign, because PA0 floats).
5. `lsusb -t` shows the app `1209:0001`; `480M` would show that U304's HS path works.

**Group 6 (LED).** Unpowered: LED_5V (TP19) and LED_DATA5V (TP20) to GND not a short. Fit last, with the wire. Plug into the host, wait for the USB configuration: the firmware then drives PB8 high and sends a frame; TP19 should go to about 5 V (`LED_5V`), TP20 shows 5 V data.

## 5. What "working" looks like (all expected, none seen)

1. `lsusb`: `1209:0001`, 480M.
2. `lykboard-calib status` (from `firmware/`, `cargo run -p lykboard-calib --`): key 1 (R1C1) shows a raw value that moves when a small magnet is brought to U1 on the underside (the Jade switch is not needed; polarity is unknown, try both poles). Other 75 keys show noise or fixed values: their inputs are open or the unfitted muxes are not there (the firmware parks unused pins). Nothing about them should hang the scan. With no calibration page, key 1 types from its first press and learns its range (hands off at plug-in; flag `uncalibrated`, then `learned`; `calib learn` shows the state, it locks in after about 8 presses); keys whose plug-in reading is outside 1300..=2648 counts or noisier than 48 counts p2p show `DISABLED` and never type. An open input that happens to rest quiet near mid-scale would learn too if it later swings 200 counts on its own (not ruled out: what the open inputs read is unmeasured).
3. Hold the magnet at U1 while plugging in: the board stays in the bootloader (`1209:0002`) if the deviation passes the guessed threshold (|raw - 2048| > 600 uncalibrated).
4. LED1 lights in the firmware's colour for pixel 0 (plan a: LED71, which is also T3's own key). 12 mA per colour channel.

## 6. What contradicts the first list, and what is unresolved

Your list: J1, F1, U303, D300, U700 + C700 C701 R700 R701 R702 R703 R705 R706, U301 C301 C303, U300 + 11 caps, Y1 + caps, U304, PP1, R1C1 stage + U201, Q703 R713 C704.

| Your list | This page | Reason |
|---|---|---|
| U303, D300 | leave off | protection only |
| R705, R706 | leave off; **fit Q701 instead** | R706 alone pulls SYSOFF the wrong way; Q701 pulls it low |
| C704 | optional | only with Q703 |
| Q703 R713 C704 | one bridge, or Q703 **R713 R714** | R714 is what keeps the gate on at reset |
| 11 caps on U300 | 13 (5 VDD, bulk, 3 core/PHY, 3 VDDA, NRST) | see section 2 item 4 |
| (missing) | **C702, Q701, FB1, R333, C304, C305, C330, R301, R302, R330, R331, R332, R340-R342, C331, C201, R501, R503, U500 chain, U501, R504, LED1** | each is on a net a fitted IC needs |

**Not resolved without the TI datasheet / hardware:** BQ24075 with no cell (BAT open, charge behaviour, SYSOFF default, ISET/ILIM/TS open behaviour, whether C702 is required); whether CHG / PGOOD matter (not for the wired build); LDO stability with C303 sitting 37 mm from U301 (fit C323 as well if U301 misbehaves); the real input current of the minimal board; the flying wire's signal quality; the firmware's colour for pixel 0 and the boot-key threshold; whether R1C1's unfitted-switch rest level lies within 600 counts of mid-scale (a held-key misread would keep the board in the bootloader).

**Count check:** 62 parts (plan b) against 580 on the full board.

## 7. The KiCad view: show only the minimum set (generated copy)

`make minimal-view` (= `python3 pcb/tools/min_population.py minimal-pcb [--plan a]`) writes, next to `3d/`:

- `pcb/kicad/steno-minimal.kicad_pcb`, plus `.kicad_pro` and `.kicad_dru` copies (git-ignored, regenerated at will). Open it in KiCad and **save under another name if you edit it**: it is a view, not a board.
- Every one of the 704 footprints gets a hidden field **`Stage`**: `min-power`, `min-3v3`, `min-mcu`, `min-usb`, `min-key-R1C1` (and `min-key-T3`), `min-led`, `min-optional`, `later-sensors` (300), `later-mux` (18), `later-leds` (150), `later-brain` (21), `later-wireless` (7), `later-battery` (9), `mechanical` (98: switches and standoffs), `testpoint` (23).
- Everything outside the minimum set and the test points is marked **DNP**: 618 footprints.
- One PCB group **`minimum-build`** holds the 63 minimum footprints (62 parts and PP1).
- Same copper, same outline, same rules: `kicad-cli pcb drc` gives the same 99 violations as the real board (95 library-footprint warnings and 4 courtyard errors, all existing).

What I checked, KiCad **10.0.8** (installed): the file loads with `kicad-cli pcb drc` and with the `pcbnew` Python module (704 footprints, 618 DNP, 704 Stage fields, one group of 63); `kicad-cli pcb render --side bottom` works and loads all 3D models (8 `${KIPRJMOD}/3d/*.step` resolve next to the file, the library models come from `${KICAD10_3DMODEL_DIR}`; no warnings). **Not checked: the GUI** (no display here). The menu names below come from KiCad's own message catalog, so the entries exist in 10.0.8; where each sits in the menus is from memory.

Clicks:
- **Editor:** KiCad 10.0.8 has the option "Indicate DNP on fabrication layers" (cross out or hide, message "Hide or cross-out DNP footprints on fabrication layers") and a "DNP markers" object in the Appearance panel; I could not click through to confirm which menu each sits in. The 63 minimum parts stay uncrossed.
- **Select the whole set:** click any minimum part: the group `minimum-build` selects as one (KiCad groups select together; to pick one member there is an "enter group" action, from memory). Or Find (Ctrl+F) with "Search Hidden Fields" ticked, text `min-power` etc., to hop through one stage.
- **3D viewer:** the checkbox "Show 3D Models marked DNP" (Preferences > 3D viewer, or the Appearance side). **Your own `~/.config/kicad/10.0/3d_viewer.json` already has `render.show_footprints_dnp = false`, so the 3D viewer should already hide them.** `kicad-cli pcb render` has no flag for it (it shows the DNP models: the render I made showed all parts), use `kicad-cli pcb export step --no-dnp` if you want a minimal 3D model.
- Appearance presets: I did not write one. KiCad's layer presets store layers, not footprint filtering; this is covered by DNP and the group. KiCad 10 also has **design variants** (a variant selector, per-variant DNP), but they are defined in the schematic, which I do not touch.

**Applying Stage to the real board later:** `python3 pcb/tools/min_population.py stage-real --out FILE` writes a copy with only the Stage fields (no DNP, no group), computed from the board at that moment. To adopt it, run it after the routing agent's last commit, diff, run `make check`, copy over. **Stage only is safe** (an extra hidden field; Gerbers and placement unchanged). **DNP on the real board is not:** the KiCad BOM and position exports would drop the parts, `pcb/tools/make_jlc_assembly.py`, `cad/src/extract.py`, `build.py`, `check.py` and `pcb/tools/showcase.py` all read the DNP attribute, and 3D renders would hide parts. Note also that `make pcb` (`generate.py`) regenerates the unrouted board and would lose the field, so apply it as a post-step.

## 8. Regenerating

```
python3 pcb/tools/min_population.py list [--plan a] [--markdown]   # the fit list and the checks behind this page
make minimal-svg                                                    # docs/img/min-*.svg
make minimal-view                                                   # the KiCad copy
```
