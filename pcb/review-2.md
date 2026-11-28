# Design review 2: steno-board PCB at 26d64bc

Independent, read-only review, 2026-11-27. Board: 2-layer, 237 x 137.5 mm, STM32F723VET6, 10 x SN74LV4051A, 76 x SC4702SO, AP2114H-3.3, USB-C HS.

**Verdict:** no wiring error found. Every connected MCU, mux, sensor, LDO, ESD and USB-C pin checks out against the datasheets. The board is not ready to order for three reasons outside the copper: the switch footprint is still a placeholder, the field at the sensor is unmeasured, and there is no MCU stock. Eight should-fixes are cheap layout changes (section 2).

## How this was checked

**Verified myself:**
- **Datasheets fetched and read:**
  - DS11853 Rev 7 (F723): Fig. 17, Table 10, Fig. 29, Tables 40/48/50/51.
  - TI SCLS428K (SN74LV4051A).
  - Semiment SC470X Rev A1.2.
  - BCD AP2114 Rev 2.2.
  - ST USBLC6-2.
  - BCD AH49H Rev 1.2.
  - GCT USB4085 drawing.
  - JLC listings for the crystal, ferrite, PTC, TVS, 22 nF parts and stock.
- **DRC and ERC** re-run on a scratch copy.
- **Board file inspected with pcbnew scripts:** pad nets, distances, zones, silk, track lengths.

**Only read (not verified):** HANDOFF, BUILD-REPORT, the earlier design-review.md, and every doc claim not listed above.

| check | result |
|---|---|
| DRC (`--refill-zones`, copy) | 0 unconnected, 2 `silk_edge_clearance` (USB-C overhang) |
| ERC (copy) | 0 |
| MCU: all 45 connected pins vs DS11853 Fig. 17 / Table 10 | all match: VBAT 6, VSS 10/26/49/74/99, VDD 11/27/50/75/100, VSSA 19, VREF+ 20, VDDA 21, VCAP 48/73, REXT 53, VDDPHYHS 54, VDD12OTGHS 55, PB14/15 = 56/57, PA9-14, BOOT0 94 |
| ADC channels (Table 10) | PA6/PA7 = ADC12_IN6/7, PC4/PC5 = IN14/15, PB0/PB1 = IN8/9, PA0-PA3 = ADC123_IN0-3. The 4/3/3 split is valid |
| Bootloader key | R1C1 -> U201 Y0 (pin 13) -> MUX0_OUT -> pin 30 PA6. 100 k pull-downs on S0-S2 |
| Mux (SCLS428K Fig. 4-1) | INH 6 = GND, 7/8 GND, 16 +3V3A, A/B/C = 11/10/9 = S0/S1/S2, COM 3 |
| Per-key chain + libhmk matrix | Script over the PCB pads: sensor 1 +3V3A / 2 RAW / 3 GND -> 2.2k -> SENSE (22n to GND) -> the mux pin that `libhmk-analog.json` names. All 76 keys, 4 spares on GND, 0 errors |
| Decoupling vs Fig. 29 | Complete: 100 nF on each VDD, 4.7 uF, VDDA and VREF+ each 100 nF + 1 uF, VDDPHYHS 100 nF + 1 uF, VCAP 2 x 2.2 uF, VDD12OTGHS 2.2 uF (Table 50: 1.1-3.3 uF), NRST 100 nF |
| SC4702 pinout (p.3) | 1 VDD, 2 OUT, 3 GND. AH49H SOT-23 (BCD) is the same. The PJSEMI AH49HSC (C510723) datasheet was not read |
| AP2114H SOT-223 (p.3) | 1 GND, 2 VOUT/tab, 3 VIN. Matches |
| USBLC6-2SC6 | 1/6 I/O1 = D-, 3/4 I/O2 = D+, 2 GND, 5 VBUS_RAW. Matches |
| USB-C | 5.1 k on each CC. VBUS -> PTC 0.5 A -> SMF5.0A -> LDO. No MCU pin sees VBUS, so 5 V tolerance is not an issue |
| HSE | 25 MHz is in the PLL1 input list (Table 48). Crystal CL 10 pF with 12 pF caps is OK (but see S3) |

## 1. Must resolve before ordering

**M1. The switch footprint is still a placeholder.**
- `tools/generate.py:55-66`: `SW_PLACEHOLDER_GateronLP_Magnetic` is just 2 NPTH 1.6 mm holes at x +-5 mm. `SENSOR_OFFSET = (0, 0)`.
- On the board, U1 sits exactly on SW1 at (50.5, 64.74), and the plate opening is 14 mm.
- Peg holes, any centre hole, the magnet position and the plate cut-out all come from the Gateron LP Magnetic drawing or a measured sample. Re-run generate, route and the checks afterwards.

**M2. The field at the sensor is unmeasured, and the RC load is outside the datasheet's stated condition.**
- The sensors are on B.Cu with the marking facing away from the magnet. The field crosses 1.2 mm of FR4 plus most of the SOT-23 body.
- SC470X p.7: the linear range is +-725 G. p.6: COUT max is **470 pF** and IOUT max is 2 mA.
- The design hangs 22 nF behind 2.2 k. The series R should isolate the output buffer (the datasheet's noise figure is "with RC filter"), but no load case like this is specified.
- Bench test before buying 76 sensors and the board: one sample switch over an SC4702 + 2.2k + 22n on a 1.2 mm (and 1.6 mm) coupon. Log the ADC over full travel and check for oscillation on a scope. Polarity (`-N` vs plain) only flips the sign (VQ = 50 % VCC for both), so firmware can handle it.

**M3. No STM32F723VET6 stock.**
- The JLC API today returns `C5270022` with stock 0. Secure the chips from an ST distributor before paying for boards.

## 2. Should fix (cheap; most are placement)

**S1. No silkscreen text at all.**
- All 479 reference designators are hidden (387 bottom, 92 top) and the board has 0 silk texts.
- PP1 (BOOT0-3V3) and PP2 (NRST-GND) have no silk, so the two pad pairs cannot be told apart. The SWD pins and the 17 test pads are unnamed. There is no board name or revision.
- For a hand-soldered board with 22n / 100n / 2.2k / 0.47R in the same 0805 size, this invites mistakes.
- Fix: show the strip references, add labels BOOT / RST / SWD `3V3 DIO CLK RST GND` and the test-pad names, plus a rev and git hash. Generate an assembly drawing (F.Fab/B.Fab PDF) for the per-key cells.

**S2. USB HS REXT: too far from the pin, and 1 % has no margin.**
- R330 is 6.9 mm from pin 53, with a **12.9 mm** trace (9.8 mm of it on F.Cu, through two vias).
- DS Table 51 requires 2.97-3.03 kohm, i.e. exactly +-1 %. A 1 % 100 ppm part (C4211) has no margin once temperature drift is added.
- Fix: put R330 directly at pin 53 on B.Cu and use 0.1 % / 25 ppm.

**S3. Crystal: thin start-up margin, long traces, hard to hand-solder.**
- The crystal (C70582) is ESR 50 ohm max, CL 10 pF. That gives gm_crit = 4·ESR·(2πf)²·(C0+CL)² = 0.71-0.83 mA/V for C0 = 2-3 pF. DS Table 40 sets Gm_crit_max at 1 mA/V.
- The load caps are 6.6 mm from pins 12/13, and HSE_IN/HSE_OUT are 9.1 / 10.5 mm long.
- Fix: choose a 25 MHz crystal with ESR <= 30-40 ohm or CL 8 pF. Pull the caps in next to the crystal pads. Use the `_HandSoldering` 3225 footprint (the pads are under the body; hot air is needed otherwise).

**S4. LDO heat is underestimated at the planning load.**
- The tab copper is only 9 x 5.6 mm (0.5 cm², B.Cu `+3V3` zone). The datasheet gives θJA 128 °C/W on a minimum pad.
- At the planning 0.65 W, expect roughly +60-70 °C, not the documented +35-50. At a realistic 0.2-0.25 A it is about +35-45 °C.
- Fix: add a +3V3 island on F.Cu above the tab with 6-8 thermal vias, or more B.Cu area. Measure on board 1.

**S5. BOOT0 and NRST parts sit far from the MCU.**
- R331 (the 10 k BOOT0 pull-down) is **28.7 mm** from pin 94. The BOOT0 net is 35.7 mm long, 28 mm of it on F.Cu along the strip.
- C326 (NRST 100 nF) is 8.8 mm from pin 14, and the NRST net is 67 mm long.
- Fix: put R331 at pin 94 and C326 at pin 14. The 470R and the pad pairs can stay remote. This costs nothing and protects against false boot or reset from coupled noise.

**S6. MCU ground vias are sparse.**
- VSS pins 26 and 49 are not in the B.Cu fill. Pin 49 is 4.5 mm from the nearest GND via, and C311's GND pad is 2.6 mm from one.
- B.Cu under the LQFP body is empty.
- Fix: add 4-6 GND vias inside the body outline and beside pins 26 and 49, down to the F.Cu plane.

**S7. The 22 nF C0G 0805 cannot be bought at LCSC (procurement decision).**
- JLC today: C2167719 has 1 pc in stock; C880899 (1206 NP0) has 2200.
- C0G is not electrically necessary here. Charge sharing is about 50 pF / 22 nF ≈ 0.2 %, so dielectric absorption and piezo effects of X7R are negligible behind 2.2 k.
- Choose: X7R 22 nF 0805 (no layout change), C0G 0805 from Mouser/Digi-Key, or a 1206 footprint.

**S8. Recovery over the USB-C depends on your own firmware.**
- The USB-C goes to the HS pins PB14/PB15. The ROM DFU is on OTG_FS PA11/PA12 only (BUILD-REPORT, from forum sources; AN2606 not read by me).
- If the app or bootloader is broken, recovery means SWD or wiring a cable to TP16/TP17.
- Accept that, but make SWD easy: a standard 2x5 1.27 mm or Tag-Connect TC2030 footprint instead of the custom 1x5 order.

## 3. Nits

- **N1.** VBUS capacitance is C301 10 uF + C330 1 uF = 11 uF, over the USB 2.0 limit of 10 uF. Make C301 4.7 uF.
- **N2.** VDDA drop: FB1 (C1017) DCR 0.3 ohm max + R333 0.47 ohm at 53 mA ≈ 41 mV. The docs say 28 mV because they ignore the DCR. Still fine (DS note 6: same source, 300 mV allowed transiently). With the AH49HSC fallback (3.2 mA max x 76 = 243 mA) it becomes about 190 mV, so set R333 to 0 ohm if the fallback is used. The AH49HSC is 0.33 mV/G (JLC listing): a low-resolution fallback only.
- **N3.** `--schematic-parity` gives 199 `net_conflict`, all only the `/` label prefix (local vs global labels), plus 92 extra footprints (SW + H). Fix the label scope in `schematic.py` so parity becomes a usable check.
- **N4.** Hand soldering:
  - The 0603 parts use the standard pads, not the `_HandSolder` variants; there is room in most of the strip.
  - Black mask makes joint inspection harder.
  - The board is 237 mm wide: iron plus hot air, not a hotplate.
- **N5.** USB4085 pads on the board are 0.70 / 0.40 mm (0.15 mm annular ring); GCT recommends Ø0.65 / Ø0.40 (0.125). HANDOFF's "0.125 mm" is the GCT figure, not what is on the board. Let JLC DFM decide. The front-edge position (`USB_EDGE_FROM_A_ROW` 6.1 mm) was not verified by me either.
- **N6.** HANDOFF.md line 25 says the bootloader reads MUX0_OUT on **PA7**. It is **PA6** (board, netlist, json, BUILD-REPORT).
- **N7.** The SMF5.0A clamps at 9.2 V while the LDO's absolute maximum is 6.5 V. The PTC limits the energy; this is common practice, so accept it.
- **N8.** The USB-C shell legs and the J2 through-hole leads stick out of the top side under the plate in the strip. Check the plate-to-PCB gap once the switch height is known (M1).
- **N9.** Firmware notes:
  - ADC sample time >= 15 cycles (mux Ron <= 225 ohm at 3 V, SCLS428K).
  - Disable OTG_HS VBUS sensing (no VBUS pin is wired).
  - The 0.2 % charge-share crosstalk can be corrected from the grounded spare channels as planned.

## 4. Checked and fine

**Analog chain:**
- Ratiometric: VDDA, VREF+, the sensors and the muxes all run on +3V3A.
- The 2.2k / 22n filter corner is 3.3 kHz (τ 48 µs), well inside the 125 µs scan.
- The SC4702 output range (0.2 V to VCC - 0.2 V) passes through the mux rail to rail.
- The mux logic inputs from 3.3 V GPIO are OK (VIH 0.7 VCC).
- The FB1 + R333 + 10 µF filter is damped (0.77 ohm series vs about 0.25 ohm characteristic impedance).

**USB:**
- ESD is about 4 mm from the connector; its capacitance is 3.5 pF max (ST datasheet).
- Each CC has its own resistor, SBU is open, and the shield goes to GND.

**Board:**
- The GND pours are on both layers, with 442 GND vias.
- The key-area F.Cu pour is solid (checked on an SVG export).
- The F.Cu select/COM buses slice the pour only in the strip, and it is stitched there.
- Copper-to-edge DRC is 0.5 mm. Thermal reliefs on the GND pads help hand soldering.
- Smallest pads are the LQFP's 0.3 x 1.9 mm (toe lengthened); everything else is SOIC, SOT-23, 0603 or 0805.

## 5. Not reviewed / still unverified

- Gateron footprint and the field (M1, M2).
- YXC crystal datasheet: pad map 1/3 = crystal and C0. Only the JLC summary was read.
- AN2606 bootloader pins.
- 2-layer USB impedance (calculation only).
- LDO temperature.
- Plate geometry.
- JLC capability numbers (from memory, not re-fetched).
- EMC.
