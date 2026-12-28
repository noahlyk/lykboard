# Plover HID: what is built

Goal: the board reports which steno keys are down over a standard-ish HID interface, so Plover and keymux's on-screen diagram can follow the hand even while the brain does the steno on the board.

**Status (2026-12-20, branch `plover-hid`): the board side is built, host-tested and cross-compiled. It has not run on a board and no real Plover or WebHID inspector has read a report. keymux's side is not built.**

## What the protocol is (dnaq/plover-machine-hid README; merged into mainline Plover)

- A vendor-defined HID interface: usage page `0xFF50`, usage `0x4C56`, one input report, **report ID `0x50`**.
- The report is a **64-bit bitmap, one bit per key/lever, sent on every state change** (not whole chords). The host builds strokes itself, so first-up chord send and auto-repeat work on the Plover side.
- Wire size: 1 byte report ID + 8 bytes = 9 bytes. The 8 bytes are **one big-endian 64-bit number with the first key below as its most significant bit** (bit 7 of byte 1): key `k` is bit `7 - k % 8` of byte `1 + k / 8`. That is how Plover reads it (opensteno/plover `plover/machine/plover_hid.py`: `int.from_bytes(report[1:9], "big")`, key `i` down when `key_state >> (63 - i) & 1`) and how QMK writes it (`quantum/plover_hid.c`: `data[b / 8] |= 1 << (7 - b % 8)`). Example: `S- T- K-` is `50 E0 00 00 00 00 00 00 00`, `*1` is `50 00 40 00 ..`. (Until 2026-12-27 the board sent it little endian with `S1-` at bit 0 of byte 1, which Plover would have read as other keys.)
- Key order (key 0 first): `S1- T- K- P- W- H- R- A- O- *1 -E -U -F -R -P -B -L -G -T -S -D -Z #1`, then `S2- *2 *3 *4 #2 #3 #4 #5 #6 #7 #8 #9 #A #B #C`, then `X1`..`X26`.
- No pressure/depth in the simple format. Depth stays on the board's depth stream (USB interface 5).
- The 25-byte descriptor was fetched from the README (`curl`, treated as data) and compared byte for byte; `plover::tests::descriptor_is_the_readmes` and the WebHID check keep it that way. The README is marked archival (merged into Plover); QMK's page says Plover understands it from 5.1.0. Sources: https://github.com/dnaq/plover-machine-hid, https://docs.qmk.fm/features/stenography.

## Built

| Part | Where | State |
|---|---|---|
| Descriptor, report, key table (`MAP`), when to report (`Reporter`) | `firmware/common/src/plover.rs` | host-tested: golden bytes for a stroke (`S- T- K-` = `50 E0 ..`), a star, `-Z`, the number bar and the join keys; every map key against Plover's reading and QMK's writer; decode = inverse of encode over 10 000 random bitmaps; order = README; one report per change; zero report on stop; a key held at the start stays out |
| Table against the docs | `firmware/common/tests/plover_usage.rs`, `firmware/hands/tests/plover.rs` | the table equals the stroke map printed in `docs/USAGE.md` (36 keys, by key legend) and the brain capture's `StenoMap::LYK` |
| Key state, modes, brain untouched | `firmware/hands/src/scankeys.rs` (`scan_plover`, `take_plover`) | host-tested end to end through the scan task's path (`hands/tests/plover.rs`): off sends nothing; mirror = off byte for byte for typing, link frames and strokes; machine types nothing and the brain gets nothing; no report without a change; all-zero on leaving steno or mode off; a key held across a profile switch; depth strokes on vs off state source |
| Mode setting, page v6 | `strokecfg.rs` (parameter byte 1), `profile.rs` | v5 and older pages load with it off; the mode is kept per slot; a mode that does not exist is refused |
| USB interface 7 and its task | `firmware/app/src/main.rs` (`plover_task`) | cross-compiles (all six `fw-*` aliases), **never enumerated**; reports queue in order, a host that does not read cannot stall anything (20 ms write timeout, then the next report is the current state) |
| `calib stroke plover get\|set`, `config` field `plover`, `CONFIG-FORMAT.md` | `firmware/calib` | host-tested against the real service |
| WebHID page | `docs/webhid/index.html` (regenerated) | shows the steno slot's mode, read only (the page writes no settings, by its own rule); codec + golden vectors, 92 checks |

## Decisions

- **Only the steno profile reports.** Leaving steno, turning the mode off, the boot protocol and calibration send one all-zero report if anything was down, and nothing more.
- **Mode lives in the steno slot's stroke parameters** (byte 1, reserved until now), page version 6, protocol number unchanged (an old board refuses a nonzero byte with a status).
- **`mirror` reports with or without the brain.** Without the brain the steno keys also type plain letters, as before, so a Plover set to this machine would double that too.
- **Number row:** ten keys, `1` is `#1`, `2` .. `9` are `#2` .. `#9`, `0` is `#A` (the earlier proposal said up to `#B`, which is eleven keys). Plover treats any `#` as the number key.
- **Star and S:** `Y` is `*1`, `H` is `*2`; the `Q`-row `S-` is `S1-`, the `A`-row `S-` is `S2-`; the join keys `T` / `G` are `X1` / `X2`. All in `plover::MAP`, one table.
- **A key held when reporting starts** stays out until it has come up (same rule as strokes held when entering steno).
- **Queue of 32 reports**, not a latest-value signal: a press and release between two host polls must not be lost. On overflow or a write timeout the next report is the current state.

## keymux (diagram), not built

- keymux's overlay takes the stroke in progress as `set_keys(chord, held)` (`src/steno/overlay.rs`), fed from the key path (evdev). With the brain capturing steno, keymux sees no steno keys, so its diagram stays empty.
- Plan: a small reader in keymux that opens the board's Plover HID interface (hidraw, matched by usage page/usage) and feeds the bitmap, converted to its own stroke bits, into `set_keys`. The board side does not depend on it; use `mirror`.

## Not verified

- No report has been read by a real Plover, the jthlim WebHID inspector, `hidraw` or `evtest`; the interface has not enumerated (descriptor size, endpoint budget and `bInterval` are counted, not measured).
- The FIFO and endpoint counts follow embassy's allocator rules; the F723's reference manual was not re-read for the HS endpoint count (embassy-stm32's table says 9 for stm32f7).
- Later, not now: Plover HID over the BLE slots (the protocol was designed for BLE).
