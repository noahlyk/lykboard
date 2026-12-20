# First flash and first link: one ordered checklist

Nothing here has been run: no probe, no board. Commands come from `BUILD-STATUS.md`, `radio-fw/README.md` and
`README.md` ("First time, over USB"); "expect" lines come from the source (`calib/src/radio.rs`, the firmware's own
behaviour) or from the simulation (`docs/wireless-sim-report.md`), and are what to compare against, not something seen.
Anything that differs is the news. Stop at the first step that does not match and tell the notes below.

Machine: `cd firmware`. Order matters: the F723 first (the board's only USB path), the dongle before the keyboard radio
(the dongle can be tested alone over USB), the radio before the link.

## 0. On the PC, once

| Step | Command | Expect |
|---|---|---|
| 0.1 udev rules (root, by hand) | `sudo cp tools/50-lykboard.rules /etc/udev/rules.d/ && sudo udevadm control --reload && sudo udevadm trigger` | no output; `udevadm verify tools/50-lykboard.rules` ended `0 failures` when checked |
| 0.2 probe-rs | `cargo install probe-rs-tools --locked`, then `probe-rs chip list \| grep -i -e nrf52840 -e f723` | lines for `nRF52840_xxAA` and `STM32F723VETx` (the F723's name here is the repo's; `STM32F723VE` is the family) |
| 0.3 tools for DFU | `dfu-util --version`, `arm-none-eabi-objcopy --version` | both print a version |
| 0.4 the build the simulation checked | `git rev-parse --short HEAD`; `cargo test --locked` | a clean tree and all tests passing; note the hash: the firmware versions below carry it |

## 1. STM32F723 (the keys), over the board's own USB-C

Bridge PP1 for the whole flash (BOOT0 to 3V3, a solder blob). Needs U304 and Y1 soldered.

| Step | Command | Expect |
|---|---|---|
| 1.1 build | `cargo fw-build` | `Finished release`; `lykboard-bootloader` 22,548 B (68.8 % of its 32 KB), app 173,780 B with the default features |
| 1.2 bootloader image | `arm-none-eabi-objcopy -O binary target/thumbv7em-none-eabihf/release/lykboard-bootloader lykboard-bootloader.bin` | a file of about 22.5 KB |
| 1.3 ROM loader visible | plug the USB-C with PP1 bridged; `dfu-util -d 0483:df11 -l` | a line with `0483:df11` ("STM32 BOOTLOADER"). None: check PP1, Y1, then U304 |
| 1.4 flash the bootloader | `dfu-util -d 0483:df11 -a 0 -s 0x08000000 -D lykboard-bootloader.bin` | `Download done.` / `File downloaded successfully` |
| 1.5 unbridge, replug | remove PP1, unplug, plug in; `lsusb -d 1209:0002` | the bootloader waits for an app: `1209:0002` |
| 1.6 flash the app | `cargo fw-flash` | `dfu-util` ends with `Download done.`; the keyboard re-enumerates as `1209:0001` |
| 1.7 hand over | `lykboard-calib info` | the version `0.1.0+g<hash>` of 0.4 (with `.dirty` if the tree was dirty): a plain version here means wrong packaging |
| 1.8 calibrate | `lykboard-calib calibrate` | per README. This is the gate of the hardware plan: USB HS enumeration and the scan time decide whether the MCU stays |

If 1.6 leaves you at `1209:0002`: R1C1 reads as held, or the app crashed three times in a row (README).

## 2. nRF52840 dongle (board v3, BC840M), over SWD

Probe: Raspberry Pi Pico with debugprobe, or an ST-Link, on the five pads (3V3, DIO, CLK, RST, GND; underside TP1-TP5).
Nothing else is connected to the dongle during this: not the PC's USB.

| Step | Command | Expect |
|---|---|---|
| 2.1 build | `cd radio-fw && cargo rx` | `Finished release`; 36,012 B (3.5 % of 1 MB), static RAM 4,332 B |
| 2.2 probe sees the chip | `probe-rs info --chip nRF52840_xxAA` | the nRF52840 and its ROM table; if APPROTECT is set the next step recovers it |
| 2.3 erase (recovers a locked module; erases the UICR too) | `probe-rs erase --chip nRF52840_xxAA --allow-erase-all` | `Erasing done` |
| 2.4 flash | `probe-rs download --chip nRF52840_xxAA --binary-format elf target/thumbv7em-none-eabihf/release/lykboard-receiver` | `Finished` with the programmed size near 36 KB |
| 2.5 first boot | `probe-rs reset --chip nRF52840_xxAA` | the first boot writes `UICR.PSELRESET` = 18 (both words) and `NFCPINS`, then resets itself once; the LED blinks fast = running with no pair key |
| 2.6 UICR | `probe-rs read --chip nRF52840_xxAA b32 0x10001200 2` | `00000012 00000012` (unverified syntax; README gives the write form) |
| 2.7 RST pad | touch RST to GND | the chip resets (the pad is a reset only after 2.5) |
| 2.8 USB | unplug the probe, plug the dongle into the PC; `lsusb -d 1209:0003` | one device with a keyboard, consumer control, mouse, gamepad and a vendor HID. Flaky: replace R2 / R3 (22 ohm) by 0 ohm |
| 2.9 status | `lykboard-calib radio status` | `dongle    link no key, 2.4 GHz key none` |

## 3. nRF52840 keyboard radio (E73), over SWD (J800)

| Step | Command | Expect |
|---|---|---|
| 3.1 build | `cd radio-fw && cargo kb` | 197,252 B (19.2 % of 1 MB), static RAM 23,520 B |
| 3.2 erase, flash, reset | the same three `probe-rs` commands as 2.3 to 2.5 with `target/thumbv7em-none-eabihf/release/lykboard-radio` | as 2.3 to 2.5; no LED on this module |
| 3.3 F723 with the radio | `cargo fw-build-wireless && cargo fw-flash --features wireless` (rev C board) | `Finished`; DTCM 60,720 B (92.7 % of 64 KB); then `lykboard-calib info` shows the new hash |
| 3.4 keyboard status | `lykboard-calib radio status` (keyboard on the cable) | `keyboard  mode ble, link ...` with `2.4 GHz key none`; if the F723 cannot reach the radio (UART8 1 Mbaud, WAKE/IRQ) the status says so |

## 4. The 2.4 GHz link

| Step | Command | Expect |
|---|---|---|
| 4.1 select the dongle | `lykboard-calib radio mode 2g4` (or tap `Fn+Space`) | no error; the mode needs no hand |
| 4.2 pair | `lykboard-calib radio pair`; hold the dongle's button (under 5 s) when asked; then `Fn+Space` held 2 s | `Paired (key xxxxxxxx). ...`; the dongle LED goes steady for 1 s when the keyboard connects |
| 4.3 both ends agree | `lykboard-calib radio status` (once per device) | the same `2.4 GHz key xxxxxxxx` on both; dongle `link connected` |
| 4.4 type | unplug the keyboard's cable, type on the cell | keys reach the PC; the simulation says: median 1.7 ms scan-to-host in clean air (`docs/wireless-sim-report.md`), so anything over about 5 ms median in a quiet room is a finding |
| 4.5 idle | leave it alone 2 minutes, press a key | the first key arrives at once (the Idle tier keeps a 200 ms keepalive); the PC does not wake from sleep on its own |
| 4.6 pull the dongle | unplug the dongle, type, replug | typing resumes; the simulation says the link returns within 120 ms of the replug |
| 4.7 forget | hold the dongle's button 5 s | `lykboard-calib radio status`: `link no key, ... key none` |

## 5. What to measure first (the simulation cannot)

1. Latency: `lykboard-bench`-style timestamps over USB with the dongle and the cell: median, p99 (simulation: 1.7 / 3.9 ms clean).
2. Retries: the keyboard's counters at 0 dBm in your room (design rule: raise TX power only above 10 % retries); Wi-Fi 1 or 6 on the
   dongle's channel is the case to try (simulation: fine at 20 % airtime, p50 206 ms at 60 %).
3. Current: the radio alone in Active and Idle (assumed 0.5 mA and 0.05 mA of average radio current in the simulation).
4. Range with the real antennas (the BC840M's PCB antenna on the 11.4 mm board is unverified).

## 6. Several Bluetooth hosts (branch `multihost-ble`; nothing below has ever run)

Needs section 3 (keyboard module and F723 with `wireless`) and three Bluetooth hosts: say a phone, a Linux or Windows PC, a
Mac or tablet, and an app such as nRF Connect on a spare phone for the stranger test. Write every time down: the point is
numbers the simulation cannot give. Keys: `Fn+Enter` held + `1`/`2`/`3` selects, `Fn+Del` (+ digit) held 2 s pairs
(`docs/USAGE.md`); `lykboard-calib radio hosts` after each step.

| Step | Do | Expect (design; record what happens) |
|---|---|---|
| 6.1 an old page | flash a module with the **old** firmware, pair a host, update to this one | `radio hosts`: slot 1 paired (the version 1 record becomes slot 0), live slot 1, and the host reconnects without pairing again |
| 6.2 pair three | pair host A into slot 1, B into 2, C into 3 | magenta blinks, passkey if shown, green; each host lists `lykboard N`; `radio hosts` three paired with different address tails |
| 6.3 same host twice | try to pair host A into slot 2 | refused: red blink, `radio hosts` last problem "already paired in another slot"; slot 2 keeps B |
| 6.4 switch 20 times | 1, 2, 3, 2, 1, ... 20 switches by the chord; note the time from the chord to the first key on the new host (stopwatch or the bench's timestamps) | every switch ends green; record median and worst reconnect (unknown: directed advertising 8 s, then the fallback), and any switch that needed more than one try |
| 6.5 stuck keys | hold a letter on host A, switch to B, release; then the other way; also hold Shift | no key stays down on A (it stops repeating at the switch), nothing repeats on B, a key held at the switch types nothing on B until let go and pressed again |
| 6.6 host off | switch to a slot whose host's Bluetooth is off; wait; turn it on at 1 min, again at 6 min | blue blinks at the switch; reconnects within the search (record how long); after 5 min the keyboard is quiet (`radio hosts`: "did not answer") and the next key press starts the search again |
| 6.7 power cut | in each state (connected, searching, pairing open, 1 s after a switch, 15 s after a switch) pull the cell or press the switch | back on the slot that was live 10 s or more before the cut (a switch younger than 10 s may come back on the previous slot: the flash write waits 10 s, by design); bonds intact in all |
| 6.8 pairing timeout | open pairing in slot 1 (which has a host) and do nothing for 70 s | the old host of slot 1 is connected again, one red blink at the 60 s, `radio hosts` says the window ran out |
| 6.9 replace a host | pair a new host D into slot 3 | C is gone from slot 3 (cannot connect), D works; the other slots untouched |
| 6.10 forget | `radio forget-slot 2` with `Fn+Space` held | slot 2 empty; selecting it: red blink and nothing advertises (check with nRF Connect that no `lykboard 2` shows) |
| 6.11 stranger | with a bond in slot 1 and slot 1 live, scan and connect to it from nRF Connect | record what is advertised (a directed advertisement is not visible to a scanner; the undirected fallback after 8 s for a host with an IRK is, under the name `lykboard 1`); a connection from the stranger gets no keys, is dropped, and cannot pair |
| 6.12 each OS | repeat 6.4 on Linux, Windows, macOS, Android, iOS | note which hosts reconnect during the directed phase (fast) and which only after the fallback (private addresses), and any that never do |
| 6.13 dongle and back | `Fn+Space` tap, type, then `Fn+Enter` held + `1` | module restarts each time (about a second), no key stuck on either side |
| 6.14 flash write while typing | change `radio battery-leds` while typing on a connected slot | no dropped link, no lost key (a write stalls the CPU for about 85 ms) |
| 6.15 the dongle | update the dongle's firmware on a dongle with a stored key | it keeps the key (its old record is version 1) |
| 6.16 range | walk away from the host and back, in the same room and through a wall | link loss, then recovery within the search; keys held at the loss are released on the host |
| 6.17 current | measure the module while searching (fast, slow, quiet) and connected idle | fills the numbers behind "5 minutes then quiet" in `docs/wireless.md` 10.7 |

