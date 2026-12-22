# One-key proof of concept: key R1C1 and LED1, no calibration

**Temporary image. Nothing here has run on a board** (host-tested logic, cross-compiled and linked only). It exists to
prove the hardware chain on **one** key before the other 75 arrays are fitted: sensor U1 -> mux U201 -> ADC -> LED1 ->
level shifter U501. The normal calibration cannot finish with 75 dead sensors (it tolerates 8), so this image has none.

Companion to `docs/minimal-bringup.md` (plan b: R1C1 + LED1, the flying wire R504.2 -> LED1.2, the Q703 bridge). The
constants below are **proof-of-concept values, not decisions**.

## 1. What it does

| Situation | LED1 |
|---|---|
| first 50 ms (ADC and rail settle), then 500 ms hands-off baseline | off, `LED_EN` low |
| at rest | **blue**, 0.5 s on / 0.5 s off (a 1 s period; "every .5 s" read as on 0.5 s, off 0.5 s) |
| key deflected (pressed, moving, or held down) | **red** (barely) -> **yellow** (half) -> **green** (full), continuous |
| back at rest for 300 ms | blue blink again (starts with the "on" half) |
| baseline railed (reads at 0 or 4095) or not still | **white** fast blink (0.1 s / 0.1 s), measures again after 2 s |
| `LED_FAULT` low for 10 ms | LED supply off, tried again after 2 s (UART letter `F`) |

- **Self-baseline:** the mean of the first 500 ms is the rest value, its peak-to-peak is the noise. Hands off the key.
- **Depth** = `|reading - rest|`. It works whichever way the sensor moves (polarity is unknown). It is mapped to 0..1
  against a span = the larger of 300 counts and the **largest deflection seen since boot** (auto-range). Consequence: the
  first deep press is green at its deepest point; a later, deeper press rescales everything; a swing smaller than
  300 counts never reaches full green.
- **Motion** = deflection above `4 x` the baseline peak-to-peak (at least 24 counts); **rest again** = below half of
  that for 300 ms (hysteresis). A key that is held down keeps its depth colour.
- Only LED1 is driven: one pixel (15 bytes + latch). The pixel is the **first** one in the stream, which is LED1 only
  because of the flying wire from R504.2 (chain index 0 is T3/LED71, not fitted). Colours are linear drive values,
  no gamma, scaled so no channel exceeds 40 of 255 (15.7 %, 1.9 mA per colour, about 3.8 mA at yellow).
- USB carries **only** the DFU runtime interface (`1209:0001`, product "lykboard PoC one key"), so `dfu-util -e` and
  `cargo fw-poc-flash` can send it back to the bootloader. No keyboard, no brain link, no calib protocol.

## 2. Constants (all in `Tuning::POC`, `firmware/poc/src/lib.rs`; the glue ones in `firmware/app/src/poc/main.rs`)

| Constant | Value | Meaning |
|---|---|---|
| `startup_ms` | 50 | samples ignored after the first one |
| `baseline_ms` | 500 | hands-off window for rest and noise |
| `rail_margin` | 32 | rest within 32 counts of 0 / 4095 = bad (dead, unfitted or railed sensor) |
| `max_rest_noise` | 150 | baseline peak-to-peak above this = not still: measure again |
| `noise_k` | 4 | motion starts at `noise_k` x peak-to-peak |
| `min_threshold` | 24 | ... but never below 24 counts |
| `release_percent` | 50 | back at rest below 50 % of the start threshold |
| `still_ms` | 300 | ... for this long |
| `min_span` | 300 | smallest colour span (counts) |
| `blink_on_ms` / `blink_off_ms` | 500 / 500 | idle blink |
| `bad_blink_ms` / `retry_ms` | 100 / 2000 | white blink, and when it measures again |
| `brightness` | 40 | largest colour channel value sent (of 255) |
| `fault_ms` / `fault_retry_ms` | 10 / 2000 | `LED_FAULT` low this long: supply off; retry |
| `SCANS_PER_SAMPLE` | 8 | one sample = mean of 8 scans 125 us apart = 1 ms |
| `SUPPLY_SETTLE_MS` | 20 | after `LED_EN` high, before the first frame |
| `REFRESH_MS` / `PRINT_MS` | 100 / 100 | LED resent at least this often; UART line period |

## 3. Before you flash

1. The **bootloader must already be on the board** (it is not: nothing has ever run). `firmware/README.md` "Flash"
   step 1 (PP1 blob, ROM loader `0483:df11`, remove PP1). udev rule installed (`firmware/tools/50-lykboard.rules`).
2. Plan b wiring from `docs/minimal-bringup.md`: **a wire from R504 pad 2 (`LED_DIN0`) to LED1 pad 2**, and Q703
   present or its pads 2-3 bridged (`+3V3S` live). PP1 removed.
3. Optional: a 3.3 V USB-serial adapter, RX to **TP16** (UART TX), GND to TP12, **115200 8N1**. Do not connect the
   adapter's 5 V. Nothing is sent to the board (TP15 is not read).

## 4. Build and flash

From `firmware/` (`CARGO_BUILD_JOBS=4 nice -n 10` if the PC is busy):

```
cargo fw-poc-build     # target/thumbv7em-none-eabihf/release/lykboard-poc (27 KB image)
cargo fw-poc-flash     # builds, objcopy -> .bin, dfu-util -d 1209:0001,1209:0002 -w -D lykboard-poc.bin (tools/flash.sh)
```

- Board in the bootloader (`lsusb`: `1209:0002`, e.g. fresh after step 1 of the README): `cargo fw-poc-flash` downloads
  and the bootloader restarts into the image by itself.
- Board running the PoC (`1209:0001`) or the normal app: the same command detaches it, waits for `1209:0002` and downloads.
- `cargo fw-poc-*` is a separate binary behind `--features poc`; `cargo fw-build` / `cargo fw-flash` are unchanged (the
  default app and bootloader binaries are byte-identical to `main`, checked).

**Back to the normal firmware:** `cargo fw-flash --no-default-features` (the same runner; see `docs/minimal-bringup.md`
"Firmware choice"). It works from the PoC because the PoC has the DFU runtime interface.

**If it does not enumerate** (`lsusb` shows neither `1209:0001` nor `1209:0002`) or the image hangs:

1. Unplug, replug. Three crashes or watchdog resets in a row leave the board in the bootloader (`1209:0002`) once.
2. Bootloader key: hold R1C1 pressed while plugging in. It counts as held only if the reading is more than 600 counts
   from 2048 and not at a rail (uncalibrated rule, `common/src/bootkey.rs`; a guess until the swing is measured).
3. Always works: bridge PP1, plug in (`0483:df11`), write an app straight to the app slot, for example
   `dfu-util -d 0483:df11 -a 0 -s 0x08010000:leave -D lykboard-app.bin` (the `.bin` of the normal app), or the
   bootloader again at `0x08000000`. Remove PP1 afterwards. (ROM loader path as in the README; the `:leave` form is
   not tried here.)

If the board stays at `1209:0002` after a successful download, the bootloader reads R1C1 as held: the key's rest
reading is more than 600 counts from 2048 (the PoC never gets to run, so there is no UART line). That is a finding
(rest offset), not a PoC bug: measure the sensor output with a meter (C101 pad on `SENSE_R1C1`; 2048 = 1.65 V) and check
U1, R1, C1, C101, U201, C201, R340-R342. The bootloader is not changed by this branch.

## 5. Reading the result

**LED:** step by step, from plug-in (times from the app start; the bootloader adds a few ms):

1. 0 to 0.55 s: LED dark, `TP19` (`LED_5V`) 0 V.
2. At 0.55 s `LED_EN` goes high: `TP19` rises to about 4.5-5 V. About 20 ms later the first frame: LED1 blue.
3. Blue 0.5 s on, 0.5 s off, forever, while the key is untouched.
4. Press (or bring a magnet to U1): red as soon as the deflection passes the threshold, then yellow, then green at
   the deepest point; it follows the key up and down.
5. Let go and keep still: 0.3 s later the blue blink returns, starting "on".
6. Rail faults: white fast blink = the baseline read 0 or 4095, or moved: see section 6.

**UART (TP16):** one line per 100 ms, `<raw> <deviation> <letter>`, for example `2051 -3 I`.

| Letter | State |
|---|---|
| `S` | first 50 ms |
| `C` | baseline (500 ms) |
| `I` | idle (blue blink) |
| `A` | active (depth colour) |
| `X` | bad baseline (white blink) |
| `F` | LED supply tripped by `LED_FAULT` |

`raw` is the mean of 8 scans, 0..4095. **Polarity:** press the key; if `deviation` goes negative, the output falls with
press. Write down rest, bottom reading and the sign: that answers `docs/bringup.md` B step 5 for this key (swing of at
least 200 counts is the pass mark; `raw` at 0 or 4095 at the bottom means clipping).

## 6. If nothing happens

First `lsusb`: `1209:0001` = the image runs (USB, clocks, flash are fine); `1209:0002` = the bootloader stayed (see
section 4); nothing = power, USB-C, U304, crystal.

| Symptom | Check (meter unless "scope") |
|---|---|
| no UART line | TP16 to adapter RX, GND TP12, 115200; the image running (`lsusb`); no line but `1209:0001` means PA9 / TP16 wiring |
| `raw` 0 or 4095, letter `X` | **TP23** (`+3V3S`) must be about 3.3 V: 0 V = Q703 missing and not bridged, or `SENS_OFF` high. **TP3** (`+3V3A`) and **TP2** (`+3V3`): 3.2-3.4 V. Sensor output (C101 pad on `SENSE_R1C1`, or U1 pin 2): 0.2-3.1 V, moves with a magnet. U201 pin 16 = `+3V3S`, pins 6-8 GND |
| `raw` frozen or jumping over the whole range | scope **TP11** (`SCAN_STROBE`): a pulse every 125 us, about 48 us high; no pulses = ADC / scan not running. Scope **TP9** (`MUX0_OUT`) against TP11: during the first eighth of the scan it shows the key's level; the other seven channels float (unfitted sensors) and may show anything, which does not matter. Selects **TP6 / TP7 / TP8** step through 000..111 |
| `raw` steady but never moves | magnet missing or too far; sensor U1 orientation (SOT-23: pin 1 VDD, pin 2 OUT, pin 3 GND); R1 2.2 k / C101 22 n / C1 100 n fitted; U201 pin 13 = `SENSE_R1C1` |
| `raw` fine, blue never shows, `TP19` stays 0 V | `LED_EN` (PB8, U500 pin 3, R501 100 k pull-down): 3.3 V at U500 pin 3 after 0.55 s? If yes, U500 (pin 1 `SYS` must be about 4.5-5 V, pin 2 GND) and R500 75 k on pin 5. UART letter `F` plus `TP19` pulsing every 2 s = `LED_FAULT` (U300 pin 43 = PE13, U500 pin 4) low: a short or overload on `LED_5V` |
| `TP19` fine, nothing on **TP20** | scope TP20 (`LED_DATA5V`): bursts of about 164 us (69 bytes at 3.375 MHz), idle low, 0 / 5 V. Flat low: PB5 (U501 pin 2 = `LED_DATA3V3`, R503), U501 supply (`LED_5V` on pin 5) and GND (pins 1 and 3) |
| TP20 shows bursts but LED1 dark | the wire R504.2 -> LED1.2 (scope on LED1 pad 2: same burst, 330 ohm in front); LED1 5 V (pad 3) and GND (pad 1) at the pads; LED mounted the right way up (pad 4 = DOUT); C601 present |
| LED1 lights the wrong colour | SK6812 wants G, R, B; the encoder sends G, R, B (`steno_leds::encode`). A swapped red and green means a different part order; blue only blinking with no red/green means pads |
| LED flickers or random colours | data edges (scope TP20: `docs/leds.md` timing: T0H 296 ns, T1H 889 ns, period 1481 ns); 5 V droop at `TP19` during a frame |
| board resets every few seconds | watchdog or crash loop (3 in a row = bootloader). Scope TP2 for a collapsing rail when the LED supply switches on (500 mA USB budget) |

## 7. What is NOT verified (all of it is unrun)

- Nothing ran on a board: not the clock tree, the scan, the ADC, USB, the SPI/DMA LED path, `LED_EN`, the fault pin.
- **Sensor polarity, rest level and swing** under a Jade magnet. Auto-range exists because of this; thresholds
  (`noise_k`, `min_threshold`, `min_span`) are guesses.
- **Mux channel mapping** (R1C1 = U201 channel X0 = select 000) comes from the generated key table; the build asserts
  it, the board is not measured. The bootloader reads the same channel at power-up.
- **Floating inputs.** The other nine muxes' outputs and U201's channels 1-7 float. The scan reads them and ignores the
  values; it cannot hang on them (it polls DMA counters, not values). They could inject charge into the ADC's shared
  sample-and-hold between the conversions of one ADC's sequence, adding offset to R1C1's reading: not measured. The
  8-scan average does not remove an offset. If `raw` looks wrong while the sensor level is right, this is the first suspect.
- **LED1 colour order** (GRB, from the datasheet notes), **800 kbit/s timing** (SPI 108 MHz / 32 = 3.375 MHz, 296 ns per
  SPI bit; checked in host tests and const asserts against the datasheet windows, not on a scope), pin slew (`Medium`).
- **Level shifter U501** (SN74LV1T34, supplied from `LED_5V`): that its input accepts the F723's 3.3 V high, and that
  its output reaches the LED's input threshold (0.65 x VDD, about 3.25 V, `pcb/kicad/bom.csv` note) after R504, are
  datasheet claims of the design, not read again here and not measured. If `LED_5V` sags (USB cable, PTC, charger drop)
  both margins shrink.
- **`LED_FAULT` polarity** (active low, open drain, internal pull-up on PE13) is from `docs/minimal-bringup.md` /
  TPS2553 reading; the net has no external pull-up.
- **USB HS PHY code**, the DFU runtime and `dfu-util -e` never ran. If the USB init wedged, the watchdog resets the board
  and after three the bootloader (which uses the same PHY code) takes over.
- Supply current: SYS, U500's 350 mA limit and the BQ24075 without a cell (`docs/minimal-bringup.md`).
- No drift tracking: a rest value that drifts by more than the threshold during a long session looks like a press;
  replug to re-measure.
- The bootloader's key rule (R1C1 "held" if more than 600 counts from 2048): not changed, depends on the unknown rest
  level.
