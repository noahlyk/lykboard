# Wireless revision firmware (rev C)

**Compiled and host-tested only. Nothing has run on a chip, and the rev C board and dongle do not exist yet.** The
design study with the numbers is `../../docs/wireless.md`; this describes what the firmware does.

## Parts

| Code | Runs on | What |
|---|---|---|
| `radio-link/` | host-tested library | UART protocol, encrypted 2.4 GHz link, report queue, radio settings, BLE report map, vendor commands, **pin map** (`src/pins.rs`) |
| `common/src/power.rs` | host-tested | power tiers, battery level, input limit, gain of a gated sensor |
| `app` with feature `wireless` | F723 | power tiers around the scan, sensor rail, Stop mode, UART to the radio |
| `radio-fw/keyboard` | module's nRF52840 | BLE HID or the 2.4 GHz link |
| `radio-fw/receiver` | dongle's nRF52840 | 2.4 GHz to USB HID (keyboard, consumer, mouse, gamepad, vendor) |
| `calib` (`radio ...`) | PC | pairing, mode, status |

The default build (`cargo fw-build`) is the wired board's and has none of the F723 wireless code.

## Behaviour

- **The cable wins.** A USB host means a wired keyboard whatever the power switch says: 8 kHz, sensors always on,
  radio off. USB 5 V without a host for 3 s (a charger) is wireless while charging.
- **Plugging or unplugging restarts the F723** (keys released, active profile kept; unsaved profile, keymap and LED
  edits are lost). Booted on the cell it never powers USB and runs the core at 108 MHz, with every peripheral clock
  unchanged.
- **Tiers on the cell** (time since a key moved; a key "moves" at 8 % of travel):

| Tier | After | Scan | Also |
|---|---|---|---|
| Active | | 1 kHz | everything works as wired: rapid trigger, SOCD, knobs, analog WASD, mouse keys |
| Pause | 2 s | 125 Hz | Stop mode between scans, link kept |
| Idle | 60 s | 40 Hz | Stop, link kept, relaxed |
| Deep | 30 min | 40 Hz | Stop, link dropped |
| Off / Empty | switch out / cell under 3.5 V for 3 s | 10 Hz | nothing is sent; Empty ends above 3.65 V or on USB |

- **Quick taps and what they cost**: the sensors are unpowered between scans, so nothing can wake the chip or latch a
  key; a tap shorter than the scan period can be missed. Idle and Deep therefore scan every 25 ms. Estimated from the
  design study's figures (not measured): Idle about 3.8 mA (2.2 at 20 Hz), Deep about 3.5 mA (1.3 at 10 Hz), so an
  untouched keyboard with 1000 mAh lasts about 10 days instead of 4 weeks. The two constants are in
  `common/src/power.rs`. A tap's report is kept for 1 s while the link comes back; a Bluetooth reconnect slower than
  that loses it.
- **No dongle in reach**: after about 0.1 s of unanswered packets the keyboard sends bursts of 16 (about 30 ms) with
  pauses doubling from 0.1 to 2 s, about 1.5 % of the time on air. A key change starts the full rate again; without
  one a returning dongle is found within a few seconds.
- **F723 to radio UART**: every message is numbered, acknowledged and sent again until it is (10 times, 5 ms apart).
- **Sensor gating**: rail on 350 us before each scan (100 us ramp, 250 us settle), off after. The short settle is a
  per-key gain, measured every 10 s while no key moves and removed from the readings, so the wired calibration serves
  both. The settle time, and that the sensor outputs discharge the same way between scans, are unproven.
- **Scan-count constants** follow the slower rate: tap length, mouse speed, rest-tracking and filter time constants.
  The knobs run on milliseconds; over BLE their pulses are stretched to 15 ms.
- **Brain** (steno): on the cell it is held in reset unless the steno profile is active (so the first stroke waits
  for it to boot), and Stop mode is not used while it runs.
- **LEDs** are off without a USB host unless turned on (`Fn+Backspace`), and then only while typing and above 3.7 V.

## Keys and tool

| Keys | Does | Tool |
|---|---|---|
| `Fn+Space` (tap) | 2.4 GHz dongle | `lykboard-calib radio mode 2g4` |
| `Fn+Enter` | Bluetooth | `... radio mode ble` |
| `Fn+Del` held 2 s | forget the Bluetooth host, pair a new one | `... radio forget`, then the hold below |
| `Fn+Space` held 2 s | allow one `radio pair` or `radio forget` (within 10 s) | |
| `Fn+Backspace` | LEDs on the cell, on / off | `... radio battery-leds on` |
| | cable only | `... radio mode off` |

`Fn` + the four thumb keys is fixed: the physical keys, not keymap actions, so no keymap can move them.

**Bluetooth pairing is open for one minute, only after it was asked for** (`Fn+Del` held, or `radio forget` and the
`Fn+Space` hold). Switching to Bluetooth with no bonded host does not open it: the radio stays silent. So the first
pairing is `Fn+Del` held 2 s too. On USB the radio is off: unplug within that minute. If the host shows six digits,
type them on the number row and Enter. Battery level reaches the host over the BLE battery service.

**Pairing the dongle** (once): plug in keyboard and dongle, `lykboard-calib radio pair`, hold the dongle's button
when asked, then `Fn+Space` on the keyboard for 2 s. `radio status` shows the same key fingerprint on both. Holding
the button 5 s forgets the key. A tap of `Fn+Space` acts when let go; held 2 s it does not switch the mode.

## Security

2.4 GHz (`radio-link/src/air.rs`, attacks tested in `radio-link/tests/air.rs`):

- 32-byte key made on the PC, written over wires only; never on air.
- Per-session keys from fresh nonces of both ends (HMAC-SHA256); data and acknowledgements ChaCha20-Poly1305 with a
  strictly rising counter. Replayed, altered, forged and recorded packets are dropped.
- Constant packet length. Keys release 150 ms after the last data not seen before (HELLOs and repeats do not count).
- **Not hidden**: when packets go (typing rhythm). Jamming stops the link. Not independently reviewed.
- **What the hold does not stop**: it guards the commands, not the firmware. A program with access to the keyboard's
  USB can ask for DFU and flash other firmware, and then none of this applies.
- Anyone with the opened device and an SWD probe can read the key: SWD is left open (no APPROTECT).

Bluetooth: LE Secure Connections only (TrouBLE's own pairing code), one bonded host, keys notified only to it over an
encrypted link, notification values not stored. A host without a screen pairs "just works", which does not stop an
active man in the middle during that one pairing. TrouBLE's security manager is young; treat BLE as the lesser link.

## Build

```
cargo fw-build-wireless && cargo fw-clippy-wireless          # F723, from firmware/
cargo fw-flash --features wireless                           # over USB DFU, rev C board only

cd radio-fw                                                  # needs clang (nrf-sdc builds its bindings)
cargo build --release -p lykboard-radio-keyboard             # one -p at a time: their critical-section choices differ
cargo build --release -p lykboard-receiver
cargo clippy --release -p lykboard-radio-keyboard -- -D warnings
cargo clippy --release -p lykboard-receiver -- -D warnings
```

First flash of either nRF52840 is over its SWD pads with a probe (`probe-rs download --chip nRF52840_xxAA <elf>`);
neither has a USB or UART bootloader, and the F723 does not yet drive the module's SWD pins (PE5 / PE6).

**Licence note**: the keyboard radio links Nordic's SoftDevice Controller (a binary library under Nordic's licence)
into GPL-3.0-or-later code. Fine for building your own; distributing that binary needs a licence exception or another
controller. The dongle and the F723 firmware do not link it.

## Hardware gate

Nothing below has been tested; in order:

1. Sensor rail gating on a bench: settling, discharge between scans, the gain's stability, supply ripple.
2. UART8 F723 to module at 1 Mbaud with the WAKE / IRQ handshake (the radio may run its UART on the internal
   oscillator).
3. The packet radio's turnaround and ack timing (`radio-fw/nrf/src/phy.rs`), range, Wi-Fi coexistence, latency.
4. BLE: advertising, pairing with passkey, reconnection, intervals, report map on Linux / Windows / macOS / phones,
   SoftDevice Controller memory (5000 bytes assumed).
5. Stop mode entry and exit (PLL, over-drive, RTC wakeup on the LSI, wake pins), the 108 MHz clock tree.
6. Battery, CC and VREFINT readings (the factory calibration address is from the datasheet), the 3.5 V cut-off.
7. Restart on plug / unplug; USB enumeration afterwards.
8. Every current: the study's runtimes are estimates, and this firmware does not turn the ADCs' reference or the
   F723's idle clocks down further than described.

Not done: flashing the radio from the F723, a bootloader for the dongle, CTS-less UART flow control, hopping beyond
four fixed channels.
