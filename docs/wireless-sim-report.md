# Wireless simulation report

Status: 2026-12-18, branch `wireless-fw-sim`. **Nothing here has run on hardware.** This is what software alone can show about
the 2.4 GHz link, the security rules and the power logic. The numbers are produced by `firmware/radio-sim` and reproduced by
`firmware/tools/radio-sim-report.sh` (same command, same seeds, same numbers).

## What was simulated

```text
workload -> F723 (numbered UART messages, resent) -> UART 1 Mbaud -> keyboard radio (host.rs + esb.rs loops)
   -> air (2.4 GHz, 4 channels) -> dongle (receiver radio_task) -> USB queues -> host poll (1 kHz) -> HID report stream
```

| Real (the code that is flashed) | Model (written for the simulation) |
|---|---|
| `air::Keyboard`, `air::Dongle` (ChaCha20-Poly1305, HMAC-SHA256 sessions, replay window, channel sweep and scan, keepalive, release timer) | the radio PHY: airtime, ramp-up, turnaround, loss, interference |
| `uart::{Outgoing, Decoder, Inbox}`, `report::Held`, `queue::ReportQueue`, `settings` record, `vendor` requests, `gesture` | the UART wire (byte errors and drops), the USB host (1 ms poll, suspend, remote wakeup) |
| | the loops that call the logic (copied from `radio-fw/keyboard/src/{esb,host}.rs` and `radio-fw/receiver/src/main.rs`, which cannot run on the host) |
| | the two-page flash store (copied from `radio-fw/nrf/src/store.rs`: same erase and write order) |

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
| wifi-busy | 4 | 3.85 | 66.32 | 88.82 | 89.81 | 0/1996 (0.000 %) | 63.2 % | 95.34 | 19.036 | 2.47 | 329 | pass |
| wifi-saturated | 5 | 13.02 | 108.41 | 140.58 | 142.37 | 0/2162 (0.000 %) | 78.5 % | 142.58 | 35.896 | 4.67 | 876 | FAIL (known: no channel adaptation: the dongle starts on RF channel 5 (under Wi-Fi 1) and moves only after 250 ms of silence): p50 ms 13.02 > 5.00 |
| ble-overlap | 6 | 1.74 | 4.16 | 17.33 | 19.39 | 0/2082 (0.000 %) | 3.0 % | 21.62 | 4.381 | 0.57 | 7 | pass |
| burst-loss | 7 | 1.78 | 82.36 | 120.14 | 122.21 | 0/2202 (0.000 %) | 31.7 % | 118.58 | 8.947 | 1.16 | 96 | pass |
| hand-shadow | 8 | 1.77 | 511.69 | 814.36 | 839.43 | 222/2146 (10.345 %) | 62.1 % | 154.00 | 18.130 | 2.36 | 310 | pass |
| range-12m-wall | 9 | 1.73 | 4.32 | 5.49 | 6.00 | 0/2186 (0.000 %) | 2.2 % | 10.54 | 4.495 | 0.58 | 0 | pass |
| dup-reorder | 10 | 1.83 | 18.27 | 19.67 | 20.27 | 0/2126 (0.000 %) | 14.0 % | 25.91 | 5.756 | 0.75 | 30 | pass |
| bit-errors | 11 | 1.78 | 12.28 | 18.35 | 21.67 | 0/2088 (0.000 %) | 8.0 % | 24.83 | 4.986 | 0.65 | 12 | pass |
| uart-noise | 12 | 1.97 | 14.17 | 22.59 | 26.57 | 0/2098 (0.000 %) | 0.0 % | 30.49 | 4.118 | 0.54 | 314 | pass |
| dongle-unplug | 13 | 1.73 | 4.29 | 435.20 | 761.53 | 191/2136 (8.942 %) | 47.5 % | 8.59 | 11.863 | 1.54 | 165 | pass |
| keyboard-reboot | 14 | 1.68 | 3.73 | 5.06 | 5.19 | 0/2082 (0.000 %) | 0.0 % | 8.12 | 4.108 | 0.53 | 0 | pass |
| host-suspend | 15 | 1.70 | 4.21 | 21.18 | 21.18 | 0/2096 (0.000 %) | 0.0 % | 26.18 | 4.107 | 0.53 | 0 | pass |
| no-dongle | 16 | 0.00 | 0.00 | 0.00 | 0.00 | 2/2 (100.000 %) | 100.0 % | 0.00 | 1.954 | 0.25 | 1 | pass |
| idle-tier | 17 | 0.00 | 0.00 | 0.00 | 0.00 | 0/0 (0.000 %) | 0.0 % | 0.00 | 0.415 | 0.05 | 0 | pass |
| clean-plus8dbm | 18 | 1.70 | 3.61 | 4.58 | 4.76 | 0/2132 (0.000 %) | 0.0 % | 8.59 | 4.194 | 0.74 | 0 | pass |
| replay-flood | 19 | 1.73 | 3.78 | 4.91 | 5.60 | 0/2112 (0.000 %) | 0.0 % | 8.17 | 4.119 | 0.54 | 0 | pass |

### Seed sweep (10 seeds each, worst case across them)

Command: `radio-sim run <scenario> --seed N` for N = 1 to 10.

| scenario | worst p50 ms | worst p99 ms | worst max ms | worst states lost | worst stuck ms |
|---|---|---|---|---|---|
| clean-steno | 1.73 | 3.98 | 5.72 | 0 | 8.7 |
| clean-roll | 1.69 | 2.64 | 3.27 | 0 | 3.7 |
| wifi-busy | 4.26 | 70.87 | 101.52 | 0 | 106.2 |
| ble-overlap | 1.75 | 15.08 | 32.67 | 0 | 22.9 |
| burst-loss | 1.80 | 133.83 | 296.94 | 6 | 207.0 |
| dup-reorder | 1.85 | 20.23 | 39.19 | 0 | 28.7 |
| bit-errors | 1.82 | 16.09 | 20.16 | 0 | 24.1 |
| uart-noise | 2.01 | 16.88 | 33.38 | 0 | 39.0 |
| dongle-unplug | 1.74 | 301.83 | 989.75 | 222 | 13.0 |
| range-12m-wall | 1.75 | 4.61 | 17.53 | 0 | 20.6 |

### Tests

```
radio-link + radio-sim: 100 passed, 0 failed, 3 ignored
heavy (ignored) fuzz, 40 million inputs per parser, release build:
test reports_vendor_and_settings_parsers_take_anything_heavy ... ok
test uart_decoder_takes_anything_heavy ... ok
test air_packets_of_any_shape_never_panic_heavy ... ok
test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out; finished in 27.04s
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

## Found, not fixed (decisions for the owner)

1. **No channel adaptation.** The dongle always starts on RF channel 5 and moves only after 250 ms of silence; the keyboard sweeps all four
   channels (2 tries each) looking for it. Channel 5 is under Wi-Fi channel 1, the most common default. One Wi-Fi network on
   channel 1: 20 % airtime median 3.2 ms (fine), 40 % airtime p99 70 ms, **60 % airtime median 206 ms and 32 of 1046 states lost**
   (`radio-sim/tests/channels.rs`, printed with `--nocapture`). Wi-Fi on 1, 6 and 11 at 50 %: median 13 ms, p99 108 ms (`wifi-saturated`, marked a
   known miss). Only RF channel 79 survives the 1/6/11 pattern. Fix idea: the dongle measures energy on its channels at start and when a
   run of duplicate counters shows lost answers, and moves to a quiet one (the keyboard's sweep finds it within about 16 ms).
2. **Stale data can be withheld and delivered later.** Freshness is the counter only: an attacker who records a data packet the dongle never
   heard and delivers it while the dongle still holds that session gets a stale key state through (released after 150 ms). Pinned by
   `security.rs::stale_data_withheld...`. Closing it needs a clock both ends share.
3. **`NO_SESSION` and replayed `HELLO`s are denial of service** at the cost of one byte or one recorded packet instead of jamming power. They
   cost a handshake, not a keystroke (the report in the air is put back in the queue); the link recovers as soon as the attacker stops
   (`security.rs`). A replayed HELLO between CHALLENGE and the first data packet forces another handshake.
4. **Two power cuts in two consecutive saves lose the settings** (key, bond; they read as defaults): after a cut in the second page's write, one good copy is
   left and nothing re-syncs the other at boot. 179 of 3000 random saves in `radio-sim/tests/flash.rs`, each needing two cuts inside the
   milliseconds of two consecutive saves. A boot-time re-sync of the two pages shrinks it to one cut. A single cut at any of the 50 steps of a save never loses
   the record (exhaustive).
5. **A new session wakes a sleeping PC** (`release_all` routes four all-up reports, each raising the wakeup). Rare now that the Idle link no longer drops.
6. **The rekey at counter 2^31 is untested**: no test can reach it (about 25 days of continuous packets at 1 kHz; 1.4 years at the 20 ms held-key
   keepalive). The branch is three lines (`on_answer`); the nonce cannot repeat before it (a session key is fresh per session).
7. **Nonce uniqueness depends on the radio chips' RNG.** Two sessions never share a keystream unless both ends return the same nonces; one stuck
   RNG is covered by the other's (tested), both stuck is not (tested as the unsafe case).

## Doc claims checked

| Claim | Simulation |
|---|---|
| 2.4 GHz adds "1 to 2 ms" scan to host (`docs/wireless.md` 2) | median 1.65 to 1.71 ms; p99 2.6 to 3.9 ms; max 5.1 ms (7-key chords) |
| No dongle: "about 1.5 % of the time on air" (`docs/wireless.md`) | 1.95 % radio on (0.31 % transmitting, the rest waiting out the 1.5 ms answer window), 0.25 mA |
| Radio 2.5 / 1 / 0.5 / 0.05 mA per tier (`docs/wireless.md` 3.4, estimates) | typing 0.53 to 0.68 mA, Idle 0.05 mA (assumed currents above) |
| Raise TX power only above 10 % retries (noise study 8) | +8 dBm costs 0.74 against 0.53 mA at 1 m; nothing to gain in clean air |
| Replayed, altered, forged and recorded packets are dropped (`docs/wireless.md` Security) | confirmed: every single-bit flip of DATA, ACK, HELLO, CHALLENGE refused; 300 replays and 300 random packets per second for 55 s changed nothing (`injected_accepted` 0 of 16,502) |
| A tap's report is kept for 1 s while the link comes back | a 5 s fade: nothing older than the stale limit is replayed (host burst at most the queue depth) |

## Memory (tests `radio-link/tests/budgets.rs`, `noalloc.rs`)

| | Size | Budget | Firmware static RAM it is part of |
|---|---|---|---|
| `Keyboard` | 1456 B | 1800 | keyboard radio 23,520 B (the rest is the SoftDevice controller, embassy, buffers) |
| `Dongle` | 264 B (232 B before fix 1) | 300 | dongle 4,332 B |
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

`cargo test --locked` (workspace): 906 passed, 0 failed, 5 ignored (845 passed before this branch). New: `radio-link/tests/{security,fuzz,noalloc,budgets,keepalive}.rs`
(32 tests), `radio-sim/tests/{chain,channels,flash,findings}.rs` (29 tests). Heavy ones: `radio-sim-report.sh --fuzz`.
