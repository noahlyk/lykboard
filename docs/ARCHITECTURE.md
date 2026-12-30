# Architecture

How the board works today, and where it is going. Status words: **exists** = written and host-tested (nothing has run on
hardware yet), **planned** = decided, not built, **open** = not decided. Detail lives in the linked files; this page is
the map.

## 1. The split in one table

| Part | Role | Status |
|---|---|---|
| **STM32F723 ("hands")** | Hall scan, calibration, rapid trigger, drift; layers, binds, mod-tap, SOCD, profiles, mouse keys, analog WASD; all USB (HS, 8 kHz); steno chord capture (part of the steno profile's base layer, under every other layer) and typing the text the brain returns | exists (steno capture, link and typing: host-tested only, `hands`, `app` feature `brain`) |
| **ESP32-S3R8 ("brain")** | Steno engine only: dictionaries, orthography, capitalisation, undo, the lyk solver. Talks only to the F723 (SPI), never USB | engine, solver and link logic exist, host-tested only; chip glue compiled, boots in QEMU, not run on a chip (`firmware/brain`); hardware rev B routed (`pcb/brain-pins.md`) |
| **keymux on the PC** | Only what needs the OS: `CMD()` keys, window / game detection → profile switch, overlay, tape file, Unicode typing, optional solver help | exists as a daemon; the board protocol side is on an experimental keymux branch (`lykboard-experimental`, not merged) |
| **Host tools** | `lykboard-calib` (calibration, profiles, SOCD, WASD, stream), `lykboard-bench` (measurements) | exist |

Rule (owner): **the board is as capable as keymux, except what needs the OS**; OS-bound jobs are HID messages keymux
serves when present. The board never needs keymux to be usable.

```
 76 Hall sensors ─ 10 muxes ─ 3 ADCs ─┐
                                      F723 ──USB HS──> PC (keyboard, consumer, vendor, DFU, gamepad, stream, mouse)
            ESP32-S3 + 128 MB flash ─SPI┘                 └─ keymux (optional, tag-team)
```

## 2. Hardware (rev A, routed; rev B adds the brain)

| Block | Part | Notes |
|---|---|---|
| MCU | STM32F723VET6, LQFP-100 | 216 MHz M7, 256 KB RAM, 512 KB flash, internal USB HS PHY (the reason for 8 kHz) |
| Sensing | 76 × SC4702 linear Hall, 2.2 k / 22 nF RC each, 10 × SN74LV4051 8:1 mux into ADC1/2/3 | 8 select steps per scan, 48 µs calculated |
| Power | USB-C → PTC → TVS → AP2114H 3.3 V LDO; sensor rail 3V3A via 0.47 Ω + ferrite | about 230 mA typical, LDO about 0.65 W |
| USB | GCT USB4105-GF-A-060, USBLC6 ESD, FSUSB42MUX switch | HS pins to the connector; PP1 bridged: PA11/PA12 for the ROM loader (TP13/TP14 stay) |
| PCB | 4 layers, 1.2 mm, all parts on the underside | `pcb/README.md`, `make check` |
| Brain (rev B) | ESP32-S3R8 QFN-56 + W25Q01JV 128 MB + 40 MHz crystal + AP2114H (+3V3B), east of the MCU | routed as a delta on rev A; pins `pcb/brain-pins.md` |
| Case | printed tray + FR4 plate, 3.0 mm under the PCB | parts under the PCB may be up to **2.5 mm** tall (0.5 mm air to the floor, `cad/src/check.py`) |

## 3. Firmware today (`firmware/`)

Rust, embassy, edition 2024. Crates: `keyengine` (keymux's layer / mod-tap / tap-dance / one-shot logic, `no_std`),
`common` (all board logic, host-tested), `board` (F723 glue, USB HS PHY), `app`, `bootloader` (USB DFU), `calib`,
`bench`. Build and flash: `firmware/README.md`.

### 3.1 Scan path (every 125 µs)

```
mux select (BSRR) → 1 µs settle → ADC1/2/3 scan + DMA → frontend: filter, calibrated depth, rest drift
  → rt: per-key rapid trigger → engine: SOCD, binds, WASD → raw-mode keys to the host
  → keymap (keyengine): action latched at key-down, mod-tap / tap-dance / one-shot, ordered output, mouse
  → HID reports (keyboard NKRO, consumer, gamepad, mouse, depth stream) + vendor events
```

### 3.2 Features

| Feature | Where | Status |
|---|---|---|
| Per-key actuation, release point, rapid trigger, dead zones | `rt.rs`, `settings.rs` | exists |
| 4 profiles (gaming, typing, steno, raw), live edits in RAM, `SaveProfile` to flash | `profile.rs`, `service.rs` | exists; a save erases one 16 KB store sector (about 0.25-0.5 s, not measured) |
| SOCD per key pair (neutral, last, first, depth wins) | `socd.rs` | exists |
| **Layers latched at key-down**: a held key keeps its layer until released | `keymap.rs` | exists; **reference behaviour**, any shared engine must keep it |
| Fn layer (media, F13-F24, navigation, modifiers on the home row) | `keymap.rs` | exists; compile-time tables are the defaults of the run-time keymaps |
| Run-time keymaps: 6 layers per slot, MO / TG / TO with priorities, mod-tap (keymux set), tap-dance, one-shot, keys with modifiers, tap statistics | `keyengine`, `keymaps.rs`, `keymap.rs` | exists, host-tested only |
| Profile switch at once (a held key keeps what it latched, as keymux), on-board override, switch / `CMD` / raw events to the host | `switch.rs`, `protocol_keymap.rs` | exists, host-tested only |
| Raw profile (one plain layer, 50 / 45 %, rapid trigger 10 / 10 %): enter with Fn + Space three taps in a row, leave with one; a plain counter on the physical keys, before any keymap | `rawgesture.rs`, `service.rs` | exists, host-tested only |
| Per-key modes normal / stream / raw (raw falls back on heartbeat loss) | `modes.rs` | exists, host-tested only |
| Recovery combo R2C1 + R2C13 at plug-in: profiles and keymaps to defaults | `recovery.rs` | exists, host-tested only |
| Mouse layer on held Tab: H J K L pointer, Y U I O wheel/pan, F D S buttons, A G back/forward, depth sets speed | `mouse.rs` | exists |
| Analog WASD → gamepad left stick or triggers, per-slot map (Fn+G) | `extras.rs`, `gamepad.rs` | exists |
| Depth binds (down / up / held, multi-point, mute) | `extras.rs` | exists |
| Rest-drift tracking (about 5 s slow, 0.15 s fast, limited to span/8) | `frontend.rs` | exists |
| Depth stream (all 76 depths per frame, up to 8 kHz; activity filter with deadband, 100 ms heartbeat, us timestamps) | `stream.rs` | exists (filter host-tested only) |
| Measurement mode, `lykboard-bench` | `firmware/docs/benchmarking.md` | exists |
| Boot key (R1C1 at power-up → DFU) | `bootloader` | exists |
| Key LED depth view: every key red at rest to green at the bottom, dim blue without a calibrated depth; `leds depth on\|off` or action `led:depth`, RAM only | `leds/src/engine.rs`, `ledsvc.rs` | exists, host-tested only |

### 3.3 USB interfaces

| # | Interface | Notes |
|---|---|---|
| 0 | keyboard | boot subclass, 29-byte NKRO |
| 1 | consumer | own task |
| 2 | vendor HID | 64-byte commands, protocol v6 (0x80-0xBF: steno / tag-team): `firmware/docs/hid-profiles.md` |
| 3 | DFU runtime | |
| 4 | gamepad | analog WASD |
| 5 | depth stream | input only, off until asked |
| 6 | mouse | mouse keys |
| 7 | Plover HID | input only, usage page 0xFF50 / usage 0x4C56, report ID 0x50, 64-bit key bitmap sent on change; per-slot mode off / mirror / machine, default off: `firmware/docs/hid-profiles.md` ("Plover HID"). 8 of 9 IN endpoints, 238 of 1024 FIFO words (counted, not measured) |

Key LEDs (branch `leds-fw`, host-tested and compiled only): `../firmware/docs/leds.md`.

### 3.4 Flash map (F723)

| Sectors | Size | Use |
|---|---|---|
| 0-1 | 32 KB | bootloader (about 20 KB) |
| 2-3 | 2 x 16 KB | settings store A / B: one image of calibration + profiles + keymaps (12.7 KB), newest valid copy wins |
| 4-7 | 448 KB | app (about 125 KB; 106 KB without `brain`) |

## 4. Firmware roadmap (no new hardware needed)

Items 1-10 exist and are host-tested only (branch `fw-roadmap`, 2026-12-05); nothing has run on hardware.

| # | Item | Status |
|---|---|---|
| 1 | Profile page in a 16 KB sector | exists: bootloader shrunk to 32 KB, store A/B in sectors 2-3 (§3.4) |
| 2 | Runtime keymap and layers in flash (two copies + CRC), get / set / save over HID, per profile | exists: `keymaps.rs`, `store.rs`, protocol 0x63-0x6C |
| 3 | keymux layer actions, mod-tap (full set), double-tap, one-shot, tap statistics | exists: `firmware/keyengine` (keymux tests ported), key-down latching kept |
| 4 | Profile switch at once, keys that are down keep what they latched; on-board toggle overrides the host until the next one, or a host focus change | exists: `Profile` and game mode actions; default keys in `docs/USAGE.md` |
| 5 | Profile-change event pushed to the host | exists: event 0x70 |
| 6 | Depth stream: activity filter, 100 ms heartbeat, us timestamps | exists |
| 7 | Per-key modes `normal`, `stream`, `raw`; raw falls back to normal on heartbeat loss | exists (a key keeps the mode it went down with; no waiting for all keys) |
| 8 | `CMD` keys send a command id only | exists: event 0x71 |
| 9 | Recovery combo at plug-in | exists: R2C1 + R2C13 (R1C1 stays the DFU key) |
| 10 | Editor | `lykboard-calib keymap / layer / modtap / mode / taps / heartbeat`; WebHID page not done |

## 5. Two-chip steno (rev B; brain firmware compiled, not run; the rest host-tested)

Crates (`firmware/`): `protocol` (SPI frames, tag-team reports, the ESP32 ROM loader's protocol), `pages` (the MMU
page window), `steno-engine` (keymux's translator, formatter, orthography, metas, packed dictionary),
`steno-solver` (lyk's solver, flat lexicon read in place or through the window, deadline), `brain-core` (brain link,
engine + solver on strokes, offload race, updates, partitions), `hands` (F723 chord capture, link state, typing,
the tag-team handler), `brain-tools` (packers, `solver-bench`), `brain` (ESP32-S3 glue, compiled, not run on a chip),
`board::brain_link` (F723 SPI3 / IRQ / EN / UART), `lykboard-calib brain` (host). Gates: keymux's 4,437
Plover-parity cases and 57 translator tests on the port (the dictionary read whole and through a two-page window);
lyk's answers identical on 5,034 sampled misses (0 diffs at beam 512, and the windowed model identical to the
whole one at every beam and window size). Build and flash: `firmware/brain/README.md`.

### 5.1 Why

Full lyk theory **with the solver** on the board, so steno works on any machine. Dictionaries: 268,857 entries, about
5 MB; solver lexicon: 28 MB blob, decoded to a heap today (keymux RSS about 288 MB). Neither fits the F723.
On the brain: packed dictionary 8.0 MB, flat lexicon 33.7 MB, read in place from a 128 MB flash.

### 5.2 Parts (estimates, about $8-13)

| Block | Part | Height |
|---|---|---|
| Brain | ESP32-S3R8, QFN-56 7×7, 8 MB PSRAM in package (the module is 3.2 mm: too tall) | 0.9 mm |
| Flash | 128 MB QSPI W25Q01JVZEIQ (WSON-8 8×6, same land as before; VCC and VDD_SPI on +3V3B: `pcb/brain-pins.md`). 64 MB W25Q512JVEIQ also works | 0.8 mm |
| Clock | 40 MHz crystal 3225 | 0.8 mm |
| Power | own LDO for the brain (AP2114H, VBUS → +3V3B); F723 and sensors stay on U301 (no buck: see 5.5 #6) | 1.8 mm |

Links to the F723 (routed on rev B, `pcb/brain-pins.md`): SPI3 (27 MHz max, 13.5 MHz in the firmware; DMA1), IRQ each way, USART2 to UART0, brain
`EN` and `GPIO0`; pad row J400 on all ten link nets (a dev board can be wired there instead), test pads for the brain's
USB.

### 5.3 Stroke path

F723 detects stroke end (every steno key up, keymux's `ChordState`) → 4 bytes over SPI → dictionary hit: text back in well under 1 ms (estimate) → miss: solver
with a hard deadline (best-so-far), optionally racing keymux → F723 types the text. Typing as HID keycodes assumes
the host layout (US QWERTY); non-ASCII goes to keymux as a Unicode report (0x81) when keymux agreed, else by the saved
Unicode mode (default `auto`: by the OS detected from USB enumeration). Exists, host-tested only: every such
decision, the per-OS sequences and the detection are in `hands::unicode` (decision table at its top). The
deadline exists: out of time, the solver answers the strokes it read and types the rest as keys, and goes on from
there on the next stroke (`steno-solver`). The race exists: with keymux there and on the board's blob, a question the
solver cannot read in its first go goes to keymux (0x82) while the brain reads on; the first reading wins, keymux's only
when it carries the brain's blob id, and each one typed is read again by the brain when idle (`brain-core` `steno.rs`,
`firmware/brain-core/tests/{offload,slow_solver}.rs`, `firmware/docs/hid-profiles.md`).

### 5.4 Images and flashing

- One bundle: F723 image + brain image + versions. The F723 has no room for the brain image (512 KB flash), so the
  **brain keeps A/B images in its own flash** (`brain/partitions-128mb.csv`); updates stream from the host
  through the F723 (vendor HID 0x83 → SPI): `lykboard-calib brain flash IMAGE`. Exists, host-tested only.
- Recovery: F723 drives `EN`/`GPIO0` into the ESP32 ROM loader and streams an image from the host over UART (0x85,
  Espressif's serial protocol): `lykboard-calib brain recover IMAGE`. The ROM loader is mask ROM: the brain cannot be
  bricked. It reaches the first 16 MB, where the bootloader, table and both app slots lie. Exists, host-tested only (a simulated
  ROM loader).
- Dictionaries and lexicon are their own partitions, updated over HID → F723 → brain with `lykboard-calib dict push`
  and `lexicon push` (refused today: link writes above 16 MB are off, use `espflash write-bin`). Having `lyk deploy` do
  it is not written.

### 5.5 Open checks, in order

| # | Check | Kills the plan if | Result |
|---|---|---|---|
| 1 | Paper: free F723 pins for SPI + IRQ + UART + EN/BOOT, SPI/DMA conflicts with the ADCs | no pins | **passed** (rev B): SPI3 PA15/PC10-12 (DMA1 streams 0 / 7; ADCs on DMA2 0 / 2 / 4; SPI1 ruled out, its RX shares DMA2 0 / 2), PD12-15 IRQ / EN / BOOT, USART2 PD5 / PD6; routed |
| 2 | Paper: underside space for about 4 ICs + passives | no room | **passed** (rev B): the patch east of the MCU between R5C9, T4 and R6C10 had no rev A copper; 23 parts placed and routed there, rev A untouched |
| 3 | Paper: ESP32-S3 external memory map (flash > 16 MB, flash + PSRAM mapped at once), esp-hal memory-mapped flash | blob cannot be mapped | **Resolved in software, host-tested** (2026-12-05): the 33.7 MB lexicon and 8 MB dictionary do not map at once (the MMU maps about 32 MB for rodata, PSRAM and data together), so the brain maps the lexicon's hottest sections whole (14 MB: the trie's nodes, 10.4 MB at twelve bytes a node, and the hottest tables after them; 98.5 % of its reads) and reads the rest, and the dictionary, through a window of 64 KB pages remapped on demand (`firmware/pages`, LRU). Answers identical to the whole mapping. Page misses a stroke at beam 32: about 44 with the default 4 MB lexicon window, 5 with 8 MB (estimate 10 µs each, about 0.4 / 0.05 ms); the dictionary about 1.2 a lookup through 2 MB. 128 MB flash (W25Q01JV; or 64 MB W25Q512JV) holds A/B + dictionary + lexicon. Still to check on the chip: the ROM MMU calls, the window's address range next to PSRAM, cache 32-bit addressing above 16 MB, 4-byte writes there. `firmware/docs/solver-bench.md` |
| 4 | Desktop solver benchmark: time per stroke and per miss, accuracy at beam 32 / 64 / 128 / 512 | far from 2-5 ms | **Done 2026-12-05** (Ryzen 5900X, 5,034 misses): per stroke mean 165 / 215 / 289 / 510 us (re-run after the page window, flat format 2), p99 0.8 / 1 / 2 / 3 ms; per miss mean 0.6 / 0.8 / 1 / 2 ms; answer right 67.4 / 69.8 / 71.3 / 72.0 % at beam 32 / 64 / 128 / 512; identical to lyk at 512. Scaled to one ESP32-S3 core (estimate, 50-70x): tens of ms at 512, about 8-15 ms at 32-64 before cache misses: deadline + small beam + offload. `firmware/docs/solver-bench.md` |
| 5 | ESP32-S3 dev board wired to the F723E-DISCO: SPI latency, solver from mapped flash (cache misses) | far from 2-5 ms | open |
| 6 | Power with the brain at 240 MHz, radio off; buck noise on the ADC readings | over budget or noisy | paper: brain about 100 mA typ / 200 mA worst case (datasheet Table 5-9 + PSRAM + flash reading); VBUS about 330 / 530 mA (worst case 30 over 500); no buck (DS11853: VDD and VDDA from one source, so the F723 stays on U301; the brain's own LDO U402 burns 0.39 W at most). Measure on board 1 |

If 4-5 fail: solver offload to keymux becomes the default, and the cheaper option is dictionaries only on the F723 with
a 16 MB QSPI flash (about $1-2), no brain.

**Fallback:** J400 carries every link net, so an ESP32-S3 dev board can stand in for U400 on the routed board
(`pcb/brain-pins.md`).

## 6. Board ↔ keymux ("tag-team"; host-tested only; keymux side on an experimental branch)

### 6.1 Handshake

Reports: vendor protocol 6, 0x80-0x86 (`protocol/src/tagteam.rs`: hello, Unicode, solver offload, brain update,
brain status, ROM loader, steno command; `firmware/docs/hid-profiles.md`); heartbeat, `CMD` and profile events are
protocol 5's. The board answers them (`hands::tagteam`, host-tested); keymux's side is on its `lykboard-experimental` branch, not
merged and never run against a board.

1. keymux sees the board (hotplug, bound to its USB serial) and opens the vendor interface.
2. Both sides send protocol version, capability bits, firmware versions, solver blob id, dictionary version.
3. Each capability is agreed on its own; a mismatch disables only that job.
4. Heartbeat about 1 s. On loss: shared jobs stop at once; key behaviour switches key by key as each is let go (a held key keeps its mode); an in-flight
   solver offload times out to the board's own answer.

### 6.2 Who does what

| Situation | Board | keymux |
|---|---|---|
| Tag-team | all keyboard and steno work; sends `CMD` ids, profile events, Unicode requests; may offload solver misses | passes the board's keys through untouched; runs `CMD`s, focus / game → profile, overlay, tape, Unicode, optional solver |
| Board alone | everything from its saved profiles; `CMD` keys inert; Unicode by the saved mode (default `auto`, by the detected OS) | - |
| Old firmware | plain keyboard | remaps it from `config.ron` as today |
| Other keyboards | - | unchanged |

### 6.3 keymux parity

| keymux feature | Lives on |
|---|---|
| Remaps, layers, mod-tap, adaptive timing, double-tap, one-shot mods, SOCD, tap statistics | board (F723): exists, host-tested only (`keyengine`, `keymaps.rs`) |
| Steno | board (brain): the table below; without a brain: keymux |
| Overlay, tape file, notifications, stats UI | keymux (board streams the state) |
| `CMD()`, `{:run:}`, `{:shell:}`, window / focus watching, game detection | keymux |
| Dictionary conversion, validation, deploy | keymux / lyk, then a packed image over HID |
| Per-keyboard configs, groups, hotplug | keymux (not needed on the board) |

Steno, against keymux 1.22.0+24.g57a87ee (all host-tested, keymux's tests as the oracle; nothing run on hardware):

| keymux behaviour | On the board alone |
|---|---|
| Translator, formatter, orthography, undo / redo, meta commands, `{=pattern}` (look-around, back-references), `#` digits | done |
| Dictionary folder: priority, `00-user.json`, `{:deleted}`, RTF, word list, notation and alias keys, `disabled_*` | done (`steno-dict-pack`) |
| lyk solver (lane after `#`, context, walls) | done; deadline 30 ms (keymux's `plugin_deadline_ms`), best-so-far past it. Speed on the chip is an estimate |
| Plugins `06` sticky `+`, `07` outline join | done (built in); other `.rs` plugins cannot run |
| `{:firstup}` / `except=`, hold to repeat and its single undo | done. The F723 asks the brain once a chord (the answer carries the entry's rule) and holds the keys that follow until it has it, so the strokes are keymux's whatever the answer took: one link round trip, about a millisecond; behind a stroke the solver is reading, the rest of a 15 ms slice. `steno-diff firstup` holds it to keymux's engine, key by key with time |
| `{:outline:last/next/explain/raw}`, `:keys`, `:each`; `{:surround:next/last/once/each}`; `{:normal}` / `:next`; the top-left key (Esc on a steno layer) | done |
| `{:retro_join}`, `{:retro_space}`, hand typing followed (undo, spacing) | done for this keyboard's keys |
| Held across a profile switch: history, capitals, spacing, raw / modal modes | done |
| `{:engine:toggle/suspend}`, `set_config`, key combos, media keys | done (`unload` has nothing to free) |
| Unicode output | done (not on hardware): `hands::unicode`; auto by detected OS, or Linux / Windows / macOS / ASCII by hand; keymux when connected |
| Non-US host layouts | as keymux: output assumes US. keymux's `typing_layout` (Dvorak / Colemak hand-typing) is not ported |
| Window change, mouse click, other keyboards end the context | impossible without the PC |
| `{:run:}`, `{:shell:}` | impossible without the PC (`run` names go to keymux; shell lines never leave the board) |
| Lookup, reverse lookup, suggestions, phrase lookup, tape, overlay, preview, notifications | impossible without a screen. Their commands go to keymux over tag-team; the board sends it no strokes, so its tape and suggestions stay empty |
| Shared history across keyboards, live reload of files | not applicable (one keyboard; `dict push`) |

Settings fixed at keymux's defaults: repeat timings, first-up on, undo stops at barriers, leaving mid-stroke
discards.

**Source of truth (open; recommended b):** (a) keymux `config.ron` is master and is pushed to the board, or (b) the
board's flash is master, edited by keymux or the editor, with an import from `config.ron`. (b) keeps the promise that
the board works on any machine.

### 6.4 Shared code

- `no_std` steno engine: exists as a port in this repo (`firmware/steno-engine`), host-tested only, keymux's tests as
  the gate. keymux itself does not use it yet (still planned: split out of keymux so both share one copy).
- Zero-copy solver read in place: exists (`firmware/steno-solver`, flat image from lyk's blob; working memory a few
  hundred KB instead of 7 MB of slots), host-tested only; lyk and keymux do not use it yet.
- `no_std` protocol crate: exists (`firmware/protocol`), host-tested only.
- Brain firmware: `esp-hal` 1.2 + embassy (esp-rtos), **compiled, not run on a chip** (2026-12-07): release build clean, app
  1.73 MB of its 2.5 MB slot; an earlier build boots to its first log line in Espressif's QEMU; Xtensa toolchain via `espup`, `make
  brain-build` (`firmware/brain/README.md`, which lists what is still unverified: MMU window, 4-byte flash, OTA, SPI slave).

## 7. Rejected

| Option | Why not |
|---|---|
| ESP32-S3 module | 3.2 mm, too tall for the cavity |
| STM32U5A5 single chip | slower core, fewer ADCs, board-crate port |
| STM32H7 | no internal HS PHY (1 kHz or an extra ULPI chip) |
| i.MX RT1062 | BGA, thin Rust support |
| Linux SoC in the keyboard | boot time, power |
| Bigger case | not needed with bare chips |
