# Wireless simulation report

Status: 2026-12-18, branch `wireless-fw-perf` (on `wireless-fw-sim`). **Nothing here has run on hardware.** This is what software
alone can show about the 2.4 GHz link, the security rules and the power logic. The numbers are produced by `firmware/radio-sim` and
reproduced by `firmware/tools/radio-sim-report.sh` (same command, same seeds, same numbers).

**Headline of this branch** (details in "Before and after channel adaptation" below; before = the firmware logic of `2153c66`):
one Wi-Fi network at 60 % airtime on channel 1 took the link from **median 1.7 ms to 268 ms, 160 of 2166 states lost, 11.8 mA of radio**
(the dongle sat on RF channel 5 under it); now the dongle measures the air at start and sits above Wi-Fi 11, and the same scenario reads
**median 1.72 ms, p99 3.8 ms, max 5.2 ms, nothing lost, 0.55 mA**. Wi-Fi on 1, 6 and 11 at 90 %: max 21.5 ms to 4.6 ms.
The clean-air rows are bit-identical (same seeds): 1.71 ms median, 0.53 mA.

## What was simulated

```text
workload -> F723 (numbered UART messages, resent) -> UART 1 Mbaud -> keyboard radio (host.rs + esb.rs loops)
   -> air (2.4 GHz, 4 channels) -> dongle (receiver radio_task) -> USB queues -> host poll (1 kHz) -> HID report stream
```

| Real (the code that is flashed) | Model (written for the simulation) |
|---|---|
| `air::Keyboard`, `air::Dongle` (ChaCha20-Poly1305, HMAC-SHA256 sessions, replay window, age limit, handshake token bucket, keepalive, release timer), `channels::{Scan, Adaptive}` (energy scan, map, idle probes, hysteresis), `txauto` | the radio PHY: airtime, ramp-up, turnaround, loss, interference; the energy readings a scan or a probe would get (`AirModel::energy`) and the time the dongle is deaf while it measures |
| `uart::{Outgoing, Decoder, Inbox}`, `report::Held`, `queue::ReportQueue`, `settings` record, `vendor` requests, `gesture` | the UART wire (byte errors and drops), the USB host (1 ms poll, suspend, remote wakeup) |
| | the loops that call the logic (copied from `radio-fw/keyboard/src/{esb,host}.rs` and `radio-fw/receiver/src/main.rs`, which cannot run on the host) |
| `settings::{load, save}` (A/B pages, sequence number, CRC) | the flash under it (`FakeFlash`: an erase and each 32-bit word write is a step the power can be cut in) |

## Assumptions

| What | Value | Where from |
|---|---|---|
| Packet on air | `(payload + 9) * 4 us` (2 Mbit/s: preamble, address, length, CRC), data packet 53 B = 248 us | `phy.rs` header, nRF52840 2 Mbit/s mode |
| Exchange | ramp 140 us, turnaround 150 us, answer window 1500 us, 4 packets per loop turn then 1 ms sleep | `phy.rs` `ANSWER_TIMEOUT`, `esb.rs` loop; ramp and turnaround **assumed** |
| UART | 10 us per byte, `WAKE` latency 300 us after 5 ms idle | 1 Mbaud 8N1; wake latency **assumed** |
| USB | full speed, 1 ms poll, one report per kind per poll, 100 us transfer, 20 ms remote-wakeup resume, queue depths 16 / 8 / 8 / 1 drop-oldest | `receiver/src/main.rs`; resume time **assumed** |
| Path loss | `40 dB + 25 * log10(d)` plus shadowing, sensitivity -90 dBm, margin turned into loss by a logistic with 2 dB slope | free space at 1 m is 40 dB; exponent 2.5 indoors **assumed**; sensitivity from the data sheet **from memory, not re-read** |
| Interference | an interferer is "on" with its duty cycle in periods (Wi-Fi 3 ms, Bluetooth 7.5 ms with a hopping centre); a packet overlapping an active one on its channel (width plus 1 MHz) is lost with 90 % | **assumed**; real Wi-Fi is burstier and weaker at the skirts |
| Bit errors | a damaged packet is dropped by the radio's CRC except for `crc_escape` of them (2^-16 for random damage; raised to 5 % in the `bit-errors` scenario so that the AEAD is exercised) | CRC-16 |
| Energy readings | 40 samples over the listening time (1.5 ms first pass, 6 ms second pass, 3 ms probe); a sample is "busy" when an interferer is on in that channel's band; busy share and a fixed -50 dBm peak become the cost. On the chip: RSSI sampling, busy at -75 dBm or stronger | **assumed**; the threshold, the RSSI sampling time and what a real Wi-Fi burst looks like at -75 dBm are exactly what hardware has to confirm |
| Wi-Fi channel plan | channel *n* is centred at 2407 + 5 *n* MHz, 22 MHz wide, plus 1 MHz each side for our own 2 MHz signal: busy from -12 to +12 MHz around the centre. With 1, 6 and 11 all busy only RF channels 75 to 80 are free (the real skirts leave the gaps 23 to 26 and 48 to 51 partly usable: the model is the stricter one) | **assumed** |
| Dongle output | 0 dBm in the standard scenarios (the firmware leaves it at +8 dBm): the cautious assumption the first numbers used; `range-edge` uses +8 | |
| Radio current | TX 13 mA at 0 dBm, 17 at +4, 23 at +8, 11 at -4, 10 at -8; RX 13 mA; **radio only** (no CPU, no crystal) | LDO mode (DC/DC off, docs/wireless.md 9.4): the data sheet's DC/DC figures (TX 0 dBm 6.4 mA, RX 6.5 mA at 3 V, **from memory**) about doubled; the 10 mA between +8 and 0 dBm is `docs/wireless-noise-study.md` mitigation 8 |
| Energy per hour | average mA = mAh per hour | |
| Latency budget | median 2.0 ms, p99 5 ms, max 8 ms in clean air | `docs/wireless.md` section 2 says "1 to 2 ms added, scan to host" (an estimate): taken as the median; the rest leaves room for the 1 kHz USB poll and a burst of states |
| Time | virtual microseconds; the radios' u32 millisecond clock starts at 1000 (tests also start 6 s and 700 ms before the wrap) | |

## Results

<!-- radio-sim:begin -->
Generated 2026-12-18 by `firmware/tools/radio-sim-report.sh` (the numbers do not depend on the date or the machine; `git log -1 -- docs/wireless-sim-report.md` says which commit).

### Standard scenarios

`radio-sim run all` (each scenario with its own seed, 60 s of virtual time unless the name says otherwise; latency is scan-to-host: the F723 hands a report over to the host receiving it):

| scenario | seed | p50 ms | p99 ms | p99.9 ms | max ms | states lost | air retransmits | max stuck ms | radio duty % | radio mA (avg) | UART resends | result |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| clean-steno | 1 | 1.71 | 3.89 | 4.97 | 5.10 | 0/2082 (0.000 %) | 0.0 % | 8.43 | 4.075 | 0.53 | 0 | pass |
| clean-roll | 2 | 1.69 | 2.46 | 2.71 | 3.14 | 0/1620 (0.000 %) | 0.0 % | 3.13 | 5.263 | 0.68 | 0 | pass |
| clean-gaming | 3 | 1.64 | 2.64 | 2.75 | 2.75 | 0/362 (0.000 %) | 0.0 % | 2.70 | 4.400 | 0.57 | 0 | pass |
| wifi-busy | 4 | 1.70 | 3.82 | 4.73 | 4.89 | 0/1996 (0.000 %) | 0.0 % | 8.16 | 3.942 | 0.51 | 0 | pass |
| wifi-saturated | 5 | 1.71 | 3.98 | 5.19 | 5.72 | 0/2162 (0.000 %) | 0.0 % | 8.49 | 4.251 | 0.55 | 0 | pass |
| ble-overlap | 6 | 1.74 | 4.54 | 6.91 | 7.12 | 0/2082 (0.000 %) | 1.6 % | 10.88 | 4.237 | 0.55 | 0 | pass |
| burst-loss | 7 | 1.79 | 61.62 | 137.53 | 174.57 | 0/2202 (0.000 %) | 29.0 % | 180.29 | 8.418 | 1.09 | 90 | pass |
| hand-shadow | 8 | 1.77 | 494.33 | 779.36 | 829.43 | 219/2146 (10.205 %) | 62.0 % | 184.37 | 18.050 | 2.35 | 309 | pass |
| range-12m-wall | 9 | 1.73 | 4.32 | 5.49 | 6.00 | 0/2186 (0.000 %) | 2.2 % | 10.54 | 4.495 | 0.58 | 0 | pass |
| dup-reorder | 10 | 1.81 | 6.51 | 9.89 | 11.62 | 0/2126 (0.000 %) | 10.3 % | 16.58 | 5.299 | 0.69 | 5 | pass |
| bit-errors | 11 | 1.78 | 4.93 | 9.37 | 10.28 | 0/2088 (0.000 %) | 6.4 % | 12.32 | 4.805 | 0.62 | 0 | pass |
| uart-noise | 12 | 1.97 | 14.17 | 22.59 | 26.57 | 0/2098 (0.000 %) | 0.0 % | 30.49 | 4.118 | 0.54 | 314 | pass |
| dongle-unplug | 13 | 1.74 | 54.66 | 546.20 | 761.53 | 191/2136 (8.942 %) | 48.2 % | 11.00 | 12.046 | 1.57 | 172 | pass |
| keyboard-reboot | 14 | 1.68 | 3.73 | 5.06 | 5.19 | 0/2082 (0.000 %) | 0.0 % | 8.12 | 4.108 | 0.53 | 0 | pass |
| host-suspend | 15 | 1.70 | 4.21 | 21.18 | 21.18 | 0/2096 (0.000 %) | 0.0 % | 26.18 | 4.107 | 0.53 | 0 | pass |
| no-dongle | 16 | 0.00 | 0.00 | 0.00 | 0.00 | 2/2 (100.000 %) | 100.0 % | 0.00 | 1.954 | 0.25 | 1 | pass |
| idle-tier | 17 | 0.00 | 0.00 | 0.00 | 0.00 | 0/0 (0.000 %) | 0.0 % | 0.00 | 0.415 | 0.05 | 0 | pass |
| clean-plus8dbm | 18 | 1.70 | 3.61 | 4.58 | 4.76 | 0/2132 (0.000 %) | 0.0 % | 8.59 | 4.194 | 0.74 | 0 | pass |
| replay-flood | 19 | 1.73 | 3.78 | 4.91 | 5.60 | 0/2112 (0.000 %) | 0.0 % | 8.17 | 4.119 | 0.54 | 0 | pass |
| wifi1-30 | 30 | 1.69 | 3.85 | 4.80 | 5.25 | 0/2168 (0.000 %) | 0.0 % | 8.10 | 4.216 | 0.55 | 0 | pass |
| wifi1-60 | 31 | 1.72 | 3.83 | 4.76 | 5.16 | 0/2166 (0.000 %) | 0.0 % | 8.37 | 4.198 | 0.55 | 0 | pass |
| wifi1-90 | 32 | 1.69 | 3.76 | 4.80 | 4.95 | 0/2174 (0.000 %) | 0.0 % | 8.15 | 4.220 | 0.55 | 0 | pass |
| wifi6-30 | 40 | 1.72 | 3.71 | 4.11 | 4.18 | 0/2150 (0.000 %) | 0.0 % | 8.57 | 4.175 | 0.54 | 0 | pass |
| wifi6-60 | 41 | 1.68 | 3.88 | 4.84 | 6.19 | 0/2174 (0.000 %) | 0.0 % | 8.14 | 4.222 | 0.55 | 0 | pass |
| wifi6-90 | 42 | 1.72 | 4.01 | 4.57 | 5.20 | 0/2142 (0.000 %) | 0.0 % | 8.63 | 4.173 | 0.54 | 0 | pass |
| wifi11-30 | 50 | 1.70 | 3.89 | 4.98 | 5.70 | 0/2180 (0.000 %) | 0.0 % | 8.69 | 4.249 | 0.55 | 0 | pass |
| wifi11-60 | 51 | 1.74 | 3.85 | 4.62 | 5.46 | 0/2130 (0.000 %) | 0.0 % | 8.12 | 4.173 | 0.54 | 0 | pass |
| wifi11-90 | 52 | 1.71 | 3.84 | 5.32 | 5.78 | 0/2114 (0.000 %) | 0.0 % | 8.49 | 4.166 | 0.54 | 0 | pass |
| wifi-two-1-11 | 60 | 1.73 | 4.08 | 4.85 | 5.26 | 0/2246 (0.000 %) | 0.0 % | 8.57 | 4.306 | 0.56 | 0 | pass |
| wifi-two-6-11 | 61 | 1.70 | 3.92 | 4.64 | 5.34 | 0/2132 (0.000 %) | 0.0 % | 8.31 | 4.146 | 0.54 | 0 | pass |
| wifi-three-90 | 62 | 1.71 | 3.55 | 4.47 | 4.56 | 0/2170 (0.000 %) | 0.0 % | 8.17 | 4.220 | 0.55 | 0 | pass |
| microwave | 63 | 1.71 | 3.91 | 4.50 | 4.58 | 0/2142 (0.000 %) | 0.0 % | 8.73 | 4.158 | 0.54 | 0 | pass |
| ble-three | 64 | 1.76 | 4.85 | 7.23 | 8.25 | 0/2070 (0.000 %) | 3.0 % | 11.02 | 4.379 | 0.57 | 1 | pass |
| range-edge | 65 | 1.88 | 7.01 | 8.75 | 11.58 | 0/2120 (0.000 %) | 13.6 % | 14.03 | 5.673 | 0.74 | 0 | pass |
| range-edge-auto | 65 | 1.74 | 5.83 | 7.63 | 8.98 | 0/2120 (0.000 %) | 3.8 % | 12.50 | 4.518 | 0.66 | 1 | pass |
| hand-shadow-auto | 8 | 1.76 | 493.33 | 829.43 | 867.37 | 227/2146 (10.578 %) | 62.3 % | 405.00 | 18.313 | 2.47 | 313 | pass |
| wifi13-arrives | 66 | 1.75 | 4.15 | 35.40 | 43.83 | 0/2264 (0.000 %) | 2.6 % | 50.61 | 4.641 | 0.60 | 9 | pass |
| wifi-comes-and-goes | 67 | 1.70 | 3.99 | 51.32 | 52.12 | 0/2632 (0.000 %) | 2.9 % | 56.32 | 4.436 | 0.58 | 13 | pass |

### Before and after channel adaptation (same scenarios, same seeds)

"Before" is `docs/wireless-sim-before.md` (commit 99ee238, the firmware logic of 2153c66); "after" is this run. Each cell is before to after.

| scenario | p50 ms | p99 ms | p99.9 ms | max ms | states lost | air retransmits % | radio mA |
|---|---|---|---|---|---|---|---|
| clean-steno | 1.71 to 1.71 | 3.89 to 3.89 | 4.97 to 4.97 | 5.10 to 5.10 | 0/2082 to 0/2082 | 0.0 to 0.0 | 0.53 to 0.53 |
| clean-roll | 1.69 to 1.69 | 2.46 to 2.46 | 2.71 to 2.71 | 3.14 to 3.14 | 0/1620 to 0/1620 | 0.0 to 0.0 | 0.68 to 0.68 |
| clean-gaming | 1.64 to 1.64 | 2.64 to 2.64 | 2.75 to 2.75 | 2.75 to 2.75 | 0/362 to 0/362 | 0.0 to 0.0 | 0.57 to 0.57 |
| wifi-busy | 3.85 to 1.70 | 66.32 to 3.82 | 88.82 to 4.73 | 89.81 to 4.89 | 0/1996 to 0/1996 | 63.2 to 0.0 | 2.47 to 0.51 |
| wifi-saturated | 13.02 to 1.71 | 108.41 to 3.98 | 140.58 to 5.19 | 142.37 to 5.72 | 0/2162 to 0/2162 | 78.5 to 0.0 | 4.67 to 0.55 |
| ble-overlap | 1.74 to 1.74 | 4.16 to 4.54 | 17.33 to 6.91 | 19.39 to 7.12 | 0/2082 to 0/2082 | 3.0 to 1.6 | 0.57 to 0.55 |
| burst-loss | 1.78 to 1.79 | 82.36 to 61.62 | 120.14 to 137.53 | 122.21 to 174.57 | 0/2202 to 0/2202 | 31.7 to 29.0 | 1.16 to 1.09 |
| hand-shadow | 1.77 to 1.77 | 511.69 to 494.33 | 814.36 to 779.36 | 839.43 to 829.43 | 222/2146 to 219/2146 | 62.1 to 62.0 | 2.36 to 2.35 |
| range-12m-wall | 1.73 to 1.73 | 4.32 to 4.32 | 5.49 to 5.49 | 6.00 to 6.00 | 0/2186 to 0/2186 | 2.2 to 2.2 | 0.58 to 0.58 |
| dup-reorder | 1.83 to 1.81 | 18.27 to 6.51 | 19.67 to 9.89 | 20.27 to 11.62 | 0/2126 to 0/2126 | 14.0 to 10.3 | 0.75 to 0.69 |
| bit-errors | 1.78 to 1.78 | 12.28 to 4.93 | 18.35 to 9.37 | 21.67 to 10.28 | 0/2088 to 0/2088 | 8.0 to 6.4 | 0.65 to 0.62 |
| uart-noise | 1.97 to 1.97 | 14.17 to 14.17 | 22.59 to 22.59 | 26.57 to 26.57 | 0/2098 to 0/2098 | 0.0 to 0.0 | 0.54 to 0.54 |
| dongle-unplug | 1.73 to 1.74 | 4.29 to 54.66 | 435.20 to 546.20 | 761.53 to 761.53 | 191/2136 to 191/2136 | 47.5 to 48.2 | 1.54 to 1.57 |
| keyboard-reboot | 1.68 to 1.68 | 3.73 to 3.73 | 5.06 to 5.06 | 5.19 to 5.19 | 0/2082 to 0/2082 | 0.0 to 0.0 | 0.53 to 0.53 |
| host-suspend | 1.70 to 1.70 | 4.21 to 4.21 | 21.18 to 21.18 | 21.18 to 21.18 | 0/2096 to 0/2096 | 0.0 to 0.0 | 0.53 to 0.53 |
| no-dongle | 0.00 to 0.00 | 0.00 to 0.00 | 0.00 to 0.00 | 0.00 to 0.00 | 2/2 to 2/2 | 100.0 to 100.0 | 0.25 to 0.25 |
| idle-tier | 0.00 to 0.00 | 0.00 to 0.00 | 0.00 to 0.00 | 0.00 to 0.00 | 0/0 to 0/0 | 0.0 to 0.0 | 0.05 to 0.05 |
| clean-plus8dbm | 1.70 to 1.70 | 3.61 to 3.61 | 4.58 to 4.58 | 4.76 to 4.76 | 0/2132 to 0/2132 | 0.0 to 0.0 | 0.74 to 0.74 |
| replay-flood | 1.73 to 1.73 | 3.78 to 3.78 | 4.91 to 4.91 | 5.60 to 5.60 | 0/2112 to 0/2112 | 0.0 to 0.0 | 0.54 to 0.54 |
| wifi1-30 | 3.51 to 1.69 | 50.85 to 3.85 | 78.00 to 4.80 | 83.18 to 5.25 | 0/2168 to 0/2168 | 53.0 to 0.0 | 1.96 to 0.55 |
| wifi1-60 | 268.25 to 1.72 | 777.47 to 3.83 | 916.03 to 4.76 | 920.81 to 5.16 | 160/2166 to 0/2166 | 92.7 to 0.0 | 11.82 to 0.55 |
| wifi1-90 | 1.69 to 1.69 | 3.76 to 3.76 | 4.80 to 4.80 | 4.95 to 4.95 | 0/2174 to 0/2174 | 0.1 to 0.0 | 0.55 to 0.55 |
| wifi6-30 | 1.72 to 1.72 | 3.71 to 3.71 | 4.11 to 4.11 | 4.18 to 4.18 | 0/2150 to 0/2150 | 0.0 to 0.0 | 0.54 to 0.54 |
| wifi6-60 | 1.68 to 1.68 | 3.88 to 3.88 | 4.84 to 4.84 | 6.19 to 6.19 | 0/2174 to 0/2174 | 0.0 to 0.0 | 0.55 to 0.55 |
| wifi6-90 | 1.72 to 1.72 | 4.01 to 4.01 | 4.57 to 4.57 | 5.20 to 5.20 | 0/2142 to 0/2142 | 0.0 to 0.0 | 0.54 to 0.54 |
| wifi11-30 | 1.70 to 1.70 | 3.89 to 3.89 | 4.98 to 4.98 | 5.70 to 5.70 | 0/2180 to 0/2180 | 0.0 to 0.0 | 0.55 to 0.55 |
| wifi11-60 | 1.74 to 1.74 | 3.85 to 3.85 | 4.62 to 4.62 | 5.46 to 5.46 | 0/2130 to 0/2130 | 0.0 to 0.0 | 0.54 to 0.54 |
| wifi11-90 | 1.71 to 1.71 | 3.84 to 3.84 | 5.32 to 5.32 | 5.78 to 5.78 | 0/2114 to 0/2114 | 0.0 to 0.0 | 0.54 to 0.54 |
| wifi-two-1-11 | 195.22 to 1.73 | 721.87 to 4.08 | 843.75 to 4.85 | 919.60 to 5.26 | 159/2246 to 0/2246 | 92.1 to 0.0 | 11.39 to 0.56 |
| wifi-two-6-11 | 1.70 to 1.70 | 3.92 to 3.92 | 4.64 to 4.64 | 5.34 to 5.34 | 0/2132 to 0/2132 | 0.0 to 0.0 | 0.54 to 0.54 |
| wifi-three-90 | 1.71 to 1.71 | 3.63 to 3.55 | 18.20 to 4.47 | 21.54 to 4.56 | 0/2170 to 0/2170 | 0.7 to 0.0 | 0.56 to 0.55 |
| microwave | 1.71 to 1.71 | 3.91 to 3.91 | 4.50 to 4.50 | 4.58 to 4.58 | 0/2142 to 0/2142 | 0.0 to 0.0 | 0.54 to 0.54 |
| ble-three | 1.79 to 1.76 | 17.26 to 4.85 | 28.81 to 7.23 | 29.87 to 8.25 | 0/2070 to 0/2070 | 11.6 to 3.0 | 0.70 to 0.57 |
| range-edge | 1.89 to 1.88 | 17.95 to 7.01 | 23.35 to 8.75 | 26.50 to 11.58 | 0/2120 to 0/2120 | 19.4 to 13.6 | 0.84 to 0.74 |
| wifi13-arrives | 1.75 to 1.75 | 3.97 to 4.15 | 4.44 to 35.40 | 5.10 to 43.83 | 0/2264 to 0/2264 | 0.0 to 2.6 | 0.57 to 0.60 |
| wifi-comes-and-goes | 34.37 to 1.70 | 667.15 to 3.99 | 776.66 to 51.32 | 777.35 to 52.12 | 96/2632 to 0/2632 | 85.9 to 2.9 | 6.90 to 0.58 |

### Seed sweep (10 seeds each, worst case across them)

Command: `radio-sim run <scenario> --seed N` for N = 1 to 10.

| scenario | worst p50 ms | worst p99 ms | worst max ms | worst states lost | worst stuck ms |
|---|---|---|---|---|---|
| clean-steno | 1.73 | 3.98 | 5.72 | 0 | 8.7 |
| clean-roll | 1.69 | 2.64 | 3.27 | 0 | 3.7 |
| wifi-busy | 1.73 | 3.98 | 5.72 | 0 | 8.7 |
| ble-overlap | 1.74 | 4.54 | 7.99 | 0 | 11.4 |
| burst-loss | 1.82 | 101.33 | 284.01 | 2 | 248.4 |
| dup-reorder | 1.86 | 7.87 | 15.19 | 0 | 21.6 |
| bit-errors | 1.79 | 5.77 | 9.90 | 0 | 13.4 |
| uart-noise | 2.01 | 16.88 | 33.38 | 0 | 39.0 |
| dongle-unplug | 1.73 | 149.41 | 856.30 | 222 | 13.0 |
| range-12m-wall | 1.75 | 4.61 | 8.75 | 0 | 12.5 |
| wifi1-60 | 1.73 | 3.98 | 5.72 | 0 | 8.7 |
| wifi-two-1-11 | 1.73 | 3.98 | 5.72 | 0 | 8.7 |
| wifi-three-90 | 1.73 | 3.98 | 5.72 | 0 | 8.7 |
| microwave | 1.73 | 3.98 | 5.72 | 0 | 8.7 |
| ble-three | 1.76 | 5.61 | 10.53 | 0 | 13.7 |
| range-edge | 1.99 | 9.15 | 14.61 | 0 | 20.4 |
| wifi13-arrives | 1.73 | 5.07 | 175.62 | 0 | 181.6 |
| wifi-comes-and-goes | 1.73 | 5.99 | 90.54 | 0 | 63.8 |

### Tests

```
radio-link + radio-sim: 187 passed, 0 failed, 3 ignored
heavy (ignored) fuzz, 40 million inputs per parser, release build:
test reports_vendor_and_settings_parsers_take_anything_heavy ... ok
test uart_decoder_takes_anything_heavy ... ok
test air_packets_of_any_shape_never_panic_heavy ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 29.16s
```
<!-- radio-sim:end -->

Reading the table: "states lost" are keyboard states (not every key: a chord is up to 14 states) that never reached the host in
order within 1 s; the queue drops what is older than 1 s on purpose. "air retransmits" is the share of packets the keyboard
heard no answer to. "max stuck" is the longest time a key was down at the host that the F723 no longer held (it includes the
normal 1 to 8 ms of latency). "radio mA" is the radio alone, assumptions above.

Clean air, 5 chords per second: **median 1.7 ms, p99 3.9 ms, max 5.1 ms, nothing lost, radio 0.53 mA** (0.68 mA for QWERTY rolls at 14 keys/s).
The design's "1 to 2 ms" holds for the median; bursts of up to 7 state changes inside 18 ms queue behind each other (each exchange takes
about 0.55 ms and the USB poll takes one report per millisecond), which is where p99 comes from.

## Bugs found and fixed

| # | Found by | Cause | Effect | Fix |
|---|---|---|---|---|
| 1 | `host-suspend` scenario: 27 wakeups in 27 s of a suspended PC | `Dongle::data` handed every keyboard report to the host, including the keepalive that repeats the current state (every 100 ms), and the receiver signals a USB remote wakeup for every report it routes | an untouched, connected keyboard keeps a sleeping PC awake (or wakes it) | a keyboard report equal to what the host already has is no event; it still keeps keys down (`air.rs`, test `radio-link/tests/keepalive.rs`, `radio-sim/tests/findings.rs`) |
| 2 | `idle-tier` scenario: 85 % of packets unanswered, 0.17 mA | Idle keepalive 1000 ms in `esb.rs` against the dongle's `SCAN_AFTER_MS` 250: the dongle left the keyboard's channel between keepalives and each keepalive needed about six tries | 3x the radio energy in the tier that is meant to be cheapest, and a slow first key after idle | keepalive constants moved into `air.rs` (Idle 200 ms, Active 100 ms) with a compile-time assert; `esb.rs` uses them. Idle radio is now 0.05 mA, 0 % unanswered |
| - | (the simulation itself) | the dongle's own clock stepped backwards when an attacker's packet was handled "earlier" than a packet already processed; `wrapping_sub` then read it as 49 days of silence and hopped channels | none on hardware (one thread, time only goes up); a harness bug, fixed by a monotonic clock in the model, noted because it shows how the dongle reacts to time going backwards | `radio-sim/src/sim.rs` |

Parsers (`uart` decoder both directions, `air` decode in every state, `report`, `vendor`, `settings`, `gesture`): 40 million random and
mutated inputs each in debug and release builds, every single-bit flip of every frame and record: no panic, no over-read, no bug.
(`cargo test --release -p lykboard-radio-link --test fuzz -- --ignored`, or `radio-sim-report.sh --fuzz`.)

## The seven findings, and what happened to each (branch `wireless-fw-perf`)

| # | Finding | What was done | Proof |
|---|---|---|---|
| 1 | No channel adaptation: the dongle sat on RF channel 5 under Wi-Fi 1; 60 % airtime there gave a median of 206 to 268 ms, states lost, 11.8 mA | `radio_link::channels`: the dongle measures every candidate channel at start (about 120 ms), picks the 4 quietest as a map, tells the keyboard in every acknowledgement, probes one channel in each idle gap, and moves the link on evidence with hysteresis (see "Channel adaptation") | the "Before and after" table; `radio-link/tests/channels.rs` (18), `radio-sim/tests/adaptation.rs` |
| 2 | A withheld packet could be delivered later in a live session | every data packet carries the keyboard's session time (12 bits, sealed); the dongle refuses a fresh counter that is more than 400 ms old by that clock, and ends the session after 4 such refusals | `radio-link/tests/hardening.rs` (age, chain, drift of 100 ppm over two hours, a 500 ppm clock) |
| 3 | `NO_SESSION` forgery and replayed HELLOs were denial of service for the price of one byte or one recorded packet | `NO_SESSION` is a MAC over the refused packet (forgery and playback of another packet's are ignored); a HELLO costs a token (16 burst, one more per 5 ms), one whose nonce already started a session costs nothing, two sessions can be pending | `hardening.rs`: 3000 valid HELLOs a second get 215 answers; a real keyboard connects within 2 ms under a flood of 1000 garbage HELLOs a second (worst of 20 runs) |
| 4 | Two power cuts in two consecutive saves lost the settings | A/B pages with a sequence number and the CRC; a save writes the page that does not hold the newest good record (`settings::{load, save}`) | `radio-sim/tests/flash.rs`: every pair of cut points of two consecutive saves from 3 histories, 20,000 random saves with 11,389 cuts: the saved record is never lost |
| 5 | The rekey at counter 2^31 was untested | `Keyboard::with_rekey_at`, `Dongle::with_rekey_at` (test hook); the dongle's answer counter now ends a session too (it could have run past the keyboard's with many repeats) | `hardening.rs`: sessions end exactly at the limit, with 25 to 30 % loss, in both directions, with a dongle restart |
| 6 | TX power and retry policy | retries stay on the channel the dongle was last heard on (5 tries once the map is known, was 2), the sweep after that goes back to that channel and the map between candidates; automatic TX power written and measured, **off** by default | below |
| 7 | A new session wakes a sleeping PC; nonce uniqueness depends on the chips' RNG | unchanged, open | |

### Channel adaptation

The ESB signal is 2 MHz wide; a Wi-Fi channel is 22 MHz. Wi-Fi 1, 6 and 11 (centres 12, 37, 62 above 2400 MHz) leave RF channels 75 to 80 and,
partly, 23 to 26 and 48 to 51. The 40 candidates are the even channels 2 to 80; the default map (what both ends start on and what the dongle
picks in quiet air, so that nothing has to be learnt) is `78, 50, 26, 66`.

| Step | What | Cost |
|---|---|---|
| start | 1.5 ms on each of 40 candidates, then 6 ms on the best 8; the 4 lowest costs (ties: default order) become the map; the best is home | the dongle is deaf for about 120 ms (a replug costs that, once) |
| answers | every acknowledgement carries `(epoch, slot, home, channel of that slot)`, cycling: the whole map in 4 acknowledgements; the keyboard follows `home` | the 3 spare bytes of the acknowledgement: no extra air time |
| typing | the keyboard says how many attempts its last packet needed (4 bits in the data packet's last 2 bytes); with the repeats the dongle saw, 8 in 16 packets makes it **suspicious**: it measures the channel in use, then the best other slot (two probes in the next two gaps after an answer), and moves only if the first is busy and the second 32 cost points better; at most every 2 s | 2 probes of 3 ms |
| idle | after 1.5 s without typing: one probe of 3 ms every 400 ms right after answering a keepalive (every 4th on the channel in use); 3 bad readings in a row of the channel in use against a better slot move the link; a map slot goes to an outside candidate only when 32 cost points better | none on the keyboard (its packets are the same) |
| lost | the keyboard tries 5 times where the dongle was, walks the map (2 tries each), then sweeps every candidate with the last channel and the map between; the dongle stays put (hopping about meets a sweeping keyboard by luck, measured: the old hopping took more than a second to meet it) | worst 63 ms to find a dongle on any of the 40 candidates from the default map; worst 387 ms after an unannounced change of the whole map (test, 1 ms steps) |
| alone | an unlinked dongle that has not scanned for 60 s scans again | one more 120 ms |

Why the loss alone does not move the link: a fade, a long distance or a burst is the same on every channel (`burst-loss`, `hand-shadow`,
`range-edge`); before it was added, every such window made the link move and cost a resync (the first version of this logic made `dup-reorder`
p99 18 to 37 ms; with the evidence rule it is 6.5 ms).

The air model is conservative: Wi-Fi is busy 12 MHz either side of its centre, so with all of 1, 6 and 11 on only 75 to 80 are free; the
real gaps are somewhat better. `wifi13-arrives` (a network on channel 13, which covers the new default home 78 but not the old 5) is the case
where the new default is the worse one: the link moves within 44 ms once, 60 s run, nothing lost; across 10 seeds the worst single wait was 176 ms.

### Retry policy and TX power

- **Stay on the channel the dongle answered on.** Before, 2 failed tries moved the keyboard on, and the dongle was not there: any loss
  burst turned into a walk over four channels. Now 5 tries stay (once the map is known; 2 before). `dup-reorder` p99 18.3 to 6.5 ms, `bit-errors` 12.3 to 4.9 ms,
  `burst-loss` 82 to 62 ms (worst of 10 seeds p99 134 to 101 ms). No change in air duty: the number of tries per burst and the pauses are as before (`no-dongle` 1.954 %).
- **Automatic TX power** (`radio_link::txauto`): +4 dBm per window of 64 exchanges with 10 or more unanswered while the link is up, one step back per 4 clean
  windows; the configured power (settings, default 0 dBm) is the floor, +8 dBm the ceiling. **Off by default** (`const TX_AUTO` in `esb.rs`): measured
  on `range-edge` (15 m and 17 dB of walls, where only the keyboard's packets are weak: the dongle answers at +8) p99 7.0 to 5.8 ms, max 11.6 to 9.0 ms, 0.74 to 0.66 mA
  (fewer retries cost more than the power); but where the loss is not about margin it costs: `hand-shadow-auto` keeps a key down at the host up to 405 ms instead of 184 ms (154 ms before this branch; a faded
  link delivers part of the backlog late), `burst-loss` +0.2 mA. A gain only for a link at the edge, a cost elsewhere, nothing measured on a chip: off, one constant to flip.
  Setting the power by hand (vendor request `TX_POWER` 0xE6, default 0 dBm) is unchanged.
- The keepalives the earlier fix chose (Active 100 ms, Idle 200 ms) are unchanged; `idle-tier` is 0.05 mA.

## Doc claims checked

| Claim | Simulation |
|---|---|
| 2.4 GHz adds "1 to 2 ms" scan to host (`docs/wireless.md` 2) | median 1.65 to 1.71 ms; p99 2.6 to 3.9 ms; max 5.1 ms (7-key chords) |
| No dongle: "about 1.5 % of the time on air" (`docs/wireless.md`) | 1.95 % radio on (0.31 % transmitting, the rest waiting out the 1.5 ms answer window), 0.25 mA |
| Radio 2.5 / 1 / 0.5 / 0.05 mA per tier (`docs/wireless.md` 3.4, estimates) | typing 0.53 to 0.68 mA, Idle 0.05 mA (assumed currents above) |
| Raise TX power only above 10 % retries (noise study 8) | +8 dBm costs 0.74 against 0.53 mA at 1 m; nothing to gain in clean air. The rule is in `txauto` (off by default, see above): worth it only for a link at the edge of its margin |
| Replayed, altered, forged and recorded packets are dropped (`docs/wireless.md` Security) | confirmed: every single-bit flip of DATA, ACK, HELLO, CHALLENGE refused; 300 replays and 300 random packets per second for 55 s changed nothing (`injected_accepted` 0 of 16,502) |
| A tap's report is kept for 1 s while the link comes back | a 5 s fade: nothing older than the stale limit is replayed (host burst at most the queue depth) |

## Memory (tests `radio-link/tests/budgets.rs`, `noalloc.rs`)

| | Size | Budget | Firmware static RAM it is part of |
|---|---|---|---|
| `Keyboard` | 1464 B (1456 B before) | 1800 | keyboard radio 24,688 B by `arm-none-eabi-size` data + bss (24,672 B before; the rest is the SoftDevice controller, embassy, buffers) |
| `Dongle` | 504 B (264 B before: two pending sessions 200 B, used-nonce ring 32 B, channel map and 40 costs about 66 B) | 560 | dongle 4,732 B data + bss (4,476 B before) |
| `ReportQueue` | 1232 B | 1540 | inside `Keyboard` |
| `Packet` / `Report` / `Decoder` / `Outgoing` / `Settings` | 54 / 30 / 56 / 56 / 77 B | +25 % each | |
| Stack of handshake + data + ack + tick + UART codec | about 7 KB in a debug build, 4.3 KB release, measured by painting on the host (x86_64, so an upper bound for Thumb opt-level s, not a measurement of it) | 12 KB | |

The protocol logic makes **zero heap allocations** across 20,000 iterations of keyboard, dongle, queue and UART codec (counting global allocator).
The queue holds 32 ordered states (a 7-key chord is 14); draining it takes under 20 ms.

## What the simulation cannot tell

- RF reality: antenna pattern, the BC840M's PCB antenna on an 11.4 mm board, the body, real Wi-Fi burst structure, adjacent-channel leakage,
  capture effect, the 2.4 GHz noise floor of the keyboard itself. Interference here is a duty cycle, not a waveform.
- Real clocks: crystal drift, the 32 MHz start-up, interrupt latency, the SoftDevice Controller's own timing for BLE, the radio's real turnaround.
  Timings are the ones assumed above.
- The SoC: current draw of the CPU and crystal, the nRF's flash erase time and its behaviour on a real power cut (the cut model is a random page), RAM beyond the
  structs measured here.
- The PC: how a real host schedules the poll, resumes, or treats a remote wakeup; Windows and macOS behaviour.
- Anything in `radio-fw` itself: the simulation reproduces its loops by hand; a difference there is invisible here. BLE is not simulated at all.
- The `lykboard-calib` side and the gesture hold timing against real key travel.

## Tests

`cargo test --locked` (workspace): 1047 passed, 0 failed, 5 ignored (991 before this branch). New in this branch: `radio-link/tests/{channels,hardening,txauto}.rs`
(18 + 19 + 5), `radio-sim/tests/adaptation.rs` (11), `radio-sim/tests/flash.rs` rewritten (7: the pair-of-cuts, 20,000 random saves,
old records, sequence wrap), `radio-sim/tests/channels.rs` and `radio-link/tests/security.rs` adjusted. Heavy ones: `radio-sim-report.sh --fuzz`.
