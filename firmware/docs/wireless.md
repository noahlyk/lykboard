# Wireless revision firmware (rev C)

**Compiled and host-tested only. Nothing has run on a chip, and the rev C board and dongle do not exist yet.** The
design study with the numbers is `../../docs/wireless.md`; this describes what the firmware does.

## Parts

| Code | Runs on | What |
|---|---|---|
| `radio-link/` | host-tested library | UART protocol, encrypted 2.4 GHz link, report queue, radio settings, BLE report map, vendor commands, **pin map** (`src/pins.rs`) |
| `common/src/power.rs` | host-tested | power tiers, battery level, gain of a gated sensor |
| `common/src/noisefloor.rs`, `blanking.rs`, `engine.rs` | host-tested | wireless-only key handling: noise floor, two-scan press confirm, radio-aware scanning |
| `app` with feature `wireless` | F723 | power tiers around the scan, sensor rail, Stop mode, UART to the radio |
| `radio-fw/keyboard` | module's nRF52840 | BLE HID or the 2.4 GHz link |
| `radio-fw/receiver` | dongle's nRF52840 | 2.4 GHz to USB HID (keyboard, consumer, mouse, gamepad, vendor) |
| `calib` (`radio ...`) | PC | pairing, mode, status |

The default build (`cargo fw-build`) is the wired board's and has none of the F723 wireless code.

## Behaviour

- **The cable wins** (default). A USB host means a wired keyboard whatever the power switch says: 8 kHz, sensors always
  on, radio off. USB 5 V without a host for 3 s (a charger) is wireless while charging.
- **Unless the switch is set to win** (`lykboard-calib radio switch-off-usb on`, stored on the keyboard): then the
  switch out means off on USB too. The board cannot cut its own supply with USB in (the charger's output follows USB;
  Q701 holds SYSOFF low, so the cell keeps charging), so the F723 shuts down instead (`board::wireless::power_off`):
  USB detached (the computer sees it unplugged), LEDs, sensors, muxes, ADCs, radio and brain off, the chip in Stop
  mode, waking about once a second for the watchdog. Switch back in: it resets and boots. While off on USB the cell
  keeps charging and LED1 (under T3) is a dim charge light: red while the charger's CHG pin says charging, green once
  it stops (charged, or a charge timer fault: the pin cannot tell them apart). Dark without USB and while running, and
  dark with no cell fitted: CHG reads "not charging" then too, so the cell voltage decides (`power::CellWatch`, read
  10 times over the first half second before the light first shows, then every 0.7 to 1 s at random). Without a
  battery the BQ24075 runs its battery detection over and over (datasheet SLUS810N, 9.3.5.4 and Figure 10-4: BAT
  pulled under 3.0 V, then lifted over 4.1 V, about 250 ms each); the second-highest and second-lowest of the last 16
  readings 700 mV or more apart, or all but one under 1 V, means no cell. Anything less clear keeps red / green, so
  a fitted cell never loses its light. The 700 mV and 1 V are guesses not yet checked on the board: the first
  board's switch sense stayed high for a minute with no cell, so its BAT may not swing as the datasheet shows, and
  then the light stays green as before. The PoC's request 0x57 reports the cell voltage, its range and the verdict
  for that bench check. Plugged in while switched off, it goes off before USB starts.
- **The switch works the same with or without a cell** (`power::Switch`, used by the app, the PoC and both
  power-up checks). Its sense `PWR_ON` is the cell voltage through the switch: out is a solid 0 V through R707; in,
  with no cell, the charger's battery detection pulls it to about 0 V for about 250 ms twice a second (first board,
  2026-12-25: VBAT 24 to 4180 mV; another day it stayed high for a minute). The cell voltage (`VBAT_SENSE`, on the
  cell side of the switch) tells the two apart: the sense low while the cell reads high can only be the switch.
  Timing (`power::SWITCH_*`):

| Rule | Time | Why |
|---|---|---|
| Out = off, a cell known | 30 ms | no USB (the board runs from a cell), or a cell reading of 3.0 V or more taken 30 ms or more into the out (the 1 M / 1 M + 100 nF divider can still show 2.46 V 30 ms into a no-cell dip); while the switch reads out on USB the app reads the cell every 10 ms (every second scan in the slower tiers: up to 50 ms in Idle), the PoC every 20 ms, so off comes 30 to 50 ms after the switch (up to 80 ms in Idle on a charger) |
| Out = off, no cell (or a cell under 3.0 V, or no reading) | 700 ms without a break | longer than the charger's longest dip; **guess** (datasheet `tDET` 250 ms typical, no maximum; dips up to 600 ms allowed for; the PoC's request 0x57 reports the longest low seen) |
| From power-up | no wait | a judged out counts from the first reading (`power::Switch`). There used to be a 1 s "armed" wait: an out within the first second after a boot (the last press of a quick run) left the keyboard on with the switch out |
| Power-up check | same rules (`power::BootCheck`) | at most about 0.7 s, then straight to off; returns at the first reading in |
| Flash work in flight | up to 3 s (`power::DRAIN_MAX_MS`) | the shutdown (and the restart after a plug or unplug) waits while a brain flash step is unanswered (update begin, chunk or commit; overlay write or clear) or the board flags are not saved yet; nothing in flight, no wait. Meanwhile the keyboard runs on and no new brain flash work is taken (`BUSY`); the switch back in cancels it. The brain's own reset on the cell (leaving steno) waits the same way |
| Back in (off loop restart, or the charger's Off tier ending) | 50 ms in | out is a solid 0 V, so any high is the switch; a no-cell high lasts about 250 ms. The off loop wakes on the switch's edge (`stop_unless` checks the switch after clearing the event register, so an edge cannot be slept through) and reads it every millisecond while it reads in; the boot after the restart reads the switch again, so a press out during it still ends off |

  On a charger the Off tier follows the judged switch too, so a no-cell dip no longer drops the radio. A deeply
  discharged cell (under 3.0 V) on USB gets the 700 ms delay: still correct, just slower.
- **On the cell, switch out = off** in hardware. If the F723 still runs (something holds the supply up), it shuts
  down the same way, whatever the setting.
- **Plugging or unplugging restarts the F723** (keys released, active profile kept; unsaved profile, keymap and LED
  edits are lost). Booted on the cell it never powers USB and runs the core at 108 MHz, with every peripheral clock
  unchanged. The charger's PGOOD is watched for up to 50 ms at power-up, a board on the cell restarts into USB on an
  intermittent signal too, and a USB boot drops to the cell only after 500 ms without PGOOD and without a configured,
  awake host (`common/src/vbus.rs`): a hub port that sags under the load does not restart it.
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
- **Keepalives**: with nothing to say the keyboard says hello every 100 ms (Active) or 200 ms (Idle), both under the dongle's
  250 ms scan timer (`air::{ACTIVE,IDLE}_KEEPALIVE_MS`, compile-time checked). A keepalive repeats the keyboard state and the dongle does
  not pass a repeat on to the PC: it keeps keys down but never wakes a sleeping host.
- **F723 to radio UART**: every message is numbered, acknowledged and sent again until it is (10 times, 5 ms apart).
- **Sensor gating**: rail on 350 us before each scan (100 us ramp, 250 us settle), off after. The short settle is a
  per-key gain, measured every 10 s while no key moves and removed from the readings, so the wired calibration serves
  both. The settle time, and that the sensor outputs discharge the same way between scans, are unproven.
- **Scan-count constants** follow the slower rate: tap length, mouse speed, rest-tracking and filter time constants.
  The knobs run on milliseconds; over BLE their pulses are stretched to 15 ms.
- **Brain** (steno): on the cell it is held in reset unless the steno profile is active (so the first stroke waits
  for it to boot), and Stop mode is not used while it runs.
- **LEDs** are off without a USB host unless turned on (`Fn+Backspace`), and then only while typing and above 3.7 V.

## Radio noise handling (from `docs/wireless-noise-study.md`)

Firmware-only items of the study, all **inside wireless mode** and off or inert on the cable. None has run on a
chip; the study's own numbers are estimates and the bench plan (its section 4) is what shows whether they are enough.

| Study item | What it is here | Default | Cost |
|---|---|---|---|
| Bench flag (section 4: "radio allowed while a host is enumerated") | vendor command `BENCH` `0xE5`, byte 1 = flags (`radio_link::vendor::bench`): bit 0 `RADIO_WHILE_WIRED` keeps the radio link up (Active power) on the cable; bit 1 `BLANKING`. Keystrokes still go over USB only, sensors are not gated, the scan stays 8 kHz. RAM only: **every power-up starts with no flag**, so wired always wins and the radio stays off | off | none off; with it on the radio runs next to the sensors, which is the point |
| 3. radio-busy blanking | `common/src/blanking.rs`: a scan whose window (rail on to scan end) saw the busy level on RADIO_IRQ is replaced by the previous scan; at most 4 in a row, then the scan is used (a stuck line cannot freeze keys). Runs only with flag bit 1 **and** the link up; otherwise it is a no-op | off | up to 4 ms stale values at 1 kHz while on; 152 bytes copied per scan while on |
| 5. two-sample press confirm | `Engine::set_confirm`: a press is passed on when the scan before also said pressed, releases are immediate; SOCD sees the confirmed state. **Active tier only**: at the 8 and 25 ms rates of Pause and Idle a second scan could lose a quick tap, so the first press after a pause is a single scan | on in wireless Active, off wired | 1 ms press latency at 1 kHz (the study's figure) |
| 6. per-key noise floor | `common/src/noisefloor.rs`: from the calibration page's rest noise (p2p counts, converted to travel units by the key's span): top dead zone >= 2 x noise, RT press / release sensitivity >= 3 x noise, release hysteresis >= 2 x noise, actuation >= 6 x noise (the last three after the dead zones are stretched out). Only raises; capped (15 % dead zone, 25 % sensitivity, 60 % actuation) so a broken key cannot swallow its travel. Applied when the engine compiles the profile, so it costs nothing per scan | on in wireless, none wired | a quiet board changes nothing; noisy keys press later and need more movement to re-trigger |
| 8. TX power | vendor command `TX_POWER` `0xE6` (byte 1: 0 = 0 dBm, 1 = +4, 2 = +8, 3 = -4, 4 = -8), stored by the radio in byte 78 of its settings (old records read 0 dBm). 2.4 GHz: applied at once; BLE: read when the controller starts (`default_tx_power`), so after the next reset | **0 dBm** (was a fixed +8 dBm) | range; raise it when retries pass 10 % |

How the noise reaches the floor: a calibration stores each key's rest noise, and the page's flag word records
whether the radio link was connected when it was saved (`CalPage::radio`; wired pages and old pages read `false`).
**To learn the noise with the radio running**: set the bench flag (`BENCH` with bit 0), wait for the link to connect
(a dongle or a BLE host in reach), then run the calibration as usual. The floor is used either way; the flag only says
whether the noise it was made from is the one the keyboard will meet. A key that measures noisy (above
`NOISY_REST_P2P`, 48 counts) is still flagged in `calib status`.

The wired path's output is not touched: the engine's wired loop is the code it was (its one addition: a flag test per
scan, and one per active SOCD pair; not measured on a chip, against the 48 us of the 125 us scan), `Engine::new` has both features off, and
`common/tests/wired_golden.rs` pins the engine's output on a 40 000-scan busy stream to numbers taken before the
change (`wireless_engine.rs` runs the same stream after switching the features on and off again).

**Not done: RADIO_IRQ as a busy level.** The blanking needs the module to hold RADIO_IRQ high from the radio's READY
to its DISABLED event (nRF PPI + GPIOTE, as in the study) and to say "a status is waiting" some other way (a byte over
the UART already carries it). Today RADIO_IRQ means "a status is waiting" and the module firmware is unchanged, so the
blanking flag must stay off on a real board until that module change exists. The F723 side reads the line at the
window's start and end only (it cannot see a pulse inside a window shorter than the scan; the EXTI latch is left
alone, the Stop-mode wake uses it).

### Profile cycling (Glove80 style): several hosts, built 2026-12-19 (host-tested; never run on a chip)

Three Bluetooth slots plus the dongle, one live at a time, switched from the keyboard. The design and the reasons:
`multihost-design.md` here and `../../docs/wireless.md` section 10; the keys: `../../docs/USAGE.md`. In short:

- **Radio module** (`radio-fw/keyboard`, `radio-link/src/{settings,hosts}.rs`): the settings record is version 2 (224 B, three
  bonds and the live slot; a version 1 record loads as slot 0); `radio_link::hosts::Hosts` is the state machine (directed
  then open reconnect, 60 s pairing window, leave-then-switch, bond replaced only when a new one is complete), `Router` keeps
  keys from crossing a switch; `ble.rs` is the glue to TrouBLE.
- **UART** (`radio-link/src/uart.rs`): `SelectHost` (12), `PairSlot` (13), `ForgetSlot` (14), `Hosts` (0x84, said after every
  `Status`); `PairBle` (5) now means "pair into the live slot". Link version 2 (`hosts::LINK_VERSION`).
- **F723** (`app/src/wireless.rs`, `radio-link/src/hostkeys.rs`): `Fn+Enter` held + `1`/`2`/`3`, `Fn+Del` (+ digit) held 2 s;
  the LED blinks (`Alert::Host`).
- **Tool and vendor commands**: `HOST` `0xE9`, `HOSTS` `0xEA`; `lykboard-calib radio hosts | host | pair-slot | forget-slot`.
- **Not in the picture**: the dongle has one pair key and is one host.

## Pin map

`radio-link/src/pins.rs` holds every F723 pin the firmware uses by name, with the board's net names.
`radio-link/tests/pinmap.rs` checks them against the **final board**: it reads `pcb/kicad/netlist.md` (net to U300
pin numbers) and the U300 symbol in `pcb/kicad/steno.kicad_sym` (pin number to port pin), and fails on any
mismatch; it also checks the 10 mux outputs and 3 select lines of the key table and that the macros that hand pins
to the drivers (`brain_link_pins!`, `radio_pins!`, the LED pins) name the same pins. The board is never changed to
fit the firmware. Run `cargo test -p lykboard-radio-link --test pinmap -- --nocapture` to see every pair.

| Net | Pin | Net | Pin | Net | Pin |
|---|---|---|---|---|---|
| RADIO_TXD (module TX, F723 RX) | PE0 | RADIO_RXD | PE1 | RADIO_WAKE | PB6 |
| RADIO_IRQ | PB9 | RADIO_RST | PD7 | RADIO_SWDIO / SWCLK | PD4 / PD3 |
| SENS_OFF | PB11 | PWR_SENSE | PC13 | PGOOD_N | PE14 |
| CHG_N | PC2 | VBAT_SENSE | PA5 (ADC IN5) | LED_FAULT (never read) | PE13 |
| LED_EN | PB8 | LED_DATA3V3 | PB5 | SCAN_STROBE | PE10 |
| BRAIN_SCK / MISO / MOSI / CS | PC10 / PC11 / PC12 / PA15 | BRAIN_IRQ / HOST_IRQ | PD12 / PD13 | BRAIN_EN / BOOT | PD14 / PD15 |
| BRAIN_RXD / BRAIN_TXD (UART) | PD5 / PD6 | MUX0..9_OUT | PA0 PA1 PA2 PA3 PA6 PA7 PC4 PC5 PB0 PB1 | MUX_S0..2 | PE7 PE8 PE9 |

## Keys and tool

| Keys | Does | Tool |
|---|---|---|
| `Fn+Space` (tap) | 2.4 GHz dongle | `lykboard-calib radio mode 2g4` |
| `Fn+Enter` (tap) | Bluetooth, on the live slot | `... radio mode ble` |
| `Fn+Enter` held, then `1` / `2` / `3` | Bluetooth slot 1 / 2 / 3 live | `... radio host 1` |
| `Fn+Del` held 2 s | pair a new Bluetooth host into the live slot (the old one stays until the new one has paired) | `... radio forget`, then the hold below |
| `Fn+Del` held, then `1` / `2` / `3`, to 2 s | pair a new host into that slot | `... radio pair-slot 1`, then the hold below |
| `Fn+Space` held 2 s | allow one `radio pair`, `radio forget`, `radio pair-slot` or `radio forget-slot` (within 10 s) | |
| | the slot table | `... radio hosts` |
| `Fn+Backspace` | LEDs on the cell, on / off | `... radio battery-leds on` |
| power switch | switch out = off on USB too (keeps charging); default off | `... radio switch-off-usb on` |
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
  USB can ask for DFU and flash other firmware, and then none of this applies. The two radio chips are stricter: they
  take only images signed with the owner's Ed25519 key (a release counter stops older ones), so a program that can send
  `UPDATE` or `ENTER_DFU` can at most make them try; the key is in `radio-fw/keys/update.pub` (**the committed one is a
  test key, replace it before use**).
- Anyone with the opened device and an SWD probe can read the key: SWD is left open (no APPROTECT).

Bluetooth: LE Secure Connections only (TrouBLE's own pairing code), up to three bonded hosts (one live at a time; the stack
holds only the live slot's bond), keys notified only to the live host over an encrypted link, notification values not stored.
Pairing is open only for a minute after an explicit request and only for that slot; a connection that is not the live
slot's host is dropped. Where the undirected reconnect fallback runs (bonds with an IRK) a stranger can connect briefly;
it gets nothing. A host without a screen pairs "just works", which does not stop an
active man in the middle during that one pairing. TrouBLE's security manager is young; treat BLE as the lesser link.

## Build

```
cargo fw-build && cargo fw-clippy                            # F723, from firmware/ (`wireless` is a default feature)
cargo fw-flash                                               # over USB DFU

cd radio-fw                                                  # needs clang (nrf-sdc builds its bindings)
cargo build --release -p lykboard-radio-keyboard             # one -p at a time: their critical-section choices differ
cargo build --release -p lykboard-receiver
cargo clippy --release -p lykboard-radio-keyboard -- -D warnings
cargo clippy --release -p lykboard-receiver -- -D warnings
```

First flash of either nRF52840 is over its SWD pads with a probe: the bootloader and the app (`radio-fw/README.md`,
"First flash"). After that both update without it, see "Updating" below. The F723 does not drive the module's SWD pins
(PD4 / PD3), so a new bootloader or a new signing key still needs the probe.

```
cd radio-fw
cargo bl && cargo bl-rx && cargo bl-clippy                   # bootloaders: keyboard module, dongle (USB DFU)
```

## Updating

Signed images only; flash map, key handling, failure modes: `radio-fw/README.md`. Host tool:

```
lykboard-calib radio keygen ~/secret/update.seed      # once; copy the .pub to radio-fw/keys/update.pub, rebuild, probe-flash the bootloader
lykboard-calib radio image kb.bin --kind keyboard --key ~/secret/update.seed -o kb.lykimg
lykboard-calib radio update keyboard kb.lykimg        # through the F723 (keyboard on USB)
lykboard-calib radio update dongle  rx.lykimg         # reboots the dongle into DFU, runs dfu-util -d 1209:0004 -D
```

Vendor commands (64-byte HID reports, `radio_link::vendor`; the next free ids after `BENCH` and `TX_POWER`; `HOST` `0xE9` and
`HOSTS` `0xEA` are in `../../docs/wireless.md` 10.5):

| Id | Name | Device | Byte 1 on | Needs a hand |
|---|---|---|---|---|
| `0xE5` | `BENCH` | keyboard | flags | no |
| `0xE6` | `TX_POWER` | keyboard | `TxPower` code | no |
| `0xE7` | `UPDATE` | keyboard | an `update::Request` (op, fields); the answer: relay result (`OK`, `NO_RADIO`, `BUSY`) and the radio module's newest `update::Reply` | no: the signature is the gate |
| `0xE8` | `ENTER_DFU` | dongle | nothing | no, same reason (the bootloader only takes signed images) |

`UPDATE` ops (`radio_link::update`): `Enter` (reset into update mode), `Begin{size, crc32, version}`, `Sig{index, 32 bytes}`
x2, `Chunk{offset, len <= 52, data, crc16}`, `End`, `Activate`, `Abort`, `Status` (answered by the F723 itself: it returns the
newest reply). The F723 relays them as `ToRadio::Update` / `ToHost::Update` (UART types 11 and 0x83) and keeps WAKE up while
an update runs. Acks are cumulative (`next` = first byte not written); go-back-N after 300 ms. Receiver and sender are pure
state machines, tested with a fake flash that loses power at every operation and a lossy, duplicating, reordering link.

While the module is in update mode the wireless link is off (type on the cable); it returns to normal mode by itself after
60 s without a request, on `Abort`, or after `Activate` (through the swap).

**Licence note**: the keyboard radio links Nordic's SoftDevice Controller (a binary library under Nordic's licence)
into GPL-3.0-or-later code. Fine for building your own; distributing that binary needs a licence exception or another
controller. The dongle and the F723 firmware do not link it.

## Simulation

`radio-sim` (host-only crate) runs the whole chain in virtual time around this crate's real logic: latency, loss, retries,
interference, power-cut and attack scenarios. Results, assumptions, the two bugs it found and what it cannot tell:
`../../docs/wireless-sim-report.md`; regenerate with `tools/radio-sim-report.sh`. Before the first flash: `tools/first-flash-checklist.md`.

## Hardware gate

Nothing below has been tested; in order. Added with the noise handling: the study's bench plan (its section 4) with
the bench flag on; whether 0 dBm holds the link (retries under 10 %); that the noise floor and the two-scan confirm
leave typing feel acceptable; the pin map on a real board (the host test proves firmware = netlist, not that the
board is built to its netlist).

1. Sensor rail gating on a bench: settling, discharge between scans, the gain's stability, supply ripple.
2. UART8 F723 to module at 1 Mbaud with the WAKE / IRQ handshake (the radio may run its UART on the internal
   oscillator).
3. The packet radio's turnaround and ack timing (`radio-fw/nrf/src/phy.rs`), range, Wi-Fi coexistence, latency.
4. BLE: advertising, pairing with passkey, reconnection, intervals, report map on Linux / Windows / macOS / phones,
   SoftDevice Controller memory (5000 bytes assumed); several hosts: `tools/first-flash-checklist.md` section 6.
5. Stop mode entry and exit (PLL, over-drive, RTC wakeup on the LSI, wake pins), the 108 MHz clock tree.
6. Battery and VREFINT readings (the factory calibration address is from the datasheet), the 3.5 V cut-off.
7. Restart on plug / unplug; USB enumeration afterwards.
8. Every current: the study's runtimes are estimates, and this firmware does not turn the ADCs' reference or the
   F723's idle clocks down further than described.

Not done: flashing the radio from the F723, a bootloader for the dongle, CTS-less UART flow control, hopping beyond
four fixed channels.
