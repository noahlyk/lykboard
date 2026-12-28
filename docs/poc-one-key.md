# One-key proof of concept: key R1C1, the whole LED chain, and every fitted key types its name, no calibration

**Temporary image. Nothing here has run on a board** (host-tested logic, cross-compiled and linked only). It exists to
prove the hardware chain on **one** key before the other 75 arrays are fitted: sensor U1 -> mux U201 -> ADC -> LED1 ->
level shifter U501, and USB HID. For bench testing while the other keys are soldered, **every fitted key types its
own name and a space** when pressed (`R1C1 `, `R6C13 `, `T1 `; section 1a), and **all 76 LEDs show a slow pastel
wave**, a pressed key's own LED its depth (section 1b). The normal calibration cannot finish with
dead sensors (it tolerates 8), so this image has none: it learns R1C1's travel while you use it, and the typing uses
fixed bench thresholds.

Companion to `docs/minimal-bringup.md` (plan b: R1C1 + LED1, the flying wire R504.2 -> LED1.2, the Q703 bridge). The
constants below are **proof-of-concept values, not decisions**.

## 1. What it does

| Situation | LEDs (every one of the chain) | R1C1 state (UART only) |
|---|---|---|
| first 50 ms (ADC and rail settle), then 500 ms hands-off baseline | off, `LED_EN` low (and no key types for the first 114 ms) | up |
| at rest, or travel not yet learned | the **pastel wave** on all 76, for ever | up |
| a key pressed to 6 % of its travel or deeper | that key's own LED at once the depth gradient: **blue** (6 %) -> **magenta** -> **red** (bottom), continuous; the others keep the wave | R1C1: down at 96 %, up below 92 % |
| released | gradient (blue near the top) until 1 s below 4 % without a break, then a 0.3 s fade back into the wave | up |
| baseline railed (reads at 0 or 4095) or not still | the wave (UART letter `X`), measures again after 2 s | up |
| `LED_FAULT` low for 10 ms | LED supply off, tried again after 2 s (UART letter `F`) | unchanged |

- **Never dark.** From the end of the first baseline every LED is always on (`steno_poc::ChainShow`); only a
  `LED_FAULT` trip switches them off.
  - **At rest: the wave** (`steno_leds::fx::wave`, the firmware's `wave` mode): a pastel hue band (saturation about
    41-50 %, no channel ever off) drifts right to left across the board, once round the colour wheel in 12 s at any
    one key; positions from `pcb/led-chain.json` (`steno_common::ledmap::LED_POS`). Level 64 of 255 before the
    gamma 2.2 table (`Tuning::ambient`), so final channel values are about 2 to 13 of 255: dim on purpose for the
    bench on USB.
  - **Pressed: the depth gradient**, on that key's own LED, from the moment its depth reaches 6 % (`GRADIENT_ENTER`,
    60 thousandths): blue at 6 % or less, magenta halfway, red at the bottom; red rises and blue falls linearly with
    the depth from 6 % to 100 % (one channel always at the cap of 40, linear, no gamma). R1C1's depth is its learned
    travel (below); every other key's is `KeyBench::depth` (section 1b).
  - **Back to the wave** once the depth has stayed below 4 % (`REST_BELOW`) for 1 s (`AMBIENT_RETURN_MS`) without a
    break, crossfading over 0.3 s (`AMBIENT_FADE_MS`); any press past 4 % in that second starts the wait again, past
    6 % shows its depth at once.
  - Every frame goes out in `IN_SPEC` (`DEPTH_SYMBOLS`, the encoding the first board's LED1 read; the old power-up
    colour cycle through `Symbols::ALL` is gone).
- **Top = rest:** the mean of the first 500 ms (hands off the key) is the rest reading, depth 0. Its peak-to-peak is
  the rest noise; above 150 counts the baseline was not hands-off and is measured again.
- **Bottom = the farthest reading seen.** Hall sensors can move either way with the press, so the bottom is the
  reading farthest from rest in **either** direction until that distance (the learned travel) reaches the minimum span,
  **200 counts** (`MIN_SPAN` of the calibration, `common/src/calib.rs`, the `docs/bringup.md` pass mark; the build
  asserts they are equal). From then on the direction is fixed and the bottom only moves further that way: the
  learned travel only grows, never shrinks. Until it reaches 200 counts the depth is 0 and the key cannot press, so
  noise at rest can never type.
- **Depth** = distance from rest along the learned direction / learned travel, clamped to 0..1 (a reading the other
  way from rest is depth 0).
- **R1C1's key state** (UART `up` / `down`, types nothing): down when the depth reaches 0.96 (within 4 % of the
  learned bottom), up below 0.92. While you press, the reading being the farthest yet makes it the bottom, so the
  depth is 1 as soon as the travel passes 200 counts; later presses use the travel learned so far. What R1C1 types
  comes from section 1a, like every other key.
- A press harder or deeper than any before moves the bottom further. A one-off spike (a knock, a bad read) can
  therefore move the gradient's red end until replug; the sample is already the mean of 8 scans. Replug re-learns
  everything.
- **The whole chain is driven**: `LED_COUNT` (76) pixels in chain order every 20 ms (`FRAME_MS`): 128 low lead bytes,
  76 x 12 pixel bytes, the 54-byte latch, 2.6 ms on the wire in one DMA transfer (the scan loop waits for it and
  catches up; `led-stb` sends the same pixels from TIM1 with interrupts off for about 2.2 ms). The frame is byte for
  byte the full firmware's (`steno_leds::encode`, one definition, host-tested); the data pin's pull-down is
  `lykboard_board::leds::hold_data_low`, set by `Leds::new` in both images. Chain index 0 is T3/LED71
  (`pcb/led-chain.json`), R1C1/LED1 is index 63. **The flying wire R504.2 -> LED1.2 (plan b) must come off once the
  LEDs before LED1 on the chain are fitted:** with it, LED1 gets the stream's first pixel and fights the
  previous LED's DOUT, and LEDs 1-13 show the colours meant for T3, T2, T1 and so on. A key without an LED or a
  socket that is not fitted still gets its pixel (the wave).
- **Current:** the wave estimates at most **116 mA** for the 76 LEDs (host test; 0.6 mA quiescent per LED included,
  `steno_leds::power`'s 12 mA per channel), and every frame is scaled down to at most **150 mA** (`Tuning::cap_ma`);
  a pressed key adds at most about 1 mA. Unmeasured.
- USB (`1209:0001`, product "lykboard", bcdDevice 0x0120): interface 0 is a boot keyboard (the standard 8-byte boot
  report descriptor, so BIOS and OS see the same report), interface 1 the DFU runtime (WinUSB on Windows by itself,
  `firmware/common/src/winusb.rs`), so `dfu-util -e` and
  `cargo fw-poc-flash` can send it back to the bootloader. No brain link, no calib protocol.

## 1a. Every fitted key types its name

For bench testing while keys are soldered: press any fitted key and it types its key-table name (`KEY_IDS`, the ids
of `pcb/kicad/netlist.md`) and a space, e.g. `R6C1 R6C13 T1 R1C1 `. `steno_poc::KeyDetect`, one per key, behind
`steno_poc::KeyBench` (ghosts, below), host-tested (`firmware/poc/tests/keys.rs`):

- **Sample:** each key's mean of the 8 scans of a millisecond (the same 1 ms sample R1C1 gets).
- **Rest:** 50 samples ignored, then the mean of the next 64 (so about 0.11 s after start). Keep hands off the keys
  while plugging in.
- **Fitted:** rest of **1300 counts** or more (bench, first board: a fitted SC4702 rests at about 1400-1750 counts,
  1.1-1.4 V; an empty socket floats about 430-1100; GND-tied mux inputs read 0). Only fitted keys type. A key that is
  not fitted keeps following its reading (1/64 per ms, about 64 ms) and becomes fitted once it rests at 1300: a key
  held down at power-up types after you let it go. Once fitted, a key stays fitted until replug. Solder with the board
  off; a replug re-measures everything.
- **Press:** the reading **500 counts** or more below rest (bottomed out reads about 300-400), for 2 samples in a row.
  **Release:** back within **250 counts** of rest, for 2 samples in a row. One press types once, however long it is
  held (no auto-repeat from the board; the host does not repeat either, because the key report is released after
  every character).
- **Drift:** while not pressed and within 60 counts of rest, rest follows the reading slowly (1/1024 per ms, about 1 s);
  a press or a half press outside that band does not move it.
- **Typing:** a press puts its name and a space on a 64-character queue (`TYPING`, an `embassy_sync` channel; the scan
  loop only `try_send`s, so it never waits); a name that does not fit whole is dropped. The keyboard task types each
  character as one boot report (capitals with left Shift, modifier 0x02; `A`-`Z` 0x04.., `1`-`9` 0x1E-0x26, `0` 0x27,
  space 0x2C) and then an all-up report. Keys pressed together type their names in press order (within the same
  millisecond, in key-table order). A USB write error (bus reset, unplug) drops what is still queued. US layout
  assumed (usages, not characters).
- **Ghosts (empty sockets):** see below; a ghost press types nothing.
- **Re-press guard:** a key that typed does not type again within **60 ms**, whatever its detector does.

**Why empty sockets "press".** An empty socket has no sensor and no 22 nF cap, so its mux input floats. When the scan
reaches it, the mux output node and the ADC's sample capacitor still hold the charge of the conversion before it: the
same mux one select step earlier (channel - 1; channel 0 follows channel 7 of the previous scan) and the same ADC one
conversion earlier (the previous mux in the ADC's sequence, `ADC_SEQ`; the first mux of a sequence follows the last
one of the previous step). It reads a mix of the two plus its own float level: a copy. After a fitted key it rests
near that key's rest (often above 1300, so "fitted") and drops when the key is pressed; the next empty socket copies
the copy. First board, one press per line: `T3 R5C4 R5C5 R4C4 R4C5 R4C3 R5C6`, `R6C13 R5C10 R5C13 R5C11 R5C12 R3C8
R4C8 R4C9` (mux 5 follows mux 4 on ADC1), `R5C8 T4 R5C7 R5C9`; only the last fitted input of each mux in select order
made ghosts, keys followed by a fitted input made none, and a ghost can be typed before its source (same sample, key
order). Raw grid: mux 1 Y7 (GND) 0, then Y0..Y6 23, 174, 292, 394, 439, 501, 523.

**The rule (`KeyBench`, `PREDECESSORS`).** Per key, its two predecessor slots (above; a slot without a key, spare or
GND, never counts as moving). Every sample, every key's *drop* = rest - reading (a key that is not fitted uses the rest
it had at start, because its tracked rest follows it down in about 64 ms). A press is a **ghost** when a predecessor's
drop, in this sample or the previous one, is at least the key's own drop minus **80 counts** (`GHOST_BAND`). A copy
always drops less than what it copies (a mix of its predecessors and a fixed float level), so this holds whichever
press is detected first, and chains are caught link by link. A real key pressed alone is never a ghost: its
predecessors are at rest. A ghost is checked again every sample while it stays down: once it is past 500 below rest
and more than 80 deeper than every predecessor (a copy never gets there) it types, so a real key pressed together with
its real predecessor types if it ends up deeper. **Risk:** a real key that stays no deeper than its pressed predecessor
(same mux, previous channel, or same ADC, previous mux) is not typed; on the bench press one key at a time. A
rest-copy rule (mute a key whose rest equals its predecessor's) was left out: the drop rule already covers exact
copies and a rest rule would mute a real key whose rest happens to be close. The host test
`first_board_every_press_types_one_name` models this board (these fitted keys, every other socket a floating copy,
spares on GND) and checks one name per press at 8, 60 and 300 ms presses; `a_copy_hovering_at_its_threshold_never_types`
is the R5C6 flicker (it typed about 90 times).

**Version (vendor request `0x5F`).** The image's firmware version as ASCII (`0.1.0+g1234567`); the USB serial is the
board's unique ID (`LYK-...`), not the version.

**Which sockets are fitted (vendor request `0x5A`).** One byte per key in key-table order, `wIndex` = first key (64
per reply: read 0 and 64): `1` fitted (made a real, typed press), `0` floating (rests below 1300, or its last press
was a ghost), `2` not decided (rests like a fitted key, not pressed yet). Press every key once, then read it. A direct
test (scan once ascending, once descending, and call a key floating when its reading changes) was considered and left
out: a floating socket in the middle of a chain copies a copy in both orders, and in the board model above the two
orders differ by as little as about 40 counts there, so it cannot tell such a socket from a fitted key. A reliable
direct test needs a known level on the mux output before each conversion (a GND-tied input exists only on muxes 1, 2
and 8, or a weak pull on the ADC pin), which is unproven on the board.

| Constant (`firmware/poc/src/lib.rs`) | Value | Meaning |
|---|---|---|
| `KEY_SETTLE_SAMPLES` / `KEY_REST_SAMPLES` | 50 / 64 | samples ignored, then averaged for the rest |
| `FITTED_REST` | 1300 | rest at or above this = fitted (bench guess) |
| `PRESS_DROP` | 500 | pressed at this many counts below rest (bench guess) |
| `RELEASE_DROP` | 250 | released within this many counts of rest (bench guess) |
| `CONFIRM_SAMPLES` | 2 | consecutive 1 ms samples for a press or a release |
| `REST_BAND` | 60 | a fitted key's rest follows the reading only within this band (bench guess) |
| `REST_SHIFT_FITTED` / `REST_SHIFT_UNFITTED` | 10 / 6 | rest filter, 1/2^n per sample |
| `GHOST_BAND` | 80 | a press is a ghost when a predecessor dropped at least this close to as far (bench guess) |
| `REPRESS_MS` | 60 | a typed key does not type again for this many 1 ms samples (bench guess) |
| `TYPE_QUEUE` (`app/src/poc/main.rs`) | 64 | characters waiting to be typed |

## 1b. Every fitted key's LED shows its depth

`KeyBench::depth` (host-tested, `firmware/poc/tests/keys.rs`): a fitted key's drop below its rest divided by its
learned full drop, in thousandths. The full drop starts at **1000 counts** (`FULL_DROP_GUESS`; first board: rest
1400-1750, bottomed out 300-400) and becomes the deepest real drop seen, so a key's first full press reads 100 %. A
key that is not fitted has depth 0, and so has a key whose drop is explained by a predecessor's (the ghost rule of
section 1a, every sample), so a floating copy of a pressed key keeps the wave. R1C1 uses `Poc`'s learned travel
instead (section 1). Replug forgets the learned drops.

## 2. Constants (all in `Tuning::POC`, `firmware/poc/src/lib.rs`; the glue ones in `firmware/app/src/poc/main.rs`)

The baseline (mean and peak-to-peak) and the travel learner are not the image's own: they are
`firmware/common/src/learn.rs`, which the full firmware also uses for every key when there is no calibration page; the
image only adds its timing, its rail/noise limits below, the LED and the key state's 96 / 92 % thresholds (UART only).

They describe the key and its sensor, not timing: where rest is, how much noise is allowed there, how far the key
must move before it counts, and where on the learned travel it presses and releases.

| Constant | Value | Meaning |
|---|---|---|
| `startup_ms` | 50 | samples ignored after the first one |
| `baseline_ms` | 500 | hands-off window for rest and noise |
| `rail_margin` | 32 | rest within 32 counts of 0 / 4095 = bad (dead, unfitted or railed sensor) |
| `max_rest_noise` | 150 | noise floor: baseline peak-to-peak above this = not still: measure again ... |
| `retry_ms` | 2000 | ... after this long |
| `min_span` | 200 | minimum travel (counts) before depth and key are live; = `MIN_SPAN` |
| `press_percent` | 96 | R1C1 state down at this share of the learned travel (UART only) |
| `release_percent` | 92 | R1C1 state up below this share |
| `brightness` | 40 | largest colour channel value of a pressed key's depth gradient (of 255, linear) |
| `ambient` | 64 | level of the wave before the gamma table (of 255): final values about 2-13 |
| `cap_ma` | 150 | a frame's estimated current is scaled down to at most this (mA, quiescent included) |
| `fault_ms` / `fault_retry_ms` | 10 / 2000 | `LED_FAULT` low this long: supply off; retry |
| `SCANS_PER_SAMPLE` | 8 | one sample = mean of 8 scans 125 us apart = 1 ms |
| `SUPPLY_SETTLE_MS` | 20 | after `LED_EN` high, before the first frame |
| `FRAME_MS` / `PRINT_MS` | 20 / 100 | a frame for the whole chain this often; UART line period |
| `AMBIENT_RETURN_MS` / `AMBIENT_FADE_MS` | 1000 / 300 | at rest this long, then this crossfade back to the wave |
| `FULL_DROP_GUESS` | 1000 | a key's full drop (counts) until it has gone deeper (section 1b) |

## 3. Before you flash

1. The **bootloader must already be on the board** (it is not: nothing has ever run). `firmware/README.md` "Flash"
   step 1 (PP1 blob, ROM loader `0483:df11`, remove PP1). udev rule installed (`firmware/tools/50-lykboard.rules`).
2. Plan b wiring from `docs/minimal-bringup.md`: **a wire from R504 pad 2 (`LED_DIN0`) to LED1 pad 2** (only while
   LED1 is the only LED; take it off once the chain before it is fitted, section 1), and Q703
   present or its pads 2-3 bridged (`+3V3S` live). PP1 removed.
3. Optional: a 3.3 V USB-serial adapter, RX to **TP16** (UART TX), GND to TP12, **115200 8N1**. Do not connect the
   adapter's 5 V. Nothing is sent to the board (TP15 is not read).

## 4. Build and flash

From `firmware/` (`CARGO_BUILD_JOBS=4 nice -n 10` if the PC is busy):

```
cargo fw-poc-build     # target/thumbv7em-none-eabihf/release/lykboard-poc (about 40 KB image)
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
2. At 0.55 s `LED_EN` goes high: `TP19` rises to about 4.5-5 V. About 20 ms later the first frame: the pastel wave
   on every fitted LED, and they stay on from now on. An LED that stays dark while its neighbours glow: its solder
   joints, or the chain stops there (every LED after a dead one is dark too: the data goes through each in turn).
3. First press of R1C1 (or bring a magnet to U1): the wave until the reading is 200 counts from rest, then red at once
   (the reading is the deepest yet, so it is the bottom, depth 100 %); `R1C1 ` is typed (section 1a). Any other
   fitted key: blue -> magenta -> red on its own LED as it goes down.
4. Let the key rise: red -> magenta -> blue. After 1 s at rest it fades back into the wave.
5. Every later press: blue from 6 % -> magenta -> red at the travel learned so far.
6. R1C1's LED keeps the wave through presses and the UART letter stays `L` = the key never moved 200 counts; letter
   `X` = bad baseline: see section 6.

**Keyboard:** open any text field (or `sudo evtest`, `xev`, `wev`): each press of a fitted key types its name and a
space, once, even if held. A key that types nothing is not fitted (rest below 1300: read it with vendor request
0x51) or does not drop 500 counts when pressed. `lsusb -v -d 1209:0001` lists interface 0 class 3 (HID, boot keyboard)
and interface 1 class 0xFE (DFU runtime).

**UART (TP16):** one line per 100 ms, `<raw> <rest> <bottom> <depth>% <up|down> <letter>`, for example
`1730 2048 1650 79% up R`.

| Letter | State |
|---|---|
| `S` | first 50 ms |
| `C` | baseline (500 ms) |
| `L` | learning: rest known, the travel not yet 200 counts (depth 0, no key) |
| `R` | ready: travel learned, depth and key live |
| `X` | bad baseline (railed or not still), measured again after 2 s |
| `F` | LED supply tripped by `LED_FAULT` |

`raw` is the mean of 8 scans, 0..4095; `bottom` is the farthest reading seen (equal to `rest` before any travel).
**Polarity:** if `bottom` is below `rest`, the output falls with press. Write down rest, bottom and the direction:
that answers `docs/bringup.md` B step 5 for this key (swing `|bottom - rest|` of at least 200 counts is the pass
mark; `raw` at 0 or 4095 at the bottom means clipping).

## 6. If nothing happens

First `lsusb`: `1209:0001` = the image runs (USB, clocks, flash are fine); `1209:0002` = the bootloader stayed (see
section 4); nothing = power, USB-C, U304, crystal.

| Symptom | Check (meter unless "scope") |
|---|---|
| no UART line | TP16 to adapter RX, GND TP12, 115200; the image running (`lsusb`); no line but `1209:0001` means PA9 / TP16 wiring |
| `raw` 0 or 4095, letter `X` (LEDs show the wave) | **TP23** (`+3V3S`) must be about 3.3 V: 0 V = Q703 missing and not bridged, or `SENS_OFF` high. **TP3** (`+3V3A`) and **TP2** (`+3V3`): 3.2-3.4 V. Sensor output (C101 pad on `SENSE_R1C1`, or U1 pin 2): 0.2-3.1 V, moves with a magnet. U201 pin 16 = `+3V3S`, pins 6-8 GND |
| `raw` frozen or jumping over the whole range | scope **TP11** (`SCAN_STROBE`): a pulse every 125 us, about 48 us high; no pulses = ADC / scan not running. Scope **TP9** (`MUX0_OUT`) against TP11: during the first eighth of the scan it shows the key's level; the other seven channels float (unfitted sensors) and may show anything, which does not matter. Selects **TP6 / TP7 / TP8** step through 000..111 |
| `raw` steady but never moves (letter stays `L`) | magnet missing or too far; sensor U1 orientation (SOT-23: pin 1 VDD, pin 2 OUT, pin 3 GND); R1 2.2 k / C101 22 n / C1 100 n fitted; U201 pin 13 = `SENSE_R1C1` |
| `raw` fine, LED never lights, `TP19` stays 0 V | `LED_EN` (PB8, U500 pin 3, R501 100 k pull-down): 3.3 V at U500 pin 3 after 0.55 s? If yes, U500 (pin 1 `SYS` must be about 4.5-5 V, pin 2 GND) and R500 75 k on pin 5. UART letter `F` plus `TP19` pulsing every 2 s = `LED_FAULT` (U300 pin 43 = PE13, U500 pin 4) low: a short or overload on `LED_5V` |
| `TP19` fine, nothing on **TP20** | scope TP20 (`LED_DATA5V`): a burst of about 2.6 ms every 20 ms (128 low bytes, then 912 pixel bytes, at 3.375 MHz), idle low, 0 / 5 V. Flat low: PB5 (U501 pin 2 = `LED_DATA3V3`, R503), U501 supply (`LED_5V` on pin 5) and GND (pins 1 and 3) |
| TP20 shows bursts but the first LED (T3, LED71) dark | R504 to LED71 pad 2 (scope there: same burst, 330 ohm in front); LED71 5 V (pad 3) and GND (pad 1) at the pads; LED mounted the right way up (pad 4 = DOUT); its decoupling cap present. With the plan b wire still on LED1, see section 1 |
| the chain lights up to one LED, the rest dark | the last lit LED's DOUT (pad 4) or the first dark one's DIN (pad 2), 5 V and GND; chain order is `pcb/led-chain.json` |
| wrong colours | SK6812 wants G, R, B; the encoder sends G, R, B (`steno_leds::encode`). The gradient never sends green: green while pressed means red and green are swapped (a different part order) |
| LED and UART fine, nothing typed | `lsusb -v -d 1209:0001`: interface 0 must be HID boot keyboard; focus on a text field. One key silent: its rest (request 0x51, single scans) below 1300 = treated as not fitted (sensor, R, C or mux input); rest fine but the press does not go 500 counts below it = magnet / sensor swing. Wrong characters = host keyboard layout (usages are US) |
| LED flickers or random colours | data edges (scope TP20: `docs/leds.md` timing: T0H 296 ns, T1H 889 ns, period 1481 ns); 5 V droop at `TP19` during a frame |
| board resets every few seconds | watchdog or crash loop (3 in a row = bootloader). Scope TP2 for a collapsing rail when the LED supply switches on (500 mA USB budget) |

## 7. What is NOT verified (all of it is unrun)

- Nothing ran on a board: not the clock tree, the scan, the ADC, USB, the SPI/DMA LED path, `LED_EN`, the fault pin.
- **Sensor polarity, rest level and swing** under a Jade magnet. The travel learning exists because of this;
  `min_span` (200, the calibration's own guess) and the 96 % / 92 % points are not measured.
- **Key-name typing:** `FITTED_REST`, `PRESS_DROP`, `RELEASE_DROP` and `REST_BAND` are bench guesses from the first
  board's readings, not measured per key. Typing speed (two reports per character, 125 us apart) not tried on a host.
- **USB keyboard:** the HID interface and the boot descriptor never enumerated on a host. The report is sent from its
  own task and only once a host configured the device; a blocked endpoint cannot stall the scan (not tested).
- **Mux channel mapping** (R1C1 = U201 channel X0 = select 000) comes from the generated key table; the build asserts
  it, the board is not measured. The bootloader reads the same channel at power-up.
- **Floating inputs.** The other nine muxes' outputs and U201's channels 1-7 float. The scan reads them and ignores the
  values; it cannot hang on them (it polls DMA counters, not values). They could inject charge into the ADC's shared
  sample-and-hold between the conversions of one ADC's sequence, adding offset to R1C1's reading: not measured. The
  8-scan average does not remove an offset. If `raw` looks wrong while the sensor level is right, this is the first suspect.
- **The full chain:** that 76 pixels in one 2.6 ms transfer every 20 ms leave typing and the ghost filter as they are
  on the board (host tests only; the scan loop waits during the transfer and catches up), the 116 mA estimate and
  150 mA cap against the real draw (SYS and U500 without a cell), the look of the wave at this level, and the
  `led-stb` variant's 2.2 ms with interrupts off (USB copes in theory: it NAKs while the CPU is busy).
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
- No drift tracking for R1C1's depth (LED1): a rest value that drifts during a long session shifts the depth; replug to
  re-measure. (The key-name typing does follow slow drift, section 1a.)
- Learned bottom outliers: the bottom only grows, so one spike past the real bottom raises the activation point for
  good (until replug). Not filtered beyond the 8-scan mean.
- The bootloader's key rule (R1C1 "held" if more than 600 counts from 2048): not changed, depends on the unknown rest
  level.
