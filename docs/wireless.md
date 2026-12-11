# Wireless lykboard: design study

Status: **study only, no board, CAD or firmware change**. Written 2026-12-10 against `main` (e70019f). Prices and stock are
LCSC/JLC API, 2026-12-10; Mouser was not checked live. Nothing was measured on hardware (none exists).

Tags: **DS** datasheet, **repo** computed from this repo, **est** my estimate, **?** not verified.

Owner requirements: keep full-speed wired USB; USB-C connects and charges; latching push switch on the back edge next to
the USB port (in = on); battery on a plug; hand-built; tight budget; 4 layers; same form factor if possible; efficient on
battery with all Hall features.

**Short answer on form factor:** not possible with a battery. The cavity under the PCB is 3.0 mm and the switch posts
use 2.5 mm of it. The case must grow by 3 mm (20.05 to 23.05 mm), or 5 mm for the better switch. Footprint unchanged.

## 1. Radio

| Option | For | Against |
|---|---|---|
| Antenna on the existing ESP32-S3R8 (`LNA_IN`, now floating) | about $1 of parts | brain sits mid-board, far from any edge; 4 layers, LED cut-outs and metal all round; no certification; needs a VNA to tune; modem-sleep alone is 13 to 33 mA (DS table 5-9, 80 MHz idle to busy, without PSRAM), BLE TX peaks 176 mA at 0 dBm |
| Swap the brain for ESP32-S3-MINI-1 | certified, 2.4 mm tall | max 8 MB flash in the module, the brain needs over 40 MB; WROOM is 3.1 mm tall; same power problem |
| **Add an nRF52840 module** as a radio-only co-processor, brain untouched | certified module (**?** check the grant), sub-mA when connected, BLE and 2.4 GHz, brain can be off | one more MCU and firmware, a UART link |
| Add ESP32-C3-MINI-1 (C2838502, $3.16, 3688) | cheap, certified, 2.4 mm | modem-sleep 13 to 28 mA (DS), no good receiver partner |

Parts: Ebyte E73-2G4M08S1C (C356849, $7.78, 481 in stock, 13 x 18 mm, ceramic antenna, 8 dBm). Raytac MDBT50Q-1MV2 is
smaller (10.5 x 15.5) but $19 and 0 stock.

**Placement (repo, scripted on the board file).** No module fits on the back edge: switch posts leave at most about
12 x 6 mm there. The **front edge, board x 56.5 to 68 mm** (x from the PCB's left edge) takes a 13 x 18 module with
**zero parts to move**. Needed there: antenna end at the board edge, no copper on any of the 4 layers under the antenna
(GND pours, In1, the sensor plane, any LED rail re-routed), keep screws and battery 10 mm away. The case is printed
plastic and the plate is FR4, so nothing shields it except the typist's hands and a metal desk (**?** range test). An
aluminium case or plate would end this.

Module link to the F723: USART6 PC6/PC7 (free today) plus a data-ready line and an enable; SWD pads for first flash.

## 2. Link

| | BLE HID | 2.4 GHz to our own receiver | Wired (unchanged) |
|---|---|---|---|
| Host needs | nothing | a USB receiver | cable |
| Report interval | 7.5 ms minimum, host picks (often 7.5 to 15 ms) | 1 ms | 0.125 ms |
| Added latency, scan to host (**est**) | 5 to 15 ms average, worse on a busy 2.4 GHz band | 1 to 2 ms | under 0.3 ms |
| Gaming | poor | good, not 8 kHz | best |

- Do both on the one module; 2.4 GHz is the gaming link, BLE the any-device fallback.
- Receiver: Seeed XIAO nRF52840 (C17209540, $10.74, 133 in stock), no soldering. An nRF52840 dongle (PCA10059) or a
  Pro-Micro clone are alternatives (price **?**). nRF52840 USB is full speed, so 1 kHz is the ceiling.
- Keyboard, mouse, consumer and gamepad (analog WASD) reports go over the air. The depth stream, DFU, 8 kHz and
  benchmarking stay wired only.
- Latencies are estimates until measured with `lykboard-bench`-style timestamps on two dev boards.

## 3. Power

### 3.1 Where it goes (battery mA; the LDO is linear, so 3.3 V current = battery current)

| Block | As the board is today | Source | Wireless measure |
|---|---|---|---|
| F723, 216 MHz | 99 to 170 | DS Table 24/25 | 60 MHz + sleep between scans, Stop when idle |
| 3 ADCs + VREF | 5.1 | DS Table 67 | off between scans |
| 76 x SC4702 | 53 typ, 106 planning | DS 0.7 mA each | **power gate** |
| Brain (ESP32-S3 + flash) | 100 typ, 200 worst | repo `pcb/README.md` | EN low; light sleep only in steno |
| 76 LEDs, all black | 46 | DS 0.6 mA each | load switch off (PB8, exists) |
| LEDs lit | up to 250 (cap) | repo | off on battery |

Added with everything on and no measures: **about 260 mA** plus LEDs.

### 3.2 What each measure saves

| Measure | Saves (active) | Cost |
|---|---|---|
| LEDs off on battery | 46 to 250 mA | firmware only |
| Brain held in reset | about 100 mA | firmware only (`BRAIN_EN` exists) |
| F723 at 60 MHz, sleep between scans, USB PHY off | about 80 mA | firmware (estimate: 19 mA left incl. ADCs) |
| Separate radio MCU instead of the S3 radio | 15 to 30 mA | $7.78 |
| **Sensor gating, idle tiers** | **48 to 54 mA in every idle tier**: work day 1350 to 170 mAh | one FET ($0.09), sensor supply split from `+3V3A` |
| Sensor gating, active at 1 kHz | 13 mA | same FET |
| Fewer sensor 100 nF (19 instead of 76) | 19 mA at 1 kHz, work day 170 to 123 mAh | free (do not fit them); wired noise **?** |
| TMR sensors | 5 mA gated | +$28 per board, see 3.5 |

### 3.3 Sensor duty-cycling: the filter, not the sensor, sets the on-time

SC4702 powers on in 5 us (DS), but each output has 2.2 k + 22 nF (time constant 48 us):

| Wait after power-on | Residual error |
|---|---|
| 150 us | 4.5 % |
| **225 us** | **1.0 %** |
| 300 us | 0.2 % |
| 370 us | 0.05 % (1 LSB) |

- The error is a fixed fraction of the signal, so with a hardware-timed sample it is a gain factor that calibration
  removes. **Keep 2.2 k / 22 nF**: no hardware change, wired noise unchanged. Wireless uses its own calibration scale.
- 2.2 nF instead would settle in 40 us but is a permanent change (about 3x more noise bandwidth-wise, 10x the
  inter-channel charge-sharing). Not recommended.
- This assumes each 22 nF discharges fully while the rail is off. **?** Bench test on 8 sensors first.
- Charge per scan: sensor current x 230 us (12 uC) + rail capacitors (76 x 100 nF = 25 uC) + outputs (2.8 uC).
  The capacitors cost more than the sensors, hence the "fewer 100 nF" row.
- Sensor average: 1 kHz 40 mA, 500 Hz 20 mA, 125 Hz 5 mA, 20 Hz 0.8 mA, 10 Hz 0.4 mA (21 / 11 / 2.7 / 0.4 / 0.2 with
  19 capacitors).
- **Per bank: not worth it.** On-time per sensor is the same, so the average does not change; it only lowers inrush.
  One switch for all 76, with a gate resistor for a 30 to 50 us rise (7.6 uF).
- Hardware: new net `+3V3S` for the 76 sensor supplies (today they, the muxes, VDDA and VREF+ share the In2 plane
  `+3V3A`). In2 becomes `+3V3S`; muxes and VDDA stay always powered, by tracks. VDDA must not be gated with VDD on.
  Wired: switch always on, about 5 mV drop, same performance.

### 3.4 Tiers

There is no interrupt wake-on-key: a Hall sensor must be powered to sense. "Wake on key" = slow polling from Stop mode.

| Tier | Enter | Scan | MCU / radio | mA, 76 caps | mA, 19 caps | Extra first-key latency |
|---|---|---|---|---|---|---|
| T0 plugged | USB host | 8 kHz, no gating | as today | from USB | from USB | none |
| T1 active | key moved in last 2 s | 1 kHz | 60 MHz + WFI | 62 | 43 | up to 1 ms (+ link) |
| T2 pause | 2 s | 125 Hz | Stop between scans, link kept | 8.5 | 6.2 | up to 9 ms |
| T3 idle | 60 s | 20 Hz | Stop, link slow | 2.2 | 1.8 | up to 50 ms |
| T4 deep | 30 min | 10 Hz | Stop, radio disconnected | 1.3 | 1.1 | up to 100 ms + reconnect (2.4 G a few ms, BLE 0.1 to 1 s, **est**) |

- Taps shorter than the scan period can be missed in T3/T4 only on the very first key; it then wakes to T1.
- T1 keeps rapid trigger, SOCD, depth binds, analog WASD and the analog knobs. The knobs (branch `analog-volume`) need
  at least 1 kHz and their constants assume 8 kHz: convert them, and stretch their 4 ms USB pulses to the link interval.
  T1 at 500 Hz (42 / 32 mA) would break knob release detection, so it is not the plan.
- Steno on battery: brain in light sleep, woken by `HOST_IRQ`; add about 5 mA active, 1.5 mA pause (**est**, PSRAM
  retention 0.14 mA DS). Off in T3/T4 means a boot delay on the next stroke; keep it in light sleep through T3.
- Fixed floor in all tiers (LDOs, leakage, flash standby): about 0.3 mA (**est**).
- MCU and radio figures are estimates from DS run/sleep/stop tables (60 MHz: 23 mA run, 7 mA sleep; Stop 0.27 mA);
  radio 2.5 / 1 / 0.5 / 0.05 mA is **est**.

### 3.5 TMR or Hall?

Hall is not what kills the battery once gated: sensors are 40 of 62 mA in T1, under 1 mA in T3, and the brain and MCU
were larger to begin with.

| | SC4702 (Hall, fitted) | MDT TMR2617S-AAC (TMR) | Allegro CT100LW | MDT TMR2501 |
|---|---|---|---|---|
| Current each | 0.7 mA typ | under 0.3 mA max | **?** | 1.5 mA |
| 76 sensors | 53 mA typ | 23 mA max | | 114 mA |
| Power-on | 5 us | 100 us | | |
| Range | +-72.5 mT | +-100 mT | +-50 mT (too small) | |
| Sensitivity | 2 mV/G | factory set 0.1 to 2 mV/V/G; order **0.500-500** (1.24 V swing at 75 mT) | | |
| Footprint | SOT-23-3: VCC, OUT, GND | **SOT-23-3, same pinout** | SOT-23-6, differential: no | TO-94: no |
| Price, LCSC stock | $0.13, in stock | $0.50, **0 stock** (C55130211); MDT's own shop, stock **?** | $2.34, 45 | $7.50, 0 |
| Noise / accuracy | 6 mVpp, 0.5 % linearity | 10 mVpp at 5 kHz, **2.5 % FS nonlinearity and 2.5 % hysteresis** of +-100 mT | | |

- Gated at 1 kHz TMR saves only 5 mA (its 100 us power-on adds to the on-time). Ungated it would save about 30 mA.
- Hysteresis is the risk for rapid trigger. Same footprint, so it is a later swap: **keep Hall, buy 10 TMR2617S, compare
  on the bench.**

### 3.6 Battery and runtime

**What fits (repo).** Today: nothing useful (free strips 6.8 mm wide). With the lower standoff 3 to 6 mm (stock length)
the cavity is 6.0 mm, 3.5 mm clear under the switch posts: a **3.0 mm cell** fits anywhere between the standoffs, up to
about 40 x 60 mm or 37 x 100 mm (right rear, board x 189 to 229). With 5 mm standoffs only 2.0 mm cells.

| Cell (3 mm, with protection board) | Capacity | Note |
|---|---|---|
| 303450 | 500 mAh | common; listings $5.50 to $10 (**?** protection varies) |
| 304060 | about 800 mAh | **est** capacity, price **?** |
| about 3.0 x 37 x 100 | about 1200 mAh | **est**, hardest to source |

LCSC has no suitable cell. Do not parallel unmatched cells; do not use a cell without a protection board.

Usage profiles (hours of T1 / T2 / T3 per day, rest T4 with the switch left on): **work day** 2 / 2 / 4, **gaming day**
4 / 1 / 3.

| LEDs off, 85 % usable | per day | 500 mAh | 800 mAh | 1200 mAh |
|---|---|---|---|---|
| Work day, 76 caps | 170 mAh | 2.5 d | 4.0 d | 6.0 d |
| Work day, 19 caps | 123 mAh | 3.5 d | 5.5 d | 8.3 d |
| Gaming day, 76 caps | 283 mAh | 1.5 d | 2.4 d | 3.6 d |
| Work day with steno brain, 76 caps | 185 mAh | 2.3 d | 3.7 d | 5.5 d |
| Continuous typing, 76 caps | 62 mA | 7 h | 11 h | 16 h |
| Untouched, switch on (T4) | 1.3 mA | 2 weeks | 3 weeks | 5 weeks |
| Switch off | under 15 uA | over a year (self-discharge dominates) | | |
| For comparison: no sensor gating, work day | 1350 mAh | under 1 d | under 1 d | under 1 d |

With LEDs on in T1 only (46 mA idle draw + about 35 mA of light, **est**): T1 goes 62 to about 143 mA, work day about
330 mAh, 800 mAh lasts 2 days.

## 4. Charging and power path

```
USB-C -> PTC -> TVS -> BQ24075 IN          cell (JST PH) -> reverse-protect P-FET -> BQ24075 BAT
                        BQ24075 OUT ("SYS") -> U301 3V3 (F723, muxes, ADC), U402 (brain), 3V3 radio, TPS2553 (LEDs)
SYSOFF: 68 k to BAT; pulled low by switch pole A (in), or by a 2N7002 whose gate is VBUS
sense:  switch pole B -> F723 pin (internal pull-up);  VBUS -> F723 pin (wake);  OUT -> divider -> PA4 (battery level)
```

- **BQ24075** (C15464, $1.03, 22 k, QFN-16 3 x 3, hot air): linear charger with power path; OUT follows USB up to 5.5 V,
  so wired behaviour is as today. Draws 4.3 uA typ / 6.5 max from the cell when idle (DS). MCP73831 is cheaper but has no
  power path: rejected.
- **Why the FET on SYSOFF:** SYSOFF high also disables charging (DS pin table). A switch alone would break "off + USB
  charges". With VBUS holding SYSOFF low it charges; with no VBUS only the switch decides.

| Switch | USB | Result |
|---|---|---|
| out (off) | none | cell disconnected, board unpowered |
| out (off) | host or charger | wired typing (host), charging, radio held off |
| in (on) | host (enumerates) | wired typing preferred, charging, radio off |
| in (on) | charger only | wireless while charging |
| in (on) | none | wireless |

- Input limit: EN2/EN1 = 500 mA mode by default; board 330 mA typ + LEDs can exceed it, the cell then supplements. The
  F723 may raise the limit (ILIM mode, about 1 A) when the CC pins advertise 1.5 A. The PTC (0.75 A) must then be re-sized.
- Charge 400 mA (ISET 2.2 k, KISET 890) for 800 mAh and up; 250 mA for 500 mAh.
- **3V3 from 3.0 to 4.2 V:** keep the AP2114H LDOs (dropout 0.45 V at 1 A DS, about 0.1 V at our load **est**). Below
  3.4 V the rail follows the cell; the Hall reading is ratiometric and everything runs to 3.0 V. Firmware stops at 3.5 V.
- **LEDs:** SK6812MINI-E needs 3.7 to 5.5 V (DS). Feed from OUT (no boost converter, no switching noise by the Hall
  sensors): 5 V on USB, cell voltage on battery, off below 3.7 V. Replace SN74AHCT1G125 (needs 4.5 V) with SN74LV1T34
  (C100024, $0.36), same SOT-23-5 positions.
- **Safety:** protected cell; 10 k NTC on TS if the cell has one (else a 10 k resistor, and no temperature cut-off);
  check cell plug polarity (not standardised) and fit the reverse FET; insulate the cell from solder joints and keep it
  out of the posts; ribs hold it without pressure; no through-hole tails over it.
- Connector: JST PH side entry (what cells come with, about 5.5 mm tall **?**, fits the 6 mm cavity with little to
  spare) or JST SH (C160402, $0.13, 2.9 mm, re-terminate the cell).

## 5. Power switch

Latching, right angle, two poles (power + sense). Position out = off, in = on.

| | XKB XKB5858-Z-F | **Alps SPPJ320600** | Alps SPUJ191000 |
|---|---|---|---|
| LCSC | C780036, $0.34, 2490 | C470431, $1.02, 713 | C278338, $0.87, 1048 |
| Latch / full travel | 1.5 / 2.0 mm | **2.5 / 3.5 mm** | 2.0 / 3.0 mm |
| Force | 250 +-50 gf (2.5 N) | 3.3 +-1 N | 1.5 +-1 N |
| Life (load / no load) | 10 k / 100 k | 10 k / 10 k | 10 k / 10 k |
| Rating | 0.1 A 30 V, silver | 0.2 A 30 V, min 50 uA 3 V | 0.1 A 30 V, min 50 uA |
| Size | body 5.8 x 5.8 x 5.1 deep, SMD | 6.6 wide x 12 deep, about 8.3 below the board, THT | 7.5 x 15.2 x 8.8, THT |
| Case | +3 mm (6 mm standoff, 0.3 mm floor pocket) | +5 mm (8 mm standoff) | +5 mm and deeper pocket |
| Feel | light, short, cheap; adequate | firm, long, clear in/out: the good one | long but soft |

- Click and feel cannot be judged from a datasheet: **order the first two and press them.** SPUN (30 k cycles) is too
  big (13 mm). Latched depth: read Alps "travel" as the locked position; confirm on the sample.
- Only about 1 uA flows through SYSOFF by itself, below these contacts' minimum: the 68 k pull-up (about 60 uA, only
  while on, zero when off) keeps them clean.
- SPPJ3 pins are 3.5 mm: trim to under 1 mm above the PCB (plate gap 1.3 mm) and add it to `check_tht_tops.py`.

### Back wall layout (board x, mm; PCB left edge = 0)

```
        USB cable relief            solid wall           switch recess
   111.4 <---- 12.74 ----> 124.1  <--- 6.9 --->  131.0 <---- 11 ----> 142.0
          centre 117.74                                  centre 136.5
```

- 6.9 mm of full wall (2.0 mm thick, uncut) between the two openings; a 12.35 mm-wide plug body ends at 123.9, so it
  cannot cover the switch.
- Recess 11 to 12 wide x 6 tall. Cap (printed or bought, about 6 x 4) face **0.3 mm below the wall face when out**,
  **1.8 mm below when in** (XKB; Alps about 2.8): visibly different, fingertip fits, hard to bump.
- A floor rib or glue behind the switch body takes the push; SMD pads alone should not.
- PCB, XKB: free of switch posts and standoffs at this x to 9 mm depth; standoff H2 (137.1, 11.5 from the back) allows
  body and pads only to about 9.5 mm, so keep the body front about 1 mm inside the PCB edge and make up length in the
  cap. TP5 and C607 move.
- PCB, Alps SPPJ3: it does **not** fit at 136.5 (12 mm body + 10 mm shaft, H2 behind it). It does fit at **x 175.6**,
  running 20 mm deep in the gap between two keys' pegs with about 0.4 mm each side (6.6 wide body only; the 7.5 mm
  SPUJ does not). That is 51 mm of wall from the USB relief; C609 and any other parts there move.
- Case split: the lap joint is now x 140.6 to 148.75 and **would cut the switch recess**. Move it to start at x 144.5
  (clears standoffs at 137.1 and 156.5; halves about 155 and 113 mm, still fit a 180 mm bed). `cad/src/model.py` needs the
  switch added to the split-clearance rule.
- Standoffs do not otherwise conflict. The branch `leds-clean` was asked about back-edge changes; no answer at writing.

## 6. Cost, firmware, risks, plan

### Cost (USD, parts only)

| Per keyboard | USD |
|---|---|
| Radio module E73 | 7.78 |
| BQ24075, FETs, LV1T34, passives, connector | about 2.50 |
| Switch | 0.34 to 1.02 |
| Cell | about 6 to 10 (**?**) |
| 6 or 8 mm standoffs, extra print material | about 3 (**est**) |
| **Added per keyboard** | **about 20 to 24** |
| Receiver (optional, one) | 10.74 |
| Test parts, once (2 XIAO, TMR samples, both switches) | about 30 |

Batch: 2 keyboards about $52 to $60, 5 keyboards about $110 to $130 (with one receiver each add $11). PCB price
unchanged (still 4 layers, same size; nothing was ordered yet).

### Board changes (large: rev C, not a delta)

Charger and path in the back-left power area; `U301`/`U402` input to OUT; `+3V3S` split (In2 re-done); radio at the front
edge with an all-layer keep-out; switch, cell connector, pins for sense / VBUS / battery ADC / gate / radio UART (PE11,
PE12, PA4, PC6 to PC9 are unused in `netlist.md`; branch `analog-volume` claims no pins); 19 to 76 sensor capacitors; CAD standoffs, openings,
cell bay, split.

### Firmware work

1. F723 power states: clock switching, Stop + LPTIM wake, ADC and sensor-rail timing from a hardware timer, tier logic.
2. Wireless calibration scale; verify rest drift and rapid trigger at 1 kHz and 125 Hz; knob constants in time units.
3. F723 to radio protocol (HID reports out, LEDs/state in); output switching USB/radio; charger-only detection.
4. nRF52840 firmware (embassy-nrf; BLE HID with `nrf-softdevice` or `trouble`; 2.4 GHz ESB) and receiver firmware
   (ESB to USB HID), pairing and encryption (ESB has none built in).
5. Battery level, low-voltage stop, LED and brain policy on battery, `lykboard-calib` settings and flashing the radio.

### Risks and what only hardware can show

- Sensor settling and discharge when gated; gain stability with temperature; supply ripple from 1 kHz switching of 40 mA.
- Real MCU/radio currents; every runtime above is calculated.
- Range and interference with this antenna position and hands on the board; BLE intervals per host.
- Whether Stop mode, the USB HS PHY and the PHY regulator restart cleanly on replug.
- Hall bias from the cell's tabs or wires; cell swelling in a 6 mm cavity.
- Switch feel; PH connector height; E73 certification and height.
- A wireless keyboard without encryption leaks keystrokes: BLE pairing, and own encryption on 2.4 GHz.
- Selling it would need regulatory work; a certified module does not cover the whole product.

### Phases

| Phase | Do | Gate |
|---|---|---|
| 0 (about $40, no PCB) | F723 DISCO + 8 sensor stages + FET: settling, current, noise; 2 XIAO: 2.4 GHz and BLE latency; press both switches; TMR samples | gating works within 1 % repeatably, latency near estimates |
| 1 | CAD: 6 or 8 mm standoffs, back wall, cell bay; print the back half | cell, switch and plug fit |
| 2 | rev C board | all checks, wired performance unchanged by design |
| 3 | firmware 1 to 5 on the DISCO + modules first | |
| 4 | build, measure the tiers, adjust timeouts | |

## 7. Decisions for the owner

1. **Case height and switch.** +3 mm with the XKB switch next to USB (x 136.5), or +5 mm with the Alps SPPJ3 (better
   feel, tight fit at x 175.6). Recommend: order both switches first; design for **+3 mm XKB** unless it feels bad.
2. **Radio and receiver.** nRF52840 module on the board, 2.4 GHz receiver plus BLE, brain untouched. Recommend **yes**.
3. **Sensors.** Recommend **keep Hall, add gating**, and test TMR2617S on the same footprint before any swap.
   (Fitting only 19 of the 76 sensor capacitors is a bench result, not a decision now.)
4. **Battery and LEDs.** Recommend a **single protected 3 mm cell, 800 mAh or larger**, LEDs **off on battery** by
   default (opt-in key), fed from the cell through the level-shifter swap.
