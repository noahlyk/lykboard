# Compatibility: will the board work on this computer?

Short answer: **no test on this desk can prove "every computer"**. What can be done is below: every descriptor the
board presents is checked against the USB 2.0 and HID 1.11 rules by host tests, the hosts that are known to be strict
(Windows' composite and HID drivers, a BIOS/UEFI keyboard driver, a full-speed hub, a KVM that reads only boot
reports) are replayed against the real USB stack, and the rest is spec reading. The gaps are listed honestly at the
end, with a 2-minute check for any new computer.

Firmware audited: lykboard `main` 63fb602 plus the fixes on this branch (`common/src/usbkbd.rs`). The live board on
the owner's PC (2026-12-30) still runs the firmware before these fixes.

## What the board presents (live, read-only)

`lsusb -v -d 1209:0001` and `sudo usbhid-dump -d 1209:0001 -e descriptor` on the owner's Linux PC, board on a root
port:

| Item | Value |
|---|---|
| Speed | high speed (480 Mbit) |
| bcdUSB / bcdDevice | 2.10 / 1.11 |
| VID:PID | 1209:0001 (pid.codes **test** PID) |
| Class | 0/0/0 (class per interface), EP0 64 bytes, 1 configuration |
| Strings | manufacturer and product `lykboard`, serial `LYK-` + 24 hex digits, LANGID 0x0409 |
| Configuration | 209 bytes, 8 interfaces, bus powered, remote wakeup, **100 mA** |
| BOS | USB 2.0 extension (LPM bit 0), Microsoft OS 2.0 platform capability |

| If | Class | Use | IN / OUT packet (HS) | bInterval |
|---|---|---|---|---|
| 0 | HID 1/1 (boot keyboard) | keyboard, 29-byte NKRO report (8-byte boot report on request) | 64 | 1 |
| 1 | HID | consumer control | 8 | 1 |
| 2 | HID | vendor (calib, keymux) | 64 / 64 | 1 |
| 3 | FE/01/01 | DFU runtime (WinUSB on Windows) | none | |
| 4 | HID | gamepad | 16 | 1 |
| 5 | HID | depth stream (178-byte report) | 256 (64 at full speed) | 1 |
| 6 | HID | mouse | 8 | 1 |
| 7 | HID | Plover HID | 16 | 1 |

All seven report descriptors read live match `common/src/hid.rs`, `gamepad.rs`, `stream.rs`, `mouse.rs`,
`plover.rs` byte for byte (the same bytes `tests/winusb.rs` asserts). Since 2026-12-30 the gamepad's descriptor has two
triggers (Z, Rz) after the sticks and a 14-byte report; that one has not been read live yet.

## Findings

Severity: **fails** = would fail on some real host; **deviation** = against the spec, tolerated by every host known
here; **cosmetic**.

| # | Severity | Finding | Evidence | Status |
|---|---|---|---|---|
| 1 | fails | A host that neither sets a protocol nor reads interface 0's report descriptor (many KVM switches, fixed-format hosts, a BIOS that skips SET_PROTOCOL) got the 29-byte NKRO report on a boot-keyboard interface: garbage keys, or an overrun of its 8-byte buffer. | HID 1.11 7.2.6 (device starts in report protocol), F.4 (the system *shall* send SET_PROTOCOL, i.e. some do not); code: `hid_task` sent NKRO unless SET_PROTOCOL(boot). | **Fixed**: `usbkbd::Keyboard::boot_format`: boot reports until the host has read the keyboard's report descriptor or chosen a protocol (details below). |
| 2 | deviation | GET_REPORT and GET_IDLE on the boot keyboard were stalled (embassy-usb's default). HID 1.11 Appendix G marks both *Required* for a boot keyboard. | embassy-usb 0.6 `class/hid.rs` control_in; HID 1.11 Appendix G table. | **Fixed**: `usbkbd::Requests` answers GET_REPORT (input: current keys in the format in force; output: LEDs) and GET_IDLE. |
| 3 | deviation | SET_IDLE with a duration was accepted and ignored; HID 1.11 7.2.4 says the report is sent again when the period passes. Linux, Windows and EDK2 never set one (Linux `hid_set_idle(.., 0, 0)`; EDK2 `InitUSBKeyboard` sends none). | HID 1.11 7.2.4; Linux `usbhid/hid-core.c`; EDK2 `UsbKbDxe/KeyBoard.c`. | **Fixed**: `hid_task` repeats the current report at the idle rate; default stays indefinite. |
| 4 | deviation | The all-keys-up report before a reboot into the bootloader went out as 29 bytes even under the boot protocol. | `hid_task`. | **Fixed** (format in force). |
| 5 | deviation | bMaxPower 100 mA, the board draws more: about 320 mA, 440 mA with LEDs at their cap (`usbpower` estimates, **not measured**). No PC or hub measures it; a bus-powered hub's supply can sag, which the low-power profile (`usbpower`) answers by switching the LEDs off. Phones and tablets with weak ports (an iPad camera adapter) may cut the port. | `common/src/usbpower.rs`. | Kept: declaring 500 mA makes Linux and Windows refuse the board behind any bus-powered hub (the reason it was lowered). |
| 6 | deviation | Suspend current: about 90+ mA, the spec allows 2.5 mA. Hosts do not measure it; a laptop asleep keeps the port powered or cuts it (then the board starts over on wake and re-enumerates). | `common/src/suspend.rs` (states it: no setting makes the board suspend-compliant). | Unchanged (needs a Stop-mode suspend in firmware). |
| 7 | deviation | A host whose first SETUP comes more than 3 s after 5 V (a PC switched on with standby power on the port, a slow BIOS) finds everything on before it configured the board (the charger fallback, `ENUMERATE_MS`). It configures normally; the board goes back to wired at once (`power::source`). | `common/src/usbpower.rs` `Budget::step`, `power.rs`. | Unchanged; harmless on PCs. |
| 8 | risk | VID:PID 1209:0001 is pid.codes' test PID: "reserved for use in private testing ... MUST NOT be used on any device that will be redistributed, sold, or manufactured" (pid.codes/1209/0001). On Windows a driver someone installed for another 1209:0001 gadget (Zadig/libusb) would bind to this board; macOS keeps the keyboard type per VID/PID; Linux's hwdb names it "pid.codes Test PID" (live `lsusb`). | pid.codes page; live lsusb. | **Proposal, not changed**: request real PIDs (see below). |
| 9 | cosmetic | BOS USB 2.0 extension has LPM bit 0; `lsusb` prints "Missing must-be-set LPM bit!". The board does not do LPM, so 0 is what it should say; the "must" is for SuperSpeed devices. | live lsusb. | Unchanged. |
| 10 | cosmetic | Plover HID's descriptor is Plover's own (a Logical collection, no Logical Minimum); Windows' parser takes it. | `tests/hid_descriptors.rs`. | Unchanged. |
| 11 | info | Windows 7 has no Microsoft OS 2.0 support: the DFU interface shows without a driver there (a yellow mark); the keyboard is unaffected. | Microsoft OS 2.0 spec: Windows 8.1 and up. | Unchanged. |

Checked and fine (no finding): interface 0 is the boot keyboard (3/1/1) with its HID descriptor between the interface
and endpoint descriptors (HID 1.11 F.3); every interface number, endpoint address, packet size and bInterval is legal at
both speeds; the other-speed configuration and the device qualifier are answered (embassy-usb stalls the first,
`usbctl` answers it); the full-speed configuration clamps the 256-byte stream endpoint to 64; one configuration and
class 0, so Windows loads its composite driver; string 0 is US English and the serial has only characters Windows takes
into an instance ID (none <= 0x20, > 0x7F or ','; Microsoft, IRP_MN_QUERY_ID); remote wakeup waits the 5 ms of idle
bus the spec asks (`suspend::may_wake`); USB-C: CC1 and CC2 each have their own 5.1 k to ground (R301, R302), so
C-to-C cables give 5 V; a SET_PROTOCOL(boot) host gets the BIOS keymap whatever profile is active
(`ProfileService::keymap_for(true)`, `Keymap::boot`): steno, gaming and home-row mods are off there.

### The report-format rule (finding 1)

| What the host has done | Keyboard report | Scan |
|---|---|---|
| SET_PROTOCOL since the last bus reset | that protocol | BIOS mode if boot |
| else: read interface 0's report descriptor since power-up (every OS: Linux, Windows, macOS, ChromeOS, Android, iPadOS) | 29-byte NKRO | normal |
| else: neither (KVM, fixed-format host, a BIOS that skips SET_PROTOCOL) | 8-byte boot report | BIOS mode |
| no USB host at all (cell, charger) | none | normal (the flag is only written on USB events) |

The descriptor read survives bus resets on purpose: Windows' HID driver resets the port to recover from errors and
goes on polling without reading the descriptor again. Linux reads it again after every reset (`hid_post_reset`).
A protocol set does not survive a reset (HID 1.11 F.3). Remaining blind spot: a host that reads the descriptor and
then ignores it while expecting boot reports without asking for them. No such host is known here; it would get NKRO
as before this change.

## Matrix

V = verified by a host test against the real USB stack or the real keymap code; S = spec or source reading only;
L = seen live on the owner's Linux PC; ? = not verifiable without that host.

| Host or situation | Expected | Evidence |
|---|---|---|
| Linux (owner's PC, root port, HS) | keyboard + all interfaces bound (usbhid), NKRO | L (lsusb -t: If 0-2, 4-7 usbhid; If 3 no driver, as intended) |
| Windows 10/11 | composite device, inbox HID drivers, WinUSB on the DFU interface, NKRO | V (`windows_enumerates_the_app`, `windows_takes_the_app_as_a_composite_device_by_default`, MS OS 2.0 tests); ? on real Windows |
| macOS | inbox HID, NKRO; Keyboard Setup Assistant once (pick ANSI) | S (Apple support "Specify a keyboard type"); ? |
| ChromeOS, Android | Linux usbhid | S |
| iPad / phone over USB-C | keyboard works if the port gives about 400 mA | S; ? (finding 5) |
| BIOS / UEFI setup, HS or FS | SET_PROTOCOL(boot), 8-byte reports, plain keymap, F1-F12, Del, arrows | V (`bios.rs`: EDK2-style start, a sentence typed at every phase of a 1 ms poll, whatever the profile; `a_bios_starts_the_keyboard_at_full_speed` through the stack) |
| BIOS with "fast boot" | no USB keyboard at all until the OS, any keyboard | S (firmware setting, not the board) |
| KVM switch (emulating, boot reports only) | boot reports, plain keymap | V (`a_host_that_never_chooses_gets_boot_reports`); ? on real KVMs |
| KVM switch (pass-through) | as the host behind it | S |
| Full-speed hub or port (12 Mbit) | everything works, stream at 64-byte packets, polls every 1 ms | V (`the_app_keeps_chapter_9_at_both_speeds`, `an_os_at_full_speed_gets_every_key_of_the_typing_profile`) |
| Bus-powered hub | configured (100 mA asked); LEDs may go off if its supply sags | V (descriptor); S (sag) |
| Powered hub, USB 3 port | as a root port (USB 2.0 device on the USB 2 lines) | S |
| USB-C to C cable | 5 V via the two 5.1 k Rd | S (pcb netlist) |
| Suspend / resume, remote wakeup | a key press wakes the host if the OS allows USB wake; the first key is kept (the report waits in the endpoint) | S (`usb_task`, `hid_task`); ? per host |
| Linux autosuspend (powertop) | allowed by usbhid (remote wakeup); first key after a wake is kept | S; L (power/control `on` on the owner's PC) |
| Windows selective suspend | off for HID by default | S (Microsoft, "Selective suspend for HID over USB devices") |
| Host never configures it | stays in its waiting state (half clock, sensors gated, LEDs off) under 100 mA (estimated) | S (`usbpower::Budget`) |
| Firmware update on Windows | `dfu-util` without a driver install (WinUSB from MS OS 2.0, app and bootloader) | V (descriptor tests); ? on real Windows |

## What is verified by test (host, `cargo test` in `firmware/`)

- `common/tests/winusb.rs`: chapter 9 and HID rules on every descriptor of the app and the bootloader at both speeds
  (device, configuration, other-speed configuration, qualifier, strings, report descriptor lengths), a checker that
  refuses broken ones, a Windows enumeration replay, a BIOS start at full speed with GET/SET_PROTOCOL, GET_REPORT,
  GET/SET_IDLE and the LED report, abandoned control transfers.
- `common/tests/bios.rs`: an EDK2-style host typing a sentence over 8-byte boot reports at full speed, every poll phase,
  every profile; the same for a host that never chooses; an OS at full and high speed with the typing profile's
  home-row mods (no lost key); the format rule over resets; the setup keys a BIOS needs.
- `common/tests/hid_descriptors.rs`: every report descriptor through a strict hidparse-like parser.

## Not verifiable here

- Real Windows, macOS, ChromeOS, iPadOS, Android machines; real KVMs and BIOSes (the BIOS is modelled on EDK2's
  source, which most PC firmware descends from, not on a captured trace).
- The board's real current (needs a USB power meter): findings 5 and 6.
- Signal quality on long or poor cables and through chains of hubs.

## VID/PID proposal (not done)

Request PIDs under 1209 from pid.codes for the app, the bootloader and the receiver (and the receiver's bootloader).
Their rules (pid.codes/howto): a public source repository, a recognised open-source licence with a LICENSE file (this
repo: GPL-3.0-or-later), a pull request adding `org/<name>/index.md` and `1209/<PID>/index.md`. Changing the IDs is a new
device to every OS once (Windows reinstalls drivers, macOS asks the keyboard type again) and needs `usb_ids`,
`tools/50-lykboard.rules`, keymux and the web page updated together. Decision is the owner's.

## 2-minute check on a new computer

1. Plug the board in directly (no hub). Type in a text field: letters, a capital, Enter.
2. Hold 7 letters at once (`asdfjkl`): all 7 appear (NKRO). Only 6 or a beep: the host or a KVM reads boot reports.
3. Windows: Device Manager has no yellow mark under Keyboards and Human Interface Devices (one under "Other devices"
   on Windows 7 is the DFU interface, harmless). macOS: if the Keyboard Setup Assistant opens, press the keys it asks
   for and pick ANSI. Linux: `lsusb -t` shows the board at 480M (12M behind a full-speed hub is fine).
4. Put the computer to sleep, press a key: it wakes (if the OS allows USB wake), and the next keys type.
5. Restart into the BIOS/UEFI setup (F2 or Del from the board; the F-keys may be under Fn) and move around with the
   arrows and Enter.
6. If the board will live behind a hub or KVM there, repeat 1, 2 and 5 through it.
