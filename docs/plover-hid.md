# Plover HID: design (not built)

Goal: the board reports which steno keys are down over a standard-ish HID interface, so Plover and keymux (its on-screen diagram) can follow the hand even while the brain does the steno on the board.

## What the protocol is (dnaq/plover-machine-hid README; merged into mainline Plover)

- A vendor-defined HID interface: usage page `0xFF50`, usage `0x4C56`, one input report, **report ID `0x50`**.
- The report is a **64-bit bitmap, one bit per key/lever, sent on every state change** (not whole chords). The host builds strokes itself, so first-up chord send and auto-repeat work on the Plover side.
- Wire size: 1 byte report ID + 8 bytes = 9 bytes. Bit 0 is the first key below.
- Key order (bit 0 first): `S1- T- K- P- W- H- R- A- O- *1 -E -U -F -R -P -B -L -G -T -S -D -Z #1`, then `S2- *2 *3 *4 #2 #3 #4 #5 #6 #7 #8 #9 #A #B #C`, then `X1`..`X26`.
- No pressure/depth in the simple format. Depth stays on the board's existing depth stream (USB interface 5).
- Descriptor (copy exactly, do not improvise): see the README. A WebHID inspector by jthlim exists for checking output.
- Sources: https://github.com/dnaq/plover-machine-hid, https://docs.qmk.fm/features/stenography (QMK says Plover understands it from 5.1.0). Not re-verified against a running Plover: nobody has tried this on the board.

## Proposed mapping of our keys to bits

| Our key (stroke map) | Bit |
|---|---|
| `Q` row S-, `A` row S- | `S1-`, `S2-` |
| T- K- P- W- H- R- | same names |
| thumbs A, O, E, U | `A- O- -E -U` |
| `Y` `*`, `H` `*` | `*1`, `*2` |
| -F -R -P -B -L -G -T -S -D -Z | same names |
| number row `1`..`0` | `#1`, `#2`..`#B` (ten keys; Plover treats any `#` as the number key) |
| the two `+` join keys (`T`, `G`) | `X1`, `X2` (unmapped by default in Plover; our engine owns their meaning) |

Open: confirm which star key is `*1` and which `#` bit each number key takes. The mapping is a table in code, easy to change.

## What "down" means

- Depth strokes off: the key's 90 % state (the same state the board's own capture uses).
- Depth strokes on: the engine's "arrived" state (so the diagram and Plover see exactly what the engine counts).
- Reports go out only when the bitmap changes (a few hundred per second at most), not at 8 kHz.

## Modes (per steno slot, default off)

| Mode | Board types text | Reports sent | Use |
|---|---|---|---|
| off | yes (brain) | no | today |
| mirror | yes (brain) | yes | keymux diagram, tools that only watch. Plover must NOT be set to this machine at the same time, or text is typed twice |
| machine | no | yes | the board is a plain steno machine for Plover on that PC; the brain is bypassed |

## keymux (diagram)

- keymux's overlay already takes the stroke in progress as `set_keys(chord, held)` (`src/steno/overlay.rs`), fed from the key path (evdev). With the brain capturing steno, keymux sees no steno keys, so its diagram stays empty.
- Plan: a small reader in keymux that opens the board's Plover HID interface (hidraw, matched by usage page/usage) and feeds the bitmap, converted to its own stroke bits, into `set_keys`. Needs the keymux side (its `lykboard-experimental` branch); the board side does not depend on it.

## Firmware work (after `profile-rework` lands: both touch the profile page and docs)

1. New HID interface (index 7) with the descriptor above; check the F723's USB HS endpoint/FIFO budget first (not verified).
2. `hands`: emit the bitmap on change from the steno key state; a per-slot mode setting in the profile page (version bump, same migration style as the profile rework).
3. `calib stroke plover get|set off|mirror|machine`, `config dump/edit` field, WebHID page field.
4. Tests: golden bytes for the report, mapping table, mirror leaves typing unchanged, machine types nothing, no report when nothing changed, a held key across a profile switch.
5. Later, not now: Plover HID over the BLE slots (the protocol was designed for BLE).

## Not verified

- The report has not been tried against real Plover or on a chip.
- The key-to-bit mapping above is a proposal.
