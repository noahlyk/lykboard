# Architecture

How the board works today, and where it is going. Status words: **exists** = written and host-tested (nothing has run on
hardware yet), **planned** = decided, not built, **open** = not decided. Detail lives in the linked files; this page is
the map.

## 1. The split in one table

| Part | Role | Status |
|---|---|---|
| **STM32F723 ("hands")** | Hall scan, calibration, rapid trigger, drift; layers, binds, mod-tap, SOCD, profiles, mouse keys, analog WASD; all USB (HS, 8 kHz); steno chord capture and typing the text the brain returns | exists (steno parts planned) |
| **ESP32-S3R8 ("brain")** | Steno engine only: dictionaries, orthography, capitalisation, undo, the lyk solver. Talks only to the F723 (SPI), never USB | planned (rev B) |
| **keymux on the PC** | Only what needs the OS: `CMD()` keys, window / game detection → profile switch, overlay, tape file, Unicode typing, optional solver help | exists as a daemon; board protocol planned |
| **Host tools** | `steno-calib` (calibration, profiles, SOCD, WASD, stream), `steno-bench` (measurements) | exist |

Rule (owner): **the board is as capable as keymux, except what needs the OS**; OS-bound jobs are HID messages keymux
serves when present. The board never needs keymux to be usable.

```
 76 Hall sensors ─ 10 muxes ─ 3 ADCs ─┐
                                      F723 ──USB HS──> PC (keyboard, consumer, vendor, DFU, gamepad, stream, mouse)
            ESP32-S3 + 32 MB flash ─SPI┘                  └─ keymux (optional, tag-team)
```

## 2. Hardware (rev A, routed)

| Block | Part | Notes |
|---|---|---|
| MCU | STM32F723VET6, LQFP-100 | 216 MHz M7, 256 KB RAM, 512 KB flash, internal USB HS PHY (the reason for 8 kHz) |
| Sensing | 76 × SC4702 linear Hall, 2.2 k / 22 nF RC each, 10 × SN74LV4051 8:1 mux into ADC1/2/3 | 8 select steps per scan, 48 µs calculated |
| Power | USB-C → PTC → TVS → AP2114H 3.3 V LDO; sensor rail 3V3A via 0.47 Ω + ferrite | about 230 mA typical, LDO about 0.65 W |
| USB | GCT USB4105-GF-A-060, USBLC6 ESD | HS pins to the connector; FS test pads TP13/TP14 for the ROM loader |
| PCB | 4 layers, 1.2 mm, all parts on the underside | `pcb/HANDOFF.md`, `make check` |
| Case | printed tray + FR4 plate, 3.0 mm under the PCB | parts under the PCB may be up to **2.5 mm** tall (0.5 mm air to the floor, `cad/src/check.py`) |

## 3. Firmware today (`firmware/`)

Rust, embassy, edition 2024. Crates: `common` (all logic, host-tested), `board` (F723 glue, USB HS PHY), `app`,
`bootloader` (USB DFU), `calib`, `bench`. Build and flash: `firmware/README.md`.

### 3.1 Scan path (every 125 µs)

```
mux select (BSRR) → 1 µs settle → ADC1/2/3 scan + DMA → frontend: filter, calibrated depth, rest drift
  → rt: per-key rapid trigger → keymap: layer resolved at key-down → engine: SOCD, binds, WASD, mouse
  → HID reports (keyboard NKRO, consumer, gamepad, mouse, depth stream)
```

### 3.2 Features

| Feature | Where | Status |
|---|---|---|
| Per-key actuation, release point, rapid trigger, dead zones | `rt.rs`, `settings.rs` | exists |
| 4 profiles (gaming, typing, steno, spare), live edits in RAM, `SaveProfile` to flash | `profile.rs`, `service.rs` | exists; a save stalls up to about 2 s (128 KB sector 7) |
| SOCD per key pair (neutral, last, first, depth wins) | `socd.rs` | exists |
| **Layers latched at key-down**: a held key keeps its layer until released | `keymap.rs` | exists; **reference behaviour**, any shared engine must keep it |
| Fn layer (media, F13-F24, navigation, modifiers on the home row) | `keymap.rs` | exists, compile-time tables |
| Mouse layer on held Tab: H J K L pointer, Y U I O wheel/pan, F D S buttons, A G back/forward, depth sets speed | `mouse.rs` | exists |
| Analog WASD → gamepad left stick (Fn+G) | `extras.rs`, `gamepad.rs` | exists |
| Depth binds (down / up / held, multi-point, mute) | `extras.rs` | exists |
| Rest-drift tracking (about 5 s slow, 0.15 s fast, limited to span/8) | `frontend.rs` | exists |
| Depth stream (all 76 depths per frame, up to 8 kHz) | `stream.rs` | exists |
| Measurement mode, `steno-bench` | `firmware/docs/benchmarking.md` | exists |
| Boot key (R1C1 at power-up → DFU) | `bootloader` | exists |

### 3.3 USB interfaces

| # | Interface | Notes |
|---|---|---|
| 0 | keyboard | boot subclass, 29-byte NKRO |
| 1 | consumer | own task |
| 2 | vendor HID | 64-byte commands, protocol v4: `firmware/docs/hid-profiles.md` |
| 3 | DFU runtime | |
| 4 | gamepad | analog WASD |
| 5 | depth stream | input only, off until asked |
| 6 | mouse | mouse keys |

### 3.4 Flash map (F723)

| Sectors | Size | Use |
|---|---|---|
| 0-2 | 48 KB | bootloader |
| 3 | 16 KB | calibration page |
| 4-6 | 320 KB | app |
| 7 | 128 KB | profile page (4 KB used) |

## 4. Firmware roadmap (no new hardware needed)

All host-testable in `firmware/common` now. Order matters where noted.

| # | Item | Status / depends on |
|---|---|---|
| 1 | **Profile page in a 16 KB sector** (removes the 2 s stall) | open owner decision; **before** item 2 |
| 2 | **Runtime keymap and layers** in flash (two copies + CRC), get / set / save over HID, inside profiles | missing: `BASE`, `FN_LAYER`, `MOUSE_LAYER` are `const` today |
| 3 | keymux layer actions (`MO`, `TG`, `TO`, priority) and mod-tap (permissive hold, chord / roll detection, double-tap hold, cross-hand unwrap, adaptive EMA timing), double-tap, one-shot mods | missing; port into a shared `no_std` engine crate; firmware semantics (key-down latching) win, `firmware/common/tests` must stay green |
| 4 | Profile switch only when all keys are up; an on-board toggle that overrides the host **until the next on-board toggle** | partly (switches apply between scans) |
| 5 | Profile-change event pushed to the host | missing (poll only) |
| 6 | Depth stream: activity filter with deadband, 100 ms heartbeat, µs timestamps | missing |
| 7 | Per-key modes: `normal`, `stream`, `raw/offload` (host processes the key); raw keys fall back to `normal` on heartbeat loss | partly (WASD slots only) |
| 8 | `CMD` keys: board sends a command **id** only; keymux maps id → command | missing |
| 9 | Recovery: key combo at plug-in resets profiles / keymap to defaults | check `bootkey.rs`, then add |
| 10 | Editor: `steno-calib` / keymux first; a WebHID page as an extra (WebHID needs Chromium, not Firefox) | missing |

## 5. Two-chip steno (planned, rev B)

### 5.1 Why

Full lyk theory **with the solver** on the board, so steno works on any machine. Dictionaries: 268,857 entries, about
5 MB; solver lexicon: 28 MB blob, decoded to a heap today (keymux RSS about 288 MB). Neither fits the F723.

### 5.2 Parts (estimates, about $8-13)

| Block | Part | Height |
|---|---|---|
| Brain | ESP32-S3R8, QFN-56 7×7, 8 MB PSRAM in package (the module is 3.2 mm: too tall) | 0.9 mm |
| Flash | 32 MB QSPI (W25Q256 class, WSON-8) | 0.8 mm |
| Clock | 40 MHz crystal 3225 | 0.8 mm |
| Power | buck 5 V → 3V3 + separate low-noise LDO for 3V3A | ≤ 2.5 mm; keep the buck away from sensors and ADC inputs |

Links to the F723 (about 10 pins, not yet checked): SPI, two IRQ lines, UART, brain `EN` and `GPIO0`, test pads for
the brain's USB and UART.

### 5.3 Stroke path

F723 detects stroke end → 4 bytes over SPI → dictionary hit: text back in well under 1 ms (estimate) → miss: solver
with a hard deadline (best-so-far), optionally racing keymux → F723 types the text. Typing as HID keycodes assumes
the host layout (US QWERTY); non-ASCII needs keymux, or Ctrl+Shift+U (GTK/IBus apps only), or an ASCII spelling.

### 5.4 Images and flashing

- One bundle: F723 image + brain image + versions. The F723 has no room for the brain image (512 KB flash), so the
  **brain keeps A/B images in its own 32 MB flash**; updates stream from the host through the F723 (DFU → SPI).
- Recovery: F723 drives `EN`/`GPIO0` into the ESP32 ROM loader and streams an image from the host over UART. The
  ROM loader is mask ROM: the brain cannot be bricked.
- Dictionaries and lexicon are their own partition, updated by `lyk deploy` → HID → F723 → brain.

### 5.5 Open checks, in order

| # | Check | Kills the plan if |
|---|---|---|
| 1 | Paper: free F723 pins for SPI + IRQ + UART + EN/BOOT, SPI/DMA conflicts with the ADCs | no pins |
| 2 | Paper: underside space for about 4 ICs + passives | no room |
| 3 | Paper: ESP32-S3 external memory map (flash > 16 MB, flash + PSRAM mapped at once), esp-hal memory-mapped flash | blob cannot be mapped |
| 4 | Desktop solver benchmark: time per stroke and per miss, accuracy at beam 32 / 64 / 128 / 512 | far from 2-5 ms |
| 5 | ESP32-S3 dev board wired to the F723E-DISCO: SPI latency, solver from mapped flash (cache misses) | far from 2-5 ms |
| 6 | Power with the brain at 240 MHz, radio off; buck noise on the ADC readings | over budget or noisy |

If 4-5 fail: solver offload to keymux becomes the default, and the cheaper option is dictionaries only on the F723 with
a 16 MB QSPI flash (about $1-2), no brain.

**De-risk path (recommended):** keep rev A as is, plus a header or test pads for SPI + IRQ + EN/BOOT/UART. Wire an
ESP32-S3 dev board to it and prove the whole chain on the real board before the brain goes onto rev B.

## 6. Board ↔ keymux ("tag-team", planned)

### 6.1 Handshake

1. keymux sees the board (hotplug, bound to its USB serial) and opens the vendor interface.
2. Both sides send protocol version, capability bits, firmware versions, solver blob id, dictionary version.
3. Each capability is agreed on its own; a mismatch disables only that job.
4. Heartbeat about 1 s. On loss: shared jobs stop at once; key behaviour switches when all keys are up; an in-flight
   solver offload times out to the board's own answer.

### 6.2 Who does what

| Situation | Board | keymux |
|---|---|---|
| Tag-team | all keyboard and steno work; sends `CMD` ids, profile events, Unicode requests; may offload solver misses | passes the board's keys through untouched; runs `CMD`s, focus / game → profile, overlay, tape, Unicode, optional solver |
| Board alone | everything from its saved profiles; `CMD` keys inert; Unicode fallback | - |
| Old firmware | plain keyboard | remaps it from `config.ron` as today |
| Other keyboards | - | unchanged |

### 6.3 keymux parity

| keymux feature | Lives on |
|---|---|
| Remaps, layers, mod-tap, adaptive timing, double-tap, one-shot mods, SOCD, tap statistics | board (F723) |
| Steno engine (dictionaries, orthography, formatter, undo, meta commands), solver, plugins `06`/`07`, lookup / reverse lookup | board (brain); without a brain: keymux |
| Overlay, tape file, notifications, stats UI | keymux (board streams the state) |
| `CMD()`, `{:run:}`, `{:shell:}`, window / focus watching, game detection, Unicode typing | keymux |
| Dictionary conversion, validation, deploy | keymux / lyk, then a packed image over HID |
| Per-keyboard configs, groups, hotplug | keymux (not needed on the board) |

**Source of truth (open; recommended b):** (a) keymux `config.ron` is master and is pushed to the board, or (b) the
board's flash is master, edited by keymux or the editor, with an import from `config.ron`. (b) keeps the promise that
the board works on any machine.

### 6.4 Shared code (planned)

- `no_std` engine crate(s) split out of keymux (steno, layers, mod-tap, SOCD), used by keymux, lyk and the firmware;
  staged, with keymux's tests as the gate (it is the owner's daily driver).
- Zero-copy solver blob read in place from mapped flash (also cuts keymux RAM and start time).
- `no_std` protocol crate: inter-chip SPI messages and the tag-team HID messages.
- Brain firmware: `esp-hal` + embassy, Xtensa toolchain via `espup`.

## 7. Rejected

| Option | Why not |
|---|---|
| ESP32-S3 module | 3.2 mm, too tall for the cavity |
| STM32U5A5 single chip | slower core, fewer ADCs, board-crate port |
| STM32H7 | no internal HS PHY (1 kHz or an extra ULPI chip) |
| i.MX RT1062 | BGA, thin Rust support |
| Linux SoC in the keyboard | boot time, power |
| Bigger case | not needed with bare chips |
