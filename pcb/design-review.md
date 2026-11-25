> **Historical record (phase 4 note):** written before the decisions to use a linear Hall sensor (SC4702SO, no TMR), to drop the LEDs, to use 2 copper layers and to move all electronics into a back strip. Findings about the TMR2617, the LEDs, 4 layers and old positions are superseded; see `BUILD-REPORT.md` and `HANDOFF.md`.

# Design review: steno-board PCB (quality, cost not a constraint)

Read-only review, 2026-11-25. Cut short by the usage limit: areas or parts marked **NOT REVIEWED** were not checked. Datasheets read this session: Artery AT32F405/402 DS Ver 2.02 (LCSC mirror), MDT TMR2617S-AAC v1.1.3, TI SN74LV4051A SCLS428K, TI TPS7A20 SBVS338H, GCT USB4085 drawing (rev B). The JLC parts API was used for the ME6211, crystal and USBLC6 summary specs. DRC and ERC were run on a **copy** of the board (no tracks yet: ratsnest 1023, DRC 499 unconnected + 3 warnings, ERC 0).

## Prioritised findings

| # | Finding | Severity | Concrete change | Affects |
|---|---|---|---|---|
| 1 | Mux charge-sharing crosstalk: with 2.2 k + 4.7 nF, a pressed key shifts the next channel on the same mux by **0.8-1.1 %** of its swing (21-28 LSB). Near the top of travel that is about 0.2 mm of false travel. Steno chords press neighbours together. The 3 µs settle delay does not fix it (see 1.3). | **Must fix before ordering** | Per-key filter cap **22 nF C0G 0805** (keep R = 2.2 k 1 %) → 0.27 % worst case (7 LSB). Add firmware correction `V = (Vmeas − k·Vprev)/(1 − k)`, with k measured on the grounded spare channels. 47 nF halves it again but adds about 100 µs of lag. | `generate.py` per-key `C1xx` (4.7n → 22n C0G), `bom.csv`, firmware |
| 2 | BOOT0 pull-down is 10 k. The datasheet asks for **3.3 kΩ or below** on PF11/BOOT0. | **Must fix** | R331 → **2.2 k or 3.3 k**. Add a 470 Ω in series with the BOOT button so a PF11 driven low cannot short +3V3. | `MCU_SUPPORT` R331, SW100 net |
| 3 | The TMR2617 order code is incomplete. "TMR2617S-AAC" has no `-s.sss-ooo` sensitivity/offset suffix. At 1.000 mV/V/Gs and offset 500 the output clips at ±450 Gs, below the 680 Gs bottom-out field. Defaults also waste half the range for a one-polarity field. | **Must fix before ordering sensors** | Measure the field at the sensor through 1.2 mm on a bench rig. Then order offset **300 (or 700, by polarity)** mV/V and sensitivity ≈ 0.6/B_peak[kGs] mV/V/Gs (for example about 0.85 for 680 Gs). | `bom.csv`, `LCSC` table, research |
| 4 | Standoffs: only 4 holes, all in the middle. A 1.2 mm, 240 × 125 mm board deflects about **0.4 mm per N** over a 100 mm span (18 mm strip, FR4 E ≈ 20 GPa). Any change in the plate-to-PCB gap changes the magnet-to-sensor distance: 0.1 mm at z ≈ 3 mm is about **10 % field**. | **Must fix before ordering** | Support every ≤ 50 mm: about 12-15 M2 standoffs plate↔PCB on a grid, including corners and top edge (gaps at 4-key junctions). Final positions need the Gateron drawing. Use an aluminium/FR4/POM plate, not steel (steel bends the field). | `STANDOFFS`, `SWITCH` placeholder |
| 5 | No VBUS protection: no fuse, no TVS, and the bulk cap sits ~110 mm from the connector. The LDO input abs max is 6 V (ME6211) / 6.5 V (TPS7A20). Hot-plug ringing on a ceramic input cap can exceed that. | Should fix | At J1: **PTC 0.5 A hold, 1206/1812** (e.g. Bourns MF-MSMF050-2) + **TVS SMF5.0A (SOD-123FL)** + 1 µF X7R. Keep total VBUS C ≤ 10 µF. | VBUS net, `USB_SUPPORT` |
| 6 | LDO: ME6211 is 50 µVrms, 70 dB PSRR at 1 kHz, no stated soft-start, and drives about 35 µF of downstream caps. | Should fix | **TPS7A2033PDBVR** (SOT-23-5, same pinout 1 IN/2 GND/3 EN/4 NC/5 OUT): 7 µVrms, 92 dB at 1 kHz, 750 µs soft-start, 300 mA, 187 °C/W. Keep one LDO for VDD + VDDA (DS 2.4.1 "same potential"). | U301 |
| 7 | FB1 ferrite + 10 µF on +3V3A is an undamped LC. It can peak near 50 kHz, close to 8 kHz harmonics from USB/scan activity. | Should fix | Add **1 Ω 0805 in series with FB1** (drop 24 mV at 24 mA, inside the 50 mV VDD-pin variation limit, DS Table 10). Add 3-4 × 10 µF spread over the +3V3A pour at the far ends. | FB1, C304, +3V3A |
| 8 | Mux select lines PC1-PC3 float during reset and the ROM bootloader, so the muxes switch randomly. The ROM also probes USART2 (PA2/PA3) and SPI1 (PA4-PA7), which are all mux COM lines sitting near mid-rail (DS Table 5). If it drives PA2 as TX, the sensor output sees up to 1.42 mA, against a 1.5 mA abs max. | Should fix + bench-verify | **100 k pull-downs on MUX_S0..2**. Test HS ROM-DFU entry on board 1. FS pads stay as the fallback. UNVERIFIED whether the ROM false-detects analog levels. | MUX_S0..2, BOOT procedure |
| 9 | OTGHS1_R 12 k "1 %". The DS gives RREF 11.88-12.12 kΩ (exactly ±1 %), so tolerance + TCR can fall outside. | Should fix | **12 k 0.1 %, 25 ppm 0603** (e.g. Yageo RT0603BRD0712KL) | R330 |
| 10 | Too few test points for bring-up: only FS D±, SCAN_STROBE, +3V3A. | Should fix | Add pads: VBUS, +3V3, 3 × GND (MCU, analog middle, connector), MUX_S0..2, MUX0_OUT, MUX9_OUT, NRST, BOOT0, LED_GATE. Add **USART1 PA9/PA10 pads** (debug console + ROM UART recovery). | `TEST_PADS` |
| 11 | No reset button. Recovery needs BOOT held while replugging. | Should fix | Second TS-1187A from NRST to GND (keep C326 100 nF). | NRST |
| 12 | ESD/edge: the F.Cu +3V3A pour reaches 0.5 mm from the edge and faces the (possibly metal) plate. No GND rim. Shield tied hard to GND. | Should fix | GND rim 1.5 mm on F.Cu/B.Cu, stitched to In1/In2 every 5 mm. Pull power pours back 1.5 mm. Plated standoffs to GND. Shield: 0 Ω + DNP pads for 1 MΩ ∥ 4.7 nF. | `zone()` RIM, standoffs, J1 SH |
| 13 | Docs are stale or wrong. BUILD-REPORT §5 says In2 = +3V3A / F.Cu = LED_5V, but generate.py has In1 + In2 GND and F.Cu +3V3A. netlist.md says "0402 R per key" (they are 0805). HS PHY current is still "UNVERIFIED" (DS Table 44: 30 mA). | Nice to have | Update BUILD-REPORT §5/§1 and the generate.py string at line ~819 | docs |
| 14 | Filter cap sits at the sensor, so the long SENSE trace (up to ~100 mm) runs unfiltered into the mux pin. | Nice to have | Move Cf to the mux input pin (R stays at the sensor). Pickup on the trace is then filtered, and the charge-share node is compact. | per-key placement |
| 15 | SWO not wired, no status LED, no fiducials. | Nice to have | PB3 → J2 pin 6. One 0805 LED + 4.7 k on +3V3 (power) and one on a spare GPIO. 3 bottom fiducials for stencil alignment. | J2, new parts |
| 16 | LDO sits in the key field (x≈104), ~0.24 W worst case, next to sensors (TCS 1000 ppm/°C). VBUS and +3V3 each run ~100 mm. | Nice to have | Move the power block to the USB/MCU corner if space allows. | `POWER_PARTS` |

Nothing above needs a part that is hard to hand-solder. All suggestions are SOT-23, SOD-123FL, 0603/0805 or 1206/1812.

## 1. Analog front end and measurement accuracy

**1.1 Reference.** On LQFP64, VREF+ is bonded to VDDA (DS Table 49 note 3), so an external precision reference is not possible. It would also be wrong here: the TMR2617 output "follows VCC changes" (ratiometric, datasheet p.1). The right design is the current one: sensors and VDDA share one node (+3V3A), so supply drift cancels. Ratiometric cancellation only works inside the sensor's 50 kHz bandwidth, so the rail must still be quiet. Hence finding 6 (TPS7A20) and finding 7 (damped ferrite). Per-sensor RC on the sensor supply is **not** recommended: it adds a sensor-to-VDDA offset and does little at 300 µA per sensor. Keep the 100 nF per sensor (datasheet Fig. 6).

**1.2 Supply budget for the analog rail.** 76 × 300 µA max (TMR2617 §5) = 22.8 mA, muxes µA, VDDA 0.56 mA max (DS Table 49). DC drop across the F.Cu comb pour is about 1 mV (estimate).

**1.3 Mux settling and charge sharing (the main accuracy issue).** Electrical settling is trivial: rON ≤ 190 Ω at 3 V (SCLS428K §5.5) × ~50 pF ≈ 10 ns. The real error is charge redistribution:
- **COM node.** The COM node is mux COS(on) 23 pF (§5.5) + ~7 pF MCU pad (DS Fig. 28 note) + trace. The trace is ~0.93 pF/cm for a 0.2 mm microstrip on 0.21 mm 7628 (my estimate). Left muxes run up to ~21 cm to the MCU, so the COM node is 33-50 pF.
- **What happens on a select change.** On each select step, the COM node holds the previous channel's (another key's) voltage and dumps it into the new channel's Cf. The error then relaxes through the 2.2 k with τ = R·(Cf + Ccom), not through Ron.
- **ADC sample cap.** The ADC sample cap (13 pF max, DS Table 49) adds a second kick from the previous ADC channel.

Computed (d = 3 µs, 7.5-cycle sampling at 27 MHz, conversion order 0-9):

| Cf | τ | fc | worst crosstalk, Ccom 33 / 50 pF | LSB at a 2.1 V neighbour step |
|---|---|---|---|---|
| 4.7 nF (current) | 10 µs | 15.4 kHz | 0.80 % / 1.06 % | 21 / 28 |
| 10 nF | 22 µs | 7.2 kHz | 0.42 % / 0.56 % | 11 / 15 |
| **22 nF** | 48 µs | 3.3 kHz | 0.20 % / 0.27 % | 5 / 7 |
| 47 nF | 103 µs | 1.5 kHz | 0.10 % / 0.13 % | 2.5 / 3.4 |

The BUILD-REPORT claim that the error "repeats identically every scan" is true only while the neighbour is still. The error depends on the neighbour's value, so it is crosstalk, not a fixed offset. This matches Giris's measured 12.9 LSB with 5.1 k + 3.3 nF.

**Constraints on R:**
- **Lower bound.** R must stay ≥ ~2.2 k. TMR2617 "VOUT current drive" abs max is 1.5 mA (§4), and a 3.3 V step into a discharged cap gives 3.3 V/2.2 k = 1.5 mA.
- **Cf directly on the pin.** Cf directly on the sensor pin is limited to 10 nF (§5 "CL ≤ 10 nF"). Behind 2.2 k it is isolated.

**Recommendations:**
- Use 22 nF **C0G** (lower dielectric absorption and no DC-bias loss vs X7R).
- Add firmware correction using the grounded spare channels: Y7 on U204-U207 follows a key channel, so it reads k·Vprev directly.
- An op-amp buffer per mux output (e.g. OPA2365, SOIC-8) would remove only the ADC kick (0.06 % at 22 nF). Not worth it once Cf = 22 nF.
- Charge injection is not specified in SCLS428K (only a test circuit), UNVERIFIED. At a typical few pC into 22 nF it is < 0.2 mV.

**1.4 ADC sampling time and oversampling.**
- **Sampling time.** At 27 MHz, 7.5 cycles allows RAIN ≤ 1.6 kΩ (DS Table 51). With Cf as the charge bucket behind ≤ 190 Ω Ron this is met. Keep 7.5 cycles. The scan time does not depend on Cf: 8 × (3 + 7.4 + ~1) µs ≈ 91 µs still holds.
- **Oversampling.** Hardware oversampling (2-256×, DS §2.15) of back-to-back samples only averages ADC noise. Sensor noise is correlated across 0.74 µs after a 3 kHz filter, so oversampling buys almost nothing. Real noise reduction comes from the analog filter and the firmware EMA across scans.

**1.5 What limits resolution (numbers):**
- **Sensor noise.** 10 mVpp max in 5 kHz BW (§5) ≈ 1.5 mV rms ≈ **1.9 LSB rms with a 22 nF filter**, or 4.1 LSB rms with 4.7 nF (24 kHz noise bandwidth).
- **ADC error.** DS Table 52 gives TUE ±2 LSB typ / ±3 max after calibration. No SNR/ENOB is given (UNVERIFIED). Assuming ~1 LSB rms ADC noise, the total is ≈ 2.1 LSB rms.
- **External ADC.** A 16-bit external ADC would cut the total only to ≈ 1.9 LSB rms (**~10 %**). It still needs a mux or an internal mux with the same charge-sharing issue. Not worth it.
- **Signal swing.** The real limits are the signal swing (finding 3; the best case is ~65 % of VDDA ≈ 2660 LSB) and dipole geometry. Illustration with z from 3 → 6.5 mm: near the top of travel the slope is only ≈ 12 LSB per 0.1 mm.
- **Sensor imperfections.** TMR hysteresis and nonlinearity are 2.5 % FS typ each (§5): they affect absolute actuation point, much less rapid trigger.
- **Temperature.** Offset tempco −0.12 mV/°C.
- **Magnetic crosstalk** from neighbour magnets at 18 mm: ≈ 0.1 % per neighbour (dipole estimate). Negligible next to the electrical crosstalk, unless the plate is steel.

**1.6 Grounding.** Two solid GND inner planes with no split is correct. Do **not** star-split or split AGND: the ADC, sensors and MCU share a reference, and a split would force the USB/LED return currents around the gap. Routing intent in route.py is right: select bus on B.Cu only, analog preferring F.Cu, penalties near digital copper. Also:
- Keep SCAN_STROBE and LED PWM edges out of the ADC sample window, or sync them to the scan.
- Put a GND stitching via within 1 mm of the USB D+ layer-change via.

## 2. USB
- **Series resistors:** none. The AT32 OTGHS PHY terminates internally, and adding resistors would break the 45 Ω termination. RREF: finding 9. OTGHS needs VDD 3.0-3.6 V (DS Table 44): met.
- **ESD:** USBLC6-2SC6 (3.5 pF max, specified for USB 2.0 480 Mb/s per the JLC listing summary) placed flow-through at the connector is fine. Its pinout (1/6 I/O1, 3/4 I/O2, 2 GND, 5 VBUS) is still from the KiCad symbol: **UNVERIFIED**, because ST's site and the LCSC PDF were unreachable.
- **CC:** 5.1 k on each CC is correct for a UFP. SBU is left open, which is fine.
- **VBUS:** finding 5. Inrush: with TPS7A20 soft-start, the input sees only the ≤10 µF at VBUS. USB-IF compliance testing NOT REVIEWED.
- **Connector:** the USB4085 is "Dip Type, PCB Top Mount" (GCT drawing). On the bottom side its body hangs below the board, so the case must clear it. Pins are 16 × Ø0.40 drill / 0.65 pad at 0.85 mm. The A↔B row jumpers add ~1-2 mm stubs, acceptable at 480 Mb/s.
- **Pair geometry:** the 0.27/0.15 mm pair over In2 GND is consistent with the generator (In2 is now GND). Confirm with JLC's calculator (already in HANDOFF).
- **EMI:** NOT REVIEWED beyond the shield option in finding 12.

## 3. Power
| load | current | source |
|---|---|---|
| MCU 216 MHz, all peripherals | 57 mA typ / **67.1 mA max** at 85 °C | DS Tables 21 / 23 |
| OTGHS PHY transfer | **30 mA typ** | DS Table 44 |
| 76 × TMR2617 | 22.8 mA max | TMR2617 §5 |
| VDDA | 0.56 mA max | DS Table 49 |
| muxes | negligible | |
| **+3V3 total** | **≈ 120 mA worst** | |
| LEDs if populated (from VBUS, 2.2 k) | ≈ 76 mA | BUILD-REPORT, Vf at 1 mA UNVERIFIED |

- **LDO dissipation:** (5.25 − 3.3) V × 0.12 A ≈ 0.24 W. TPS7A20 DBV: +45 °C rise (RθJA 187 °C/W). ME6211: θJA not read, UNVERIFIED.
- **Headroom:** dropout ≤ 145 mV at 300 mA, so the TPS7A20 is fine down to VBUS 4.4 V.
- **Decoupling:** matches DS Fig. 9 (4.7 µF + 100 nF per VDD pin, 100 nF + 1 µF on VDDA). Sensor and mux decoupling are present.
- **Sequencing:** a single rail, so VDD and VDDA rise together. Calibrate the ADC after each power-up (DS §4.3.20 note).

## 4. MCU support
- **Pin map:** re-checked against DS Fig. 1. Pins 18/19/47/48 are GPIO PF4-PF7, not supplies, so leaving them open is fine. Configure unused pins as analog in firmware.
- **Crystal:** X322512MSB4SI is 12 MHz, CL 20 pF, ±10 ppm, ESR 80 Ω (JLC listing). With 30 pF load caps, CL = 15 + Cstray (2-7 pF, DS §4.3.6): OK. Layout: keep it ≤ 5 mm from pins 5/6 (it is ~6-7 mm now), with a GND guard and no select lines (pins 9-11 are adjacent) running beside it.
- **NRST:** internal 30-50 k pull-up (DS Table 39) + 100 nF: OK. Reset button: finding 11.
- **BOOT0:** finding 2.
- **SWD:** J2 pinout is the ARM 10-pin standard, from memory: UNVERIFIED but very likely right. SWDIO/SWCLK have internal pull-up/down (DS Table 9 note 6).
- **Bootloader:** DS §2.5/Table 5 lists OTGHS1 (with 12 MHz HEXT) as a ROM bootloader interface, so HS DFU should work. Keep the FS pads, and add UART pads as a third route (finding 10). Risk from analog pins: finding 8.

## 5. Mechanical and EMC
- **Standoffs and flex:** finding 4.
- **Thickness:** 1.2 mm stays the right call only with the extra support. 1.6 mm is 2.4× stiffer but adds 0.4 mm to the magnet gap. Decide after the bench field measurement.
- **Edge:** finding 12.
- **Finish:** **ENIG** (already set in the stackup). Reasons: flat pads for the 0.5 mm LQFP and stencil printing, better wetting for hand rework, no HASL thickness spread, and it suits the black look.
- **Mask/silk:**
  - **Top:** black mask, no top silk (all-black look).
  - **Bottom:** keep white silk with refdes, essential for hand assembly.
  - **Black mask on the LQFP:** check the mask dam between 0.5 mm LQFP pads, since JLC black needs ≥ 0.13 mm. A lost dam makes bridges likelier. Black mask also lowers contrast for bridge inspection, so use a loupe and good light.
- **Fiducials:** finding 15.
- **Plate material:** non-ferrous (finding 4).

## 6. Manufacturability and testing
**DFM checks to run:**
- DRC with JLC 4-layer rules
- annular ring on the USB4085 0.40 mm drills
- mask dams on U300
- copper-to-edge ≥ 0.5 mm
- NPTH LED windows vs pads (custom rule already)
- JLC impedance calculator for the pair
- `check_bottom.py` again with the real switch drawing
- gerber review in a viewer before ordering

**Bring-up order (one board first, keep the other four bare):**
1. **Bare board.** Ohmmeter VBUS-GND, +3V3-GND, +3V3A-GND: none shorted.
2. **Power only.** Populate the power block only (PTC, TVS, LDO, ferrite, caps). Use a current-limited supply at 5 V / 100 mA. Check +3V3 and +3V3A within ±1.5 % and their difference < 25 mV. Scope ripple: < 1 mV pp on +3V3A.
3. **MCU.** Add the MCU, crystal, decoupling, SWD, BOOT/RESET. Check SWD attach and read the IDCODE. Flash blink on SCAN_STROBE and confirm 216 MHz from the clock maths. Supply current should be ≈ 60 mA.
4. **USB.** Add USB-C, ESD and CC. Check `lsusb -t` shows 480M and the descriptor has bInterval 1. Do 50 replugs. Enter ROM DFU over HS with BOOT0.
5. **One sensor.** Add one sensor + R + Cf + one mux. Stream raw values. Check rest noise ≈ 2 LSB rms. Press for a monotonic change. Scope MUX COM after a select edge to see the recovery τ.
6. **One mux.** Populate a full mux (8 keys). Press each key and log the other 7 channels to measure k (crosstalk). Target < 0.3 %.
7. **Full board.** Check scan strobe < 125 µs, 76 live channels, spares at 0, and 8 kHz host rate ≥ 7800/s. Run a 10-minute soak.

**First-prototype strategy:**
- Before ordering anything, test sensor + switch on a small breakout (finding 3, 4).
- Then assemble one board in the stages above.
- Order sensors only after the field measurement fixes the sensitivity code.

## 7. Schematic, netlist and generator
Datasheet-verified:
- **BOOT0 pull-down** (finding 2): DS p.36, Table 9 note 7.
- **RREF tolerance** (finding 9): DS p.64, Table 44.
- **Floating select lines during reset/bootloader** (finding 8): DS p.16, Table 5 bootloader pins.
- **Incomplete sensor order code** (finding 3): TMR2617 p.2, selection guide.

ERC 0 relies on power flags. A human-readable schematic was **NOT REVIEWED** in detail. LED block (DNP): AO3401A pinout is still UNVERIFIED. With the gate pulled to VBUS through 100 k, PB8 must have its internal pull-up/down disabled (DS p.38 note 3).

**NOT REVIEWED:** routed copper (the routing agent had not written tracks yet), USB-IF compliance and EMI detail, plate/case design, a stencil/paste plan.
