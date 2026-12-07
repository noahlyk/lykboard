# Benchmarking the lykboard

How to measure the board so that every number can be repeated, and compared with another keyboard under the
same conditions. The firmware side is a read-only measurement mode; the host side is `lykboard-bench`.

**Everything on this page that needs the board, a jig or an instrument is a hardware gate: none of it has been run.**
What has run: the recorder, the protocol and every analysis, against a simulated board (`lykboard-bench --selftest`,
`cargo test`). The simulation has exact ground truth and says nothing about the real sensor, the real USB timing or
another keyboard.

## What is built

### Firmware: measurement mode (`common/src/debug.rs`, added in protocol 3)

Off at power-up, read-only (it never changes what a key does: it runs after the engine and only reads), switched on and
off over the vendor HID channel, and left off when `lykboard-bench` ends. It records:

| what | detail |
|---|---|
| samples | the filtered 12-bit ADC reading (what the calibration and the engine see) of one key, or of every key every Nth scan; bit 15 = the key is down after rapid trigger and SOCD |
| scan stamps | `DWT` cycle counter at scan start and at scan end (end = after scan, filter, calibration, engine and keyboard state), every Nth scan |
| report stamps | the cycle counter when a keyboard report finished sending, with the end time of the scan that made it |
| counters | scans, reports sent, missed scan slots, reports overwritten before they were sent, min / max / sum of scan time and of start-to-start period (all in cycles; `cpu_hz` converts), dropped records |

Cost. **Disabled: one relaxed atomic load and a branch per scan** in `scan_task` and one in `hid_task` per report (the
recorder is not touched, the key closure is not called). Enabled, per scan: about 12 integer operations for the
counters; every Nth scan one ring push for one key (or 76 for all keys, which is why all keys needs `decimate >=
64`) and one stamp push; per sent report one stamp push. Memory: 256 samples x 8 B, 64 scan stamps x 12 B, 32 report
stamps x 12 B (about 3.2 KB RAM, plus the same in flash for the initial image). The rings are fixed size and drop
the newest record when full, counting it. The usable stream rate is limited by the 64-byte, 1 ms vendor endpoint:
at most 8 samples or 5 stamps per drain, one drain = one request/answer round trip (1 to 2 ms): one key at the full 8 kHz
does not fit, use `--decimate 2` to `4` (2 to 4 kHz). The counters are exact whatever the stream does.

Not measured on the chip: what the enabled mode adds to the scan time (hardware gate; run `lykboard-bench scan` with
and without it: with it on, the board's own `scan_time_us` includes it).

### Protocol 3 (commands 0x50-0x52, same framing as `hid-profiles.md`)

| code | name | request (after byte 0) | answer |
|---|---|---|---|
| 0x50 | DebugConfig | `[1]` flags: bit 0 enable, bit 1 record stamps (others 0); `[2]` select 0 none / 1 one key / 2 all keys; `[3]` key (select 1); `[4]` decimate (record every Nth scan, 1..255) | ack. Enabling clears the rings and counters. Refused: `BadArgument` (bad flag, select, decimate 0, all keys with decimate < 64), `BadKey` |
| 0x51 | DebugStatus | none | `[2..5] scans, [6..9] reports_sent, [10..13] missed_scans, [14..17] reports_overwritten, [18..21] dropped_samples, [22..25] dropped_stamps, [26..29] scan_min, [30..33] scan_max, [34..41] scan_sum (u64), [42..45] period_min, [46..49] period_max, [50..57] period_sum (u64), [58..61] cpu_hz` |
| 0x52 | DebugDrain | `[1]` kind 0 samples / 1 scan stamps / 2 report stamps | `[2]` kind, `[3]` count, from `[4]`: samples 8 x `{seq u32, key u8, raw u16}` (bits 0-11 reading, bit 15 down), stamps 5 x `{seq u32, start u32, end u32}`, reports 5 x `{scan_seq u32, scan_end u32, sent u32}` |

Cycle values are `u32` and wrap in about 20 s at 216 MHz; the host unwraps with wrapping subtraction. A missed scan
slot is counted when the start-to-start period exceeds 1.5 nominal periods: `round(period / 125 us) - 1` per late scan.

### Host: `lykboard-bench`

```
lykboard-bench rate   [--seconds 300] [--evdev /dev/input/eventN] [--gaps FILE]
lykboard-bench noise  --key K [--samples 20000] [--decimate 4]
lykboard-bench sweep  [--key K | --key all] [--seconds 10] [--decimate N]
lykboard-bench repeat --key K [--presses 50] [--seconds 120] [--decimate 1]
lykboard-bench scan   [--seconds 10] [--decimate 8]
common: --json (summary as JSON; errors as {"ok":false,"error":...}), --csv FILE (the data behind it), --selftest
lykboard-bench --selftest        # every analysis against the simulated board, checked against its known truth
```

| command | what it reports | CSV |
|---|---|---|
| `rate` | events, duration, mean / std / min / worst gap (us), mean rate, histogram of gaps | histogram (and per-gap with `--gaps`, streamed, any length) |
| `noise` | samples, mean, RMS and peak-to-peak (counts), effective bits (RMS), noise-free bits, drift per minute, share of the travel if the key is calibrated, sequence gaps | `seq,t_s,reading` |
| `sweep` | per key that moved: rest, bottom, span, direction, downstroke (5 % to 95 %) duration, straight-line fit (slope, r^2), maximum and RMS deviation as % of span | `key,t_s,reading,fit` |
| `repeat` | presses, reading at press and release edges in counts and in thousandths of the travel: n, mean, std, min, max, range | `n,press_seq,press_reading,press_travel,release_reading,release_travel` |
| `scan` | scan time (mean, min, max from the board's counters; std from the stamps), period (mean, min, max), start jitter (RMS and peak residual of the scan start against a straight clock), load %, headroom, missed scans, report latency (scan end to report sent), overwritten reports | `seq,start_us,scan_us,start_residual_us` |

Definitions (so the numbers mean one thing):

- **Effective bits** `log2(4096 / (rms * sqrt(12)))`: 12.0 for an ideal 12-bit converter whose only noise is its own
  quantisation (RMS 0.29 count); capped at 12. **Noise-free bits** `log2(4096 / peak-to-peak)`.
- **Linearity** is of the reading against TIME over the 5 %-95 % downstroke, as the maximum deviation from the
  least-squares line in % of the span. It equals linearity against travel only when the press speed is constant: use the
  jig, not a finger. The sensor's response is a curve; this number is how far from a straight line it is, not an error.
- **Actuation point** is the reading at the first recorded sample with the key down, up to `decimate` scans after the edge. At
  a stroke speed of `v` counts per scan that is a bias of up to `v * decimate` counts; the tool says which decimation
  it used. Keep `v * decimate` far below the spread you want to resolve (slow the stroke, or use `--decimate 1` and check
  `board_dropped_samples` is 0 in the output; a dropped sample can swallow an edge).
- **Scan time** is scan start to the end of the per-scan work, from the board's cycle counter: it contains the ADC
  scan, filter, calibration, engine, keyboard state and (when on) the recorder itself.
- **Start jitter** is how far scan starts wander from an even clock (the residual of a straight-line fit of start time
  against scan number over the recorded scans), not the period spread of single scans (that is `period_us`).
- **`rate` measures key-change gaps**: the board sends a report only when a key changes. To measure the polling
  interval itself, drive the keys at a steady fast rate (Test 4) or watch the bus (usbmon).
  `rate --evdev` works on any keyboard, which is what makes comparison with another keyboard possible.

`--selftest` against the simulation, `cargo test -p lykboard-bench`: see the sections below; the hardware numbers need the
protocols that follow.

## Test protocols

Common rules, for every test below:

1. Same host, same cable, same port (no hub unless it is part of the question), same USB power; note OS and kernel,
   desktop session (use a console or a bare session), CPU governor (`performance`), and run with no other
   load. Note the board's firmware version (`lykboard-calib info`), and the room temperature.
2. Warm up: board powered 30 minutes before any noise or drift number.
3. Calibrate first (`lykboard-calib calibrate`), check `lykboard-calib status` (no clipping, no noisy flag), and keep
   the calibration for the whole series. Save the output of `lykboard-calib info` and `status` with the results.
4. Always use `--json` and `--csv` and keep the files: the CSV is the raw data, the JSON the summary. Name them
   `<date>-<test>-<key>-<fw version>.{json,csv}`.
5. Repeat a series on three different days before quoting a number; report the spread between the days too.

### 1. Rest noise (hardware gate)

Setup: board on a rigid surface, no one touching the desk, no keys pressed, no cable movement; switch-top removed
or stabilised if the test is of the sensor rather than of the switch.

```
for k in R1C1 R3C4 ...; do
  lykboard-bench noise --key $k --samples 40000 --decimate 2 --json --csv noise-$k.csv > noise-$k.json
done
```

40000 samples at `--decimate 2` is 10 s. Capture the 4 spare grounded mux channels the same way if you want the ADC floor
without any sensor (hardware gate in the README: the spare channels). Report per key: RMS and peak-to-peak (counts),
effective bits, drift per minute; check `seq_gaps` and `board_dropped_samples` are 0 (otherwise the stream missed
samples: raise `--decimate`). A hand near the board, a charging phone or a fan changes the numbers: say what was around.

### 2. Travel sweep (hardware gate)

Jig: a motorised linear stage (stepper or voice coil with a driver, or a precision screw with a motor) with a flat plunger
pressing the key at its centre, speed constant 1 to 4 mm/s, stroke longer than the key travel, with the stage position
logged (encoder or step count) or at least start and end marked on the logic analyzer. Plunger force limited by a
slip clutch or a load cell so the switch is not damaged at the bottom.

```
lykboard-bench sweep --key R3C4 --seconds 12 --decimate 2 --json --csv sweep.csv > sweep.json   # then run the stage
```

Start the command, wait one second, run the stage (down, hold at the bottom 1 s, up). Per key: span, linearity (max
deviation % of span). The CSV (time, reading) combined with the stage position log gives reading against millimetres,
which is the real curve; the tool alone only has time. For all keys (slow, 40 snapshots per second): `--key all`, press
each key in turn within the window; keys that moved are listed, the rest under `not_moved`.

### 3. Repeatability (hardware gate)

Jig: the same stage or a solenoid / voice-coil presser with a fixed stroke, fixed speed and a fixed force
(spring-loaded plunger or a calibrated mass dropped at the same height), pressing at 4 Hz.

```
lykboard-bench repeat --key R3C4 --presses 1000 --seconds 600 --decimate 2 --json --csv repeat.csv > repeat.json
```

Report mean, std, min, max and range of the actuation point (thousandths of the travel, and counts), and of the
release point, over at least 1000 presses; check `board_dropped_samples` is 0. Do it for three keys and with rapid trigger
off (profile `steno`) and on (`gaming`), because rapid trigger changes the release point and the re-press. The
actuation point of the sensor chain (reading at the key-down edge) is what the firmware acts on; the mechanical
variation of the jig is part of the number, so first measure the jig alone with a dial gauge or encoder and quote both.

### 4. Polling interval and report timing (hardware gate)

(a) Bus level: `modprobe usbmon`, then `tshark -i usbmonN -Y 'usb.endpoint_address == 0x81'` (the keyboard IN
endpoint; confirm the number with `lsusb -v`) and look at the intervals between the IN transfers: at USB high speed with
`bInterval = 1` they are 125 us (the README hardware gate 1: if the link falls back to full speed it is 1 ms).
(b) Host events: a steady stream of key changes is needed, since the board only reports changes. Mount a small
coil (or a magnet on a voice coil) near the sensor under a key, driven by a signal generator at 500 Hz to 2 kHz so the
sensor sees an alternating field larger than the actuation depth; the key changes state every period (no moving
parts). Then, on the host:

```
lykboard-bench rate --seconds 300 --json --csv rate-hist.csv --gaps rate-gaps.csv > rate.json           # hidraw
lykboard-bench rate --evdev /dev/input/eventN --seconds 300 --json --csv ... > rate-evdev.json         # kernel timestamps
```

Report mean rate, std and worst gap and the histogram for both; the evdev numbers exclude this program's scheduling.
For the other keyboard use `--evdev` only (the hidraw mode opens the lykboard). 300 s at 1 kHz is 300000 events; the tool keeps
only running statistics, so hours work. The generator frequency and the coil drive amplitude go in the record: if the
gaps follow the generator, the host path is clean; extra long gaps are host or USB stalls.
The scan is not locked to the USB frame (it runs on its own 125 us ticker), so the time from a scan to the IN slot that carries its report has a spread of up to one period; `report_latency_us` shows it.
Device side of the same thing, from the board's own timer: `lykboard-bench scan --seconds 300` (`scan_time_us`,
`start_jitter_us`, `missed_scans`, `report_latency_us`, `reports_overwritten`). Missed scans or overwritten reports
during the run are failures of the firmware's timing, not of the host.

### 5. End-to-end latency (hardware gate)

Latency from the physical press to the host seeing it, as one distribution. Two variants:

**A. Wire to host (no display).** Instruments: a logic analyzer (at least 100 MHz) and a USB analyzer (a hardware
protocol analyzer that timestamps packets on its own clock) or, if you only have the logic analyzer, a second
microcontroller acting as a USB host-side timer is NOT equivalent: do not use it for parity claims.
Jig: the stage or solenoid of Test 3 with a photogate or a limit switch at a fixed depth just above the key's actuation
point, so the stimulus edge is a known distance before actuation. Capture simultaneously:

| channel | signal | how |
|---|---|---|
| 0 | stimulus: the photogate / switch output (press has reached depth D0) | the jig |
| 1 | scan strobe, board pad `PE10` (high during a scan) | probe on test pad TP11 |
| 2 | the keyboard report on the USB bus | USB analyzer trigger out, or its capture aligned by the stimulus edge on its trigger input |

Latency = time from channel 0 (stimulus) to the report packet on the bus. Decompose with the strobe: stimulus to the next
scan start (uniform 0..125 us), scan duration (48 us calculated), scan end to report in the IN slot (`report_latency_us`
from `lykboard-bench scan`). Run 1000 presses at random phase relative to the scan clock (jitter the stimulus with
random delays), report median, 99th percentile and maximum, not the mean alone.

**B. Press to photon.** Same stimulus; a photodiode on a screen square that a small test program (reading evdev, writing
one white pixel block) lights on key-down; the diode through a comparator into logic analyzer channel 1. Latency =
channel 1 minus channel 0. This includes the display (refresh period, scanout position), the compositor and the
program: measure the display alone first (a program that lights the square at a time it picks, with the same photodiode
and the same square position) and subtract its distribution, or run the same rig with the other keyboard and compare
the two raw results only (same host, same program, same square, 1000 presses each).

For parity claims against another keyboard: same jig and pressing profile, same host and port, same test program, same
actuation setting (the other keyboard actuating at the same depth as the profile, rapid trigger on in both), 1000 presses each,
interleaved (alternate keyboards every 100 presses to cancel drift), and report the median and p99 of both with the
CSV. No number from a datasheet or a review goes into the comparison.

## What this does not tell you

- The sensor's linearity in millimetres, and the switch's real travel: needs the stage position log (Test 2).
- Anything about another keyboard's internals: only what the host sees (`rate --evdev`) and the end-to-end jig can be compared.
- Latency components inside the host: the OS, the compositor and the application are in variant B.
- The noise of the real board before it is built into a keyboard with its case, cable and USB hub: measure it in the
  final assembly, not on the bench.
