LED_EN pin: PB8

# Key LEDs

One addressable RGB LED under each key (SK6812MINI-E class), one daisy chain, driven from the F723. **Host-tested and
compiled only: nothing here has run on hardware.** The board side (level shifter, load switch, LED placement) is the PCB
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

SK6812MINI-E (OPSCO datasheet; copies disagree slightly, the narrowest window is used): code period at least 1.20 us,
T0H 0.2-0.4 us, T0L at least 0.8 us, T1H 0.58-1.0 us, T1L at least 0.2 us, reset (low) over 80 us.

The bit clock comes from the APB2 clock in `steno_common::clocks` (216 MHz / 2 = 108 MHz), never typed in:
`steno_leds::encode::pick_divisor(PCLK2_HZ)` searches the SPI divisors for the fastest that meets every window; the
build asserts the result (`board/src/leds.rs`) and that embassy's baud-rate mapping would pick the same divisor.

| | value |
|---|---|
| SPI divisor | 32: 108 MHz / 32 = **3.375 MHz**, one SPI bit 296 ns |
| encoding | **5 SPI bits per LED bit**: `0` = `10000`, `1` = `11100` |
| result | period 1480 ns, T0H 296, T0L 1184, T1H 888, T1L 592 ns: all inside the windows |
| per LED | 24 bits x 5 = 120 SPI bits = 15 bytes (G, R, B, MSB first) |
| frame | n x 15 + 54 zero bytes; the 54 zero bytes are the 128 us latch. **76 LEDs: 1194 bytes = 2.83 ms** |

The obvious 4-bit scheme (`1000` / `1100` at 3.33 MHz, period 1.185 us) is 1.2 % under the 1.20 us minimum period at
the only divisor the APB2 clock gives, so 5 bits are used. 3 bits per LED bit would need a 2.4-3.2 MHz clock; 108 MHz
has no divisor there that also meets the windows. Tests: `leds/tests/leds.rs` (timing for 108 MHz and other clocks, the
neighbouring divisors fail, encode and decode round trip, bit patterns).

## Frames, and the scan

The task (`app/src/leds.rs`) runs on the same thread-mode executor as the scan, so it is built to never hold the CPU:

- every 4 ms (16 ms while off) it reads the key depths into a **peak per key**: a tap shorter than a frame still glows;
- every 16 ms (62 Hz) it renders a frame: effects, gamma, current cap and encode in **four slices with an `await`
  between them** (each about 10 us of CPU, counted, not measured), then sends by DMA. The CPU is free during the 2.83 ms
  transfer;
- the scan task is changed only by a relaxed atomic load per scan (`leds::scan_finished`), by one event push on an LED
  key, and by two alert hooks. Scan timing is otherwise as before: nothing is added to the ADC path, nothing touches the
  ADC DMA streams. A slice can delay the next scan start by up to its length (jitter of at most about 10 us once per
  4 ms; **not measured**: look at PE10 / `lykboard-calib info` once on hardware).

**Sensor interference knob: `sync`** (`leds set --sync gapped|free`, default `gapped`). The PCB side noted that SPI edges
might couple into the Hall ADC readings; nobody has measured it.

| `sync` | what it does |
|---|---|
| `gapped` (default) | the frame goes out in pieces of 25 bytes (59 us on the wire), one after each scan finishes (the scan task signals right after its ADC work). A piece ends before the next scan starts if the scan task yields within about 65 us of its start; the gap between pieces is 65 us, under the 80 us latch time (a piece boundary is always between colour bytes, where the line is low). A 76 LED frame takes 48 pieces = about 6 ms (computed). If scans stop, a piece goes out after 5 ms anyway. |
| `free` | one DMA transfer per frame, 2.83 ms, over about 23 scans. |

Gapped is the default because a flicker is visible and harmless, while a disturbed sensor is invisible and harmful.
If the LEDs flicker (a gap longer than the chain's latch), set `free`. Whether the SPI peripheral keeps MOSI low
while it is disabled between pieces (`embassy` clears SPE for each `write`) is unknown; both modes depend on it at least
at the frame ends.

## Power

SK6812MINI-E: constant-current channels, **12 mA per colour** at full duty (the OPSCO datasheet lists a "5 / 12 mA
current version"; 12 mA is assumed, so a 5 mA part makes the estimate conservative), 36 mA for a white LED. **0.6 mA per
LED** with everything off is an assumption (a distributor listing, not the datasheet text): 46 mA for the 76 LEDs. The estimate is linear in the 8-bit value after gamma (the chip dims by PWM).

- **Cap: 250 mA** (`steno_leds::power::MAX_TOTAL_MA`, the one place). A frame over the cap is scaled down uniformly
  (colours keep their ratios) before it is encoded. Settings can only lower the cap (`leds set --cap 100`).
- Why 250: the board declares 500 mA (`config.max_power`); the sensors take about 53 mA, the MCU and the brain the rest;
  real draw is unmeasured.
- **LEDs stay off until the host has configured the USB device** (the 500 mA budget exists only then; the unconfigured
  limit is 100 mA) and go off at once on suspend.
- **Bus-powered hub:** the device cannot tell whether it sits behind a bus-powered hub (whose ports give each device
  one unit load, 100 mA, unless the hub is self-powered). On such a hub set `leds set --cap 40` (or `leds off`); the
  board itself already declares 500 mA, so this is only a guard for the LEDs. Not detected.
- An all-black frame still costs the quiescent figure (about 36 mA) while the load switch is on, so the switch goes off when the
  LEDs are disabled, at brightness 0, idle, or suspended.

Worst cases from the tests: full white at brightness 255 estimates 250 mA after the cap.

## What the LEDs show

Lowest priority first; higher rows draw over lower ones.

| | |
|---|---|
| mode base | `reactive` (default): the profile colour dim; `solid`: steady at about 60 %; `breathe`: breathing, 4 s; `dark`: nothing; `wave`, `aurora`, `ripple`: pastel ambient effects over the whole board (below), not the profile colour |
| profile colour | slot 0 gaming **red-orange** `ff1800`, 1 typing **blue** `006eff`, 2 steno **green** `00ff46`, 3 raw **white** `ffffff` (a stored page that still has the old practice purple `aa00ff` in slot 3 loads as white) |
| steno, brain not answering | the colour breathes (steady once the link is up; nothing special without `brain`) |
| layer held | keys that do something on the layer light in the layer colour, the others dim to half: Fn cyan `00c8ff`, mouse magenta `ff00c8`, nav yellow `ffd200`, no-home-row-mods light green `78ff78`, command orange `ff5a00` |
| special keys of the layer | a key that does something on the layer and is one of these gets its own colour, a little brighter (about 60 % against 43 % for plain layer keys): **Caps Lock** (Fn+Esc) amber `ffaa00`, **F12** (Fn+top-right) lime `beff00`, **game mode** (Fn+top-left) pink `ff0096`, **knob keys** (volume, brightness, LED brightness, scroll) violet `c800ff`, **a key that switches profile** the colour of the profile it goes to (so blue for the base key, green for steno), and **Space** while Fn is held, in raw's colour (Fn + Space is the raw profile's gesture, read from the physical keys, so no keymap lists it). `steno_leds::engine::Hints`, filled by `ledsvc::roles` from the keymap on the layers that are on |
| Caps Lock (host's LED report) | the key that toggles it, Esc (Fn+Esc), amber `ff7800` on every layer. The firmware has the host's LED state (the keyboard LED output report, Caps and Num Lock bits), so this needs nothing new |
| key glow | **depth-proportional**: instant on press, brightness follows the calibrated travel, fading tail of about 350 ms after release; below 2.5 % travel nothing (rest noise) |
| modifier held | a plain modifier key that is down (Shift, Ctrl, Alt, Super, and A S D F on the Fn layer) turns **white** at full level |
| calibration needed (no valid page) | whole board: two amber blinks every 2 s |
| calibrating | every key red until its press is done, then green |
| error | whole board red, 4 Hz, 3 s: scan failure (all keys released), a failed flash write |
| bootloader request (Fn+B, `calib bootloader`) | white / blue at 8 Hz for the 45 ms before the reboot (about one frame; the bootloader itself keeps the LEDs off: the reset drops `LED_EN`) |
| test pattern | whole board, 15 s, `leds test` |

Alerts, calibration states, test patterns and the depth view are drawn at a brightness of at least 160 so they show at
low settings.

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

### Depth view (optional, off by default)

A diagnostic look that replaces the profile and layer colours, the Caps Lock and modifier colours, the key glow and the
calibration-needed blink: **every key shows its own travel**, red at rest blending linearly to green at the bottom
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
wakes them (fade in, first frame 10 ms after `LED_EN` rises). `idle 0` = never.

Brightness is linear 0-255 and is followed by a gamma 2.2 table (a non-zero value never becomes 0); the default is 160.

## Settings

| setting | default | note |
|---|---|---|
| enabled | on | master switch; off = switch low |
| brightness | 160 | 0-255; 0 also switches the supply off |
| mode | reactive | solid, reactive, breathe, dark, wave, aurora, ripple |
| colours | per profile, above | RGB, 4 slots |
| idle minutes | 10 | 0 = never |
| cap mA | 250 | at most 250 |
| sync | gapped | gapped, free |

Held in RAM, changed live, **saved only by `leds save`** (the LED keys do not save, so a held brightness key writes no flash). Fn+U / Fn+I are
analog knob keys by default (`knob:leddown` / `ledup`, `hid-profiles.md`); `led:up` / `led:down` still work as actions. Stored as a 32-byte page (`"STLD"`,
version, fields, four colours, CRC-32) in the settings image (`common/src/store.rs`): a **trailer after the keymap page,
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
binding with `BadAction`). In **steno with the brain** the steno keys are taken before the keymap sees them, so there only Fn+`` ` `` works
(leave steno or use `lykboard-calib leds`). Tests: `hands/tests/led_keys.rs` (every slot, with and without a brain, no
existing binding changed, nothing typed, once per press), `hands/tests/{profile_keys,parity}.rs` unchanged and passing.

## Host commands

Vendor HID, protocol 6 addition, `0xC0-0xCF` (`common/src/protocol_led.rs`; `0xC6-0xCF` answer `UnknownCommand`; a
firmware without LEDs answers `UnknownCommand` to all of them, which is how a tool finds out). The protocol number stays
6; see `hid-profiles.md`.

| cmd | request | answer |
|---|---|---|
| `0xC0` Get | none | settings + state |
| `0xC1` Set | `[1]` field mask (bit 0 enabled, 1 brightness, 2 mode, 3 idle, 4 sync, 5 cap, 6 colours), then the values in the answer's layout; `[9]` colour slot mask | settings + state; `BadArgument` with the byte as detail |
| `0xC2` Save | none | ack; `FlashError` if the write failed |
| `0xC3` Test | `[1]` pattern: 0 chain walk, 1 colours, 0xFF stop | ack |
| `0xC4` Defaults | none | settings + state (RAM only) |
| `0xC5` DepthView | `[1]` 1 on, 0 off | settings + state; `BadArgument` (byte 1) for anything else |

Settings layout (request and answer): `[2]` enabled, `[3]` brightness, `[4]` mode, `[5]` idle minutes, `[6]` sync,
`[7..9]` cap mA, `[10..22]` four RGB colours. Answer extras: `[22]` flags (1 LED_EN high, 2 frames going out, 4 test,
8 USB configured, 16 unsaved, 32 depth view on), `[23..25]` estimated mA of the last frame, `[25..27]` cap factor (256 = none), `[27]` slot
shown.

```
lykboard-calib leds get                     settings and state
lykboard-calib leds on | off
lykboard-calib leds set --brightness 120 --mode breathe --idle 5 --color steno=00ff40
lykboard-calib leds set --mode wave            or aurora, ripple (ambient modes, above)
lykboard-calib leds set --sync free --cap 100
lykboard-calib leds save
lykboard-calib leds defaults
lykboard-calib leds test walk | colors | stop
lykboard-calib leds depth on | off          every key shows its travel (RAM only)
```

## Tests

`cargo test -p steno-leds` (59: gamma, timing, encoder, power, settings page, effects, fades, idle, alerts, test
patterns, USB gating; depth view: colour endpoints, clamping, never dark, the no-data colour, lit at brightness 0 and
idle but not when switched off, the cap, what still draws over it, leaving it gives back the same frames; ambient
modes, `tests/fx.rs` and the end of `tests/leds.rs`: the sine table, the pastel band at every hue, wave and aurora
deterministic, pastel, never dark and bounded frame to frame, the wave travels, a ripple starts at its key and grows,
presses start no ring in other modes, every mode survives the page),
`-p steno-common` (`tests/{ledsvc,protocol_led,store}.rs`: chain table, LED positions, roles from layers, requests, tap shorter than a
frame, store trailer and old-reader compatibility, the depth view toggle and command), `-p steno-hands --test led_keys`,
`-p lykboard-calib` (parsing, end to end against the service, an old firmware named).

## Not verified (all of it, on hardware)

- **SPI timing on a scope**: that SPI1 at 3.375 MHz gives the pulses above on the shifter's output, the pin speed
  (`Medium`) and the level shifter's edges, whether the line idles low between frames and between gapped pieces.
- Power-on and reset states: LED_EN low through reset, the first frame after `LED_EN` rises (10 ms wait is a guess),
  the load switch's rise time and inrush on VBUS.
- **EMI on the sensors**: whether either `sync` mode changes the Hall readings (compare `lykboard-bench noise` with LEDs
  off and `leds test colors`); the scan's cost with the LED task running (PE10 pulse period, `scan_ns_measured`).
- The current figures (12 mA per channel, 0.6 mA quiescent), the 250 mA cap against the real USB draw, behaviour on a
  bus-powered hub.
- That the LED task's slices keep the scan on time, and that the signal from the scan task wakes the task promptly.
- The effects' look: brightness steps, gamma, colours next to the printed legends; whether the ambient modes read as
  pastel through the keycaps and whether `ripple`'s rings are visible at the default brightness; whether the depth view's mid-travel
  (red plus green, after gamma) reads as yellow and the no-data blue as clearly dimmer.
- The embassy `Spi::write` on SPI1 with DMA2 stream 5 next to the register-level ADC scan on the same DMA controller.

## Flash and RAM

Release builds, `size -A` of the app ELF (before = `leds-experimental`, 6fa4acb): with `brain` 154 244 to 165 636 bytes
(+11 392, 36 % of the 448 KB app region); without `brain` 133 812 to 146 444 (+12 632). DTCM (data + bss) 54 312 to
55 572 bytes of 65 536; `.dma` +1 196 (the 1 194 byte frame buffer); the bootloader is unchanged (22 552 bytes of its
32 KB).
