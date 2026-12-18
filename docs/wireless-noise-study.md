# Radio noise study: can the E73 (U800) cause phantom keys on the 76 Hall sensors?

Board: `pcb/kicad/steno.kicad_pcb` at 0c3fa01 (worktree `wt-wireless`, read only). Scripts: the analysis scripts (not committed) (parse the board file, no KiCad needed).
Tags: **[D]** derived from the board file or the repo's own numbers, **[DS]** datasheet or repo research value, **[E]** estimate (physics with assumed inputs), **[?]** unknown, needs the bench.

## 0. Result in five lines

- Nothing found that can make a phantom press by itself: the sum of every path below is at most about 25 counts [E] against 82 counts to the first actuation edge on the weakest allowed key (span 200) and 245 to 688 on a normal key [D].
- The one real exposure is **rapid-trigger chatter on a held key with a small span** (RT sensitivity is 11 counts at span 200 [D]) and **RF rectification in the nearest 2 to 4 sensors** [?]. Both are firmware-tunable and measurable on board 1.
- The radio supply path is not the problem: the sensors are ratiometric and the ADC reference sits on the same rail, so slow ripple cancels; what is left is at most about 6 counts [E].
- A shield can will not help Hall phantoms. Supply filtering is nearly useless below 10 kHz (that is where the bursts live). Firmware (blanking, 2-sample confirm, noise-scaled thresholds, TX power) is the fix.
- No board change is justified before the order.

## 1. Numbers every later estimate uses

| Item | Value | Tag |
|---|---|---|
| Sensor SC4702, 3.3 V | 20 mV/mT (2 mV/G), quiescent 1.72 V, 1.36 V swing at 68 mT, linear to about 72.5 mT | DS (pcb/HISTORY.md section 6) |
| ADC | 12 bit, VREF+ = +3V3A, 0.806 mV per count, so 1 count = 0.040 mT | D |
| Full swing | 1.36 V = 1687 counts; minimum accepted span `MIN_SPAN` = 200 counts (= 8 mT) | D (calib.rs) |
| Supply sensitivity of a count | 4095 x r / 3.3 V with r = Vout / Vdd: 0.65 counts per mV of ADC-reference ripple at rest (r 0.52), 1.16 at bottom-out (r 0.93), when the sensor output does not follow the ripple | D |
| Sensor output RC | 2.2 k x (22 nF + 33 to 50 pF): tau 48.5 us, fc 3.3 kHz (pcb/README 5.2) | D |
| Scan | 48 us per scan, 8 kHz wired; wireless T1 1 kHz | DS (README) |

Thresholds in counts (settings.rs defaults: actuation 400, release hysteresis 50, RT press/release 60, top/bottom dead zone 40; thresholds apply after the dead zones are stretched out, usable fraction 0.92) [D]:

| Span (counts) | Top dead zone | Hysteresis | RT press / release | First actuation edge |
|---|---|---|---|---|
| 200 (minimum) | 8 | 9 | 11 | 82 |
| 600 | 24 | 28 | 33 | 245 |
| 1690 (full swing) | 68 | 78 | 93 | 688 |

`NOISY_REST_P2P` flags a key as noisy at 48 counts peak to peak; EMA `FILTER_SHIFT` 1 is already applied; rest tracking (`DRIFT_TRACKING`) removes slow offsets.

## 2. Coupling paths

### 2a. Conducted (supply)

Path: +3V3 (U301 AP2114H at 136.7, 63.5) -> branch A to FB1 (107.7, 43.5) -> R333 -> +3V3A -> Q703 -> +3V3S plane (In2). Branch B from the same LDO to U800 (C800 10 uF + C801 100 nF at the module) and the F723 VDD. The two branches split at the LDO: the radio burst current does not flow through FB1 or R333. The only shared impedance is the LDO output (its output capacitors and loop) [D, from the board; the +3V3 track graph from U301 to U800 could not be extracted by script, so the track resistance of branch B (estimate 0.1 to 0.2 Ω for about 90 mm of 0.4 mm track) does not matter either: it is outside the shared part].

Filter values [D from bom.csv and netlist]:

| Part | Value | Note |
|---|---|---|
| FB1 | BLM21AG601SN1D, 600 Ω at 100 MHz, DCR 0.21 Ω | |
| R333 | 0.47 Ω | total series 0.68 Ω, plus 0.17 Ω of +3V3A track R333 -> VDDA/VREF+ (127 mm, 35 um copper, script) |
| +3V3A caps | C304 10 uF, C305 100 nF, C324/C325 100 nF, C317/C318 1 uF = 12.3 uF nominal | |
| +3V3S caps | 76 sensor + 10 mux 100 nF = 8.6 uF nominal (C704 4.7 nF is the gate) | |
| Q703 | AO3401A, about 0.06 to 0.09 Ω (DS, recalled) | |
| Effective C | nominal 21 uF; with X5R derating at 3.3 V (10 uF 0805 to about 5 uF) about 14 uF [E] | |

First-order corner fc = 1 / (2 pi R C) with R = 0.68 Ω: 11 kHz (21 uF) to 17 kHz (14 uF) [D/E]. The ferrite is only 0.2 to 1 Ω below 1 MHz [E], so it adds nothing in the band that matters.

Attenuation of the supply filter and the net error at the ADC (fc_supply 16.7 kHz; "follow" = fraction of the ripple the sensor output does not track because of its own 3.3 kHz RC; the ADC reference sees the ripple directly; error = 0.65 counts/mV x (1 - H_RC) x |H_supply| x ripple at +3V3):

| Frequency | Source of it | Supply filter | Sensor does not follow | Counts per mV at +3V3 |
|---|---|---|---|---|
| 133 Hz | BLE event at 7.5 ms | 0.0 dB | 4 % | 0.03 |
| 1 kHz | 2.4 GHz poll, event envelope | -0.02 dB | 30 % | 0.19 |
| 3 kHz | packet / IFS envelope (150 us gaps) | -0.14 dB | 68 % | 0.44 |
| 8 kHz | scan rate, alias of faster bursts | -0.9 dB | 93 % | 0.60 |
| 32.768 kHz | sleep clock (no current burst, only a tiny RTC load) | -6.9 dB | 99.5 % | 0.30 |
| 115200 to 1 M baud edges | UART | -35 dB at 1 MHz | 100 % | 0.01 |

Source ripple at +3V3: 20 mA step x LDO output impedance. The AP2114H loop impedance is not known to me from a datasheet: assume 0.05 to 0.5 Ω in the 1 to 100 kHz band, so 1 to 10 mV at +3V3 [E, measure at TP2]. Result: 0.2 to 1.9 counts at 1 kHz, 0.5 to 5.4 counts at 8 kHz, **at most about 6 counts peak at the worst key** [E]. Ground return: 20 mA x a few milliohm of plane = about 0.1 mV [E], negligible.

Context [D from docs/wireless.md]: the sensor gating itself pulls 25 uC from +3V3A on every power-up (76 x 100 nF), about 4 mV of droop on the 6.5 uF effective on that side [E]. That is the same size as the radio burst and is already handled by waiting 225 us before sampling. The radio is not the largest conducted disturbance on the sensor rail.

An RC or ferrite in series with R333 cannot fix the 1 to 3 kHz content: changing R333 from 0.47 to 1 Ω moves the corner from 16 to 9 kHz, which changes the 1 kHz line by 0.5 % and the 8 kHz line from -0.9 to -2.0 dB.

### 2b. Near field and coupling between nets (script, board file)

Geometry:

- U800 is on B.Cu (same side as the sensors), at (104.3, 150.7). Pads span x 97.9 to 110.7, y 141.8 to 155.8. The ceramic antenna sits at the board's front edge: keep-out box 96.3..112.3 x 156.44..162.74 mm on **all four layers**, no copper, vias or tracks inside it (checked: 0 segments, 0 vias). The board edge notch runs at y about 159.8 near it.
- Sensors nearest the module body (distance from the pad bounding box +0.9 mm margin; the body outline itself is not in the file):

| Sensor | Key net | Distance to module body | Distance to antenna keep-out |
|---|---|---|---|
| U68 | RAW_R6C3 | 6.8 mm | 7.3 mm |
| U56 | RAW_R5C4 | 7.8 mm | 23.3 mm |
| U55 | RAW_R5C3 | 10.3 mm | 24.1 mm |
| U69 | RAW_T1 | 14.2 mm | 13.5 mm |
| U57 | RAW_R5C5 | 18.9 mm | 28.6 mm |

  Sensors within 20 / 30 / 50 mm of the module centre: 2 / 4 / 13 of 76 [D]. All of the first four are inside the reactive near field of the chip antenna (lambda 125 mm, lambda / 2 pi = 20 mm).
- Muxes: U207 (131, 138.1) 19.6 mm, U208 (77, 138.1) 20.2 mm; the others are over 65 mm away.
- Analog nets with a track within 10 mm of the module pads: SENSE_R5C4 (0.8 mm), MUX7_OUT (1.5 mm), RAW_R5C4 (7.8), SENSE_T1 (8.0), RAW_R6C3 (8.2), RAW_T1 (9.6), SENSE_R6C3 (9.9). No analog track enters the antenna keep-out. The nearest analog track end to the keep-out is SENSE_T1, 7.7 mm.

Radio nets (RADIO_IRQ/WAKE/RST/RXD/TXD/SWDIO/SWCLK, XL1/XL2 for the 32.768 kHz crystal) run from the module to the F723 at (157.7, 144.8): 56 to 98 mm each, on F.Cu and B.Cu, through the same corridor as the thumb sensors T1 to T3 (x 123 to 170, y 140 to 170) [D].

Same-layer closeness between a radio net and an analog net (edge to edge; `a6.py` samples every 0.2 mm):

| Radio net | Analog net | Layer | Length within 0.3 / 0.5 / 1.0 mm |
|---|---|---|---|
| RADIO_IRQ | SENSE_R5C4 | F.Cu | 0 / 5.3 / 23.8 mm |
| RADIO_RXD | SENSE_T3 | F.Cu | 6.4 / 6.8 / 7.8 mm |
| RADIO_SWCLK | MUX2_OUT | B.Cu | 0 / 0 / 3.7 mm |
| RADIO_SWCLK | RAW_T3 | B.Cu | 0 / 2.9 / 3.5 mm |
| XL2 (32 kHz) | MUX7_OUT | B.Cu | 0 / 0.3 / 2.2 mm |
| RADIO_WAKE, RADIO_TXD | MUX2_OUT | B.Cu | 0 / 0.8 / 1.3 and 0 / 0.2 / 1.0 mm |
| all radio nets | all SENSE_ (filtered) nets | | 6.4 / 12.8 / 38.5 mm total |
| all radio nets | all MUX_OUT (COM) nets | | 0 / 1.8 / 9.7 mm total |
| all radio nets | RAW_ (before the 2.2 k) | | 0 / 2.9 / 3.5 mm total |

Smallest edge-to-edge gap: 0.25 mm (RXD / SENSE_T3). Opposite-layer crossings (radio on one outer layer over an analog net on the other, 1.2 mm apart with In1 GND and In2 +3V3S between): 16 radio/analog net pairs, all behind two solid planes, so no direct coupling.

Estimated coupling [E; assumed mutual capacitance 0.01 to 0.02 pF per mm at 0.3 to 0.5 mm gap over 0.21 mm prepreg]:

- Onto a SENSE node (22 nF to ground): 7 mm x 0.015 pF = 0.1 pF; 3.3 V x 0.1 pF / 22 nF = 0.015 mV. Zero counts. Safe even at 24 mm of run.
- Onto a MUX_OUT COM node (33 to 50 pF, driven by 22 nF through Ron up to 190 Ω): 4 mm x 0.015 = 0.06 pF; 3.3 V x 0.06 / 40 pF = 5 mV for about 10 to 30 ns (Ron x node C is 7.6 ns). It only matters if an edge lands within about 30 ns before the sample switch opens: a single sample off by up to about 6 counts, rare, and the EMA with shift 1 halves it [E]. Real exposure only for MUX2_OUT and MUX7_OUT.
- Crystal XL2 onto MUX7_OUT: about 1 V swing at 32.768 kHz [?] x (0.04 pF / 40 pF) = 1 mV, about 1 count, and it beats against the 8 kHz scan at 768 Hz [E]. Unknown: measure.
- RF at 2.4 GHz: 8 dBm = 6.3 mW. Far-field formula at 7 mm (E = sqrt(30 P G) / r, G 1): about 60 V/m, several times that in the reactive near field; at 100 mm 4 V/m [E, weak]. A short trace over a ground plane picks up a few percent of E x length: about 30 mV peak at the nearest sensor; square-law rectification in a diode junction gives V^2 / (4 n VT) = 6 mV, up to 8 counts. This is a bound with large error bars. The nearest 2 to 4 sensors (U68, U56, U55, U69) are the only ones plausibly affected; beyond 30 mm the field is under 15 V/m and the effect under 1 count [E]. **RF rectification offset is the single largest unknown [?]; one CW test settles it.**

### 2c. Return path (ground reference) under the radio nets

- F.Cu radio runs: In1 is solid GND 0.21 mm below. B.Cu radio runs: the plane 0.21 mm below is **In2 = +3V3S (the sensor supply), not GND** (stackup in the file: F.Cu / 0.21 / In1 GND / 0.6 / In2 +3V3S / 0.21 / B.Cu) [D].
- Slots and splits: sampled every 0.25 mm along every radio segment against the filled polygons of In1 and In2: the only gaps in the reference plane are via and pad anti-pads (clusters of 0.3 to 2 mm). **No slot, no split, no island crossing** [D]. The three In2 GND islands (163.8..171.3 x 139.2..143.9; 152.9..161.8 x 44.3..61.4; 158.4..162.9 x 62.2..67.3) are away from the radio corridor except the first, which is at the F723.
- Layer changes: 37 vias on radio nets; nearest GND via 0.8 to 5.5 mm, typical 2 to 3 mm [D]. A return current changing from the In2 (+3V3S) side to In1 (GND) at a layer change goes through the 100 nF sensor and mux caps: that is the weakness: edge current of about 10 mA per edge [E] pushes millivolt-scale ns glitches onto the +3V3S plane. They are far above the sensor and ADC bandwidth, so they only matter via RF rectification (path 2b).
- B.Cu length of each radio net: IRQ 21 mm, WAKE 14, RXD 12, TXD 8, RST 33 (static), SWDIO 33 and SWCLK 77 (static in service; used for programming only) [D]. In service only about 55 mm of live B.Cu routing sits over +3V3S.
- No analog track runs under the antenna keep-out (0 hits).

### 2d. Cell lead and charge current: magnetic bias

Position: J700 at (116.8, 141.0) on B.Cu, 10.7 mm from sensor U56, 14.4 mm from U57, 17.5 mm from U69 (centre distances, script). The cell bay is right rear (board x 189 to 229), so the lead runs about 75 mm and its route in the 8 mm cavity is not defined in the repo [?]. On-board trace VBAT_CELL is 6 mm long, 10 mm from the nearest sensor.

Straight wire, B = mu0 I / (2 pi d) = 200 uT x I[A] / d[mm]; sensor 20 mV/mT, 0.806 mV per count [D, formula]:

| I | d = 1 mm | 2 mm | 3 mm | 5 mm | 10 mm |
|---|---|---|---|---|---|
| 0.1 A (battery run) | 20 uT = 0.5 count | 0.25 | 0.17 | 0.10 | 0.05 |
| 0.33 A (board typ) | 66 uT = 1.6 | 0.8 | 0.55 | 0.33 | 0.16 |
| 0.4 A (charge) | 80 uT = 2.0 | 1.0 | 0.66 | 0.40 | 0.20 |

Worst case a wire a millimetre from a sensor is 2 counts (0.08 mT), or 1 % of the minimum span and 0.1 % of the typical span. The go and return wires of the cell run side by side, which cancels most of it (about s / d with s the spacing) [E]; only the component perpendicular to the sensor's face counts, which is zero for a wire directly under it. It is a DC offset that steps when charging starts or stops; rest tracking follows it within 5 s [DS firmware]. The radio's own 20 mA burst gives 0.02 counts at 5 mm [D].

The magnetic risks that remain are mechanical, not electrical: the Ni tab and the cell's steel foil near the magnets, and a cell that moves. A shift would be a static rest offset change, found by the calibrate-in-place test (section 4, state F) [?].

On-board traces beside sensors (centre distance to the nearest segment, script; the sensor element is 0.5 to 0.7 mm above the board so these are close to the worst case):

| Net | Nearest sensor | Distance | Sensors within 3 mm |
|---|---|---|---|
| VBAT (charge 0.4 A) | U56 | 2.0 mm | 4 |
| SYS | U21 | 1.8 mm | 4 |
| VBUS | U3 | 0.3 mm | 4 |
| LED_5V | U32 | 0.8 mm | 1 |

0.4 A at 2 mm is 1.0 count; 0.5 A of VBUS at 0.3 mm is 3.3 counts [D]. These are the same for the wired board today. The charge current steps (CC to CV, plug and unplug) move rest by at most 1 to 3 counts.

### 2e. LED_5V and the SK6812 PWM

LEDs are off on battery (TPS2553 gate), on when wired. Trunk 250 mA cap; one trace at 0.8 mm from U32 [D]: 250 mA at 0.8 mm = 62 uT = 1.9 counts static; the PWM modulation is a fraction of it and spread over 228 channels with unrelated phases, so under 0.5 counts RMS [E]; one LED at 12 mA [E] at 2 mm is 0.03 counts. SK6812 PWM frequency about 1.2 kHz [DS, recalled, verify]. Conducted: LED_5V comes from SYS before the AP2114H; PSRR of that LDO is about 60 dB at 1 kHz [DS, recalled, verify], so 25 mA of ripple x 0.5 Ω (PTC) = 12 mV on SYS gives about 12 uV at +3V3 [E]: nothing. Wired only, and not a radio effect: listed only because the owner asked.

## 3. Mitigations, ranked

### (i) Already in the design

| What | Where | Effect |
|---|---|---|
| Ratiometric sensors with VREF+ on the same rail | pcb/README 5.1 (VREF+ tied to +3V3A) | slow supply ripple cancels (section 2a) |
| FB1 + R333 0.47 Ω + 12 uF on +3V3A, and 76 + 10 local 100 nF on +3V3S | netlist, bom | -35 dB at 1 MHz, -7 dB at 32 kHz |
| Q703 gate with 225 us settle wait before sampling | wireless.md 3.3, 9.3 | the scan can be timed away from the power-up edge |
| 2.2 k + 22 nF per sensor output, 3.3 kHz | README 5.2 | no HF pickup into the mux |
| Solid In1 GND and In2 plane both under the radio routes, no slots (checked) | stackup | clean return except where B.Cu runs over +3V3S |
| 0.47 Ω / ferrite split: radio on +3V3 before the filter, not after | netlist | the radio never loads +3V3A |
| Antenna keep-out on four layers, module at the edge | steno.kicad_pcb zone "antenna keep-out" | sensors start 7 mm from it |
| EMA shift 1, rest drift tracking, noisy-key flag at 48 counts, RT "no chatter" rule, dead zones | firmware/common settings.rs, rt.rs, frontend.rs | rest offsets follow; small noise cannot edge |
| Radio held in reset whenever a USB host is enumerated | wireless.md 4 and 9.3 | no radio noise in wired use |

### (ii) Firmware (cost and defaults)

| # | Measure | Default | Cost | Expected gain |
|---|---|---|---|---|
| 1 | **Radio-quiet UART**: F723 starts UART TX only after the scan ends; radio answers only after a poll or after raising RADIO_IRQ | no UART edge inside the 48 us scan | none | removes the only digital-edge crosstalk onto MUX2/MUX7_OUT [E] |
| 2 | **Phase-locked sampling** (the radio MCU knows its event times): wireless T1 scan starts at a fixed offset after each event ends; 2.4 GHz at 1 ms: event 0 to about 300 us, sensors powered at 300 us, sample at 525 us | scan lands in the quiet slot | up to 0.5 ms extra latency, no energy | removes burst content from the sample |
| 3 | **Radio-busy blanking** using RADIO_IRQ re-used as a level (nRF PPI + GPIOTE: high from RADIO READY to DISABLED): the scan is dropped and the last value held if the line was high at any time from power-up to the end of the scan | BLE 7.5 ms interval: about 7 to 13 % of the 1 kHz scans held | none | removes BLE events (133 Hz) completely; a data-ready message goes over the existing UART instead [needs a small protocol change] |
| 4 | **Median of 3 scans** inside the quiet slot | 3 scans = 2 extra x 53 mA x 48 us at 1 kHz = about 5 mA average (8 % of T1) | 5 mA | rejects one-scan spikes; on wired 8 kHz only 2x oversampling fits (96 of 125 us), so use the median only wireless |
| 5 | **Two-sample press confirm** in wireless mode (press edge accepted when the second consecutive scan is also over the threshold; release immediate) | 2 scans = +1 ms at 1 kHz; wired stays at 1 scan | 1 ms | kills any single-sample phantom |
| 6 | **Per-key learned noise floor**: calibrate records rest noise with radio at +8 dBm streaming (calib page already stores noise per key); then raise thresholds per key: top dead zone >= 2 x noise_p2p, RT press/release >= 3 x noise_p2p, hysteresis >= 2 x noise_p2p, actuation >= 6 x noise_p2p (all in counts) | e.g. noise 4 counts: dead zone 8, RT 12, hysteresis 8, actuation 24 | firmware + 1 more calib state | makes the thresholds follow the board that is actually built |
| 7 | **Minimum rate gate**: a press needs the reading to have moved at least 2 x noise_p2p within the last 4 ms (an RF offset step shows up as an instant step on a key that did not move before) | 4 ms window | none | only catches steps; ignore if noise is below the thresholds |
| 8 | **Lower TX power**: BLE 0 dBm (field amplitude -60 % against +8 dBm), 2.4 GHz 0 dBm, raise only when retries pass 10 % (`radio_link::txauto`, written 2026-12-18, off by default: `docs/wireless-sim-report.md` "Retry policy and TX power"); nRF DC/DC off (LDO mode, already the plan in 9.4) | 0 dBm | about 10 mA less in TX, more range loss | cuts the RF term by 2.5x |
| 9 | **Bunch the radio events**: one connection interval at 15 ms in T1 and 30 to 100 ms in T2/T3; batch the 2.4 GHz reports into the 1 kHz slot | fewer events per second | latency | fewer samples touched |
| 10 | Rest tracking window (existing) `DRIFT_SLOW_SHIFT` 9 stays | | | removes the DC part of any radio offset after about 5 s |

Order of value: 3 and 5 first (no hardware, cheap, together kill both single-sample and event-synchronous errors), then 6, then 8, then 2 and 4 only if the bench shows a residue.

### (iii) Hardware without re-routing (bodges)

Ranked by usefulness; none is needed unless the bench test fails.

| # | Bodge | What it does | Verdict |
|---|---|---|---|
| 1 | Lower TX power or move antenna orientation: not a bodge, firmware item 8 | | first |
| 2 | Add an RADIO_BUSY wire from a free E73 GPIO pad (pads 1 to 10 and 27 to 31 have no net on this board [D]; pick a plain GPIO from the E73 datasheet) to a free F723 pin (PB8 and most PB/PC/PD/PE pins are free [DS README]); it makes firmware item 3 independent of RADIO_IRQ | | cheap, only if item 3 on RADIO_IRQ is not enough |
| 3 | Series element in the radio supply: cut the +3V3 track at U800 pad 19/23 and bridge with 2.2 Ω to 3.3 Ω + add 47 uF at the module | smooths 150 us to 1 ms bursts above about 1 kHz (R 3.3 Ω x C 47 uF: corner 1 kHz); drop 20 mA x 3.3 Ω = 66 mV | it changes nothing below 1 kHz, where the burst energy lives, and the 66 mV is fine for the nRF; a low-value help, last resort. The exact cut point could not be verified from the file (the +3V3 net islands do not join in my track graph) |
| 4 | R333 from 0.47 to 1 Ω | corner 16 -> 9 kHz | worthless: 0.5 % at 1 kHz; costs 53 to 106 mV extra drop and VDDA may differ from VDD by up to 300 mV only [DS Table 17 note 6]. Do not |
| 5 | Shield can or copper tape on the module's digital half | see section 3a below | no |
| 6 | Copper tape on the case between module and U68 | blocks and detunes the ceramic antenna | no |
| 7 | Move the key U68 / U56 sensors | impossible | no |

### (iv) Future revision

- Via fence (GND vias 2 mm pitch) around the module's digital sides, leaving the antenna side open, plus the 3 mm clear rule.
- Shield-can footprint (a frame of GND pads, can on the digital two thirds of the module, height under 2.5 mm), antenna keep-out kept.
- Separate radio LDO (for example 3.3 V, 200 mA, with 2.2 uF) from SYS, with a ferrite and 10 uF at U800, so the F723 and the sensors never share an output impedance with the radio.
- Move U800 so its UART/IRQ/WAKE are under 30 mm and away from the thumb sensors; keep radio nets on F.Cu over In1 GND only (no B.Cu over +3V3S); route SWD only as a stub to J800 (it runs 98 mm now).
- 32.768 kHz crystal away from MUX7_OUT, or use the internal RC.
- Optionally a hardware RADIO_BUSY wire from a pad to a free pin.

### 3a. Does a shield help?

No, for this problem. Reasoning:

1. The strongest RF source is the antenna, which has to radiate; a can cannot cover it, and metal next to the ceramic antenna detunes it. The E73 already has its own can over the nRF52840 [?, check the sample].
2. A can on the digital part only cuts spurious emission (clock harmonics, DC/DC at 2 to 4 MHz) which is 40 dB or more below the carrier [E]; a Hall sensor responds to a 2.4 GHz carrier only by rectification, not to those.
3. The coupling that can matter is supply (low kHz), through the LDO: a shield does nothing for it.
4. Ratiometric Hall plus 22 nF shunt already removes the wire-borne HF pickup.

A can is worth its footprint only if the first board shows an RF offset that scales with antenna proximity AND the offset is from a harmonic, which the CW test (section 4, state E) separates from the carrier.

## 4. Bench plan on the first board

Equipment: board with all 76 sensors and switches, a USB-C charger (not a host), the dev PC, a scope on TP2 (+3V3), TP3 (+3V3A), TP11 (scan strobe), TP15/TP16 (UART); `lykboard-calib` (status, calibrate, stream, taps), `lykboard-bench noise/scan`. A small firmware switch is needed first (not in the repo yet): **radio allowed while a host is enumerated** (a bench flag), because in the current logic USB host = radio held off, and the tools talk over USB HID. A second route for a charge-only cable is a wireless counter in the radio telemetry; the first route is simpler.

Preparation: same keys always (20 keys, choose the 4 nearest: R6C3 (U68), R5C4 (U56), R5C3 (U55), T1 (U69), plus 16 others spread out). Run `lykboard-calib calibrate` once in state A, hands off. The magnets stay in the switches, board on a non-metal surface, power at 3.3 V from the LDO, same room, keys not touched during a test.

| State | Setup |
|---|---|
| A | Radio held in reset (RADIO_RST low), no LEDs, no charger: the reference |
| B | Radio booted, idle (no advertising, no link) |
| C | BLE connected to the PC at 7.5 ms and 30 ms intervals, +8 dBm, then 0 dBm |
| D | 2.4 GHz link to the dongle streaming at 1 kHz, +8 dBm, then 0 dBm |
| E | CW test: nRF `radio_test` unmodulated carrier at +8 dBm on 2402, 2440 and 2480 MHz for 60 s each (the worst case for RF rectification) |
| F | Charging: cell connected through J700, charger on a USB-C power-only brick, switch on, CC phase (0.4 A) and after CV; also the cell lead moved to touch the nearest sensors |
| G | LEDs on, 76 at 50 %, then all white (wired; 250 mA) |
| H | Everything: BLE streaming + charging + LEDs where allowed |

Per state, for each of the 20 keys:

1. `lykboard-bench noise --key <id> --seconds 30` (mean, RMS, peak to peak, effective bits) and `lykboard-calib stream --csv --seconds 60` (all keys) at 1 kHz, saved.
2. Scope TP3 AC-coupled, 200 us/div, trigger on TP11 then on RADIO_IRQ: p2p ripple; TP2 the same (this gives the LDO impedance: p2p / 20 mA).
3. `lykboard-calib taps` before and after (phantom counter).

Numbers to extract per key: mean shift against A (counts), RMS and p2p noise, worst single-sample excursion from the mean.

Pass criteria (counts; the 4 nearest keys and the worst of the other 16 must pass):

| Quantity | Pass | Why |
|---|---|---|
| Mean shift against A | <= 2 counts (and <= 4 on the nearest 4 in state E) | rest tracking removes the rest, but a step must not look like a press |
| p2p noise | <= 12 counts, and p2p(state) - p2p(A) <= 4 | 12 is under a fifth of the weakest first-edge (82) and equals the weakest RT sensitivity (11) minus margin; keys with span under 600 get <= 8 |
| Worst single sample from the mean | <= 0.25 x (actuation edge in counts) = 20 at span 200 | |
| TP3 ripple with radio streaming | <= 3 mV p2p (about 2 counts) | the model gives 1 to 10 mV at +3V3 and 0.2 to 6 counts |
| Phantom presses, 1 hour untouched in state H, plus 30 minutes in each of C, D, F, G | 0 events, 0 releases on a held key (a weight on 4 keys at 50 % travel for RT chatter) | |
| Typing check | 10 minutes of text in D against wired: no extra characters | |

Reading the result:

- Mean shift or noise rises only in E (CW) and only on U68 / U56 / U55 / U69 and falls with distance: RF rectification. Fix: firmware items 2 and 3 plus TX power 0 dBm; if still over, a ferrite on the sensor VDD pin (bodge) or relocation in a later revision.
- Noise rises in B to D on all keys at the same time, with TP3 ripple: supply. Fix: firmware items 3 and 5, a lower TX power; then the bodge 3.
- Noise rises in F: magnetic (cell lead) or supply from the charger: re-route the lead, twist the pair.
- Noise rises in G only: LED supply (wired, not a radio problem).

## 5. Does anything justify a board change before the order?

Evidence for "no":

1. Every derived coupling path is at or below about 6 counts; the sum is about 25 counts against 82 counts at the weakest allowed key [E/D]. The one place where the margin is under 1x is RT chatter on a key with span 200, and only if every term hits at once; it is closed by firmware item 6 [D].
2. The geometry is already good: antenna on the edge with a four-layer keep-out, no analog track under it, 7 mm to the nearest sensor, continuous reference planes, radio on the unfiltered side of the filter, nets that run beside analog nodes are mostly shunted (SENSE with 22 nF).
3. The weaknesses found (B.Cu radio routing over +3V3S, MUX2/MUX7_OUT 0.3 mm from radio nets, SWCLK at 98 mm) are not worth a re-spin: they need re-routing that invalidates the verified board and the ordered file set; each is fixable in firmware or a later revision.
4. The things that cannot be known from paper (RF rectification, LDO impedance, crystal coupling) are bench questions with a 30-minute answer. Hardware fixes for them (a shield footprint or a radio LDO) cost a re-route and may not apply.
5. No cheap board edit exists that is safe at this stage: adding a series pad in the radio rail needs the +3V3 track edited around U800, and I could not even trace the net to confirm where; a single added footprint is not worth reopening DRC and the fab pack.

Recommendation: **order the board as it is.** Add four firmware items before bring-up (RADIO_IRQ as busy level with blanking, two-sample confirm in wireless mode, noise-scaled thresholds from a radio-on calibration, TX power 0 dBm by default), add the bench flag for radio-with-host, and run the section 4 plan on board 1. Only a failed pass on states C to F justifies a revision, and then the order of fixes is: firmware, TX power, bodge 2 (RADIO_BUSY wire), bodge 3 (supply series element), and last the rev D list (radio LDO, shield-can footprint, nets re-routed on F.Cu only).
