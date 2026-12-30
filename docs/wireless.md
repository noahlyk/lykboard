# Wireless lykboard: design study

**2026-12-28: the default case is the 6 mm one** (`cad/ASSEMBLY.md` "Case variants"): 3 mm 304050 cell, lead 8.2 mm from the antenna, dongle between two key columns with a hook latch. The 8 mm standoff, 403450 cell and dongle pocket figures below describe `CASE_VARIANT=dongle8`.

Status: sections 1 to 8 are the **design study**; section 9 is what rev C actually does (it wins where they differ). Written 2026-12-10 against `main` (e70019f). Prices and stock are
LCSC/JLC API, 2026-12-10; Mouser was not checked live. Nothing was measured on hardware (none exists).

Tags: **DS** datasheet, **repo** computed from this repo, **est** my estimate, **?** not verified.

Owner requirements: keep full-speed wired USB; USB-C connects and charges; latching push switch on the back edge next to
the USB port (in = on); battery on a plug; hand-built; tight budget; 4 layers; same form factor if possible; efficient on
battery with all Hall features.

**Owner since the first draft:** a thicker case is fine; do **both** 2.4 GHz and Bluetooth; the receiver is **our own
plug-in dongle**, stored in a click-in pocket on the case (section 7).

**Short answer on form factor:** same footprint, thicker. The cavity under the PCB is 3.0 mm and the switch posts use
2.5 mm of it. Lower standoff **3 to 8 mm** (8 mm: M2 F-F hex, **4.0 mm across flats**, the standard size): case **+5 mm, 20.05 to 25.05 mm**; why 8 and not 7: `cad/ASSEMBLY.md` "Standoff height and standard sizes". That is what the dongle pocket
needs; it also gives a 4 mm cell and room for the better switch. (6 mm / +3 mm would hold a 3 mm cell but no dongle.)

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

Module link to the F723: USART6 PC6/PC7 (free today) plus a data-ready line and an enable; SWD pads for the first flash (updates after that go over USB or the F723, section 9).

## 2. Link

| | BLE HID | 2.4 GHz to our own receiver | Wired (unchanged) |
|---|---|---|---|
| Host needs | nothing | a USB receiver | cable |
| Report interval | 7.5 ms minimum, host picks (often 7.5 to 15 ms) | 1 ms | 0.125 ms |
| Added latency, scan to host (**est**) | 5 to 15 ms average, worse on a busy 2.4 GHz band | 1 to 2 ms | under 0.3 ms |
| Gaming | poor | good, not 8 kHz | best |

- Both on the one module (decided); 2.4 GHz is the gaming link, BLE the any-device fallback.
- Receiver: our own nRF52840 dongle (section 7), same module as the keyboard. nRF52840 USB is full speed: 1 kHz ceiling.
  Two Seeed XIAO nRF52840 (C17209540, $10.74, 133 in stock) are only for the bench phase.
- Keyboard, mouse, consumer and gamepad (analog WASD) reports go over the air. The depth stream, DFU, 8 kHz and
  benchmarking stay wired only.
- Latencies are estimates until measured with `lykboard-bench`-style timestamps on two dev boards.

### 2.1 The 2.4 GHz link under interference (simulated, 2026-12-18, branch `wireless-fw-perf`; nothing run on hardware)

Numbers: `docs/wireless-sim-report.md` (same scenarios and seeds before and after; `firmware/tools/radio-sim-report.sh`).

- **Channels.** 40 candidates (even RF channels 2 to 80). The dongle measures all of them when it starts (about 120 ms deaf), keeps the 4
  quietest as a map (default `78, 50, 26, 66`: above Wi-Fi 11, between 11 and 6, between 6 and 1, under 11), and tells the keyboard the map in its
  acknowledgements (3 spare bytes: no air time). In quiet air the choice is the default, so both ends agree before anything is learnt.
  Wi-Fi on 1, 6 or 11 at 30, 60 or 90 % airtime, two networks, three at 90 %, a microwave oven, three Bluetooth links: median 1.7 ms, p99 under 5 ms,
  max under 9 ms, nothing lost (the old link: median 268 ms and 160 states lost with one network at 60 % on channel 1).
- **Moving.** Idle (nothing typed for 1.5 s): one 3 ms look at another channel every 400 ms, only right after answering a keepalive, so the keyboard's next
  packet is at least 100 ms away; 3 bad readings of the channel in use against a better one move the link. Typing: when 8 of 16 packets needed a
  repeat the dongle measures the channel in use and then the best other one, and moves only if the first is busy and the second clearly better (loss that is
  the same on every channel, a fade or distance, moves nothing). At most every 2 s. A network that appears over the link costs one
  move (`wifi13-arrives`: max 44 ms, nothing lost).
- **Finding each other.** The keyboard follows the dongle's `home` slot in the answers. If an update is missed it stays 5 tries where it last heard the
  dongle, walks the map, then sweeps every candidate (a dongle on any of the 40 is found within 63 ms from the default map; a whole map changed behind its back, 387 ms worst).
  The dongle never hops: a sweeping keyboard meets a parked dongle.
- **Radio duty.** The keyboard's packets are the same size and the same schedule: Idle tier 0.05 mA, no dongle in reach 1.95 % duty (as before).
  The dongle is USB powered; its scans and probes cost the keyboard nothing.
- **Transmit power.** The settings value (`TX_POWER` 0xE6, default 0 dBm) is used as before. `radio_link::txauto` can raise it by steps while the link
  loses 10 of 64 exchanges and lower it after 4 clean windows; off by default (a gain only for a link at the edge of its margin, a cost in a fade).
- **What only a chip can say:** the RSSI sampling time and the -75 dBm "busy" threshold, how real Wi-Fi bursts look to a 3 ms probe, the answer
  timing the retry policy assumes (1.5 ms window, 5 tries), whether the gaps between Wi-Fi 1, 6 and 11 are usable, antenna and body effects.

#### Security under the same logic (`air.rs` header; tests `radio-link/tests/{security,hardening}.rs`)

- **Freshness inside a session.** A data packet carries the keyboard's session time (12 bits, sealed); the dongle refuses a new counter more than 400 ms old by that
  clock (tested: two keyboard clocks 100 ppm apart for two hours without one refusal; a 500 ppm clock costs a handshake about every quarter hour, no key) and ends the session after 4 refusals. A
  withheld packet can still be delivered inside 400 ms of its making (and its keys are released after 150 ms): bounded, not zero. Delivering a chain one by one does not help.
- **Handshake cost.** A HELLO costs the dongle HMACs: a token each (16 at once, one more per 5 ms), a HELLO whose nonce already started a session is
  refused for free, two sessions can be pending (one replayed HELLO cannot push the real one out), and `NO_SESSION` is a MAC over the refused packet
  (a forged or replayed one is ignored). What remains: an attacker who transmits continuously still jams; one who floods HELLOs takes the dongle's tokens
  (the real keyboard still connected within 2 ms at 1000 flood packets a second, but a flood at the full 2 Mbit/s rate is a jammer by another name);
  a stale packet delivered 4 times ends the live session (one handshake); the nonce ring forgets sessions older than 8.
- **Rekey.** A session ends at counter 2^31 on either side (the dongle's answer counter too); the hook that makes this testable is `with_rekey_at`.
- **Settings.** Two flash pages A/B with a sequence number and a CRC; a save writes the page that does not hold the newest good record. Any number of power
  cuts leaves the newest complete record readable (tested at every step, every pair of steps of two saves).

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
  The firmware scans every 25 ms in T3 and T4 for this reason (est 3.8 / 3.5 mA): see `firmware/docs/wireless.md`.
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

**What fits (repo).** With the chosen 8 mm standoff the cavity is 8.0 mm, 5.5 mm clear under the switch posts. **Chosen cell: YDL 403450**,
LiPo 3.7 V, **650 mAh**, 4.0 x 34 x 52 mm including its protection board, 50 mm 26 AWG leads (red +, black -), JST PH2.0 (PHR-2) plug
fitted (seller's figures, **not measured**). Bay, lead route, margins and the 5 mm alternative: 3.7. The table and runtimes below use
500 to 1200 mAh; **at 650 mAh** (85 % usable, the table's draws, calculated): work day 3.2 d, work day with 19 caps 4.5 d, gaming day
2.0 d, work day with steno brain 3.0 d, continuous typing 8.9 h, untouched with the switch on 17.7 d.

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

### 3.7 Cell bay as built (YDL 403450; `cad/src/wireless.py`, checked by `make cad`, 2026-12-16)

| Item | Value | Status |
|---|---|---|
| Cell | 4.0 x 34 x 52 mm with its protection board (the short end the leads leave from), 650 mAh, 50 mm 26 AWG leads, PHR-2 plug | seller's figures, **unverified** (thickness, lead position on the end, lead length) |
| Swell | 10 % thickness over life: 4.0 -> **4.40** | typical LiPo figure, **assumption** |
| Bay | right of J700, key-area x 90.3 to 126.7, y 51.2 to 105.4 (floor Z -9.2): inner 34.8 x 52.6 (0.4 play across, 0.3 along), ribs 0.8 x 2.5, lead end towards the front | between standoffs H9 / H20 (1.2 / 0.8 mm) and the H8 / H14 column; was a 60 x 40 bay left of J700 |
| Lips | two, over the west long edge, 1.6 overhang, 0.7 thick, **0.3 above the swollen cell** (underside 4.7 over the floor, top Z -3.8) | the west rib is open in the middle to push the cell out |
| Margin, cell (swollen) to the PCB underside | 3.60 | cavity 8.0 - 4.40 |
| Margin to the switch post ends (Z -3.70, the standoff-height limit: 5.50 above the floor) | **1.10** (1.50 for a fresh 4.0 cell) | `cell swell margin` |
| Nearest part / post / standoff to the swollen cell | 1.10 (switch SW45 post) | `cell bay fits and holds` |
| In and out | tilt 12 deg with the east edge up, the west edge 1.5 under a lip, lay down (6 poses, 0.000 mm3 overlap); removal is the same backwards | `cell goes in and out` |
| Lead | cell end to the plug's back **42.7 mm of the 50 mm** lead: **7.3 mm slack** (goes into a looser curve in the straight run); out of the end (exit gap 8 wide, +-3 for the lead's position), a quarter turn to the west, 18 mm along the front, a second quarter turn back into J700's mouth | `cell lead route` |
| Bend radius | 7.8 on the pair's centre line = **7.1 on the inner lead = 5.07 x the 1.4 lead diameter** (rule: >= 5) | `cell lead route` |
| J700 polarity | pin 1 = + (VBAT_CELL) is the **right** pin as seen from the keyboard's front, looking into the mouth; a lead arriving straight from the front puts **red on the right**. PH plugs are not keyed: **meter the first cell against the board before charging** (9.4) | `pcb/kicad/steno.kicad_pcb` pads read: 1 at x 117.75, 2 at 115.75; the cad stand-in is a plain box |
| Lead to the antenna keep-out | **8.8 mm** (3D, pair envelope) against the 10 mm rule: **WARN, owner decision** | see below |

**The conflict (decide it).** J700 is fixed by the ordered board: its mouth faces the keyboard front and U800's antenna end is 11.9 mm from the plug's back, north-west of it.
A lead leaves a plug along its axis and must turn back to the cell, so it swings through the area between the plug and the antenna. With the
bend rule met (inner lead >= 5 x diameter) the pair comes within 8.8 mm of the antenna (it lies 3.5 mm below the module, on the floor); the 10 mm
rule is only met with a bend of R 2.5 (inner lead 1.3 x diameter, no): R 6.5 gives 9.0, R 4.5 9.5, R 3.0 9.9. Options: (a) keep as built and
accept 8.8 mm for an insulated pair (RF not tested: range check with the first board); (b) relax `RADIO_ANT_CLEAR` for the lead only;
(c) a tighter first bend at the plug (not recommended for a cell lead). `make cad` shows it as `WARN OPEN: cell lead vs antenna keep-out`.

**5 mm alternative (503450, about 1000 mAh; computed, not built).** 5.0 x 34 x 50: swollen 5.50, which is **exactly the 5.50 mm
clearance under the switch post ends**: zero margin, and the lips (top 1.0 above the swollen top) would hit the posts. It would need: the bay
floor recessed 0.6 (1.0 of the 1.6 mm floor left; swollen cell then 0.6 under the posts) and the lips dropped (ribs plus a strip of tape), or the
standoffs 10 mm (the next stock length: case 2.0 mm taller, M2x6 top screws engage as before, check the 8-mm-only checks) with the PCB
unchanged. Plan view: 50 x 34 fits the 52.6 x 34.8 bay unchanged; the lead route would be 2 mm longer unless its exit stays at y 104.3 (set
`BATT_AT`). Parameters to change: `BATT_L`, `BATT_T`, `BATT_RIB_H`, the lip block in `batt_add`.

**Not verified (no hardware):** the cell's real thickness, swell and lead position / length; the plug's back at 1.5 mm in front of J700's
mouth (`BATT_PLUG_OUT`); the wire diameter (1.4 each); the tilt-in motion with a real, slightly flexible cell; RF with the lead 8.8 mm from the antenna.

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
- **Safety:** protected cell; a fixed 10 k from TS to GND (no temperature cut-off);
  check cell plug polarity (not standardised) and fit the reverse FET; insulate the cell from solder joints and keep it
  out of the posts; ribs hold it without pressure; no through-hole tails over it.
- Connector: JST PH side entry (what cells come with, about 5.5 mm tall **?**, fits the 8 mm cavity) or JST SH (C160402, $0.13, 2.9 mm, re-terminate the cell).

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
| Height under the PCB | 5.8 (clear) | 8.3 (0.3 mm floor pocket at 8 mm standoff) | 8.8 (deeper pocket) |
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
- As built (cad/ASSEMBLY.md): a round printed cap, 5.4 dia, in a 14 x 10 x 2.85 deep finger dish centred on the plunger axis (board x 136.5,
  2.9 under the PCB). The face is **0.55 behind the wall plane released (off), 2.05 behind it latched (on)**, full push 2.55 (strokes 1.5 / 2.0 +-0.2 from the XKB drawing); 5.39 mm of solid
  wall to the USB-C relief. The cap is pushed into its boss from inside before the board goes in; its flange keeps it from coming out.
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
| Radio module E73 + 32.768 kHz crystal | 7.90 |
| BQ24075, FETs, LV1T34, passives, connector | about 2.50 |
| Switch | 0.34 to 1.02 |
| Cell | about 6 to 10 (**?**) |
| 8 mm standoffs, extra print material | about 3 (**est**) |
| **Added per keyboard** | **about 20 to 24** |
| Receiver dongle with shell (section 7) | about 9 to 11 |
| Test parts, once (2 XIAO, TMR samples, both switches) | about 30 |

Batch, each keyboard with its dongle: 2 about $60 to $70, 5 about $150 to $175 (the 5 dongle PCBs are one JLC order).
Keyboard PCB price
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
- Hall bias from the cell's tabs or wires; cell swelling; the dongle latch wearing.
- Switch feel; PH connector height; E73 certification and height.
- A wireless keyboard without encryption leaks keystrokes: BLE pairing, and own encryption on 2.4 GHz.
- Selling it would need regulatory work; a certified module does not cover the whole product.

### Phases

| Phase | Do | Gate |
|---|---|---|
| 0 (about $40, no PCB) | F723 DISCO + 8 sensor stages + FET: settling, current, noise; 2 XIAO: 2.4 GHz and BLE latency; press both switches; TMR samples | gating works within 1 % repeatably, latency near estimates |
| 1 | CAD: 8 mm standoffs, back wall, cell bay, dongle pocket; print the back right part | cell, switch, plug, dongle click |
| 2 | rev C board + dongle board | all checks, wired performance unchanged by design |
| 3 | firmware 1 to 5 on the DISCO + modules first | |
| 4 | build, measure the tiers, adjust timeouts | |

## 7. Receiver dongle and its pocket

### Board

2 layers, 14 x 22 mm (**est**), all parts on top, antenna end of the module at the far end from the plug with no copper
under it.

| Part | USB-A | USB-C | Note |
|---|---|---|---|
| E73-2G4M08S1C (C356849) | $7.78 | $7.78 | same part and radio code as the keyboard |
| Plug | AM90 right-angle male (C6386905, $0.07, 6.4 k) | TYPE-C-31-G-03 male (C840338, $0.93, 1.3 k) | |
| 3.3 V LDO (SOT-23-5), 4.7 uF + 100 nF | about $0.10 | about $0.10 | VDD = VDDH = 3.3 V, 5 V to the module's VBUS pin; the 5 V high-voltage mode would need an inductor on DCCH |
| USBLC6-2SC6 (C7519) | $0.17 | $0.17 | D- / D+ |
| 2 x 5.1 k on CC | none | $0.01 | |
| LED + resistor, DFU/pair button | about $0.10 | about $0.10 | |
| PCB share (5 pcs) + printed shell | about $1 to 1.5 | about $1 to 1.5 | **est**, not quoted |
| **Per dongle** | **about $9** | **about $10** | |

| | USB-A | USB-C |
|---|---|---|
| Size with shell (W x T x L) | 15.6 x 5.3 x 34 mm (plug 12 sticks out) | 15.6 x 4.4 x 29 mm (plug 6.7) |
| Plugs into | PCs, TVs, consoles, hubs | laptops, phones, tablets |
| Hand soldering | very easy | 12 contacts at fine pitch: drag solder, flux, check for shorts |
| Sturdiness | strong shell, two pegs | small plug on a short board: the printed shell carries knocks (collar on the plug, saddle, clamped board edges; section 7 Shell); **not print-tested** |

Module soldering: castellated edge pads, iron is enough (check the sample for pads underneath). A 6.2 x 7 mm module
(HJ-840, C50052094, $7.95, 44) would make a 10 mm-wide dongle but is LGA (hot air) and its certification is **?**.
A PCB-edge USB-A plug (no connector) needs a 2.0 mm board and gives about the same thickness: not worth it.

### Board v2 (`pcb/receiver`, 2026-12-15): what changed and what was checked

Outline 14.6 x 30.6 x 0.8, plug position, antenna keep-out (y 27.1 to the end, all layers) and all-parts-on-top are unchanged; the shell was not edited and `cad/receiver/shell.py` still reports no interference and a clean drop-in (22 board solids, 2 more than before).

| Ref | Part | LCSC | Stock (2026-12-15) | Min qty / unit | Per dongle | Role |
|---|---|---|---|---|---|---|
| FB1 (new) | Murata BLM15PX221SN1D, 0402 bead, 220 ohm @ 100 MHz, DCR 0.1 ohm | C160973 | 56 150 | 50 / $0.0152 | $0.015 | VBUS pi filter: C1 -> FB1 -> C5 |
| D2 (new) | onsemi ESD5Z5.0T1G, SOD-523, 5 V, clamp 18.6 V | C82044 | 167 420 | 20 / $0.0336 | $0.034 | ESD clamp on raw VBUS, cathode to VBUS |
| C4 (changed) | Samsung CL10B104KB8NNNC, 100 nF | C1591 | 2 013 000 | 100 / $0.0056 | $0.006 | was C14663: **out of stock** on LCSC (page and API, 2026-12-15) |

Everything else is as in section 7 above (E73, plug, AP2112K, USBLC6, 5.1 k, 2 x 22 ohm, LED, button, SWD pads). Parts per dongle with the module: about **$9.20** (was $9.15), plus PCB and shell. Netlist: VBUS (plug, C1, D2, USBLC6 pin 5) is now separate from VBUSF (AP2112K input, C5, module pin 27), joined only by FB1.

**Why the filter and the clamp.** The AP2112K takes 6.0 V absolute maximum on VIN and the nRF52840 VBUS pin 5.5 V. Ceramic caps straight on the plug (1 uF and 4.7 uF) plus a cable's inductance ring on hot-plug (the usual USB overshoot to about twice the supply): the lossy bead (L about 0.35 uH against 5.7 uF gives Z0 about 0.25 ohm, DCR 0.1 ohm, Q about 1, **calculated, not measured**) damps that, and keeps host switching noise off the LDO and the radio's supply. The TVS takes ESD at the connector (it does **not** clamp a slow overshoot: its clamp is 18.6 V). Together about $0.05 per dongle.

**Pin and netlist audit against the E73-2G4M08S1C manual v1.9 (section 3 pin table), read, all correct:**
27 VBUS (5 V in for the internal USB regulator), 29 D-, 31 D+, 19 VDD and 23 VDDH both on 3.3 V, 25 DCCH open (LDO mode, correct with VDDH = VDD), 26 P0.18/RESET, 37 SWDIO, 39 SWDCLK, 15 P0.05 (LED), 10 P0.30 (button), 5 and 21 GND. No netlist bug found. USBLC6-2SC6 pairs (1-6, 3-4) and AP2112K pins (1 VIN, 3 EN tied to VIN, 5 VOUT) were checked as well. Notes, not bugs:

* **RST pad:** P0.18 is a plain GPIO until UICR.PSELRESET[0] and [1] are written with 18 (section 9.2 has the same requirement for the keyboard). Do that at the first flash or the RST pad does nothing. Now stated in `fab/order.txt`.
* **P0.09 / P0.10 (pins 41, 43, NFC):** unused and unrouted. They behave as GPIO unless UICR.NFCPINS is set, so nothing is needed on the board.
* **22 ohm in series on D+/D-:** Nordic staff say on DevZone that the nRF52840 USB PHY already has its series resistance and needs none (not in the manual; **I could not confirm the product spec figure**). Kept because they are placed and cost $0.003; if enumeration is flaky, replace them with 0 ohm links before suspecting anything else.

**Evaluated and dropped.**

| Candidate | Decision |
|---|---|
| 32.768 kHz crystal | No. The dongle is USB powered and always on: ESB uses the 32 MHz HFXO and needs no sleep clock; the calibrated LFRC is enough for the BLE connection timing it might run. P0.00 / P0.01 stay free. Also no room. |
| Second or 2-colour LED | No. The plug side has no free 0603 spot (courtyards touch), the only free GPIO pad (P1.09, pin 17) would have to cross the LED trace, and the shell has one 1.5 mm light hole over D1 (a second LED needs a shell change). Use blink patterns on the one LED. |
| Shield-tab RC (1 M || 4.7 nF) | No. The four S1 tabs stay on GND with the pour; the usual choice for a bus-powered device. Solder all four for strength (see Shell). |
| More decoupling | No. 4.7 uF + 1 uF + 100 nF on 3V3, 4.7 uF on VBUSF; the E73 manual gives no decoupling figure and the module has its own. |
| RESET capacitor, SWD header | No room; the five underside pads (3V3, DIO, CLK, RST, GND) are the access. |

**Not verified (no hardware, nothing printed):** RF range and whether the bead changes it; the overshoot reduction (calculated only); real fit of the 0402 bead and SOD-523 in the cramped corner (DRC and courtyards are clean at 0 violations, solder paste and hand placement are not tried); polarity of D2 on the real part (cathode = pad 1 per KiCad's footprint, check the marked end against `fab/assembly-top.pdf`); plug height and print fit (as in Shell); stock of the E73 (not at LCSC, section 9.5).

**Buy list delta (5 boards):** add FB1 C160973 x 50 ($0.76) and D2 C82044 x 20 ($0.67); change C4 from C14663 to C1591 x 100 ($0.56 instead of $0.52); nothing removed. LCSC upload list: `pcb/receiver/fab/lcsc-receiver.csv`.

### Board v3 shrink study (2026-12-15, branch `wireless-receiver-v3`; routed 2026-12-16, see "Board v3 routed" below)

Goal: smaller dongle, a couple of dollars more is fine, certified radio. What sets the size today: the E73 is 13 x 18 and drives the
board width (14.6) and length; the plug (ears 10.1 wide) only needs about 11 mm. Read from datasheets/shop pages 2026-12-15 (what I
could not open is marked **not read**).

| Module | Size (mm) | Antenna | USB D+ / D- / VBUS pins | 32 MHz xtal | Certification (source) | Price / stock | Mounting | Roles P0.05 / P0.30 / P0.18 / SWD |
|---|---|---|---|---|---|---|---|---|
| **Fanstel BC840M** (chosen) | 7.0 x 12.02 x 1.5, L-shaped (7.17 body + 10 x 4.85 antenna block) | PCB trace, wants 5.5 mm past the host board edge | yes: A4 D+, A5 D-, B5 VBUS (pin table read) | on board (datasheet) | FCC ID X8WBC840M, IC 4100A-BC840M, TELEC 201-190140, RCM, listed in Fanstel's datasheet v1.00 (2019). **Grant not opened on fcc.report (blocked by Cloudflare)** | LCSC C5447804 $10.63, **0 stock**; Mouser showed 2,203 in stock on a search page (price **not captured**) | LGA 64 pads, 0.8 mm pitch, 0.3 mm round: hot air + paste (owner OK) | G7, G1, B4, B1/C1: all present |
| HJ-840 (HJSIP) | 6.2 x 7 x 1.0 | built-in, keep copper and parts off the back | yes: F1, G1, F2 (table read) | not stated in the text I read (block diagram not read) | manual v1.8 says "passed BQB FCC CE IC SRRC": a claim, **no FCC ID, no report found** | LCSC C50052094 $8.04, 34 in stock | LGA 64, 0.65 mm pitch; the manual's land-pattern drawing has **symbols, no numbers**: the footprint cannot be built from it | all present |
| Insight SiP ISP1807-LR-RS | 8 x 8 x 1 | integrated | USB listed, pin map **not read** | in SiP (not read) | datasheet lists BT SIG, CE, FCC/IC, TELEC/KCC; FCC ID looks like 2AAQS-ISP1807 (inferred from a fcc.report URL, **not opened**) | LCSC C5264268 $12.18, 0 stock | LGA 62, pitch **not read** | not read |
| Raytac MDBT50Q-1MV2 / -P1MV2 | 10.5 x 15.5 x 2.2 (search summary of Nordic's list) | chip / PCB | not read | not read | not read | LCSC C5118826 $17.66 (5 in stock); P1MV2 C5119772 $7.94 (0) | castellated + LGA | not read. Saves only ~2.5 mm per side vs E73 |
| Fanstel BT840 / BT840E | 15 x 20.8 (BT840), 14 x 16 (BT840E-P in a JLC listing) | PCB / u.FL | not read | not read | FCC ID X8WBT840N in a search result | BT840E C5162133 $10.05, 0 | castellated + LGA | larger than E73 for BT840: dropped |
| Holyiot 18010 / Minew MS88SF3 | 18 x 13.5 / 18.5 x 12.5 | chip | not read | not read | not read | MS88SF3 C20416747 0 stock | | no size gain: dropped |
| Ebyte E73-2G4M08S1C (today, fallback) | 13 x 18 x 3.0 (model) | ceramic chip | yes: 27, 29, 31 castellated (audited in v2) | yes | Ebyte's claims; **FCC grant not verified** | not at LCSC, Ebyte $7.78 | castellated, iron | all present |

Not looked at: other Ebyte modules (E104 family), u-blox NORA-B1 (10 x 15), Laird BL654 (10 x 15), Murata.

**Pick: BC840M.** The only small module where I could read a real pin table, a real land-pattern drawing with numbers, a stated 32 MHz crystal, and a certification ID in the maker's datasheet. 0.8 mm pitch is much easier by hot air than the HJ-840's 0.65 mm with an unlabeled drawing, which is also $2 cheaper but has no certificate I can point at. The ISP1807 is 8 x 8 but $12, out of stock at LCSC and its pin map and land pattern were not read. Cost: about +$2.85 per dongle against the E73. Keep the E73 footprint and 3D model in `rx.pretty/` and `3d/` as the fallback; `generate.py` builds the BC840M board only.

**Size effect.** Board 11.4 x 17.35 (was 14.6 x 30.6), 198 mm2 vs 447 mm2. The module's 10 x 4.85 antenna block hangs 5.5 mm past the board end, off the copper, as Fanstel recommends (p. 15), so it adds to the dongle length only as plastic.

**Plug and the other parts.**

| Option | Tip to tail | Height | Anchoring | Verdict |
|---|---|---|---|---|
| HRO TYPE-C-31-G-03 (C840338, $0.93, 1,271 in stock), kept | 13.60 (11.25 past the board edge) | 2.40 | 2 big SMD ears 1.3 x 2.1 + 2 small, 12 contacts, shell sunk 0.95 | **kept**: nothing else is both shorter and usable at 0.8 mm board |
| TYPE-C-31-G-10 (C5370430, $1.03, 183), mid-mount | 13.18 (8.50 past the edge) | 2.55 | clamps a **1.4 +-0.15 mm** board, 6 anchor pads | saves 0.4 mm of dongle length only (the 4.7 mm of rear body sits inside the board length); needs a non-standard board thickness; dropped |
| TYPE-C-31-G-09 (C5370429, $0.60, 203) | 12.35 | 5.60 over the legs | 3 slotted + 2 round THT pegs, two rows of 12 pads | 1.25 mm shorter but 3 mm taller; dropped |
| TYPE-C-31-G-06 (C283539, $0.74) | 7.20 | 2.88 | shell only | 4.05 mm shorter, but **no CC pin**: no VBUS from a USB-C host. Dropped |
| TYPE-C-31-G-07 / -08 (C530607 / C2909200) | 13.75 / 15.5 | 2.40 / 2.90 | | longer: dropped |
| Hanxia 24P RA-ST (C55200595, $0.40) / RA-QCHT (C55200594) | 13.75 / 13.75 | 2.40 | | not shorter; dropped. Vertical Hanxia / Chuangyue plugs (C55200592, C56376199): wrong orientation |

Plug length saved: **0 mm**. The saving of this study comes from the module and the 0402 parts. Passives went to 0402 (R, C; LED stays 0603, an 0402 LED's stock was not checked). LDO: TLV75533PDQNR (X2SON-4 1 x 1, C2861882, $0.35, 2,455) would save about 2 mm in the plug-side band but is hard to hand solder: AP2112K kept. USBLC6-2SC6 kept (a smaller pin-compatible part was not verified). 4.7 uF 0402 is a 10 V X5R part (C23733): on the 5 V VBUSF rail it keeps maybe half its capacitance (**calculated from typical DC-bias curves, not measured**); C5 there is the only cap affected.

**Shell for v3: built (2026-12-16, `cad/receiver/shell.py` rewritten; it measures the board's own STEP, so it follows the placement).** Outer
**13.6 W x 5.0 T x 37.5 L** (bare plug 6.8 + shell 30.7; the estimate was 4.9 thick: the roof is 0.1 above the SW1 top at 2.79, and the collar
leaves 0.08 per side instead of 0.05). Bottom half 13.6 x 30.7 x 2.7, top half 13.6 x 30.7 x 4.0. Result of the run: 106 board solids,
**0 interference** with either half, the board **drops straight into the bottom half**, halves do not touch, one solid each; **`walls.py`: no wall under
0.8 mm anywhere, under 1.0 mm only one 0.03 mm3 corner blob** (top half, tail edge). **Not checked:** print fit, strength, the 2.56 mm
spec plug (it fits the collar by calculation: opening 2.65 high from the plug bottom, spec plug 2.56). **After routing:** if a part moves,
run `~/.cache/steno-cad-venv/bin/python cad/receiver/shell.py` (re-measures the board, rewrites the STL / STEP and `cad/receiver/shell.json`),
then `make cad`: `model.py` reads `shell.json`, so the pocket follows; `make cad` FAILs `receiver shell STEP` if the two ever disagree.
Hand-chosen numbers are at the top of `shell.py` (wall 1.0, collar clearance 0.08 per side, bare plug 6.8, cavity 0.25 past the module).

### Board v3 routed (2026-12-16, branch `wireless-receiver-v3`)

**BC840M pad orientation: not mirrored (settled from primary sources).** Fanstel's own Eagle package `BC840M-v1.lbr` (fanstel.com/download-document): antenna block top-left, A0 top-left next to it, A column on the left, 0.66 mm to the body edge: the same plan view as `rx.pretty/BC840M`. The datasheet's p. 15 "mounting on the host PCB" figure draws the module on the host board in the same orientation as the p. 10 "top view". The EV-BC840 Gerber (`EV-BC840-V0-GB.zip`, top copper, viewed from the top): 8 x 8 grid of 0.3 mm pads at 0.800 mm pitch, antenna end up, and the GND pads of rows 4/5 tied together on the right-hand (G/H) side, where the footprint has them. The three agree. Not done: a physical module on a board. **Open dimension conflict**: Eagle (body 12.0, notch 7.2 from the bottom edge) and the datasheet drawing's proportions agree; the datasheet's printed "6.3" label and Fanstel's STEP file (12.3 tall, block from 6.3) put the notch only 0.15 mm beyond pad row 0. The board is safe under either: copper stops 0.17 mm beyond row 0 (keep-out strip on both layers, no pour, track or via), and the block still hangs >= 5.5 mm. A caliper on the first module settles it.

**Routing.** 11.4 x 17.35 kept. 135 tracks, 34 vias (about 20 of them GND returns and stitching). Proposed by `tools/route.py` (grid A*, 0 / 45 / 90 degrees, 0.15 clearance), pasted into `generate.py`; the plug VBUS tie, shield ties and the whole USB pair are hand-written. USB: plug to clamp is a parallel 45 degree fan-out 0.4 mm apart, clamp to 22 ohm to module; D+ 11.33 mm, D- 11.30 mm, skew 0.03 mm (tuned with a leg on D+); D- crosses D+ once (the module has D+ below D-, the plug D+ left of D-) through two vias on the bottom layer, none on D+. VBUS (raw) and VBUSF split at FB1; module pad B5 (VBUS) is fed from VBUSF; 3V3 0.3 mm. Under the module body only short stubs and bottom-layer lanes. Placement moves to make it route (all small): R2/R3 swapped pads (series resistor net order), C1 -0.9 mm, D2 -0.9 mm, R1 -0.85 mm. LED (0, 8.7) and button (3.7, 14.0) did **not** move, so the shell numbers above still hold.

**Pin / net audit (BC840M datasheet v1.08 pin table, `check.py` asserts it):** A4 D+, A5 D-, B5 VBUS (5 V USB regulator input, filtered side), A7 VDDH and F5 VDD both 3.3 V (REG0 off), A6 DCCH open (DC/DC output only in high-voltage mode), G7 P0.05 LED, G1 P0.30 button, B4 P0.18 nRESET (needs UICR.PSELRESET = 18 written at the first flash), B1 SWDIO, C1 SWDCLK, GND G0 G4 G5 G6 H4-H7, NFC pins D2 / E2 (P0.09 / P0.10) and the 32 kHz pins F6 / F7 open. The datasheet asks for 4.7 uF on VDD (C3 4.7 uF + C2 1 uF + C4 100 nF on 3V3, C5 4.7 uF on VBUSF) and the DC/DC inductors are inside the module. No wrong pin found.

**Checks run:** `tools/check.py` full mode: 0 DRC violations, 0 unconnected, 0 footprint errors (kicad-cli `--severity-all --refill-zones`), mask dams >= 0.1 mm, via rings >= 0.15 mm from every SMD pad, angles, courtyards, hand-solder access, keep-out, USB skew, pin audit. 3D render of both sides looked at. Fab pack regenerated (`pcb/receiver/fab/`). **Only read, not tested:** RF performance, FCC/CE status of this layout, print fit of the shell, the real module's outline.

**Buy list (per 5 boards; LCSC and parts.csv read 2026-12-16).** UPS adds 10 USD per customs line past five on LCSC parcels, so only five lines stay at LCSC. Owned already (keyboard order): USBLC6-2SC6 C7519, 1 uF 0402 C52923, 100 nF 0402 C1525.

| Part | Where | Number | Stock / price |
|---|---|---|---|
| U1 BC840M | **Mouser** | 308-BC840M | 13.77 each (given); LCSC C5447804 has 0 |
| J1 USB-C plug | LCSC | C840338 | 1,271, 0.93 |
| SW1 button | LCSC | C720477 | 855,830, 0.051 |
| D1 LED red 0603 | LCSC | C2286 | 7.3 M, 0.0077 |
| R1 5.1 k 0402 | LCSC | C25905 | 6.2 M, 0.0008 |
| R2, R3 22 ohm 0402 | LCSC | C25092 | 3.1 M, 0.001 |
| U2 AP2112K-3.3 | **Mouser/DigiKey** | AP2112K-3.3TRG1 | LCSC only 5 left |
| C3, C5 4.7 uF 0402 10 V | **Mouser/DigiKey** | CL05A475MP5NRNC | **LCSC 0 stock** |
| D2 ESD clamp | **Mouser/DigiKey** | ESD5Z5.0T1G | LCSC 163 k (moved only for the line count) |
| FB1 bead 220 ohm | **Mouser/DigiKey** | BLM15PX221SN1D | LCSC 55 k (moved only for the line count) |
| R4 1 k 0402 | **Mouser/DigiKey** | RC0402FR-071KL (any 1 k 0402) | LCSC C11702 10 M (moved only for the line count) |

Mouser and DigiKey pages blocked my reads (Akamai / Cloudflare, connection reset), so **their stock and prices were not read**; the MPNs are the maker parts and should be checked in the cart. Mouser has no per-line fee, so the one Mouser order carries the module plus six lines. `fab/lcsc-receiver.csv` lists only the five LCSC lines.

### First flash

E73 modules ship blank (Ebyte manual), so USB does nothing yet. SWD pads on the dongle and on the keyboard
(SWDIO, SWCLK, RESET, 3V3, GND).

**The keyboard flashes its own module (2026-12-20, branch `swd-flash`; written and tested against a software model of the chip,
never run on a chip, a pin or a board).** The F723 drives the module's SWD over PD3 / PD4 / PD7, the same nets as J800 (section 9.2):
`lykboard-calib radio swd-flash --dry-run` (connects and prints the debug port ID, FICR part, flash size, lock state, UICR; changes
nothing; run it first), then `radio swd-flash --bootloader <bin|elf> --app <bin|elf>` (full erase, write, read back every byte, reset
the module) and `radio swd-recover` for a locked chip. It starts only after `Fn+Space` held 2 s, ends by itself after 60 s idle and
leaves the pins parked. No debug probe needed for the keyboard. Design, protocol, gating, power (the module is on the F723's own
`+3V3`), the 1 MHz clock (50 to 4000 kHz), the model's time for 250 KB (10 s) and 500 KB (20 s) plus the USB round trips, the first
bench checks and every limit: `firmware/docs/swd-flash.md`; procedure with pass criteria: `firmware/tools/first-flash-checklist.md` 3.
**The dongle has the same five pads and no F723**: wire its DIO, CLK, RST and GND to J800 pads 2, 3, 4, 5 of a keyboard whose U800 is
**not fitted yet**, power the dongle from its own USB (never from both), and flash with `--kind dongle` (details in the design note).

**The probe path stays as the fallback** (the dongle without wiring it to J800, a dead or unflashed F723, a chip the F723 cannot
unlock): with a Raspberry Pi Pico as debug probe (about $5, **?**, now optional in `docs/order/SHOPPING.md`) and `probe-rs`:
erase-all if the chip arrives locked (APPROTECT), flash the bootloader and the app and pair the 2.4 GHz key over
the dongle's vendor HID. **After that first flash both nRF52840 firmwares update without a probe** (2026-12-18, built and host-tested, never run on a chip):
both chips carry an embassy-boot bootloader (swap with trial boot and rollback) and take only signed images; the dongle through USB DFU
(`dfu-util`), the keyboard module through the F723 (`lykboard-calib radio update keyboard`). Flash map, signing, failure
modes: `firmware/radio-fw/README.md`; protocol: `firmware/docs/wireless.md` ("Updating"). The firmware writes `UICR.PSELRESET` = 18 itself on its first boot
(embassy-nrf `init`). Commands, flash map and checklist: `firmware/radio-fw/README.md`. Built 2026-12-18 for the v3 board
(BC840M pins, internal RC for the low-frequency clock, LDO mode), never run: `firmware/BUILD-STATUS.md`. Pads for pogo pins or three soldered wires.

### Shell

Two printed halves (PETG or MJF PA12) that glue or press on two tail pins; no screws. A dimple on one side for the
pocket latch, a lip at the tail for a fingernail, rounded corners, an LED light hole (1.5), a 2.0 pin hole for the pair
button. Plastic only over the antenna block. **Board v3 (BC840M): outer size 13.6 W x 5.0 T x 37.5 L** (bare plug 6.8, shell 30.7); the E73 board v2 had
16.9 x 6.0 x 45.15. `cad/receiver/shell.py` exports the board's STEP, measures it, builds the halves and checks interference, the drop-in of the
board and the two halves against each other (how to re-run after routing: in the Board v3 study above).

**Load path (the plug is the weak point: about 37 mm of dongle sticks out of a laptop).** The goal is that a knock goes
shell -> plug body, not into the 12 signal pads and 4 shield tabs:

| Feature | Value (v3) |
|---|---|
| Collar round the plug metal shell | 4.45 mm long (the plug is 11.25: 6.8 mm stays bare, enough to mate) |
| Collar clearance (plug STEP 8.25 x 2.40, the USB-C spec shell) | 0.08 each side, 0.04 below, 0.20 above (spec max height 2.56 still fits: 0.05 over it) |
| Saddle over the plug's rear body | s 0 to 3.3, 0.04 over the body (body top 2.25), full width; parts start at s 3.2 (all under 2.0) |
| Floor pad under the plug end of the board | s 0.2 to 4.8, nothing on the underside there (test pads start at s 5.5) |
| Board edges | clamped between floor ledges (0.1 high, the 1.0 mm edge strip) and top-half rails (0.02 gap, 0.15 over the edge); module (10 wide, 0.44 off centre) has 0.1 side clearance |
| Halves locked | two nose tongues (0.9 x 2.2, 0.8 tall, in the collar walls, 0.8 of wall each side of their groove) and one tail tongue (7.0 x 1.0, 0.8 tall) into grooves with 0.05 per side; 2 tail pins at x +-5.1 (1.2 into 1.3 holes) |
| Roof / floor | 1.0 / 1.0 at the groove, floor 0.9 under the collar; cavity ceiling 2.9 over the board underside (SW1 top 2.79, 0.11 clear), roof outer 3.9 |
| Side wall at the board groove | 1.0; groove 11.6 wide for the 11.4 board |
| Tail wall behind the cavity | 3.1: 1.0 wall, 1.1 groove for the tail tongue, 1.0 wall; cavity ends 0.25 past the antenna block (module end s 22.87) |
| Plastic over the antenna block | roof 1.0 over a 5.5 mm block hanging past the board, side walls 1.2 at the cavity, nothing metal |

Receptacle opening is 8.25 x 2.56: the plastic starts 6.8 mm behind the plug tip, as before; a 13.6 x 5.0 shell
will not fit a deeply recessed port, same as before.

**Walls (2026-12-16, v3; the v2 rework of 2026-12-14 got every wall to 0.9 to 1.0).** Measured on the STL with `cad/receiver/walls.py` (voxel opening, 7 GB, 2 minutes):
**nothing under 0.8 mm; under 1.0 mm one 0.03 mm3 corner blob** (top half, tail edge). JLC3DP's MJF minimum for large areas is 1.0 mm; 2.0 mm for 100 x 100 mm and
up, the shell is far smaller. **Not met / unverified.** Nothing was printed. The collar (0.08 per side) and the tongues (0.05 per side) are below what MJF holds (see
`docs/manufacturing.md` 3b: we want 0.1 mm per side and ask the vendor); strength is a design improvement, not tested; fit of the real plug (height 2.40 vs the spec's 2.56)
is unconfirmed. The 1.0 mm lip behind the fingernail groove and the 0.8 mm walls beside the nose tongue grooves are the thinnest parts left.

**After printing:** put a drop of epoxy or hot glue between the plug body and the board, and solder all four shield
tabs (S1) properly; do not rely on the signal pads for strength.

### Either way up, and the roof (2026-12-18)

The dongle goes into the pocket either way up (USB-C is reversible): the shell's outer shape is mirror-symmetric (latch dimple on both side walls, nail groove on both faces), and the pocket has a roof over its whole length (1.05 thick, 0.15 play above and per side), so it cannot lift or rattle. Only the LED and the pair button care: they are on the PCB-top side, so flipped you pull the dongle, turn it and push it back to pair or to see the LED. Details and checks: `cad/ASSEMBLY.md` "DFM pass ... either way up"; fit risk and print rules: `docs/manufacturing.md` 3d / 3e.

### Pocket in the case (needs the 8 mm standoff)

**BACK wall (moved 2026-12-17 from the right side wall)**, mouth in the back wall face, slot running inward (towards -y):

| | mm |
|---|---|
| Slot position | back wall, centre board x 45.0 (outer width 16.2: x 36.9 to 53.1), chosen by `cad/src/rx_search.py` as the middle of the widest free stretch (x 22.2 to 68.3 between standoffs H5 and H1); the other stretches are listed in cad/ASSEMBLY.md |
| Inner width x height | 13.8 x 5.15 (shell 13.6 x 5.0: 0.10 per side, 0.15 above) |
| Inner depth | 37.65, flush (receiver 13.6 W x 5.0 T x 37.5 L, bare plug 6.8 + shell 30.7; latch dimple on one side face 1.0 from the tail end, 3.3 above the shell bottom, 0.45 deep, r1; finger scoop at the mouth, over the top face; 0.15 at the plug end) |
| Side walls and end stop | 1.2 |
| Floor | case floor recessed 0.4 (1.2 left) |
| Z (PCB top = 0) | slot -9.6 to -4.45 (0.75 under the switch posts, which end -3.7); no roof inside, a short bridge at the mouth |

- The dongle goes in **plug first** (plug protected), tail flush with the wall, pulled out by the lip.
- **Click:** a printed cantilever in one slot wall with a 0.4 mm bump into the shell dimple; two 0.15 mm crush ribs stop
  rattle. **No magnets** (Hall sensors).
- Clear of everything (repo coordinates): standoffs at (233.5, 50 from back) and (243, 98.5); the cell bay is at board x 90 to 127;
  USB, switch and the radio antenna (front, x 56.5 to 68) are far away. Right half of the case; the lap joint is not near.
- The USB shell is partly ferromagnetic and sits about 3 mm under a few sensors: **?** check their rest values with the
  dongle in and out (rest tracking should absorb it; if not, move the pocket or use a stainless/brass shell).
- Wall above the mouth stays about 5 mm; test-print the corner alone first.

## 8. Decisions for the owner

Decided: thicker case, 2.4 GHz **and** Bluetooth, own dongle.

1. **Dongle plug.** USB-A or USB-C. Recommend **USB-A** (any PC, $0.07 plug, trivial to solder); USB-C if your main
   computer has no free USB-A port.
2. **Switch.** The height argument is gone with 8 mm standoffs. XKB next to USB (x 136.5, light, short) or Alps SPPJ3
   (firm, long, tight fit at x 175.6, 51 mm of wall from USB). Recommend **Alps**, after pressing both ($0.34 / $1.02).
3. **Sensors.** Recommend **keep Hall, add gating**; bench-test TMR2617S on the same footprint before any swap.
4. **Battery and LEDs.** Recommend **one protected 4 mm cell, about 1000 mAh or more** (3 mm 800 mAh if that is what can
   be bought), LEDs **off on battery** by default, fed from the cell through the level-shifter swap.

## 9. Rev C as built (parts, pin map, power control)

Schematic data is in `pcb/tools/generate.py` (section "REV C"), positions in `pcb/tools/placement.json` ("wireless",
"moved"). Where the large parts sit (key-area mm): button SW700 (134.5, 4.5); cell connector J700 (74.75, 99.0), mouth to the
front, so the lead leaves the cell bay on its front right; radio U800 (62, 108.74), antenna on the front edge with a copper
keep-out; charger U700 (79.5, 38). New parts keep 0.5 mm of soldering room to their neighbours where there is any.

### 9.1 New parts

| Ref | Part | LCSC | Checked against | Note |
|---|---|---|---|---|
| U700 | BQ24075RGTR, QFN-16 3 x 3 | C15464 | TI SLUS810N table 7-1, 8.5 | hot air; pads +0.3 mm |
| U800 | Ebyte E73-2G4M08S1C | C356849 | user manual v1.9 section 3 | only the edge pads (iron); inner pads stay unsoldered |
| SW700 | XKB5858-Z-F, right angle latching | C780036 | XKB drawing rev A1 | see 9.4 |
| J700 | PH 2.0 right angle SMD (BOOMELE PH-2P) | C47647 | its drawing (fits the JST S2B-PH-SM4-TB land) | pin 1 = + |
| Q700, Q703 | AO3401A | C15127 | basic part | reverse-cell FET, sensor-rail switch |
| Q701, Q702 | 2N7002 | C8545 | basic part | SYSOFF pull-downs |
| Y800 | 32.768 kHz Epson Q13FC13500003, 9 pF | C99010 | JLC parameters | 2 x 12 pF |
| U501 | SN74LV1T34DBVR (was SN74AHCT1G125) | C100024 | TI datasheet | same pads, pin 1 NC |
| R, C | 700 / 800 series: 10 k, 100 k, 68 k (C23231), 1 M (C22935), 2.2 k (C4190), 4.7 nF (C1621) | | | 0603 / 0805 |
| J800, TP21-23 | radio SWD pads (3V3 DIO CLK RST GND); SYS, VBAT, +3V3S | | | not fitted / pads |

### 9.2 F723 pins (all were free)

| Pin | Net | Dir | Level and default |
|---|---|---|---|
| PE0 / PE1 | RADIO_TXD / RADIO_RXD | in / out | UART8 RX / TX (AF8), no flow control |
| PB9 | RADIO_IRQ | in | module has something to send, high = yes, EXTI9 |
| PB6 | RADIO_WAKE | out | high = bytes coming |
| PD7 | RADIO_RST | out, open drain | low = module in reset (needs UICR PSELRESET, set at first flash: `swd-flash` writes it); also nRESET of an SWD session |
| PD4 / PD3 | RADIO_SWDIO / RADIO_SWCLK | io / out | parked (analog) except in an SWD session: the F723 flashes the module (`firmware/docs/swd-flash.md`, `lykboard-calib radio swd-flash`; never run on a chip); same nets on J800 |
| PB11 | SENS_OFF | out | **low or floating = sensors on** (1 M pull-down), high = off |
| PC13 | PWR_SENSE | in | **high = switch latched (on)**, low = off; 100 k series; EXTI13 |
| PE14 | PGOOD_N | in, pull-up | low = USB power present; EXTI14 |
| PC2 | CHG_N | in, pull-up | low = charging |
| PA5 | VBAT_SENSE | analog | cell / 2 (1 M / 1 M, 100 nF; long sample time; ADC12 IN5) |
| PB8 / PE13 | LED_EN / LED_FAULT | out / in | LED supply now from SYS; LED_FAULT moved from PB7 for routing (the firmware does not read it) |

Input limit: fixed at 500 mA (owner, rev C): BQ24075 EN2 (pin 5) to GND, EN1 (pin 6) to VBUS through 100 k (R703). TI
SLUS810 table: EN2 EN1 = 0 1 is USB500; both pins have about 285 k pull-downs, so EN1 sits near 3.7 V at 5 V (VIH 1.4 V).
No CC sensing. Charge current 400 mA fixed, CE tied on.

Radio module (E73) side: RXD P0.13, TXD P0.24, WAKE in P1.09, IRQ out P0.05, nRESET P0.18, SWD, crystal on P0.00 / P0.01.
USB pins unused, VBUS open, VDDH = VDD = +3V3.

#### Bus-powered hubs

Until the host sets a configuration the board runs at half clock with the sensors and LEDs off and the brain in reset,
then comes up in steps (`steno_common::usbpower`; `lykboard-calib diag`, line `usb power`).

**One configuration, bMaxPower 100 mA** (`usbpower::DECLARED_MA`), like most keyboards. The rule both hosts apply:

- Linux (`drivers/usb/core/hub.c`, `hub_configure`): a hub that is not self-powered gets `hub->mA_per_port =
  unit_load; /* 7.2.1 */` (100 mA for USB 2), and each child's `bus_mA` is that. `usb_choose_configuration`
  (`generic.c`): `if (usb_get_max_power(udev, c) > udev->bus_mA) { insufficient_power++; continue; }`, then logs
  "rejected %d configuration%s due to insufficient available bus power". With every configuration rejected the device
  stays unconfigured.
- Windows: "If the device is downstream of a bus-powered hub, the device can enumerate successfully but may not be able
  to start due to insufficient power ... a bus-powered hub cannot supply more than 100mA to a port, whereas a
  self-powered hub can supply 500mA. The device will have a code 28 in Device Manager" (Microsoft USB blog, "What to Try
  When Your USB Device is an 'Unknown Device'"); the hub reports `DeviceNotEnoughPower` (`USB_CONNECTION_STATUS`,
  usbioctl.h).
- Windows also needs the single configuration (composite only with one: Microsoft, "Enumeration of USB composite
  devices"); from `5a93cce` to `0450ee4` a second, 100 mA configuration (hub mode, opt-in at the end) made Windows load
  no driver. It is gone (`store::flag::RETIRED_HUB_MODE`, vendor `0xED` retired).

**The board draws more than it declares** (estimates, not measured): 87 mA before configuration, about 320 mA with the
LEDs off, 440 mA with them at their 120 mA cap. A hub does not limit a port to its budget: the limit is its upstream
port (500 mA for a USB 2 hub, shared with the hub itself and its other ports) and the voltage lost on the way. Risks:
the hub's supply sags and the board browns out, or the upstream port's current limit cuts the hub (every device on it
drops). Not USB-compliant behind a bus-powered hub; harmless on a computer port or a powered hub (500 mA or more each).

**Low-power profile** (`usbpower::Session`, automatic): after a trip of the brown-out guard (`pvd`, VDD under about
2.9 V; the board resets itself), a brown-out reset (BOR without power-on), or VDD (VREFINT, one reading every 0.5 s)
under 3.10 V twice in a row while running, the LEDs stay off, their supply too (76 chips idle at about 1 mA each, so
a dimmer cap would still cost 76 mA), for the rest of the plug-in. Saves 120 mA at the cap. Sensors, scan rate, the
216 MHz clock and the brain stay (the brain has no slower clock to ask for over the link; half the F723's clock would
cost scan time). The session word is RTC backup register 1 (VBAT is on +3V3): it survives the board's own resets (the
guard's, a crash, a DFU detach) and is cleared at the first boot on the cell (the cable went) or lost with every supply
(no cell): the next plug-in tries full power. `lykboard-calib diag` shows the profile, the brown-outs this plug-in
and VDD. Not handled: a hub that cuts power altogether (no cell) looks like a replug, so the board comes back at full
power each time.

Already low with no change: the LED supply is off whenever every LED is dark (`steno_leds::engine`), and the
sensors are gated only in suspend (gating them while typing would cost the scan).

Firmware cannot change what the charger takes: USB500 is strapped, so with a cell that wants charge the input takes up
to 500 mA from plug-in (the charger backs off only once its input sags to 4.5 V, VIN-DPM). Hardware change: EN1
(U700.6, off R703) and CE (U700.4, off ground) to two MCU pins that are low at reset: USB100 until configured, then
USB500 after configuration, USB100 or charging off in the low-power profile. Inrush is not the suspect: VBUS carries
2 uF (C330, C700; USB allows 10 uF) and the rest sits behind the charger's limited input (not measured). The bootloader
still asks for 500 mA (one configuration): behind a bus-powered hub Linux and Windows do not configure it, so update the
board from a computer port or a powered hub. Changing it to 100 mA is safe (the same descriptor change) but needs the
bootloader flashed over SWD.

### 9.3 Power

- `VBUS` = F1 -> TVS -> BQ24075 IN only. `SYS` (its OUT) feeds U301, U402 and the LED switch U500. Cell: J700 -> Q700 ->
  `VBAT` -> BQ24075 BAT and the switch.
- SYSOFF (high = cell off, no charging) has a 1 M pull-up to VBAT and two pull-downs: Q701 (gate = VBUS) and Q702 (gate =
  `PWR_ON`, which the switch connects to VBAT). So: USB present = charge whatever the switch says; no USB = the switch
  decides. The F723 reads `PWR_ON` and keeps the radio in reset when it is low.
- **R705 (VBUS to GND) is 10 k, not 100 k** (first board, 2026-12-23): on battery about 20 uA leaks into `VBUS` (source
  not found; likely U700's IN). Through 100 k that made about 2 V, over the 2N7002's 1.0 V minimum threshold (onsemi
  datasheet: 1.0 / 2.1 / 2.5 V), so Q701 held SYSOFF low against R706 plus the BQ24075's internal ~5 M pull-up (TI:
  SYSOFF high needs 1.4 V) and the switch could not turn the board off. 10 k keeps `VBUS` near 0.2 V; with USB in it
  costs 0.5 mA. The off current below did not include this leak: measure it on a board with R705 = 10 k.
- Off, unplugged (calculated): BQ24075 6.5 uA max + cell divider 2.1 uA = **under 9 uA** (limit 15).
- `+3V3S` (76 sensors **and the 10 muxes**) is Q703 after `+3V3A`; `+3V3A` keeps VDDA / VREF+. Edge about 70 us
  (10 k, 4.7 nF), so the inrush does not pull VDDA down; start the settling time after it. While off: do not drive the mux
  COM pins.

### 9.4 Differences from the study, and what is not proven

- **The XKB -F switch is single-pole** (its circuit diagram; LCSC says SPDT), not the two poles of section 4. The sense
  signal and SYSOFF therefore share one contact through Q702. The drawing's pin diagram is hard to read: **put a meter on
  the sample before ordering the board** (latched must join pads 2 and 4, released must not).
- The Alps SPPJ320600 is not a drop-in: it does not fit beside USB (section 5), so it needs its own preset, position and
  routing.
- Muxes are gated with the sensors (study: muxes stay powered). Their logic inputs tolerate 5.5 V unpowered (SCLS428).
- No thermistor (owner's decision; 2-pin cell): R702 10 k TS to VSS, TI's "TS function not used".
- **Charge only at room temperature (0-45 C): there is no temperature protection.**
- The reverse FET Q700 protects with USB absent; with USB present the charger can switch it on into a reversed cell.
  **Check the cell plug's polarity with a meter** (PH polarity is not standard).
- Not proven without hardware: sensor settling and discharge when gated, VDDA dip at the rail edge, the E73's internal
  DC/DC parts (run LDO mode until checked), antenna range, every current figure.

### 9.5 Buying the E73 (both boards depend on it), checked 2026-12-10

LCSC's retail shop no longer returns the part (product API empty for C356849 and C2764963); the 481 pieces seen are JLC's
parts library (usable with JLC assembly). Loose, from search results only (the shop pages block automated checks, so
**stock and price are not verified**): RobotShop "ebyte-e73-2g4m08s1c" (about $6.50, about 95 to 110 pieces), eBay seller
cdebyte (Ebyte's own, about $5.60), ebyteiot.com (Ebyte's shop, about $5). Same footprint variant: E73-2G4M08S1CX
(C2764963; its manual not compared). Order the modules first.

### 9.6 Case pocket at the final receiver size

**Board v3 shell (2026-12-16):** slot 13.8 x 5.15 x 37.65 deep (receiver 13.6 x 5.0 x 37.5), mouth in the right outer wall (board x 257.1), end stop included it reaches board x 218.2, y 66.65 to 82.85 from the back (was 17.1 x 6.15 x 45.3, board x 210.6, y 65 to 84.5). The slot floor is recessed 0.4 into the case floor (1.2 of 1.6 mm left) and its top is Z -4.45, 0.75 under the switch posts (Z -3.70); the old 6.0 thick shell had to sit lower (recess 0.7, top -3.75). `make cad` (0 FAIL, 3 WARN, see cad/ASSEMBLY.md): no standoff, part, switch post or cell inside the pocket's box, the latch clicks and releases (arm 11 x 1.2 x 6.1, about 1.2 N, estimate), and the real shell STEP seats with 0.000 mm3 overlap. Not tested on a print: slot clearances (0.10 per side) against what MJF / FDM hold.

*Before the shrink (v2, E73):* inner depth 45.3 mm, slot 17.1 x 6.15, y 65 to 84.5 from the back, floor recess 0.7, top Z -3.75.

## 10. Several hosts: three Bluetooth slots, the dongle, the cable (2026-12-19, branch `multihost-ble`)

**Written and host-tested only. Nothing here has run on a chip or a board; TrouBLE's behaviour (reconnect timing,
directed advertising, bond storage, resolving list) and every timing below are unverified.** Code: `firmware/radio-link/src/{hosts,hostkeys,settings}.rs`
(pure, tested by `radio-link/tests/hosts.rs`), `firmware/radio-fw/keyboard/src/{ble,host,main}.rs` (glue, compiled and
linted only), `firmware/app/src/wireless.rs` (keys, LEDs, status). Short design note: `firmware/docs/multihost-design.md`.

### 10.1 What a host is

| Host | Link | Always there? | Chosen with |
|---|---|---|---|
| Cable | USB, wired | yes, **not a slot**: a USB host wins over everything wireless (section 9 and `firmware/docs/wireless.md`, "The cable wins"); plugging or unplugging restarts the F723 as before | the cable |
| Dongle | own 2.4 GHz link, one pair key | when paired | `Fn+Space` tap, `radio host dongle` |
| Bluetooth slot 1, 2, 3 | BLE HID, one bond each | when paired | `Fn+Enter` held + `1`/`2`/`3`, `radio host 1..3` |

Exactly one wireless host is live; reports go only to it. Changing between the dongle and Bluetooth resets the radio module
(one radio stack at a time, as before, about a second); changing between two Bluetooth slots does not.
**Owner's earlier decisions this keeps**: both 2.4 GHz and Bluetooth, the cable always wins, nothing sent to two hosts at
once (the bench flag `RADIO_WHILE_WIRED` still only keeps the link up for noise tests; keystrokes stay on USB).

**Why three slots.** Three is what Logitech and most multi-host keyboards ship (Glove80 has five). The record has room
for four (`settings.rs`: 224-byte record, 40 bytes a bond, a compile-time assert), the F723's chord uses number-row keys
1 to `SLOTS`, and the advertised names (`lykboard 1`..`4`) fit. More would need a bigger record and more keys, nothing
else: the SoftDevice Controller is built for **one** connection (`peripheral_count(1)`, unchanged: only one host is
ever connected, so bonds do not cost controller memory) and TrouBLE keeps room for 10 bonds in its table (`BONDS`
default; we load one at a time). Flash: the settings page holds the 224-byte record in 4 KB, and a slot costs 40 bytes.
`SLOTS` is one constant (`radio_link::settings::SLOTS`).

### 10.2 Per slot

| Stored (flash, `radio_link::settings`) | Volatile |
|---|---|
| LTK (16 B), peer identity address and type, IRK if the host sent one, "authenticated" (passkey) flag | state: Empty, Bonded, Active (connected), Pairing (`SlotState`) |
| the live slot index (written when it has stood 10 s, not on every switch) | the last problem (`HostError`) |

Name for advertising: `lykboard 1`..`lykboard 3` (the GATT device name stays `lykboard`; hosts may show either).
**Settings record version 2** (`settings.rs`): version 1 (96 B, one bond) still loads, its bond becomes slot 0 and the live
slot is 0; the first save writes version 2 into the other page (A/B pages with sequence numbers and CRC, as before, so a
power cut at any step still leaves a good record: `radio-sim/tests/flash.rs`). **Downgrade**: an older firmware finds no
good record in a version 2 page and starts from defaults (bonds and pair key forgotten).

### 10.3 Switching and pairing: the state machine (`hosts.rs`)

```
Idle (quiet or advertising) --host connects--> Securing --encrypted, the bonded host--> Connected
   ^                                              | timeout 5 s (30 s pairing), wrong peer, pairing failed
   +---- Leaving <---- select / pair / forget / power off ----------------------------+---- (from Connected too)
        (all keys released on the old host, then disconnect; 2 s at most, else the module resets)
```

| Situation | What advertises | How long | Then |
|---|---|---|---|
| bonded slot, host without IRK | directed to the bond (fast 50 ms interval, slow 1 s after 30 s) | 5 min | quiet |
| bonded slot, host with IRK (may use private addresses) | directed 8 s, then undirected under the slot's name, fast to 30 s, slow to 5 min | 5 min | quiet |
| quiet after 5 min | nothing | until a key is pressed (`activity`), a slot is selected, or the power tier changes | search starts again |
| empty slot | **nothing**: selecting it never opens pairing | | needs `pair` |
| pairing (explicit only) | undirected, name `lykboard N`, LE Secure Connections only, bondable | 60 s (`PAIR_WINDOW_MS`) | the old bond of that slot is back (`PairTimeout`) |
| power off (Deep tier, switch, empty cell) | nothing, link dropped | | on Active/Idle the search starts again |

Rules the tests hold (`tests/hosts.rs`, random events and a power cut at every step):

- **Never silent for good**: a bonded slot always searches again after a key press; a switch that cannot complete resets the
  module after 2 s; a connection that does not encrypt in 5 s is dropped.
- **Never advertising to strangers when a bond exists**: with a bond only directed advertising, plus the undirected fallback
  *only for a bond that has an IRK* (the host may use a private address that directed advertising to the identity address
  cannot reach); whoever connects there is checked against the bond (`PeerCheck`) and dropped if not. **Open limit**: a
  stranger can connect during the undirected fallback, it just never gets keys (encrypted characteristics, nobody is
  bondable) and is dropped on the spot when the address does not resolve with the IRK.
- **A bond is overwritten or deleted only on purpose**: `pair(k)` keeps the old bond in the table and in flash until the new
  one is complete (a failed or timed-out pairing brings the old host back, and the stack holds *no* bond while pairing is
  open so the old host cannot walk in and the same host can pair again). `forget(k)` is the only deletion. The same host
  cannot be paired into two slots (`DuplicateHost`).
- **Flash wear**: a bond change is written at once; a changed live slot only when it has stood 10 s (20 switches in a minute
  are one write; about 2 x 10,000 erase cycles of the two pages is the limit otherwise).

### 10.4 Keys (all with the physical `Fn`, on the thumb keys the radio keys already used)

| Chord | Does |
|---|---|
| `Fn+Space` tap | dongle (unchanged) |
| `Fn+Enter` tap | Bluetooth, live slot (unchanged, but acts on the release now) |
| `Fn+Enter` held, press `1` / `2` / `3` | Bluetooth slot 1 / 2 / 3 (also from the dongle: the module resets into Bluetooth on that slot) |
| `Fn+Del` held 2 s | pair a new host into the **live** slot (unchanged) |
| `Fn+Del` held, press `1` / `2` / `3`, hold to 2 s | pair a new host into that slot |
| `Fn+Space` held 2 s | allows one `radio pair-slot` / `forget-slot` / `forget` from a program (unchanged) |

No layout changes: the Fn layer is full (checked in `docs/USAGE.md`: F1-F12, `1`..`=` are F13-F24, every letter row,
`B` bootloader) apart from the bottom-left modifiers, which a chord on them would collide with (`Fn` + Ctrl + Home is a
real combination). A digit is taken only while `Enter` or `Del` is held with `Fn` and the host is not asking for a
passkey; alone or with `Fn` alone (F13-F24) it does what it did. The keys are taken out of the report before any keymap,
as the other radio keys are.

### 10.5 Messages

UART (`radio_link::uart`, F723 <-> radio module), acknowledged and numbered like the others:

| Type | Direction | Body | Meaning |
|---|---|---|---|
| 5 `PairBle` | to radio | | open pairing in the live slot (version 1 called it "forget the host") |
| 12 `SelectHost` | to radio | host code (0 dongle, 1..3 slot) | make it the live host |
| 13 `PairSlot` | to radio | slot 0..2 | open pairing in that slot |
| 14 `ForgetSlot` | to radio | slot 0..2 | delete that bond |
| 0x84 `Hosts` | to F723 | version, live slot, 3 x (state, 3 address bytes), last problem (15 B) | said after every `Status` |

**Link version 2** (`hosts::LINK_VERSION`): the F723 and the radio are updated separately. Old numbers never change; an unknown
type is dropped without an answer (the F723 gives up after its 10 tries), so a new F723 with an old radio does nothing
harmful, and `Hosts` is simply never said (`radio hosts` then reports "a radio from before the slots"); an old F723 with a
new radio uses `PairBle` and `SetMode` as before (it pairs into the live slot, which is slot 1 after an update).
Vendor HID (`radio_link::vendor`, keyboard only):

| Id | Name | Byte 1 | Byte 2 | Needs a hand |
|---|---|---|---|---|
| `0xE9` | `HOST` | 0 select, 1 pair, 2 forget | host code (0 dongle, 1..3 slot; pair and forget take 1..3) | pair and forget: yes (`Fn+Space` 2 s) |
| `0xEA` | `HOSTS` | | | no; the answer is the slot table (`HostsAnswer`) |

### 10.6 What it shows

No LED showed the link before; the slot indication reuses the alert path (`steno_leds::engine::Alert`):

| Event | LEDs (all keys) | For |
|---|---|---|
| slot N selected, looking for its host | N short **blue** blinks, repeated | 2.5 s |
| the host connects | N **green** blinks | 1.5 s |
| pairing open in slot N | N **magenta** blinks | 5 s (pairing stays open 60 s) |
| any new problem (`SelectEmpty`, `PairTimeout`, `DuplicateHost`, ...) | the red error blink | 3 s |

It shows even with the LEDs "off on battery" (the tier must allow LEDs at all: Active tier and the cell not low) but not with
LEDs disabled in the LED settings. `lykboard-calib radio hosts` prints the table (slots, paired or empty, live `*`, the last
three address bytes of each host, the last problem); `radio status` shows the live slot's host as paired or none.

### 10.7 Interactions

- **Held keys**: a switch releases everything on the old host (an all-up report per kind it was holding, then 30 ms, then
  the disconnect), drops what was queued for it, and masks keys still down at that moment until they are let go (`Router`),
  so nothing reaches the new host from before and nothing repeats on it. A Bluetooth reconnect after a link loss keeps the
  old behaviour (the short history, then what is down). A mode change that resets the module releases first too.
- **Modes**: `Fn+Space` / `radio mode 2g4` (dongle) and `Fn+Enter` (Bluetooth) behave as before; Bluetooth means "the live
  slot". `Fn+Enter` pressed with no paired slot stays silent (pairing is never opened by it).
- **Sleep and wake**: Power off (Deep tier, switch, empty cell) drops the link and cancels an open pairing window; Active
  starts a fresh search on the live slot. A tap's report is kept 1 s as before.
- **Update mode** (`radio update keyboard`): no radio stack runs, slot commands are not accepted; the settings page is not
  touched. After the update the module boots into version 2, which reads the old record.
- **Battery**: the battery service level goes to the live host only; searching 5 min then going quiet bounds the cost of an
  absent host (a continuous search is not budgeted anywhere in section 3). The advertising intervals (50 ms / 1 s) are
  estimates, not measured currents.
- **Dongle**: one pair key, one "slot"; nothing about it changed except that the settings record is bigger (+128 B RAM).

### 10.8 What is not known until a chip runs it

TrouBLE 0.8 with the SoftDevice Controller: whether directed advertising reconnects hosts that use private addresses
(Linux, Android, iOS, Windows each differ), whether the resolving list is in step when advertising restarts after a
switch (TrouBLE syncs it "when idle"), how long a reconnect really takes, whether two bonds can be loaded one after the
other without a stale resolving-list entry, whether a host shows `lykboard N` or `lykboard`, the real current of the
search, and whether a flash write during a connection stalls the link past the supervision timeout (4 s is configured).
The list for the first bench session: `firmware/tools/first-flash-checklist.md`, section 6.

## Push-push eject for the dongle (idea, 2026-12-17: calculated, NOT modelled in the case, NOT tested)

Heart-cam carrier at the dead end of the back-wall slot, compression spring behind it, fixed 0.6 to 0.8 mm steel pin in the wall. Numbers (`python cad/src/pushpush.py`): stroke 9 = 6 proud (ejected) + 3 push; carrier 14 long; spring OD 5.0 x wire 0.50 x free 22 mm, 18 active coils, rate 0.38 N/mm, solid 10 (generic music-wire size, no catalog part number checked): force 0.76 N ejected, 3.0 N latched, 4.2 N pushed in; shear stress at latched 322 MPa = 16 % of the wire's tensile (set needs about 45 %): 2.8x margin for a spring held compressed for days; at release the net eject force is about 2.6 N. Extra slot behind the latched nose 28 mm, pocket depth 66.9 from the wall face. Free stretches at that depth: centre x 51.2 to 68.3 (between H7 and H1, middle 59.8) and 196.2 to 222.8 (middle 209.5); 22.2 to 29.8 and 167.2 to 174.8 are 7.6 wide. So it fits at x about 59.8 or 209.5 without moving anything. Open: cam friction, the heart groove geometry, spring catalog part, print tolerance on the 0.8 mm groove, the dongle's pushing face (a nose chamfer in shell.py).

## Push-push eject, modelled (the default dongle latch since 2026-12-18; `RX_LATCH=arm` builds the older click arm; supersedes the numbers in the idea section above)

Built as a real variant in the CAD (`cad/src/pp.py`, `cad/ASSEMBLY.md` "Dongle latch variants"): carrier with heart-cam groove, 0.5 mm follower wire, spring and end seat; push-push is the default pocket; the older click-arm pocket builds with `RX_LATCH=arm`. Free stretches of the back wall at the deeper slot (footprint 50.9, +0.6 wall): x 22.8 to 30.3, **51.3 to 68.3**, 167.8 to 174.8, **196.8 to 222.8**; the push-push pocket is at **x 209.8** (26 mm of room), the click-arm pocket stays at x 45.0 (the two are alternatives, one per build). True extra depth: 12.05 mm (the first estimate, 28, put the spring behind the plug; here the carrier's prongs run alongside the plug and the spring is 16 mm free, 3.56 OD, 8 mm long when latched). Spring: generic music-wire 3.56 mm (0.140 in) OD x 0.36 mm (0.014 in) wire x 16 free, 12 active coils, rate 0.42 N/mm, solid 5.04: 1.27 N ejected, 3.4 N latched, 4.0 N pushed in; the closest real catalog family found is Lee Spring LC 014 (inch), no exact part number verified (the web search did not surface one). Follower: 0.5 mm music wire or a paperclip piece, 20 mm lever, 0.37 N and 600 MPa at the tip. Everything about cam friction, spring set and print tolerance is untested.
