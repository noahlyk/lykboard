# First flash of the radio module from the F723 (SWD)

**Written, linted, and tested against a software model of the chip. It has never run on an nRF52840, on the F723's pins,
or on a board: nothing here is measured.** Branch `swd-flash` (from `wireless-final`, 2026-12-20).

Goal: the keyboard's own STM32F723 flashes the nRF52840 radio module (E73-2G4M08S1C, U800) over SWD, so that the owner
needs no debug probe (a Raspberry Pi Pico with `probe-rs` was the plan). The board already has the wires: SWDIO is
`RADIO_SWDIO` = U800 pin 37 = U300 pin 85 (PD4), SWCLK is `RADIO_SWCLK` = U800 pin 39 = U300 pin 84 (PD3), nRESET is
`RADIO_RST` = U800 pin 26 (P0.18) = U300 pin 88 (PD7, open drain); the same three nets go to the J800 pads 2, 3 and 4
(`pcb/kicad/netlist.md`).

## In plain words

1. The PC runs `lykboard-calib radio swd-flash --dry-run`. The keyboard (on USB) asks for `Fn+Space` held 2 s, then
   connects to the module, reads its debug port ID, part number, flash size and lock state, and prints them. Nothing
   is changed. This is the first thing to run on a real board.
2. `lykboard-calib radio swd-flash --bootloader lykboard-boot.bin --app lykboard-radio.bin` (also asks for the hand):
   the F723 erases the whole chip (which also removes a lock), the PC streams the bootloader, the app and the UICR words
   in 48-byte pieces, the F723 writes each piece into the module's flash, the PC reads every byte back and compares, and
   the F723 resets the module so it boots the image. Everything is checked; any failure ends with a plain sentence.
3. `lykboard-calib radio swd-recover` only erases (for a locked chip).
4. The SWD pins are parked (analog) all the time except inside such a session. A session ends on `Exit`, or by itself
   after 60 s without a request, and then the radio link comes back.

## Where the code is

| Layer | File | What it does | Tests |
|---|---|---|---|
| wire | `radio-link/src/swd.rs` | ADIv5 SWD host: line reset, JTAG-to-SWD, request packet, ACK, parity, WAIT / FAULT / RESEND, DPIDR, SELECT, CTRL/STAT power-up, MEM-AP CSW/TAR/DRW with the 1 KB wrap, sticky-error checks | unit + `radio-sim/tests/swd_wire.rs` |
| chip | `radio-link/src/swd_nrf.rs` | nRF52840: CTRL-AP (IDR, APPROTECTSTATUS, ERASEALL), FICR, NVMC (WEN, READY, page and UICR erase), word writes with repair, read-back verify, AIRCR reset | `swd_wire.rs`, `swd_faults.rs` |
| service | `radio-link/src/swd_service.rs` | what the F723 runs: the vendor command `SWD` 0xEB, gating, one session, no image kept | `swd_e2e.rs`, `radio-link/tests/swd_codec.rs` |
| PC | `radio-link/src/swd_host.rs` | the sender: windows, resync, verify, recover | `swd_e2e.rs` |
| calib | `calib/src/radio_swd.rs` | `radio swd-flash`, `swd-recover`, `.bin` / ELF loading, the plan check, messages | its own 9 tests (service and chip model behind a fake device) |
| F723 | `board/src/swd.rs`, `app/src/wireless.rs` | PD3 / PD4 / PD7 as `SwdPort`; session in a static; quiet radio task | compiled and linted for thumb only |
| model | `radio-sim/src/nrf_swd.rs` | the nRF52840 at the bit level (below) | it is the test bench |

`radio-link` is the home (not `common`): `common` is linked into the wired build and the bootloader, `radio-link` only into
the `wireless` app and the host tools; the wired app has the same size and the same DTCM before and after (section Limits).

## Wire protocol (vendor command `SWD` = 0xEB)

64-byte reports like every vendor command. Byte 0 is `0xEB`, byte 1 the op. Answers: byte 1 `result` (OK 0, NEEDS_HAND 2, SWD 6),
byte 2 the op, byte 3 the mode (0 off, 1 read-only, 2 armed), byte 4 a `code`, bytes 8-11 a detail word, bytes 12-59 a body.

| Op | Request bytes | Does | Needs |
|---|---|---|---|
| 0 `Enter` | armed (1), kHz (2) | starts a session: the radio UART goes quiet, nRESET is released, SWCLK / SWDIO become outputs | **the hand** (`Fn+Space` 2 s); a read-only session needs it again to become armed |
| 1 `Exit` | | closes NVMC writes, parks the pins, restores the radio link | |
| 2 `Status` | | mode, where the next byte goes, SWCLK cycles used, service version | |
| 3 `Connect` | | line reset, DPIDR, power-up, CTRL-AP ID, lock state, FICR (part, variant, RAM, flash) | session |
| 4 `EraseStart`, 5 `ErasePoll` | | CTRL-AP ERASEALL, one status read per poll (each request is a few ms at most) | armed |
| 6 `Segment` | address | the next `Write` goes here (flash or UICR, word aligned) | armed, erased in this session |
| 7 `Write` | address, length (4 to 48, whole words), data | writes at the chip's next address only (a repeat is acknowledged and not written again; a gap is `BAD_OFFSET` with the right address) | armed, erased, segment |
| 8 `Read` | address, words (1 to 12) | flash, UICR or FICR only | session |
| 9 `Run` | how (AIRCR, CTRL-AP reset, nRESET pin) | resets the module | armed |

Versioning: the wireless vendor range 0xE0 to 0xEF has been extended before (`UPDATE` 0xE7, `HOST` 0xE9) without touching
`protocol::PROTOCOL_VERSION` (still 9: that number is for the main protocol, and a bump would collide with the depth-stroke
branch's); the new command carries its own `SERVICE_VERSION` (1) in `Status` and `Enter`. A firmware without the service answers
`BAD_ARGUMENT` (a wireless build from before) or the protocol's `UnknownCommand` (a wired build): both are result byte 1, and
the tool says "no SWD service, update the F723 over USB first".

Streaming (`swd_host.rs`): 4 chunks of 48 bytes make a window. Each answer carries the chip's next address, so the sender
knows at once which bytes are in. A report without an answer is sent again (6 tries); a repeated chunk is not written
again. If the sender and the chip disagree (a lost window, a restarted service) it asks `Status` and carries on from the
chip's address instead of starting over. The tests lose 4 % of the requests and 4 % of the answers, and kill 12 reports in a
row mid-image: the flash is exact and no word is written more than the chip allows (two writes between erases).

## Gating: how a stray packet or key cannot erase the radio

* Nothing runs before `Enter`, and `Enter` asks `Fn+Space` held 2 s on the physical keys, the same `gesture::Confirm` that
  guards the pair key and Bluetooth pairing (read before any keymap, 10 s window, used up by one command). A thousand random
  vendor reports without it move no pin (`nothing_works_without_enter_and_the_pins_stay_parked`).
* A session is read-only or armed, chosen at `Enter`. `--dry-run` is read-only: erase, write and run answer `NOT_ARMED`.
* Writes need an erase finished in the same session, a `Segment`, and strictly the chip's next address.
* The session ends by itself after 60 s (`Service::tick`, called by the radio task about every 20 ms), on `Exit`, and the
  tool always sends `Exit` on any error.
* While a session runs the radio task sends nothing, drains its queues, drops WAKE and keeps the UART decoder reset;
  afterwards it starts over (status every second brings the link back). nRESET (PD7) is released for the session and at the end.
* The wired build has none of it (feature `wireless`).

## Power

The module's VDD and VDDH (U800 pins 19 and 23) are on the `+3V3` net, the F723's own rail (`pcb/kicad/netlist.md`: `U800.19`,
`U800.23` next to `U300.6` etc.), from U301 (AP2114H) after the BQ24075's SYS. So the module is powered whenever the F723 runs,
and the service is only reachable over USB, where SYS follows the 5 V (`docs/wireless.md` section 4). No separate step. If the
tool gets no answer on SWD it says: "is the keyboard powered (USB cable or cell + switch), is U800 soldered, are the SWD nets
(PD3, PD4) intact? The module's 3V3 is the same rail as the F723's". (The F723 runs at 216 MHz whenever USB is up; the SWD
clock delay is computed for that.)

Not known: how the shared rail behaves while the module writes flash (the F723 and the module share it; not measured).

## The model and what it proves

`radio-sim/src/nrf_swd.rs` implements the target at the bit level behind the same `SwdPort` trait the F723 implements, clock edge
by clock edge: the line-reset and 0xE79E detection, the request header with parity, turnaround, ACK, data, parity; DP registers
(DPIDR, CTRL/STAT with a delayed power-up acknowledge, SELECT, RDBUFF, RESEND, ABORT, sticky flags, "DPIDR first after a line
reset"); AP 0 with CSW, TAR (the low 10 bits wrap), DRW, posted reads; AP 1 (CTRL-AP); FICR; UICR; NVMC with CONFIG, READY, word
writes that only clear bits and stall the bus 41 us, page and UICR erase 85 ms; ERASEALL 295 ms; APPROTECT old (opens at the
reset after an erase) and improved (open after an erase, closed again by every reset unless `UICR.APPROTECT` = 0x5A);
AIRCR reset. Faults: WAIT bursts, FAULT, no ACK, a bad ACK, bad read parity, a flipped data bit, a flipped request bit, power loss
before a transaction or in the middle of a flash word, random bit errors on the line. Counters: bus contention, protocol-order
violations, flash words written more than twice.

**Everything in it is my reading of the documents below, not a measurement.** If the chip differs, the tests are right about
the code and wrong about the chip.

## Sources

Read in this session:

* CMSIS-DAP "DAP_Transfer" (`arm-software.github.io/CMSIS-DAP/latest/group__DAP__Transfer.html`): request bits APnDP, RnW, A2, A3;
  SWD ACK values OK 1, WAIT 2, FAULT 4 (read LSB first it is 0b001, 0b010, 0b100).
* probe-rs `architecture/arm/sequences.rs`: line reset (SWDIO high for at least 50 cycles, then idle low), the JTAG-to-SWD switch
  `0xE79E` (16 bits, least significant bit first), "more than 50 cycles high, at least 2 idle cycles" before the first request.
* probe-rs `vendor/nordicsemi/sequences/nrf52.rs`: CTRL-AP registers RESET 0x00, ERASEALL 0x04, ERASEALLSTATUS 0x08,
  APPROTECTSTATUS 0x0C (non-zero = open), and the order reset pulse, ERASEALL, poll to 0, reset pulse, re-check.
* embassy-nrf 0.11 `src/lib.rs` and `chips/nrf52840.rs`: UICR addresses (`PSELRESET` 0x10001200 / 0x10001204, `APPROTECT`
  0x10001208 = 0x5A for HwDisabled, `NFCPINS` 0x1000120C), improved APPROTECT from build code `F` (FICR `INFO.VARIANT`
  at 0x10000104, third letter), the `APPROTECT.DISABLE` register at 0x40000558.

From memory, not re-read here (check before trusting): Arm IHI 0031 (ADIv5) request/ACK/data/parity/turnaround structure and
the DP/AP register map, the 1 KB limit of TAR auto-increment, CSW = 0x23000052 (the value debuggers commonly send for a 32-bit
auto-increment access on a Cortex-M); nRF52840 Product Specification: FICR `INFO.PART` 0x10000100, `INFO.RAM` 0x1000010C, `INFO.FLASH`
0x10000110, NVMC `READY` 0x4001E400, `CONFIG` 0x4001E504, `ERASEPAGE` 0x508, `ERASEUICR` 0x514, 41 us per word write, 85 ms page
erase, two writes per word between erases, CTRL-AP IDR 0x02880000, DPIDR 0x2BA01477; Armv7-M AIRCR 0xE000ED0C and the
`SYSRESETREQ` key 0x05FA0004.

Bit sequences are checked in `swd_wire::connect_puts_the_specified_bits_on_the_wire` (a recorder on SWDIO: 56 ones, 0xE79E LSB
first, 56 ones, 4 idle zeros, the DPIDR request 0xA5, the turnaround, ACK and data released, the ABORT write with its parity) and in
`swd.rs` unit tests (all seven request bytes against hand-derived values, all 256 bytes in `swd_codec.rs`).

## Clock and time

The F723 drives each edge with a single BSRR store and spends each half period in `cortex_m::asm::delay` of
`cpu_hz / (2 * kHz * 1000) - 12` cycles (the 12 is a guess for the store, the call and the loop start; to be measured with a
logic analyser). At 216 MHz: 1 MHz = 96 cycles a half period, 4 MHz = 15. GPIO speed is set to very high. The service accepts
50 to 4000 kHz and defaults to **1 MHz**: slow enough that the loop overhead and a few centimetres of track cannot matter, fast enough
that nobody waits. Why not more: above about 4 MHz the delay loop is shorter than its own overhead, so the number the tool asks
for stops being the number the pins do; the nRF52840's documented SWD ceiling is not something I read here. Start the first bench
run at `--khz 250` and move up while the dry run stays clean.

Model results (the model's time, from the SWCLK cycles plus WAIT retries plus the waits for ERASEALL and NVMC; a real image has
some blank words that are skipped, so these are upper bounds on the SWD part; each includes the full erase 0.3 s, the write and the
read-back of every byte):

| Image | SWCLK | NVMC READY polled | SWD time | SWCLK cycles | Reports |
|---|---|---|---|---|---|
| 250 KB | 1 MHz | every 16 words | **10.3 s** | 10 M | 10,441 |
| 500 KB | 1 MHz | every 16 words | **20.4 s** | 20 M | 20,857 |
| 500 KB | 4 MHz | every 16 words | **9.1 s** | 35 M | 20,857 |
| 500 KB | 1 MHz | after every word | 41.0 s | 40 M | 20,857 |

Why 4 MHz is not four times faster: a word write stalls the chip's bus for 41 us and the debug port takes one request at a time, so
about 42 us a word is spent whatever the clock; at 1 MHz about 120 us a word is the wire. The real images are 222 KB (keyboard radio app) +
4 KB (bootloader): about 9 s at 1 MHz. The dongle's app is 43 KB: under 2 s.

**Not in these numbers:** the USB round trip of each 64-byte report. At 1 ms per hidapi write-and-read that adds about 2 ms a
report, about 21 s for the 10,441 reports of 250 KB, comparable with the SWD time. Pipelining several reports before reading the answers
is not implemented (the tool is strictly one request, one answer). Expect about 30 s for the keyboard's first flash on a first try.

**READY polling.** The request was a READY poll for each word; the default is every 16 words (and at the end of every 48-byte
write), because a poll costs four transactions and the chip's own bus stall already paces the writes (a DRW write while the NVMC is
busy is answered WAIT). `NrfConfig::ready_every_words` is 1 in the "every word" row, and the tests run 1, 2, 7, 16 and 64.
Every byte is read back, so a missed completion shows up as a mismatch.

## What a repeat does to the chip

* Word writes: a block that fails is read back and only the words that still differ are written again; a word that cannot become
  the wanted value without an erase is an error (`NeedsErase`). A repeated report is acknowledged without a second write. Written
  words: 0 above the limit in every test (`overwrites == 0`), including a power loss in the middle of a word.
* Blank words (0xFFFFFFFF) are not written (the chip is blank after ERASEALL), which is also what makes padding free.
* Errors in the middle: reads and writes are retried 3 times, each after a reconnect (line reset, DPIDR, power-up); a WAIT is
  retried 2000 times then aborted; a FAULT clears the sticky flags and reconnects; the polls for READY, ERASEALL and the power-up
  acknowledges have limits (0.3 s, 3 s, 20 ms). A dead chip ends a run in under 5,000 transactions.
* `NVMC.CONFIG` stays at WEN between 48-byte writes (a third of the transactions); `Exit` and `Run` end it, and a reset puts it back.

## UICR and the access port

`swd-flash` writes `UICR.PSELRESET[0]` and `[1]` = 18 (`--no-uicr` skips it): without them P0.18 is an ordinary pin, so the RST pad
and the F723's reset line (PD7) do nothing, and a reset by `--reset pin` has no effect. The app also writes them on its first boot
(embassy-nrf `init`) and would reset once; writing them here saves that reset and makes `first-flash-checklist` 2.6 read
`00000012 00000012` from the start.

On nRF52840 from build code F on (FICR `INFO.VARIANT` third letter, read after the erase) the flash also gets `UICR.APPROTECT` =
0x5A: without it the access port closes at every reset and the first boot has to write the word itself and reset once more. Whether
a given module is "new" silicon, what an erased UICR means after a reset on it, and whether the erase really leaves the port open
until the reset: unverified, and the one place where reality can invalidate the flow. The flow is arranged so that both readings
work in the model: after ERASEALL the port is looked at before any reset; the chip is reset only if it is still closed.

## First bench checks (none done)

In this order, stop at the first that fails:

1. A multimeter on `+3V3` and on J800 pin 1 with USB only; U800 soldered; J800 pads not bridged.
2. `radio swd-flash --dry-run --khz 250`: expect debug port ID `0x2ba01477`, part `0x52840`, flash 1024 KB, RAM 256 KB, protection
   open (or LOCKED). A blank Ebyte module may be either. No answer: scope SWCLK (PD3) and SWDIO (PD4) at the J800 pads; the first
   request is `0xA5` after 56 ones, 16 bits `0x9E 0xE7`, 56 ones, 4 zeros.
3. Measure the real SWCLK against the setting (250, 1000, 4000); raise `--khz` only while the dry run stays clean.
4. `swd-recover` on a module you can afford to erase: time the erase (the model says 0.3 s); see whether the port is open after it
   and after a reset; read `INFO.VARIANT`.
5. `swd-flash` with the bootloader and app: check the read-back, then `lykboard-calib radio status` (the module answers on the UART
   after the replug), then `first-flash-checklist.md` 3.4.
6. Pull USB in the middle of a write once: the next run must recover (erase starts over).
7. USB round trip per report (the 30 s estimate), and that the IWDG (4 s) never fires during an erase poll.
8. The first reset: does the module boot the bootloader and the app, does P0.18 reset after PSELRESET, does `+3V3` hold during the
   writes.

## Flashing a dongle with the keyboard's F723

The dongle (board v3, BC840M, `pcb/receiver`) has the same five pads and no F723: 3V3, DIO (SWDIO), CLK (SWCLK), RST, GND
(TP1 to TP5). The keyboard's J800 pads are, in order, 1 `+3V3`, 2 `RADIO_SWDIO`, 3 `RADIO_SWCLK`, 4 `RADIO_RST`, 5 GND
(`pcb/kicad/netlist.md`). Wire DIO to 2, CLK to 3, RST to 4, GND to 5, and flash with `--kind dongle` and the dongle's two images
(`lykboard-boot-dfu` and `lykboard-receiver`, built by `cargo bl-rx` and `cargo rx`).

What must be true first:

* **The keyboard's own U800 must not be fitted yet** (or be removed). It sits on the same SWDIO and SWCLK nets; two nRF52840 on one
  SWD line both answer a DPIDR read. The natural order: flash the dongle through J800 before U800 is soldered (the E73 is not bought
  yet).
* **Power the dongle from its own USB, not from the keyboard's 3V3.** Leave pad 1 (+3V3) unconnected and plug the dongle into any USB
  power source; the signals are 3.3 V on both sides and the grounds are joined by pad 5. Do not connect the keyboard's 3V3 to the dongle
  while its USB is plugged in: that would put two supplies on one rail (and the dongle's AP2112K output would be driven backwards).
  If the dongle is to be powered from the keyboard instead, leave its USB unplugged and use pad 1; never both.
* Check with a meter that nothing is shorted between the dongle's 3V3 and GND, and that J800 pad 1 is not joined to the dongle.
* Keep the dongle's RST pad: `UICR.PSELRESET` is blank on a new module, so it does nothing until this flash has run.
* The dongle comes up in USB DFU mode afterwards with `lykboard-boot-dfu` (`dfu-util -l` shows `1209:0004` for a moment, then the app).

This is documentation only (the F723 side is the same code); it has no test of its own except `--kind dongle` in the plan check.

## Limits (honest list)

* Never run on a chip, a F723 pin or a board; the board is not assembled and the E73 is not bought.
* The SWCLK rate, the loop overhead (12 cycles), the margin at 4 MHz, ringing on the 25 mm tracks: unmeasured.
* The model's chip behaviour (above) is my reading of documents, mostly from memory; real APPROTECT and reset behaviour may differ.
* The first reset: with nRESET not yet configured, `--reset pin` does nothing; `--reset aircr` (default) needs the AP open.
* USB time per report is not included; the sender does not pipeline.
* Enter's gesture and the radio task's quiet are the only protections against a program: a person who holds `Fn+Space` and runs the
  tool can erase the module, which is the purpose. The module's own update path (`radio update keyboard`) is untouched and still the
  way to update after the first flash.
* Not done: writing the 2.4 GHz pair key by SWD. `radio pair` after the first flash (it needs the hand on both ends) stays the way.
* `tools/dtcm-budget.sh`: wireless DTCM 35,528 B (54.2 %), +112 B for the service state; wired build unchanged.
