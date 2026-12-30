LED_EN pin: PB8

# Key LEDs

One addressable RGB LED under each key (SK6812MINI-E class), one daisy chain, driven from the F723. On hardware so
far: the one-key image drives all 76 LEDs on the first board with the frame described under Timing; the full
firmware sends the same bytes since 2026-12-27 (**its effects and modes on the board: not seen yet**). The board side (level shifter, load switch, LED placement) is the PCB
work on branch `leds-pcb`; this file is the firmware side. Code: `leds/` (crate `steno-leds`: encoder, effects, the
ambient effects `fx.rs`, settings, no hardware), `common/src/{ledmap,ledsvc,protocol_led}.rs` (chain table, service, commands), `board/src/leds.rs`
(pins), `app/src/leds.rs` (the task), `calib/src/leds.rs` (`lykboard-calib leds`).

## Pins and wiring

| Signal | Pin | Note |
|---|---|---|
| `LED_DATA` | **PB5** = SPI1_MOSI (AF5), LQFP-100 pin 91 | to the 3.3 V to 5 V level shifter, then the chain's DIN. No SCK pin is used. |
| `LED_EN` | **PB8**, push-pull output, pin 95 | high = the high-side load switch passes VBUS to the LEDs. The switch's pull-down keeps the LEDs off whenever the pin is not driven high. PB8 was the old LED gate of the sensor-only board (`pcb/HISTORY.md`: "PB8 free"). |
| DMA | DMA2 stream 5, request channel 3 (SPI1_TX) | the ADCs use DMA2 streams 0 / 2 / 4 (`app/src/scan.rs`), untouched |

To move a pin change `LED_DATA` / `LED_EN` and the `led_pins!` macro in `board/src/leds.rs` (one place) and this table.
The chain order is `pcb/led-chain.json` (below), not code.

`LED_EN` is low: after any reset (the pin is an input with the switch's pull-down), in the bootloader (it never touches
the pin), in a panic or fault (`watchdog::crash_reset` drives it low as an output before the reset), at once on USB
suspend (`UsbEvents::suspended`, not waiting for the LED task), and until the host has configured the USB device.
The app drives it low as an output at start-up, before the 32 ms rest-sampling at boot.

## The chain: one table

`pcb/led-chain.json` (`{index, key, ref}` per LED, written by `pcb/tools/led_chain.py` on `leds-pcb`) is read by
`common/build.rs` into `LED_OF_KEY` (key to chain index, `NO_LED` for a key without one) and `LED_COUNT`. Today:
**76 LEDs, one under every key**; index 0 = T3 (nearest the data shifter), then T2, T1, R6C3, R6C2, R6C1, up to
row 5, and so on. A chain file may still leave a key out: it works and draws nothing. Without the file the table is the layout order (identity, 76). The build
fails if the file is not a clean list (indices 0..count once each, known key ids, no key twice). `STENO_LED_CHAIN_JSON`
overrides the path. Nothing else in the firmware knows the order; `lykboard-calib leds test walk` moves one white LED
along the chain (it should follow the file's order; a wrong order or a dead LED shows at once). The framebuffer holds
76 LED slots at most; only `LED_COUNT` are rendered and sent (`encode::frame_len`), the rest of the buffer stays zero
(the latch).

## Timing

SK6812 datasheet windows: T0H 300, T1H 600, T0L 900, T1L 600 ns, each +-150 ns; code period 1.25 us +-600 ns; reset
(low) at least 80 us (`steno_leds::encode::Timing::within_spec`).

The bit clock comes from the APB2 clock in `steno_common::clocks` (216 MHz / 2 = 108 MHz), never typed in:
`steno_leds::encode::pick_divisor(PCLK2_HZ)` searches the SPI divisors for the fastest that meets every window; the
build asserts the result (`board/src/leds.rs`), that embassy's baud-rate mapping would pick the same divisor, and that
the lead is at least 280 us and the latch at least 80 us at the real bit time.

| | value |
|---|---|
| SPI divisor | 32: 108 MHz / 32 = **3.375 MHz**, one SPI bit 296 ns |
| encoding | **4 SPI bits per LED bit** (`encode::SYMBOLS` = `Symbols::IN_SPEC`): `0` = `1000`, `1` = `1100` |
| result | period 1185 ns, T0H 296, T0L 889, T1H 593, T1L 593 ns: all inside the windows |
| per LED | 24 bits x 4 = 96 SPI bits = 12 bytes (G, R, B, MSB first); a colour byte is 4 SPI bytes, every SPI byte two whole LED bits, so every byte ends low |
| frame | **128 zero bytes (the lead, 303 us)**, n x 12, **54 zero bytes (the latch, 128 us)**, in one buffer (`encode::frame_len`). **76 LEDs: 1094 bytes = 2.59 ms** |

The same bytes in both images: the one-key image (`steno_poc`, `encode_frame` with `DEPTH_SYMBOLS` = `SYMBOLS` after
`LEAD_BYTES`) and the full firmware (`encode_range` in the LED task's slices) make the identical frame, tested
(`poc/tests/poc.rs::the_image_sends_the_full_firmwares_frame_bytes`, `leds/tests/leds.rs::every_encoder_gives_the_same_frame`,
`known_colour_bytes`). This is what drives all 76 LEDs cleanly on the first board (one-key image, 2026-12-27).

- **Why 4 bits:** the encoding before it, 5 bits (`10000` / `11100`, `Symbols::LONG_ONE`, period 1481 ns), had T1H
  889 ns, over the 750 ns limit; on the first board LED1 stayed dark with it (2026-12-22). Its symbols also straddled
  SPI bytes, so a late DMA byte could stretch a high pulse; with 4 bits a stall only stretches a low.
- **Why the lead:** embassy's `Spi::write` clears SPE at the start of every transfer and the data pin is undriven while
  SPE is 0. `lykboard_board::leds::hold_data_low` puts the pin's pull-down on (the board's R503 alone does not hold
  the line; `Leds::new` calls it, after the SPI constructor that sets the pull to none), and whatever the line does
  there, 303 us of low follow before the first data bit: every chip resets (280 us for WS2812B-V5 type clones, 80 us
  for the SK6812). Between two frames the line is low for latch + idle + lead, at least 431 us.
- The first frame after `LED_EN` rises waits `engine::POWER_UP_MS` (20 ms, the one-key image's wait too).

Tests: `leds/tests/leds.rs` (timing for 108 MHz and other clocks, the neighbouring divisors fail, the old encodings
fail the windows, encode and decode round trip, bit patterns, known colour bytes, one buffer with no reset-length low
inside the data, every encoder the same frame).

## Frames, and the scan

The task (`app/src/leds.rs`) runs on the same thread-mode executor as the scan, so it is built to never hold the CPU:

- every 4 ms (16 ms while off) it reads the key depths into a **peak per key**: a tap shorter than a frame still glows;
- every 16 ms (62 Hz) it renders new content: effects (gamma and brightness in 1/256 of a count) and the current cap in
  **19 slices of 4 LEDs with an `await` between them**. They were four slices of 19, "each about 10 us of CPU,
  counted, not measured"; measured on the board (2026-12-29, `lykboard-calib diag`) the task had a poll of 50 us or
  more at every tick and one of 915 us, and a scan waits for the poll to end. The tick's reading of the keyboard and
  its bookkeeping are slices of their own now, and `diag` shows the longest stretch of each kind (`passes`, the LED
  task's line); the new slices are **not measured**;
- **every 4 ms (250 Hz)** it sends one [dither](#dithering-finer-than-8-bits) step of that content: dither and encode
  in 19 slices (54 instructions per LED for the dither and 38 for the encode in the compiled code, about 7 000 for the
  frame; the board spends about two cycles on an instruction), then the **whole frame in one DMA transfer** (lead,
  LEDs, latch: 2.59 ms). The CPU is free during it. Only the work is sliced, **never the send**. When no channel of
  the content sits between two counts the ticks between content frames send the same frame again (since 2026-12-28;
  it used to send nothing then): a chain garbled by a glitch on its supply or data line is rewritten within 4 ms
  instead of 16. The tick is a
  fixed 4 ms schedule (`Timer::at`), so the 2.59 ms send does not stretch it; a tick that runs late starts the next
  at once, never a burst;
- the scan task is changed only by a relaxed atomic load per scan (`leds::scan_finished`), by one event push on an LED
  key, and by two alert hooks. Scan timing is otherwise as before: nothing is added to the ADC path, nothing touches the
  ADC DMA streams (the scanner clears only its own streams' flags, 0 / 2 / 4; the LEDs use stream 5). A slice can
  delay the next scan start by up to its length (19 slices every 4 ms for the dither and 38 more every 16 ms for the
  content, plus the two of every tick; their longest is on `diag`'s passes page, **not measured yet**).

**Why one transfer (the first board, 2026-12-27):** the full firmware used to send a frame in 25-byte pieces, one after
each scan (`sync gapped`, the default), with the line low and SPE off between pieces for at least 66 us, longer
whenever the scan or another task ran late. With all 76 LEDs fitted the first LEDs (T3, T2: chain index 0 and 1)
flickered through orange, green, light blue and white "like an activity light", while the one-key image drove the
whole chain cleanly. That is what a reset at every gap does (the analysis, not a scope trace): each piece (5 colour
bytes, 1.7 LEDs of 5-bit data) lands on LED 0 and 1 again, so T3 and T2 show a different slice of the frame every few
hundred microseconds and little reaches the rest of the chain. The old 5-bit encoding (T1H out of spec) and the
undriven pin while SPE is off at each piece's start add to it. A low inside a frame that any chip takes for a reset
breaks the chain, so there is none now.

**`sync`** (`leds set --sync gapped|free`, default `gapped`) stays as a setting (stored page and host tool unchanged)
but no longer splits the frame:

| `sync` | what it does |
|---|---|
| `gapped` (default) | the frame starts right after a scan finishes (the scan task signals after its ADC work; after 5 ms without scans it starts anyway), then goes out in one transfer over about 21 scans |
| `free` | the frame goes out in one transfer as soon as it is encoded |

The PCB side noted that SPI edges might couple into the Hall ADC readings; nobody has measured it. With one transfer
per frame at 62 Hz the edges ran during about 21 of every 128 scans; with the dither at 250 Hz the line is busy 64 %
of the time (about 82 of every 128 scans). If that shows in the readings (`lykboard-bench noise` with the LEDs on
and off), set `dither::FRAMES_PER_CONTENT` to 1 (one frame per content frame, the old 62 Hz, no dither between) or
fix the analog front end; never send in pieces.

## Power

SK6812MINI-E, OPSCO datasheet Rev 02: constant-current channels at **12 mA per colour** (section 9, the 12 mA
version of a "5 / 12 mA current version" part, no tolerance given), PWM **1.2 kHz** and static consumption **IDD 1 mA**
typical (section 10). The estimate takes **13 mA per channel** (1 mA of headroom; the datasheet's switching test runs
at IOUT 13 mA) and **1 mA per chip** at rest: 40 mA for a white LED, **76 mA for the 76 dark chips**. It is linear in the
8-bit value after gamma (the chip dims by PWM). Until 2026-12-28 it took 12 mA and 0.6 mA (a distributor listing),
about 30 mA under the datasheet at every frame: at the 120 mA cap the chain could really draw about 150 mA.

- **Cap: 120 mA** (`steno_leds::power::MAX_TOTAL_MA`, the one place; it was 250 until 2026-12-28). Over the cap the
  resting look is scaled down first and the effects only if they are over it on their own
  ([below](#brightness-curves)); colours keep their ratios. Settings can only lower the cap
  (`leds set --cap 100`); a higher value from a stored page, a host's `Set` (keymux's settings sync) or a config file
  is clamped to 120, not refused, so the rest of those settings still applies.
- Why 120: on the wireless board (rev C) the whole board runs from the BQ24075 charger's output, and its input is fixed
  at USB500 (EN2 EN1 = 0 1, R703): **450 / 475 / 500 mA** min / typ / max (TI SLUS810, electrical characteristics,
  `IINmax`). The rest of the board takes about 300 mA typical (`docs/wireless.md` 3.1: F723 at 216 MHz 99, ADCs 5, 76
  sensors 53, brain 100, plus the radio and leakage; estimated, not measured). 300 + 120 + 30 mA margin = 450 mA, the
  low end of the limit (`power::BOARD_TYPICAL_MA`, `BUDGET_MARGIN_MA`, a compile-time check). Over the limit the
  charger lets its output sag and only a fitted cell makes up the rest (battery supplement mode); **without a cell**
  nothing does, the 3.3 V rail follows it down and the MCU faults, or the charger's supplement-mode short-circuit
  protection (OUT more than 250 mV under BAT for 250 us) switches the whole board off for 60 ms. With the old 250 mA cap
  the board could ask about 550 mA: the likely reason the board reset on 2026-12-28 when the brightness was raised (no
  cell fitted, the brain up; not measured). The firmware arithmetic was checked and is not the cause
  (`leds/tests/leds.rs`). In the bootloader the LEDs are off (LED_EN is parked and held low by R501, the brain held
  off by R400) except LED1's blink in DFU mode (below), on only while the host has the bootloader configured.
- The TPS2553 load switch (R500 75 k: 314 / 352 / 397 mA) is the hardware backstop for a firmware fault; it is above the
  charger's limit, so it protects the switch and the LEDs, not the board's supply.
- **LEDs stay off until the host has configured the USB device** (the 500 mA budget exists only then; the unconfigured
  limit is 100 mA) and go off at once on suspend.
- **Bus-powered hub:** the device cannot tell whether it sits behind a bus-powered hub (whose ports give each device
  one unit load, 100 mA, unless the hub is self-powered). On such a hub use `leds off`: a cap under the dark chips'
  76 mA (`leds set --cap 40`, say) draws every frame black but keeps the chips powered. Not detected.
- An all-black frame still costs the quiescent figure (about 76 mA) while the load switch is on, so the switch goes off when the
  LEDs are disabled, idle, or suspended (a brightness edit lights them for as long as it lasts).
- **Bursts** (`steno_leds::power::Counts`, `burst_factor`): the cap holds the average, not the instant. Every chip
  turns its lit channels on together at the start of its 1.2 kHz PWM period, and the chips' oscillators drift, so now
  and then many periods start together and every lit channel draws its 13 mA at once (only the load switch's limit,
  397 mA at most, stops it). What the LEDs take above their share (`power::SHARE_MA`, 120 mA: the input limit less the
  board and the margin) then comes out of the capacitance on SYS and LED_5V (`power::RESERVE_NF`: C501, C701, C301,
  C420 and the LEDs' 100 nF, assumed 35 uF left at 5 V bias). The firmware adds that charge up per PWM period for the
  worst case (every period starting together) and scales a frame whose burst would sag SYS by more than 0.8 V
  (`power::BURST_NC`, 28 uC), with the average cap, whichever is lower. The resting steno look (short pulses) is never
  touched; a full stroke at the top brightness is ruled by the average cap (host test `a_stroke_at_the_cap`: 229 mA
  asked, scaled to 116 mA, burst 20.6 uC of 28). The capacitance and the PWM alignment are assumptions, not measured.

### Brown-outs: what the board records

The brown-out guard (`lykboard_board::pvd`, VDD under 2.85-2.99 V) records its trip as the stop reason
`brown-out guard` with the LED estimate of the frame on the wire then (`board::leds::ON_WIRE`, 2 mA steps, or "LED
supply off"). Before 2026-12-28 it reset without a record: `lykboard-calib diag` read "reset pin, software" and
"last stop none recorded", which on this firmware means exactly that guard. `lykboard-calib diag` also prints the LED
page (`Request::Diag` page 2, `steno_common::diag::DiagLeds`, since boot): frames sent, SPI errors, slow transfers
(over the wire time + 50 us: the only place a stall inside a frame could hide; timed to the DMA's transfer-complete
interrupt, `board::leds::DmaDone`) and the longest, the LED task's wake-ups after the DMA (late over 175 us, one scan period plus 50 us, since 2026-12-29: over 50 us,
the earlier mark, was passed by nearly every frame because the transfer's end falls in a scan pass; and the
longest: the time another task held the executor, with the line low, harmless), LED_EN rises, the worst frame estimate (mA), the worst burst (uC, against
the 28 uC limit), and how many content frames the cap and the burst limit scaled.

**What firmware cannot do:** a chip that loses its supply or ground for a moment (a cracked joint flexed by a key
press) garbles the data for every LED after it, and those LEDs then show whatever they decoded, at any brightness,
until the next frame (4 ms). Their current ignores the cap; only the load switch's limit (R500, 314-397 mA) bounds it,
and that plus the board is over the charger's limit without a cell: SYS sags and the guard resets the board. A larger
R500 is the only bound on that (hardware).

Worst cases from the tests: every look the engine draws (solid white on every key, every key pressed to the bottom and
held as a modifier, the Fn layer lit, Caps, game mode on every key and toggling (its flashes), analog WASD on every key and toggling (its flashes), Rocket League mode on every key and toggling, the calibration blink and run, the depth view, the test pattern, the DFU
alert) at the top brightness and at an unclamped 255 stays at or under 120 mA after the cap, frame after frame
(`the_brightest_frames_at_the_top_stay_under_the_cap`). The cap factor is in 256ths, so a frame far over the cap may
land up to about 20 % under it.

## What the LEDs show

Lowest priority first; higher rows draw over lower ones.

| | |
|---|---|
| mode base | `reactive` (default): the profile colour dim; `solid`: steady at about 60 %; `breathe`: breathing, 4 s; `dark`: nothing; `wave`, `aurora`, `ripple`: pastel ambient effects over the whole board (below), not the profile colour |
| profile colour | slot 0 gaming **red-orange** `ff1800`, 1 typing **blue** `006eff`, 2 steno **green** `00ff46`, 3 raw **white** `ffffff` (a stored page that still has the old practice purple `aa00ff` in slot 3 loads as white) |
| steno, brain not answering | the colour breathes (steady once the link is up; nothing special without `brain`) |
| steno profile | **instead of the mode base**: only the steno keys lit, in the steno overlay's colours, the stroke bright ([below](#steno-look)) |
| layer held | keys that do something on the layer light in the layer colour, the others dim to half: Fn cyan `00c8ff`, mouse magenta `ff00c8`, nav yellow `ffd200`, no-home-row-mods light green `78ff78`, command orange `ff5a00` |
| special keys of the layer | a key that does something on the layer and is one of these gets its own colour, a little brighter (about 60 % against 43 % for plain layer keys): **Caps Lock** (Fn+Esc) amber `ffaa00`, **F12** (Fn+top-right) lime `beff00`, **game mode** (Fn+top-left) **bright pink `ff0096` while game mode is on, dim white `5a5a5a` while it is off** (full level, not 60 %: the key says the state, not only where it is), **analog WASD** (Fn+G) the same way: **bright gold `ffc800` while the gaming profile's analog WASD is on (the only WASD mode that runs; shown the same in every profile), bright purple `7800ff` in Rocket League mode, dim white `5a5a5a` while it is off**, **knob keys** (volume, brightness, LED brightness, scroll) violet `c800ff`, **a key that switches profile** the colour of the profile it goes to (so blue for the base key, green for steno), and **Space** while Fn is held, in raw's colour (Fn + Space is the raw profile's gesture, read from the physical keys, so no keymap lists it). `steno_leds::engine::Hints`, filled by `ledsvc::roles` from the keymap on the layers that are on |
| Caps Lock (host's LED report) | the key that toggles it, Esc (Fn+Esc), amber `ff7800` on every layer. The firmware has the host's LED state (the keyboard LED output report, Caps and Num Lock bits), so this needs nothing new |
| game mode on | **R1C1 only** (the game mode key, top-left; `ledmap::GAME_KEY`): steady pink `ff0096` at the Caps indicator's level (200 of 255, effects brightness, so it shows in `dark` mode and at the dimmest setting), on every layer, profile and look: solid, reactive, breathe, dark, the ambient modes, the steno look, under the rescue light and during a brightness edit (the meter is on R5). In the depth view it shows while R1C1 is at rest; pressed, the key shows its travel like the others. Off: nothing, the key looks as it would without the feature. Pink, not the gaming profile's red-orange `ff1800`: in gaming the whole board is that red, so a red indicator would vanish into it; the pink's blue channel is what no profile background has (typing blue has no red, gaming red no blue). Effective game mode, one colour whichever way it came on: the key (Fn+top-left), keymux's game window (profile switch to gaming) or keymux's background flag in steno or raw (0x6E); `ProfileService::game_mode`. Manual and automatic are not told apart: a dimmer pink for automatic would be hard to tell from the normal one at low brightness, and it changes nothing about what the keys do |
| analog WASD on | **the WASD keys of the gaming profile that are on the gamepad** (only its mode runs) (`Extras::wasd`, W A S D unless `wasd set --keys` moved them, without the keys the map puts on `none`; `ledsvc::wasd_pad_mask`; all four with `stick` and `racing`): steady gold `ffc800` at the Caps indicator's level (200 of 255, effects brightness), while the gaming profile is active on every layer and look, like the game mode indicator; in typing, steno and raw only while a layer with Fn+G on it is held (the Fn layer: a preview of gaming's mode, so it can be seen and changed from there; `steno_leds::engine::wasd_shown`), never in their normal view, other layers, depth view or rescue light: solid, reactive, breathe, dark, the ambient modes, the steno look, under the rescue light and during a brightness edit; held Fn too (the four keys stay gold, G says on or off). Pressed, a key glows over its gold as any key does; in the depth view the keys show gold at rest and their travel (what the stick reads) when pushed. Off: nothing, the keys look as they would without the feature. Gold because it is none of the profile backgrounds and not the game pink: against the gaming red-orange `ff1800` it has the green, against typing blue and steno green the red, against raw white no blue; it is also far greener than the Caps amber on R4C1 next to A. The one colour it shares is the nav layer's yellow (`ffd200`), only while nav is held. Gaming only: switching from gaming with it on to typing shows the keys plain at once, and back gold at once, without a flash |
| Rocket League mode | **A and D only** (the map `rocket` in analog mode: A and D steer on the stick, W and S type; the third step of Fn+G: off -> analog -> Rocket League -> off): steady purple `7800ff` (`ROCKET_ON`, 200 of 255 like the other indicators) instead of the gold, in gaming on every layer and look, in the depth view at rest, under the rescue light (in another profile only with Fn held, as the gold); W and S are not lit by it (they look as with WASD digital). Held Fn, G is bright purple (`HINT_ROCKET`). The owner's rule, in gaming in every look (and on the Fn layer of every profile): the plain gamepad colours W A S D gold, Rocket League mode only A and D purple, WASD digital (game mode without the pad) no WASD colour at all. Purple because it is not the gold, not the game pink and no profile background: against gaming red-orange it has the blue, against typing blue `006eff` the red and no green, against steno green and raw white no green. Nearest colour: the knob keys' violet `c800ff`, only on the F row while Fn is held. `steno_leds::engine::Inputs::wasd_rocket` |
| WASD mode changed (each Fn+G) | **the four WASD keys**, a confirmation: on (to the analog stick), two gold pulses (100 ms lit, 80 ms dark, twice, 360 ms); off, one white flash (240 ms), the four together. Over their glow and the hints, under the alerts, tests and a running calibration; never longer than 400 ms and blocks nothing. Rocket League mode on (the Fn+G after the analog stick): A and D pulse purple twice (the same timing, `rocket_flash`; W and S go plain at once); off (the Fn+G after it): A and D one white flash. Held Fn, G shows the gaming profile's mode in any profile: dim white off, gold analog, purple Rocket League. Every Fn+G shows its step on the next frame, no waiting. A change of the gaming profile's mode flashes (Fn+G, `wasd toggle`, `wasd set gaming`, keymux's host WASD) where the indicator shows: in gaming, and on the Fn layer of any profile (a Fn+G in typing or steno flashes on the Fn layer; without Fn outside gaming nothing shows, and letting Fn go ends the flash with the preview); a profile switch does not flash (the state shows or hides steady), nor the state at power-up. `steno_leds::engine::wasd_flash` |
| game mode changes | **R1C1 only**, a confirmation: on, two pink pulses (100 ms lit, 80 ms dark, twice, 360 ms); off, one white flash (240 ms). Over the key's glow and its Fn hint, under the alerts, tests and a running calibration; never longer than 400 ms and blocks nothing (the key acts at once, the flash is only drawn). Any change flashes, keymux's following a game window too; not the state at power-up. `steno_leds::engine::game_flash` |
| key glow | **depth-proportional**: instant on press, brightness follows the calibrated travel, fading tail of about 350 ms after release; below 2.5 % travel nothing (rest noise) |
| modifier held | a plain modifier key that is down (Shift, Ctrl, Alt, Super, and A S D F on the Fn layer) turns **white** at full level |
| calibration needed (no valid page) | **T3 only** (right inner thumb, LED1; `ledmap::CAL_KEY`), the rest of the board shows the normal mode: once the LEDs are up after power-up, plug-in or `calib reset`, **5 rounds of two bright amber blinks every 2 s** (at the alert brightness floor), then a **soft amber pulse** (1.6 s up and down every 4 s, level 70 of 255 at the normal brightness) for as long as there is no page. A suspend or an idle fade does not restart the bright rounds. `steno_leds::engine::cal_look` |
| calibrating | every key red until its press is done, then green |
| error | whole board red, 4 Hz, 3 s: scan failure (all keys released), a failed flash write |
| bootloader request (Fn+B, `calib bootloader`) | white / blue at 8 Hz for the 45 ms before the reboot (about one frame; the reset drops `LED_EN`; then the bootloader's own blink, below) |
| test pattern | whole board, 15 s, `leds test` |
| brightness edit (a `knob:ledup` / `leddown` key held, or a brighter / dimmer key, and about 1.4 s after) | the edited brightness is what shows, whatever would hide it: LEDs switched off, idle-faded or in `dark` mode light up (dark mode as `solid`, the profile colour) and go back afterwards; the rescue light stands back. **The meter** ([below](#brightness-knob)) covers row R5. Alerts, test patterns, the depth view and a running calibration still cover the board. A key press wakes idle-faded LEDs as always, so after an edit they stay on for the idle time |
| end of the brightness range | **T3 only**: blinks towards dark while a knob key pushes past the limit ([below](#brightness-knob)); over the calibration-needed pulse |
| board being updated | **T3 only**, over everything on it: magenta / black at 4 Hz (brightness 160 at least) while the brain is updated or recovered over the link (`brain flash`, `brain recover`, a dictionary or lexicon push; stops on the end, an abort, a failed step, ROM exit, or 10 s after an abandoned session), and from the DFU alert to the reset (about 45 ms, so only the magenta half shows). Switched-off LEDs and an unconfigured or suspended USB still keep it dark. In DFU mode the bootloader blinks T3 magenta / black at 4 Hz itself (configured and awake USB only, the rest dark, solid through a sector erase; `dfu::Blink`; a bootloader flashed before 2026-12-29 drives no LEDs) |
| rescue light (Fn tapped twice, pressed again and held) | replaces the mode base, steno look and depth view: the Fn layer's keys in their usual colours, the LED keys white, the rest dark, at no less than brightness 96 (`engine::RESCUE_BRIGHTNESS`), with the LEDs off, in `dark` mode or idle too. Letting go shows what was there; no setting changes and nothing is saved. Still needs a configured, awake USB (off the cable: the power tier allowing LEDs) and stays under the current cap. About 116 mA estimated (at the cap), 76 mA of it the 76 chips at rest (78 mA in raw, which has no Fn layer keys to show). While held, LEDs on / off switches the LEDs visibly back on (at 96 at least), and that stays. A brightness edit (below) takes precedence: the rescue light stands back and nothing is raised or switched. The Fn taps count as key activity, so idle-faded LEDs are awake afterwards |

Alerts, calibration states, test patterns and the depth view are drawn at a brightness of at least 160 so they show at
low settings.

### Brightness knob

The range is 24 to 192 (`LedConfig::MIN_BRIGHTNESS`, `MAX_BRIGHTNESS`): no brightness is off, only the on / off key
and `leds off` are. At 24 a full channel is 1.4 counts (dithered as 1.5): dim, plainly lit. A lower value from a host
or a config is raised to 24; a stored page with brightness 0 (older firmware) loads switched off.

- **Meter:** R5C1 to R5C13 (left to right) show the knob's position between 24 (0 %) and 192 (100 %). Keys
  left of the fill point are full, keys right of it dark, the one it falls in at the fractional part, perceptually
  (74 %: nine keys full, the tenth at 62 %, three dark), dithered. Each knob has its own colour, whatever the profile,
  mode or steno look (`knob_ui::METER_COLOURS`): LED brightness warm white `ffb46e`, volume cyan `00c8ff`,
  microphone (volume with Shift) magenta `ff00aa`, display brightness amber `ff7800`. It is drawn at the effects'
  level (96 at least) and counts as an effect: the resting look makes room for it. Its keys take at most what the cap
  leaves over the rest of the frame, or half the drive current, whichever is more, so the resting look stays visible
  under it. It stays 1 s after the last change, then fades over 0.4 s.
- **The PC's knobs:** with keymux running (tag-team `HOST_LEVELS`, `docs/board-sync.md`), the volume, microphone and
  display brightness knobs show the PC's level the same way (0-100 %; muted: the bar at a third, dim). keymux sends
  the levels when one changes and every second; a level older than 3 s is not shown, so without keymux those knobs
  show no meter (never a guessed level). They light nothing that is off.
- **At an end:** while an LED knob key is held against the limit it pushes into (192 or 24), T3 blinks: about 0.7 s a blink down to
  half for a light press, 0.14 s down to dark for a deep one.

### Brightness curves

The setting (24-192) is the knob's **position**, not a light level. Two curves turn it into light (owner, 2026-12-29:
"even on max brightness it's still dim and doesn't put the keys on bright because of the effects"):

| | what | full level |
|---|---|---|
| **base** | the resting look: the profile colour, the steno idle tints, the ambient modes, the dimmed keys under a layer | the brightest the current cap allows for that look (`Engine::base_top`, `power::top_level`) |
| **effects** | key glow and held modifiers, the steno stroke, a layer's keys and their hints, Caps Lock, the calibration and update blinks, the meters, alerts, test patterns, the depth view, the rescue light | level 255 |

A curve is a knee `AT:LEVEL` in percent: a straight line from the floor (position 0 %: base level 24, effects 40) to
`LEVEL` % of full at `AT` % of the range, then another to full at the top. Defaults: **base `50:40`**, **effects
`50:100`**, which gives four regions:

| position | base | effects |
|---|---|---|
| top (192) | full: as much as the cap allows | full |
| upper half | falls to 40 % | full |
| lower half | falls | fall with it |
| bottom (24) | very dim, lit | very dim, still brighter than the base |

The percentages are of the perceptual scale (gamma 2.2 follows). The effects are never under the base. A key part of
the way down, or a fading tail, sits between the two levels by its glow. Set with `leds set --base-curve 50:40
--effect-curve 50:100` (AT 1-99, LEVEL 0-100), `base_curve` / `effect_curve` in a config file; saved with the LED
settings.

**The cap** (`power::split16`): the engine keeps, for every LED, what of it is the resting look. A frame over the cap
is scaled in two parts: the base first, down to a quarter of the light it would have alone (`power::BASE_KEEPS`, about
half as bright to the eye), then the effects (what a press adds over the base). So a pressed key is always brighter than
a resting one and typing never blinks the board dark. The cost: the chips alone take 76 of the 120 mA, so **the resting
look dips while keys are pressed**, and several keys at once share what is left. The burst limit is checked on the
result, as before, and scales the whole frame if it has to.

### Ambient modes: `wave`, `aurora`, `ripple`

Three base modes that light the board from each LED's **place on it** instead of the profile colour
(`steno_leds::fx`, called from `engine::ambient`). The places are `LED_POS` (`common/src/ledmap.rs`), generated by
`common/build.rs` from the `x`, `y` (mm) of `pcb/led-chain.json` (or the key's place in `pcb/layout.json` when the chain
file has none), in tenths of a millimetre; nothing is typed in by hand.

| mode | looks like |
|---|---|
| `wave` | one pastel hue band drifting right to left across the board, a diagonal lean; once round the colour wheel in 12 s at any key, about three quarters of the wheel across the board at once; steady brightness (level 160 of 255, like `solid`) |
| `aurora` | drifting pastel clouds: three slow sines over x, y and time that bend each other (a domain warp, so the shapes flow rather than slide), the palette drifting round the wheel in 40 s, and a gentle brightness swell from about two thirds to full (level 180); every period 11-40 s |
| `ripple` | the wave, dimmer (level 110), and every key press starts a soft ring (the opposite colour of the wheel, level 220) that grows from that key at 150 mm/s and fades over 1.6 s; up to 8 rings at once |

- **Pastel:** every colour is three cosines 120 degrees apart around a high base (`fx::pastel`): saturation 41-50 %
  (the tests hold 35-55 % at every LED, every frame), the dimmest channel never under 45 % of the brightest, so no
  LED is ever black and there are no dark gaps.
- **Smooth:** at full scale a channel moves at most 1 (wave) or 3 (aurora) of 255 per 16 ms frame; on the wire
  (default brightness, gamma) at most 2 (tested over 16 s).
- **Cost:** integer maths only, a 257-entry sine table built at compile time, a few lookups and multiplies per LED
  (an integer square root per LED and live ring in `ripple`), no allocation; it runs in the existing render slices.
- Key glow, layer colours, Caps Lock, modifiers, calibration, alerts and the depth view draw over them as over any
  base; the brightness, gamma, idle and the current cap apply as always.
- **Pick one:** `lykboard-calib leds set --mode aurora` (then `leds save` to keep it), or Fn + `'` to step through all
  seven. The default stays `reactive`.
- A firmware from before these modes refuses mode 4-6 in `leds set` (`BadArgument`), and reads a stored page with one
  of them as no page (LED defaults; the other pages are untouched).

### Steno look

In the steno profile (slot 2), with or without the brain, `steno_leds::steno_look` replaces the mode's base. It is on by
default: `leds set --steno-look off` gives the steno slot the mode again. The other profiles are not touched.

Colours: keymux's steno overlay (`keymux overlay`, the diagram on the screen), from one table that cites its source,
`steno_look::OVERLAY_SRGB` = keymux `src/overlay/render.rs` lines 149-152 (`Theme::default`, main 4dfeb50; Lapwing
Lab's palette). Groups as the overlay draws them; `ə` in the left hand's colour as in the owner's keymux config
(`extra_colors: {"ə": Left}`).

| keys | overlay colour | LED colour (`PALETTE`) | at rest | in the stroke |
|---|---|---|---|---|
| `S- T- K- P- W- H- R-`, `ə` (Q) | amber `e8a24a` | `dca45d` | level 56 of 255 (22 %) before the brightness | the colour at the full level |
| `A O E U` | blue `5b9bd5` | `6699c7` | level 56 | full |
| `-F` to `-Z` | purple `a07ad8` | `9b7dc8` | level 56 | full |
| `*` (Y, H), `+` (T, G) | green `6fae7e` | `78aa84` | level 56 | full |
| `#` (number row, Z) | green | `78aa84` | level 44 | full |
| every other key | | | **off** | off |

- **sRGB to the LEDs:** the values already mean the same light on both (the LED path applies gamma 2.2, a screen
  sRGB's curve), but the LED's primaries are purer than a screen's, so each colour is mixed 20 % towards its own grey
  (`steno_look::DESATURATE`, Rec. 709 luma). An estimate, not compared side by side with the screen. A theme file
  (`overlay-theme.ron`, matugen) recolours the overlay on the screen; the board keeps the built-in palette.
- The steno slot's colour setting is not used by the look (it stays the steno profile key's hint colour and the
  steno slot's colour with the look off).
- **Which keys:** every key the capture's map (`StenoMap::LYK`) gives a stroke bit, grouped by the bit
  (`steno_hands::lights::steno_keys`). No list of positions of its own.
- **Levels:** the number keys are the largest group and are dimmer. At rest the keys sit at a few counts of the 8-bit
  PWM; the [dither](#dithering-finer-than-8-bits) keeps their hue there (8 bits alone round a dim amber to grey).
- **Stroke:** every steno key down from the first until all are up, read every 4 ms; a key that came up again stays
  lit. When the last key is up the stroke stays for 80 ms and fades to rest over 220 ms; a new stroke cancels that. It
  shows the physical keys: with depth strokes on (off by default) the engine may count a different set.
- **No depth glow and no modifier white** here: a key is either in the stroke or not.
- **Draws over it:** the Fn (or another) layer's hints (the other steno keys drop to half, no stroke is shown while a
  layer is held), Caps Lock on Esc, calibration needed and running, alerts, test patterns, the depth view.
- **Brain not answering:** the resting keys breathe (half to one and a half times their level).
- Brightness, LEDs off, idle, USB state and the current cap apply as ever. A resting key never rounds to dark while the
  brightness is above 0 (at the cap with most of the board white it is scaled down with everything else).

### Depth view (optional, off by default)

A diagnostic look that replaces the profile and layer colours, the Caps Lock and modifier colours, the key glow and the
calibration-needed indicator on T3: **every key shows its own travel**, red at rest blending linearly to green at the bottom
(`steno_leds::engine::depth_colour`; red plus green is always 255, so a key with a depth is never dark). The depth is
the one the LED task already samples for the glow: the calibrated travel the scan computes (`Shared::distance`,
thousandths), as a peak since the last frame, below 2.5 % read as rest; no tail, so a key that comes up is red in the
next frame. **Keys without a usable depth show dim blue `00006e`** (a colour the travel never shows): a key on the
key with no calibration page that has not learned its travel yet (or never will: its power-up rest is not credible,
`common/src/learn.rs`), or a key whose sensor calibration marked disabled. A key that has learned its travel without a
calibration shows its depth like a calibrated one. Calibration
while it runs (red / green per key), alerts and test patterns still draw over it.

It lights the LEDs whatever the brightness and the idle limit say (like an alert; any brightness under 160 is raised to
160), but the master switch, the USB state and the current cap rule it as always. Frame rate, slices and cap are the
same code path. It is **not a setting**: RAM only, off at power-up, never in the stored page (`leds save` does not keep
it, `leds defaults` does not turn it off), and turning it on or off changes no setting, so leaving it shows exactly what
would have shown without it (glow tails included: tested frame for frame).

Switch it with `lykboard-calib leds depth on | off`, or bind the keymap action `led:depth` (a toggle) to a key with
`lykboard-calib keymap set` (no key has it by default: no Fn slot near the LED keys is free). `leds get` shows
`depth view on | off`.
Idle: after `idle` minutes (default 10) without a key the LEDs fade out over 0.6 s and the switch goes off; any key
wakes them (fade in, first frame 20 ms after `LED_EN` rises). `idle 0` = never.

The brightness setting is the knob's position, 24-192, default 160 ([brightness curves](#brightness-curves)); the light
follows a perceptual scale (gamma 2.2). A stored page or a host asking for more than 192 gets 192. Every look (the modes, the ambient effects, the steno look, alerts) draws with the
clamped brightness.

**How a colour dims** (`gamma::scale_lit16`, since 2026-12-28): the look's colour is gamma-corrected first and then
scaled as a whole by the brightness in linear light, at 2^24 precision, and kept in 1/256 of a count (`Rgb16`); the
dither shows it in quarter counts. The gamma is a power law, so every channel keeps its share: a colour keeps its hue
at every brightness, each channel's average within an eighth of a count of the exact value (8 bits alone: half a
count; `the_dithered_colour_keeps_its_hue`). The old path scaled the 8-bit value first and then sent each channel
through the gamma table on its own, lifting any channel that rounded to 0 to 1: a dim red-orange (`ff1800`) turned
orange, a dim blue went cyan. A lit colour never goes dark while the brightness is not 0 (a level inside the engine; the setting is never under 24): below one count on its
strongest channel the colour is held at its dimmest step, the strongest channel at one steady count and the others at
their share of it (rounded to 8 bits that is the old rule: the strongest at 1, any with half its share at 1). The cap
then scales the whole frame in 1/65536 (`power::FULL`).

**Smooth changes:** the brightness the frames show glides to the setting (`engine::GLIDE_MS`, 80 ms time constant), in
1/256 steps of the scale, so the knob's steps and a jump from a host read as one ramp. The knob (Fn+U / Fn+I,
`knob:leddown` / `ledup`) moves the setting in fine steps of 4 (`LedConfig::KNOB_STEP`: 42 from the bottom to the top): a
light press is one step, held deep it repeats up to 28 a second (about 1.5 s for the whole sweep; the knob's usual
depth curve and spin-up, `knob set led ...` tunes it), and it stops at 24 and at the top the cap allows (192 at most). The key actions `led:up` /
`led:down` still step by 24 (`BRIGHTNESS_STEP`). The glide works in 1/256 steps of the scale and the light follows
in quarter counts ([dithering](#dithering-finer-than-8-bits)), so the dim end of the sweep changes in about four times
as many steps as before: holding the knob from 8 to the top, a dim key's largest change in one frame is 20-25 % of its
light against 50-100 % with 8 bits (`the_dithered_knob_ramp_is_finer_at_the_dim_end`; the largest is at the floor,
one count to one and a quarter).

### Dithering (finer than 8 bits)

2026-12-28 (owner): "the LED brightness still kinda steps: are we not using power input but actually editing the
colour? I would prefer we actually manipulate the input power if we can."

**There is no hardware brightness control on this board.** What exists:

| | what it does | dims the LEDs? |
|---|---|---|
| SK6812MINI-E channels | constant-current drivers, 12 mA each (the part comes as a 5 mA or a 12 mA version: fixed at manufacture), switched by an **8-bit PWM** per channel (the repo's datasheet notes, `../../docs/leds.md` 0 and 5.3: 4 kHz) | only through the PWM value |
| the chip's protocol | 24 bits per LED: G, R, B, nothing else (`encode.rs`); no global brightness or current field (an APA102 has a 5-bit one; the SK6812 has none) | no |
| `LED_EN` (PB8) -> TPS2553 load switch U500 | on or off, soft start 0.2-1.5 ms into a 47 uF reservoir (`../../docs/leds.md` 3) | no: switching it off resets every chip (their data is lost), and the soft start and reservoir make it far too slow to pulse |
| R500 75 k on the switch's ILIM | the switch's **protection** limit, 314 / 352 / 397 mA for the whole chain | no: a fault limit, not a drive current; a lower limit would only make the rail sag |

So the colour value is the LED's power input: the PWM duty is the only handle the chips have, and the firmware already
sets it from the brightness in linear light (`scale_lit16`). What made the steps is that 8 bits are coarse at the
bottom: the steno look's resting keys and the `reactive` base sit at 1-6 counts, where one count is 15-100 % of the
light.

**Temporal dithering** (`steno_leds::dither`) adds two bits below the count: each channel of each LED shows `n` or
`n + 1` from frame to frame, an accumulator carrying the remainder (first-order error diffusion), so the average is the
value in quarter counts: **10 effective bits**.

| | value |
|---|---|
| dithered frames | **250 Hz** (one every 4 ms; a frame is 2.59 ms on the wire, 1.4 ms left for the slices) |
| content (effects, glide, keys) | 62 Hz as before (every 4th frame) |
| resolution | quarter counts (2 bits): 10 bits per channel |
| slowest flicker it adds | **62.5 Hz** (a quarter or three quarters; a half is 125 Hz), one count deep, above the flicker fusion of a dim light; 3 bits would add 31 Hz, visible on dim keys, so it is 2 |
| the floor | the dimmest step is one **steady** count on the strongest channel: no LED blinks between dark and lit |
| phases | every LED starts at its own phase (3 x chain index + channel, mod 4), so keys of one colour do not step together |
| hue | each channel's average within 1/8 count of the exact value |
| CPU | about 7 000 instructions a frame for the dither and the encode, in 19 slices (from the compiled code; about two cycles each on the board: some 65 us, 1.6 % of the core at 250 Hz; not measured) |
| RAM | the task's state grows by the 456-byte content frame, the 228-byte accumulators and the 228-byte wire frame (task pool 1 768 bytes) |

**The cap with the dither:** a dithered frame can show each lit channel one count above its average, so the cap counts
that (`power::factor16`): a frame whose brightest dithered frame is under the cap is not scaled; one over it is
scaled so that its average is under the cap less one count per lit channel, so **every** frame on the wire stays under
120 mA (tested frame by frame, `the_cap_holds_for_every_dithered_frame`). With every key white at the top that leaves
about 109 mA on average.

## Settings

| setting | default | note |
|---|---|---|
| enabled | on | master switch; off = switch low |
| brightness | 160 | 24-192 (clamped): the knob's position |
| base curve | 50:40 | [brightness curves](#brightness-curves) |
| effect curve | 50:100 | |
| mode | reactive | solid, reactive, breathe, dark, wave, aurora, ripple |
| colours | per profile, above | RGB, 4 slots |
| steno look | on | the steno profile shows the [steno look](#steno-look) instead of the mode |
| idle minutes | 10 | 0 = never |
| cap mA | 120 | at most 120 (more is clamped) |
| sync | gapped | gapped, free |

Held in RAM, changed live, **saved only by `leds save`** (the LED keys do not save, so a held brightness key writes no flash). Fn+U / Fn+I are
analog knob keys by default (`knob:leddown` / `ledup`, `hid-profiles.md`; fine steps of 4, above); `led:up` / `led:down` still work as actions (steps of 24). Stored as a 32-byte page (`"STLD"`,
version, fields, four colours, the two curves in bytes 24..28 (zero in an older page: the defaults), CRC-32; the steno look is bit 1 of the flags byte, set = off, so an older page has it on and older firmware ignores it) in the settings image (`common/src/store.rs`): a **trailer after the keymap page,
outside the body CRC**, its length in header bytes 19-20 (reserved before). The image version stays 1, so the bootloader
and firmware from before the LEDs read the image exactly as before and ignore the trailer (tested:
`common/tests/store.rs::the_led_page_is_invisible_to_a_reader_from_before_it`); the sector still holds one image
(12 752 bytes of 16 384). A page that fails its CRC, a wrong version or a value out of range gives the defaults without
touching the other pages. The A/B sectors work as for calibration and profiles (the newest valid image wins; saving the
same settings writes nothing). Going back to older firmware: it ignores the LED page, but a keymap page that holds an LED
key binding (written by a `profile save` with these defaults) does not decode there and that slot returns to its defaults.

## Keys (default profiles, Fn layer, every slot)

No existing binding changed: these four keys had no Fn binding (their Fn legend in `pcb/layout.json` is empty).

| keys | does |
|---|---|
| Fn + U | brightness down (steps of 24) |
| Fn + I | brightness up |
| Fn + `'` | next mode (solid, reactive, breathe, dark, wave, aurora, ripple) |
| Fn + `` ` `` | LEDs on / off |

Action `led:toggle`, `led:up`, `led:down`, `led:mode`, `led:depth` (the depth view on / off; not bound by default) in
`lykboard-calib keymap set` (kind 20, 4 bytes, argument = code 0-4; code 4 is new, a firmware from before it refuses the
binding with `BadAction`). In steno they work the same: the capture sits in
the base layer, under Fn (`hands/tests/layer_stack.rs`). Tests: `hands/tests/led_keys.rs` (every slot, with and without a brain, no
existing binding changed, nothing typed, once per press), `hands/tests/{profile_keys,parity}.rs` unchanged and passing.

## Host commands

Vendor HID, protocol 6 addition, `0xC0-0xCF` (`common/src/protocol_led.rs`; `0xC6-0xCF` answer `UnknownCommand`; a
firmware without LEDs answers `UnknownCommand` to all of them, which is how a tool finds out). The protocol number stays
6; see `hid-profiles.md`.

| cmd | request | answer |
|---|---|---|
| `0xC0` Get | none | settings + state |
| `0xC1` Set | `[1]` field mask (bit 0 enabled, 1 brightness, 2 mode, 3 idle, 4 sync, 5 cap, 6 colours, 7 steno look; a firmware from before it refuses bit 7 with `BadArgument`), then the values in the answer's layout; `[9]` colour slot mask | settings + state; `BadArgument` with the byte as detail |
| `0xC2` Save | none | ack; `FlashError` if the write failed |
| `0xC3` Test | `[1]` pattern: 0 chain walk, 1 colours, 0xFF stop | ack |
| `0xC4` Defaults | none | settings + state (RAM only) |
| `0xC5` DepthView | `[1]` 1 on, 0 off | settings + state; `BadArgument` (byte 1) for anything else |

Settings layout (request and answer): `[2]` enabled, `[3]` brightness, `[4]` mode, `[5]` idle minutes, `[6]` sync,
`[7..9]` cap mA, `[10..22]` four RGB colours, `[28]` steno look (**0 on, 1 off**), `[29..33]` base and effect curve (AT, LEVEL each; in a `Set` an AT of 0 leaves that curve as it is, so an older host changes nothing; no mask bit). Answer extras: `[22]` flags (1 LED_EN high, 2 frames going out, 4 test,
8 USB configured, 16 unsaved, 32 depth view on), `[23..25]` estimated mA of the last frame, `[25..27]` cap factor (256 = none), `[27]` slot
shown.

```
lykboard-calib leds get                     settings and state
lykboard-calib leds on | off
lykboard-calib leds set --brightness 120 --mode breathe --idle 5 --color steno=00ff40
lykboard-calib leds set --mode wave            or aurora, ripple (ambient modes, above)
lykboard-calib leds set --base-curve 50:30     the resting look dimmer in the middle (brightness curves, above)
lykboard-calib leds set --steno-look off       the steno profile shows the mode like the others
lykboard-calib leds set --sync free --cap 100
lykboard-calib leds save
lykboard-calib leds defaults
lykboard-calib leds test walk | colors | stop
lykboard-calib leds depth on | off          every key shows its travel (RAM only)
```

## Tests

`cargo test -p steno-leds` (`tests/dither.rs`: the quarter-count grid and the peak, the error under one count for steady
and gliding values, exact every four frames, the average light never falls as the setting rises and has at least twice
the steps of 8 bits, hue within 1/8 count, the floor steady and lit, every dithered frame under the cap at every cap,
the frame timing; `tests/leds.rs`: the knob ramp from the dim end; and the rest, 59 before: gamma, timing, encoder, power, settings page, effects, fades, idle, alerts, test
patterns, USB gating; depth view: colour endpoints, clamping, never dark, the no-data colour, lit at brightness 0 and
idle but not when switched off, the cap, what still draws over it, leaving it gives back the same frames; ambient
modes, `tests/fx.rs` and the end of `tests/leds.rs`: the sine table, the pastel band at every hue, wave and aurora
deterministic, pastel, never dark and bounded frame to frame, the wave travels, a ripple starts at its key and grows,
presses start no ring in other modes, every mode survives the page),
`-p steno-common` (`tests/{ledsvc,protocol_led,store}.rs`: chain table, LED positions, roles from layers, requests, tap shorter than a
frame, store trailer and old-reader compatibility, the depth view toggle and command), `-p steno-hands --test led_keys --test led_steno` (the steno look through the service),
`-p lykboard-calib` (parsing, end to end against the service, an old firmware named).

## Not verified (all of it, on hardware)

- **SPI timing on a scope**: that SPI1 at 3.375 MHz gives the pulses above on the shifter's output, the pin speed
  (`Medium`) and the level shifter's edges (the one-key image's clean chain on the first board says they work; no scope
  trace yet).
- **The full firmware's frames on the board**: the same bytes as the one-key image (tested on the host), but sent from
  the LED task while the scan's ADC DMA (DMA2 streams 0 / 2 / 4, very high priority) runs; the image's scan loop waits
  for its transfer instead. A late DMA byte only stretches a low (every SPI byte ends low).
- Power-on and reset states: LED_EN low through reset, the first frame after `LED_EN` rises (20 ms, the one-key image's wait),
  the load switch's rise time and inrush on VBUS.
- **EMI on the sensors**: whether either `sync` mode changes the Hall readings (compare `lykboard-bench noise` with LEDs
  off and `leds test colors`); the scan's cost with the LED task running (PE10 pulse period, `scan_ns_measured`).
- The current figures (13 mA per channel, 1 mA quiescent, from the datasheet's typical values), the 120 mA cap against
  the real draw of the board and the charger's 450 mA floor (measure the SYS current with the LEDs at the cap and no
  cell), behaviour on a bus-powered hub. The burst model: whether the chips' PWM periods line up at all, the
  capacitance left on SYS and LED_5V, and how far SYS really sags (scope TP21 SYS while typing at the cap).
- That the LED task's slices keep the scan on time.
- **The dither on the board:** whether 62.5 Hz components one count deep are invisible through the caps (in a dark
  room, in peripheral vision, with the eyes moving), whether 250 Hz frames keep the chain clean and the scan on time
  (`lykboard-calib diag`: late scans; the slices' CPU is estimated from the compiled code, not measured), and whether
  the SPI line busy 64 % of the time shows in the sensor noise.
- The steno look on the board: whether the overlay's colours read the same through the keycaps as on the screen
  (the 20 % desaturation is a guess), whether the groups are told apart at rest, the fade timing.
  Its render cost: host release build, 76 LEDs with every steno key in the stroke, 1.5 us a frame against 1.0 us for
  `reactive`; on the F723 not measured (estimated a few microseconds more per render slice).
- The effects' look: brightness steps, gamma, colours next to the printed legends; whether the ambient modes read as
  pastel through the keycaps and whether `ripple`'s rings are visible at the default brightness; whether the depth view's mid-travel
  (red plus green, after gamma) reads as yellow and the no-data blue as clearly dimmer.
- The embassy `Spi::write` on SPI1 with DMA2 stream 5 next to the register-level ADC scan on the same DMA controller.

## Flash and RAM

Release builds, `size -A` of the app ELF (before = `leds-experimental`, 6fa4acb): with `brain` 154 244 to 165 636 bytes
(+11 392, 36 % of the 448 KB app region); without `brain` 133 812 to 146 444 (+12 632). DTCM (data + bss) 54 312 to
55 572 bytes of 65 536; `.dma` +1 196 (the 1 194 byte frame buffer; 1 094 bytes since the 4-bit encoding and the
lead, `.dma` 1 288 bytes in all, 2026-12-27); the bootloader is unchanged (22 552 bytes of its
32 KB).
