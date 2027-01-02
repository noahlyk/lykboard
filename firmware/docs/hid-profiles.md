# Live profiles and SOCD over HID

Protocol version 6 of the vendor HID interface (USB interface 2, 64-byte reports, no report ID; the host tool
`lykboard-calib` and keymux use the same channel). Version 2 added profiles and SOCD, version 3 the read-only measurement
commands 0x50-0x52 (`benchmarking.md`), version 4 analog WASD, depth binds and the depth stream (0x48-0x4C, 0x60),
version 5 keymaps, events and the stream filter (0x61-0x7F, "Protocol 5" below), version 6 the steno / tag-team
range 0x80-0x87 and statuses 15-18 ("Protocol 6" below).

| ids | use |
|---|---|
| 0x01-0x30 | calibration, info, bootloader |
| 0x40-0x4F, 0x55 | profiles, SOCD, WASD, binds, depth-stroke settings and reach |
| 0x50-0x52 | measurement |
| 0x60-0x6F | stream, stream filter, heartbeat, keymaps (protocol 5), dry mode, game mode flag, host WASD |
| 0x70-0x7F | events: board to host, unasked (protocol 5) |
| 0x80-0x87 | steno / tag-team (protocol 6): hello, Unicode, solver offload, brain update, brain status, ROM loader, steno command, Unicode mode |
| 0x88-0x8E | board sync (tag-team version 3): dictionary overlay, settings fingerprint, stroke handoff; [`docs/board-sync.md`](../../docs/board-sync.md) |
| 0x8F-0x91 | stroke echo (board to host), host keys, the PC's levels (host to board): [`docs/board-sync.md`](../../docs/board-sync.md) |
| 0x91-0xBF | reserved for steno / tag-team; answered `UnknownCommand` |
| 0xC0-0xC5 | key LEDs: get, set, save, test, defaults, depth view (protocol 6 addition, below; 0xC6-0xCF answered `UnknownCommand`) |

Written and tested on the host only (`common/tests/protocol_profiles.rs`,
`common/tests/service.rs`, `calib/src/profiles.rs`); **never run on hardware**.

All integers are little endian. A request is one 64-byte report, byte 0 = command, unused bytes 0. The answer is one
64-byte report, byte 0 = the command it answers, byte 1 = status (0 = ok), then the payload. A non-ok answer is always
the short form `[cmd, status, detail lo, detail hi, 0...]`. The calibration commands (0x01-0x30) are unchanged from
version 1; `GetInfo` below is the new command `0x40`, the old `0x01` info is untouched.

Additions still within protocol 6 (rebuild `lykboard-calib` with the firmware): the LED commands 0xC0-0xC5 (`leds.md`; a firmware without them answers `UnknownCommand`, which is how a tool detects it, so the protocol number did not change), keymap action kind 20 `Led` (code 0-4; 4 = depth view) and kind 21 `Knob` (an older firmware answers `SetKeymap` with `BadAction`); old `Info` (0x01) bytes 25..29 = scan
errors, u32 LE (0 is healthy). `CalSave` byte 1: 0 = every key required, 1 = save missing keys as disabled (the
answer's detail = number disabled). `KeyStatus` flag bit 4 = disabled. In the calibration page a disabled key is
stored as rest = bottom = 0xFFFF. A successful `dfu-util` download exits 0 and the board restarts by itself.

Travel values are **thousandths of the calibrated travel** (0 = rest, 1000 = bottom-out). The real switch travel is
not measured, so there are no millimetres.

## Concepts

- **Slots**: 4 profiles, fixed names `0 gaming`, `1 typing`, `2 steno`, `3 raw`. Each slot holds the parameters of
  every key (`KeyParams`) and 8 SOCD pair entries. (Slot 3 was `practice` until profile page version 5 and keymap page
  version 2; older pages load with slot 3 reset to the raw defaults, `profile::PAGE_VERSION_V4`,
  `keymaps::PAGE_VERSION_V1`.)
- **RAM versus flash**: every command changes RAM only, except `SaveProfile`. At power-up the board boots into the slot
  stored as boot slot, or into `typing` (everything at its named default) if the profile page is erased, corrupt or
  from another board revision.
- **Applied between scans**: `ActivateProfile`, an edit of the active slot and `LoadDefaults` on the active slot are
  picked up at the start of the next scan, never in the middle of one. The firmware precomputes every key's thresholds
  then; the scan loop itself only compares integers.
- **Keys** are indices 0..75 (position in `pcb/layout.json`; `lykboard-calib` also takes ids such as `R3C4`).

### KeyParams (13 bytes)

| offset | size | field | notes |
|---|---|---|---|
| 0 | 2 | `actuation` | press point (without rapid trigger) / start of the rapid trigger zone |
| 2 | 2 | `release_point` | where a key without rapid trigger releases, and where a rapid trigger key leaves its zone. Must be below `actuation` and above `top_deadzone`. The release hysteresis is `actuation - release_point` |
| 4 | 2 | `rt_press` | rapid trigger press sensitivity (1..1000) |
| 6 | 2 | `rt_release` | rapid trigger release sensitivity (1..1000) |
| 8 | 2 | `top_deadzone` | readings at or below read as 0 |
| 10 | 2 | `bottom_deadzone` | readings at or above `1000 - bottom_deadzone` read as 1000 |
| 12 | 1 | flags | bit 0 = rapid trigger on; bit 1 = **auto** (see below); bit 2 = **tuned to its noise** (`gametune`, gaming slot only, see below); bits 3-7 reserved, must be 0 |

**Rapid trigger mode (flags bits 0-1).** `0b00` off, `0b01` on (forced, what every earlier firmware and host wrote for
"on"), `0b10` or `0b11` auto. The firmware writes auto as `0b11`, so a reader that only knows bit 0 still sees
"rapid trigger on". Auto: the firmware enables rapid trigger on a key while its binding, in the layers that are on, is a
plain tap key, and runs the plain actuation / release point otherwise (modifiers, mod-tap, layers, profile, LED, media
keys; table in `docs/USAGE.md`). The binding is looked up once when the layers or the keymap change (`rtauto`,
`ProfileService::sync_rt`), never per scan; a key that is down or still in its rapid trigger zone keeps its mode until
it is fully up. The steno slot (2) never runs rapid trigger in auto mode; an explicit `on` there still does. Backward
compatibility: no protocol version change. Old hosts keep working (a `1` still means on, `0` off; they cannot set or
see auto, and a GetProfile answer with bit 1 set is refused by a host that treats it as reserved, so update the host
tool with the firmware: `lykboard-calib` and the WebHID page here read it). A new host talking to an old firmware gets
the reserved-bit refusal for auto and must send `on`/`off`. Saved pages (profile page version unchanged) keep their
bytes: a page saved by an older firmware reads as on/off per key, nothing is migrated silently; convert with
`lykboard-calib profile set <slot> --rapid-trigger auto` or `rapid_trigger: auto` in the config. `Info.rapid_trigger`
(key 0) is true for both on and auto. The SetKeyParams field mask bit 2 (rapid trigger flag) carries both flag bits.

**Tuned to its noise (flags bit 2, `common/src/gametune.rs`; 2026-12-30).** Gaming slot only, 0 by default. While the
key runs rapid trigger, its actuation point, the end of its rapid trigger zone and its rapid trigger steps are worked out
from its calibration (span, rest noise, held-down noise) and used where they are lower than the slot's numbers, which
stay as stored and as `GetProfile` answers them. With `n` the rest noise and `w` the larger of rest and held-down noise
(peak to peak, thousandths of the range): actuation `max(60, 3 n + 20)`, zone end `max(20, 2 n)` above it, steps
`max(25, 5 w)`. The present values stay for a key without a calibration or a rest noise, with a rest noise over 35, or
on the radio with a calibration made without it; the steps also without a held-down noise. A change of the mark takes
effect on a key at rest. No protocol or page version change: with the bit never set, wire and page are as before. A host
from before it refuses a `GetProfile` answer that has it set. **The stored page never has the bit**: the marks are in
the 12 bytes of padding behind the page's CRC (a bit a key, 10 bytes, and the low half of their CRC-32; 0xFF without a
mark), which a firmware from before them does not read. It loads every profile as ever, untuned, and its next save drops
the marks.

Dead zones are stretched out, not clipped (thresholds apply to the stretched travel). Validation: every value at most
1000, sensitivities non-zero, `top + bottom < 1000`, `actuation < 1000 - bottom_deadzone`,
`top_deadzone < release_point < actuation`.

### Default profiles

| slot | actuation | release | rapid trigger | press / release | dead zones top / bottom |
|---|---|---|---|---|---|
| 0 gaming | 120 | 80 | on | 40 / 40 | 30 / 30 |
| 1 typing | 400 | 350 | on | 60 / 60 | 40 / 40 (= `settings::RT`) |
| 2 steno | 900 | 850 | off | (unused) | 40 / 40 |
| 3 raw | 500 | 450 | on | 100 / 100 | 40 / 40 |

All SOCD pairs off (the gaming keymap does SOCD itself, `socd:` actions). These are starting points to tune on the bench, like everything in `settings.rs`.

## Commands

| code | name | request bytes (after byte 0) | answer |
|---|---|---|---|
| 0x40 | GetInfo | none | `[1]=0, [2] protocol (6), [3] slot count (4), [4] active slot, [5] boot slot, [6] key count (76), [7] max SOCD pairs (8), [8] page status, [9] KeyParams length (13)` |
| 0x41 | ActivateProfile | `[1] slot`, `[2]` 1 = caused by a window / focus change | ack |
| 0x42 | GetProfile | `[1] slot, [2] first key` | `[2] slot, [3] first, [4] count (1..4), [5..] count x KeyParams` (rest zero) |
| 0x43 | GetSocd | `[1] slot, [2] pair` | `[2] slot, [3] pair, [4] key A, [5] key B, [6] mode, [7] 0, [8..9] hysteresis` |
| 0x44 | SetKeyParams | `[1] slot, [2] field mask, [3..15] KeyParams, [16..25] key bitmap` | ack, detail = number of keys changed |
| 0x45 | SetSocd | `[1] slot, [2] pair, [3] key A, [4] key B, [5] mode, [6..7] hysteresis` | ack |
| 0x46 | SaveProfile | `[1] slot` | ack (after the flash write: one 16 KB erase, the board stalls a few hundred ms, not measured) |
| 0x47 | LoadDefaults | `[1] slot` | ack |
| 0x48 | GetExtras | `[1] slot` | `[2] slot, [3] WASD mode (0 digital, 1 analog), [4..7] W A S D key indices, [8..9] tap length in scans, [10] bind count (12), [11] WASD map (`extras::WasdMap`)` |
| 0x49 | SetExtras | `[1] slot, [2] mode, [3..6] W A S D keys, [7..8] tap length, [9] WASD map (0 = stick)` | ack |
| 0x4A | GetBind | `[1] slot, [2] index (0..11)` | `[2] slot, [3] index, [4] key, [5..6] depth, [7] usage, [8] flags` |
| 0x4B | SetBind | `[1] slot, [2] index, [3] key, [4..5] depth, [6] usage, [7] flags` | ack |
| 0x4C | ToggleWasd | none | the gaming slot's WASD one Fn+G step on, from any active slot (digital -> analog -> rocket -> digital); ack, detail = the new state (0 digital, 1 analog, 2 rocket: `extras::WasdState`) |
| 0x4D | GetStroke | `[1] slot` | `[2] slot, [3..18] the 16 parameter bytes` (below) |
| 0x4E | SetStroke | `[1] slot, [2..17] the 16 parameter bytes, [18] 1 = forget what was learned` | ack (the reach is never touched; RAM only) |
| 0x4F | GetReach | `[1] slot, [2] first key` | `[2] slot, [3] first, [4] count (up to 40), [5..44] reach in percent of travel` |
| 0x55 | SetReach | `[1] slot, [2] first key, [3] count (up to 40), [4..43] reach 30..100 percent` | ack (RAM only) |
| 0x60 | Stream | `[1..2] every` (0 = off) | ack, detail = every |

An ack is `[cmd, 0, detail lo, detail hi, 0...]`.

- **Depth-stroke parameters** (protocol 9, `common/src/strokecfg.rs`, 16 bytes): `[0]` flags (bit 0 enabled), `[1]` the
  **Plover HID mode** (0 off, 1 mirror, 2 machine; "Plover HID" below; any other value is refused), `[2..15]` 0 (reserved:
  anything else is refused). There is no dial, window, policy or tuning field; a version 3 page's were ignored on load.
  A slot in the flash page (version 4) carries these 16 bytes and one reach byte per key (92 bytes); versions 2 and 3
  still load, with the feature off (a version 3 page keeps its reach). Page version 6 is the first that may carry a mode in
  byte 1; versions 4 and 5 (byte 1 always 0) load with the mode off, and the next save writes version 6. The protocol
  number stays 9: the byte was reserved and a firmware from before refuses a nonzero one with a status, so a host that sets
  a mode on an old board is told, not ignored.
- **KeyStatus** (protocol 9): 14 bytes a key, four keys a report: raw, distance, rest, bottom, rest noise, held-down noise
  (peak to peak LSB; 0: not measured), flags; protocol 10 uses the 14th byte, spare until then, as a second flags byte
  (`flag2`; bit 0 `NO_SWITCH`, below). The held-down noise is measured in the existing press step (lean on the key
  for about a second) and stored in calibration page version 2 (version 1 loads with it unmeasured).

- **GetInfo page status** (`[8]`): 0 = profiles loaded from flash; 2 = nothing saved (defaults); 1, 3-9 = a page was
  rejected (too short, magic, version, key count, slot count, board revision, CRC, invalid value). In all those cases
  the board runs the defaults.
- **GetProfile** returns up to 4 keys per report (`first .. first + count`); read all 76 keys with `first` = 0, 4, 8, ...
  (`count` is 4 except for the last report).
- **SetKeyParams field mask**: bit 0 `actuation`, 1 `release_point`, 2 rapid trigger flag, 3 `rt_press`, 4
  `rt_release`, 5 `top_deadzone`, 6 `bottom_deadzone`, 7 the tuned flag (flags bit 2; a firmware from before it answers `BadArgument`; another slot than gaming: `BadParams`). A write of all the numbers (mask 0x7F) leaves that flag as it is. Only the masked fields are taken from
  the request; the others keep their value per key. The result is validated per key and the whole command is applied
  or refused, never half.
- **Key bitmap**: bit k of byte `16 + k/8` (bit `k%8`) selects key k. One key, a list and all keys are all bitmaps
  (all keys = 76 bits set, `0xFF` x 9 then `0x0F`). An empty bitmap, or a bit beyond key 75, is refused (`BadKey`).
- **SetSocd**: `mode` 0 off, 1 neutral, 2 last input wins, 3 first input wins, 4 depth wins. `hysteresis` (0..1000) is
  used by depth wins only. A pair needs two different keys (an off pair may be anything valid); a key may be in at most
  one pair that is not off, per slot. Turning a pair off frees its keys.
- **ActivateProfile** (protocol 5): applied at the next scan, with keys held or not (a key that is down keeps what it
  latched at key-down, a held layer key keeps its layer, and a key that is down keeps the thresholds of the profile it
  went down in until it is fully up and above the new release point, so the switch neither releases it nor presses it
  again); refused with status 12
  while an on-board profile key holds the override, unless byte 2 is 1 (a window or focus change on the host), which
  ends the override. In the **raw** profile entered on the board (Fn + Space three taps in a row, `rawgesture.rs`)
  byte 2 does not end the override either: only Fn + Space (or the top-left key) takes the board out. Older firmware ignores byte 2. Slots 0 / 1 also set the game mode on / off. The switch is
  reported as event 0x70.
- **SaveProfile**: writes slot `slot` **and its keymap** as they are in RAM into the store, keeps the other slots as they are stored
  (or their defaults if no valid page is stored; unsaved live edits to other slots are not written), and records the
  slot that is **active at that moment** as the boot slot. To make slot 2 the boot profile: `ActivateProfile 2`, then
  `SaveProfile 2`. The game mode is transient: gaming being active (keymux, a profile key, Fn + top-left) is saved as
  boot slot `typing`, whichever slot is being saved. Only `SaveProfile 0` with byte 2 = 1 (`lykboard-calib profile save
  gaming`, the slot named) makes the board boot into gaming, until the next save without it.
- **LoadDefaults** resets slot `slot` to its named default, SOCD off. RAM only.

### Status codes

| code | name | meaning, detail |
|---|---|---|
| 0 | Ok | |
| 1 | UnknownCommand | unknown command byte |
| 4 | FlashError | `SaveProfile` could not write or verify the page |
| 5 | BadArgument | truncated report, undefined mode, unknown mask or flag bit, empty mask |
| 6 | BadSlot | slot 4 or higher |
| 7 | BadKey | key index 76 or higher, empty or out-of-range key selection; detail = the key |
| 8 | BadParams | parameters of a key do not validate; detail = that key; nothing was applied |
| 9 | BadPair | pair index 8 or higher |
| 10 | BadSocd | invalid pair (same key twice, hysteresis above 1000), or a key already in another active pair |
| 11 | BadExtras | the four WASD keys are not four different keys, tap length not 1..4000, or a bind that does not validate (key, depth 1..1000, keyboard usage) |
| 12 | Overridden | `ActivateProfile` while the on-board override is on; detail = active slot |
| 13 | BadAction | a keymap action that does not decode or validate; detail = its index in the request |
| 14 | BadLayer | layer index 6 or higher (or layer 0 where its priority would change) |
| 15 | NoBrain | protocol 6: no brain fitted (firmware without `brain`), or it is not answering |
| 16 | Busy | protocol 6: a buffer is full or a step is in flight; send the same report again |
| 17 | BrainRefused | protocol 6: the brain refused an update step; its `link::ack` code is byte 2 |
| 18 | Timeout | protocol 6: the brain did not answer an update step in time |

(2 and 3 are calibration statuses.) Malformed input always gets one of these; the firmware never panics on it.

## Example session

```
lykboard-calib profile list                                   # which slot is active, which is boot
lykboard-calib profile activate gaming                        # now, RAM only
lykboard-calib profile set gaming --keys R3C4,R3C5 --actuation 200 --release-point 160
lykboard-calib socd set gaming 0 R3C4 R3C5 last               # SOCD on one pair, this slot
lykboard-calib profile save                                   # active slot to flash; boots into typing (gaming is transient)
lykboard-calib profile get gaming --json                      # everything, machine readable
```

On the wire, the first three, as 64-byte reports (shown without the trailing zeros):

```
-> 40                                  GetInfo
<- 40 00 06 04 01 01 4c 08 02 0d       protocol 6, 4 slots, active 1, boot 1, 76 keys, 8 pairs, no page, 13 bytes
-> 41 00                               ActivateProfile 0
<- 41 00 00 00                         ok
-> 45 00 00 1e 1f 02 00 00             SetSocd slot 0, pair 0, keys 30 and 31, last input wins, hysteresis 0
<- 45 00 00 00                         ok
```

JSON output (`--json`) of `profile list`: `{"ok":true,"protocol":6,"active":0,"boot":1,"num_keys":76,"max_pairs":8,
"page":"no profiles saved (defaults in use)","slots":[{"slot":0,"name":"gaming","active":true,"boot":false},...]}`.
Failures print `{"ok":false,"error":"..."}` and exit 1. `profile get --json` has `keys` (index, id, all parameters)
and `socd` (pair, key_a, key_b, mode `off|neutral|last|first|depth`, hysteresis).

## Rapid trigger and SOCD semantics

**Layering.** Rapid trigger (per key) decides WHEN a key turns on and off. SOCD (per pair) decides WHICH key of a
pair is let through while both are on. SOCD never turns on a key that rapid trigger has off (its output is always a
subset of rapid trigger's), and at most one key of a pair is ever in the HID report. A suppressed key keeps running its
own rapid trigger state machine, so when it comes back it reflects where the finger really is. Keys in no pair, and
pairs set to `off`, are not touched at all.

**What counts as "went down"** is the rapid trigger press edge. A key that rapid trigger releases and presses again
(a quick re-tap without leaving the zone) counts as a new input.

Modes, when both keys of a pair are on:

| mode | result |
|---|---|
| neutral | neither key. The one still held comes back when the other goes up |
| last input wins | the key that went down most recently. The earlier key is cancelled even if it was already past actuation, and becomes active again when the winner goes up while it is still on |
| first input wins | the key that went down first. The later key is ignored until the first goes up, then it becomes active if still on |
| depth wins | the key pressed deeper (stretched depth, 0..1000). The winner changes only when the other key is deeper by **more than** `hysteresis`, so near-equal depths do not flicker. A key that joins while the other is already on starts behind it and must exceed the band to take over |

If both keys go on in the same scan (125 us apart is not an order), the deeper one counts as the more significant for
`last`, `first` and `depth` alike, ties going to key A of the pair. `neutral` cancels both.

Interaction examples (last input wins, A deeper than B throughout):
1. A on, B on later: output B only. B's rapid trigger releases it (lifted by `rt_release`): B off, A (still on) output.
2. While A is suppressed it rises and its own rapid trigger releases it. B then goes up: nothing is output, since A is
   off in the rapid trigger sense. A pressed again (by `rt_press`) comes on.
3. Depth wins: with both on, a key does not take over because rapid trigger turned it on; only depth decides, with the
   band. When the winner's rapid trigger releases it, the other key, if on, is output.

**Profile switch and live edits**: at the next scan boundary each key whose parameters changed takes them. On a **slot
switch** a key that is down (or in its rapid trigger zone) is held over: it keeps the thresholds it went down with until
it is up and back above the new release point (`Engine::held_over`), so the switch never releases it or presses it again.
A key that is up takes the new slot's thresholds at once: one already past the new actuation point goes down with the
switch (typing to gaming, a finger past 12 %). On an
**edit** of the active slot a changed key is re-seeded from its current depth (a key still beyond the new release point
stays down, a key not beyond the new actuation point is up; no release or press is emitted just for the edit, but a key
that no longer qualifies releases), a held-over key excepted; pairs whose
configuration changed restart from scratch (both keys on at once count as pressed in the same scan).

## Flash and save

Profiles live in the settings store (flash sectors 2-3, `common/src/store.rs`): one image holds the calibration
page, the profile page and the keymap page; the two sectors are written in turn and the newest valid image wins, so a
power cut during a save keeps the previous settings. A save erases one 16 KB sector (the CPU stalls a few hundred ms,
not measured); a save that changes nothing writes nothing. Profile page (`common/src/profile.rs`): magic `STPF`,
version 2, key count, key table hash, slot count, boot slot, per slot 76 x KeyParams, 8 x pair (key A, key B, mode, 0,
hysteresis), the 68-byte extras block (mode, 4 WASD keys, tap length, 12 x bind), CRC-32. A page from another board
revision, another version or key/slot count, a bad CRC, or a value that does not validate is rejected whole and the
defaults are used; each page of the image falls back on its own.

## Analog WASD, depth binds and the depth stream (protocol 4)

Written and tested on the host (`common/tests/extras.rs`, `common/src/extras.rs`, `gamepad.rs`, `stream.rs`,
`calib/src/profiles.rs`); the USB side builds (`cargo fw-build`) but **has not run on hardware**.

### Analog WASD

The board always shows three more things to the host: a **gamepad** (USB interface 4, 14-byte reports: 16 buttons,
X/Y = left stick, Rx/Ry = right stick, then Z = left trigger and Rz = right trigger, 0..32767; 10 bytes before 2026-12-30)
and the **depth stream** (interface 5, below); interfaces 0 to 3 are unchanged. Each slot stores a WASD mode, but **only the gaming slot's runs**
(`profile::GAMING_SLOT`, `Engine::wasd_runs`): while typing, steno or raw is active the engine compiles digital, so W A S D
type whatever their slot has stored (kept for the page and the host; `calib wasd get` warns):

- `digital` (default in every slot): W A S D are ordinary keys; the pad stays at zero.
- `analog`: the four keys send **no keyboard usage**; the scaled depth of each (after the dead zones, 0..1000) becomes the
  left stick: X = D - A, Y = S - W (up is negative, the usual pad convention). A diagonal is pulled back onto the unit
  circle, so W + D at full depth is 0.71 / 0.71, not a corner. Opposite keys subtract, so SOCD has nothing to decide in
  this mode (the SOCD pairs of the slot are not used for the stick).
- Which four keys: `SetExtras` (default: the QWERTY W A S D). Any four different keys work, e.g. the arrows.
- Where they go (analog): the slot's **WASD map** (`extras::WasdMap`), 2 bits a key (W bits 0-1, A 2-3, S 4-5, D 6-7):
  0 its own stick direction, 1 right trigger, 2 left trigger, 3 not on the pad (the key types as a normal key). Presets
  `stick` (0x00), `racing` (0x21: W right trigger, S left trigger, A/D the stick's X) and `rocket` (0x33: A/D the
  stick's X, W/S type; analog + `rocket` is Rocket League mode, the third Fn+G step, `Engine::cycle_wasd`). Two keys on one trigger give the deeper; a trigger is the depth on
  the same line as the stick (`gamepad::trigger`). Wire: `SetExtras` byte 9, the `GetExtras` answer's byte 11 (0 from
  a tool or a board before the map: `stick`). Page: byte 7 of the slot's extras (reserved and 0 before, so no page
  version change; a firmware from before the map refuses a page with a non-`stick` map and boots the defaults).
- How hosts see the triggers: Linux `hid-generic` makes Z/Rz `ABS_Z`/`ABS_RZ`; SDL's automatic mapping of an unknown
  pad (`BTN_SOUTH` present from the Game Pad buttons, `ABS_RX`/`ABS_RY` taken as the right stick) takes `ABS_Z`/`ABS_RZ`
  as `lefttrigger`/`righttrigger` (SDL2 `LINUX_JoystickGetGamepadMapping`); Steam and Proton use SDL. Windows
  DirectInput: Z axis and Z rotation; no automatic SDL mapping there (Steam asks for a one-time setup).
- **Switching**: `Fn + G` (a latched Fn-layer action, it fires at key-down and types nothing), or `ToggleWasd` over HID,
  steps the gaming slot in RAM from any active slot: digital -> analog (the slot's map) -> Rocket League (analog, map `rocket`) -> digital; `profile save` keeps it. The change is applied between scans. Going analog
  drops the key output at once; going digital keeps a key that is still held silent until it is released, so the switch
  itself never types a stray press. Switching into or out of gaming turns the gamepad on or off with it (a stick held at
  the moment of the switch returns to neutral). The board has no LEDs: `lykboard-calib wasd get <slot>` or the stream's `analog` flag shows the mode.

### Depth binds

A bind says "when `key` goes deeper than `depth` (scaled, 1..1000), tap `usage`". 12 per slot, any keyboard usage
(letters, digits, named keys, modifiers). It fires on the way down, once per press; the key has to come back 3 % above
the depth to re-arm. A tap lasts `tap length` scans (default 64 = 8 ms, 125 us per scan; a game polling at 125 Hz still
sees it) followed by a gap of the same length, so two taps in a row are two presses. Taps are ORed into the keyboard
report. Flag bit 0 = enabled, bit 1 = **mute key**: the key's own press sends nothing while that bind exists, so
"5 E in one stroke" is five binds on E (20/40/60/80/100 %) with mute on. This is depth, not time: nothing changes
meaning by how long a key is held, so it is not a dual-role key. Keep it to the gaming slot; the steno slot has none.

Two more flag bits pick what a bind does at its depth (`lykboard-calib bind set ... --when down|up|held`):

| flags | `--when` | behaviour |
|---|---|---|
| neither | `down` | tap on the way down (above) |
| bit 2, **on release** | `up` | tap on the way up: the key must first go 3 % past the depth, then the tap fires when it comes back above it |
| bit 3, **hold** | `held` | no tap: the usage is down for as long as the key is past the depth (released 3 % above it). A second key further down the stroke: W walks, W past 85 % also holds Shift |

Bits 2 and 3 together are refused (status 11). With one bind of each kind a key has four points on one stroke (down
past a shallow depth, down past a deep one, up past the deep one, up past the shallow one), each sending its own usage.

### Depth stream (for a Linux host program)

`Stream { every }` turns on a stream on its own input-only HID interface (usage page 0xFF01, interface 5): every
`every`-th scan (1 = every scan, up to 8 kHz) becomes one 178-byte frame (protocol 5: + timestamp, below): frame number (u32; a gap is a skipped frame),
key count, flags (bit 0 = analog WASD, bit 1 = mouse layer on), active slot, then the calibrated depth of every key (u16, 0..1000, 76 of them)
and a 10-byte bitmap of the keys the firmware reports as pressed. Off at power-up; a host that reads slowly skips frames
(the board keeps the newest), it never delays a keyboard report. Full rate is 1.4 MB/s of a 60 MB/s bus. Layout:
`common/src/stream.rs`. `lykboard-calib stream [--every N] [--seconds S] [--csv]` prints it.

Typical split: leave the firmware's keyboard and gamepad as they are for games, and let a host program read the stream
(hidraw, `usage page 0xFF01`) for anything cleverer: its own analog axes through uinput, logging, plots, bind tables
that change without a flash write.

Untested on hardware: the USB endpoint and FIFO budget of the new interfaces on the OTG_HS core (8 IN endpoints with
Plover HID, the driver is set up for 9; FIFO RAM is 4 KB for all of them, 238 words in use, "Plover HID" below), the 8 kHz stream rate, and how each game reads the
pad. The first bring-up checks are `lykboard-calib wasd toggle`, `lykboard-calib stream --seconds 2` and `evtest` on the pad.

## Plover HID (interface 7)

The eighth interface (number 7, `usb_ids::IF_PLOVER`, after the mouse) tells a host which steno keys are down, in the
protocol of dnaq/plover-machine-hid (merged into mainline Plover; source of the descriptor and the key order). Code:
`common/src/plover.rs` (descriptor, key table, report, when to send), `hands/src/scankeys.rs` (the key state and the modes),
`app/src/main.rs` (`plover_task`). Nothing here has run on a board or against a real Plover.

- **Descriptor** (25 bytes, the README's, byte for byte): `06 50 FF` usage page 0xFF50, `0A 56 4C` usage 0x4C56,
  `A1 02` logical collection, `85 50` report ID 0x50, `25 01 75 01 95 40` 64 one-bit fields, `05 0A 19 00 29 3F` ordinal usages
  0 to 63, `81 02` input, `C0`. One input report, no output report, no boot subclass. `bInterval` 1 (125 us), max packet 16.
- **Report** (9 bytes on the wire): `[0]` 0x50, `[1..8]` one 64-bit number, **big endian**, key 0 (`S1-`) = its most
  significant bit (bit 7 of byte 1), key 63 (`X26`) = bit 0 of byte 8: key `k` is bit `7 - k % 8` of byte `1 + k / 8`.
  This is how Plover reads it (opensteno/plover `plover/machine/plover_hid.py`: `int.from_bytes(report[1:9], "big")`,
  key `i` down when `key_state >> (63 - i) & 1`) and how QMK (`quantum/plover_hid.c`) writes it. Key order, key 0
  first: `S1- T- K- P- W- H- R- A- O- *1 -E -U -F -R -P -B -L -G -T -S -D -Z #1`, then
  `S2- *2 *3 *4 #2 #3 #4 #5 #6 #7 #8 #9 #A #B #C`, then `X1` .. `X26`. Examples: `S- T- K-` (Q, W, S) is
  `50 E0 00 00 00 00 00 00 00`; the star on `Y` (`*1`) is `50 00 40 00 00 00 00 00 00`; `-Z` is
  `50 00 00 04 00 00 00 00 00`; the number key `1` (`#1`) is `50 00 00 02 00 00 00 00 00`. Inside the firmware a bitmap
  (`u64`) has bit `k` = key `k`; `plover::encode` / `decode` are the only conversion.
- **Our keys** (`plover::MAP`, the only table; a test compares it with the stroke map of `docs/USAGE.md` and another with the
  capture's map):

  | Key | Key index (0 = `S1-`) |
  |---|---|
  | `Q` / `A` (the two `S-`) | `S1-` (0) / `S2-` (23) |
  | `W S E D R F` | `T- K- P- W- H- R-` (1-6) |
  | thumbs `Space Enter` / `Del Bksp` | `A- O-` (7, 8) / `-E -U` (10, 11) |
  | `Y` / `H` (the two `*`) | `*1` (9) / `*2` (24) |
  | `U J I K O L P ; [ '` | `-F -R -P -B -L -G -T -S -D -Z` (12-21) |
  | number row `1` .. `0` | `#1` (22), `#2` .. `#9` (27-34), `#A` (35) |
  | the two `+` join keys, `T` / `G` | `X1` (38) / `X2` (39) |

- **When**: only when the bitmap changes, never at the scan rate. A report is queued (32 deep, oldest first: each is a change
  the host builds strokes from); if the host does not read the interface a write that takes more than 20 ms makes the queue
  stale and the next report is the state as it is, so a host that starts reading is right from its first report.
- **Which state**: the one the capture sees: with the slot's depth strokes on the depth-stroke engine's arrived keys, else the
  keys the rapid-trigger engine says are down (the steno slot's 90 % / 85 %). The scan sends a report only in the steno slot.
- **Modes** (the steno slot's stroke parameter byte 1; `calib stroke plover get|set off|mirror|machine`, `config` field
  `plover`, default off):

  | Mode | Reports | The board types steno | Brain |
  |---|---|---|---|
  | `off` | none | as ever (the brain) | as ever |
  | `mirror` | yes | as ever | gets every stroke as in `off` (byte for byte, tested) |
  | `machine` | yes | no | gets nothing; the steno profile is a plain steno machine for Plover. Keys that are not steno keys still work |

  `mirror` with a Plover on the PC set to the board as its machine types every stroke twice. In `mirror` the reports go out
  with or without the brain (without it the steno keys also type plain letters, as before).
- **No stuck key**: while reports stop (the mode goes off, the profile leaves steno, the boot protocol, calibration) one
  all-zero report goes out if anything was down. A key that was already down when reporting (re)starts, or when `machine`
  ends, stays out of the reports (and of the typing) until it has come up. Profile switches stay immediate: the host sees
  every key up at the switch, and the held key's release sends nothing.
- **USB budget** (OTG_HS, embassy's rules, counted not measured): 8 of the 9 IN endpoints (EP0 and the interfaces 0, 1, 2, 4, 5, 6
  and 7; the DFU runtime interface has none), 2 of 9 OUT (EP0, vendor). FIFO words: RX 30 + 16 + 16 = 62, IN 16 each for EP0 and
  interfaces 0, 1, 2, 4, 6, 7 (the 16-word minimum) and 64 for the 256-byte stream = 176; 222 before interface 7, 238 with it, of
  1024. The configuration descriptor grows by 25 bytes, about 209 of its 256-byte buffer.

## Mouse keys

A seventh interface (number 6) is a mouse: 5 buttons, X and Y as 16-bit relative counts, wheel and horizontal pan.
The mouse layer is on while the left-hand **Tab** key is held (Tab itself types as Fn + Tab) and changes only these keys:

| keys | action |
|---|---|
| H J K L | pointer left, down, up, right (the Fn arrow order) |
| Y U I O | pan left, scroll down, scroll up, pan right |
| F D S | left, right, middle button |
| A G | back, forward |

Layers are decided when a key goes **down**, never while it is held: a mouse key stays a mouse key (its depth still
sets the speed) after Tab is let go, until that key itself comes up, and a key already down when Tab is pressed keeps
its own action. Every other key types as usual, and the Fn layer still wins while Fn is held (Fn + H is the Left arrow in mouse mode
too). Speed follows depth: a key at its actuation point moves the pointer at 40 counts/s, bottomed out at 2400
counts/s, growing with the square of the depth in between (wheel: 3 to 40 notches/s). Opposite keys subtract. The
numbers are `MOUSE_*` in `common/src/settings.rs`, fixed at build time. Motion is carried between scans to a fraction
of a count, and what the host has not polled yet adds up instead of being overwritten, so no motion is lost at any
polling rate. A slot in analog WASD mode keeps A S D for the stick (they are silent as keys there, so also as mouse
buttons). Nothing here is timed: no acceleration ramps, no tap-versus-hold.

## Analog knobs

Keymap action `Knob(code)` (`lykboard-calib keymap set <slot> <layer> <key> knob:<name>`). Code `common/src/knob.rs`,
shared numbers `KNOB_*` in `common/src/settings.rs`. Depths are scaled travel (0..1000). Nothing is told apart by time
(no tap-versus-hold, no delay then jump: the repeat spins up).

| code | names (up end, down end) | sends | tuning (zero, full, top steps/s) |
|---|---|---|---|
| 0, 1 | `volup`, `voldown` | consumer 0xE9 / 0xEA | volume 500, 900, 15; with Shift held `mic` 500, 900, 10 |
| 2, 3 | `briup`, `bridown` | consumer 0x6F / 0x70 | brightness 500, 900, 10 |
| 4, 5 | `scrollup`, `scrolldown` | wheel notch | scroll 450, 950, 40 |
| 6, 7 | `scrollright`, `scrollleft` | horizontal notch | hscroll 450, 950, 30 |
| 8, 9 | `up`, `down` | arrow key | arrows 750, 950, 120 |
| 10, 11 | `right`, `left` | arrow key | arrows |
| 12, 13 | `ledup`, `leddown` | nothing to the host: key LED brightness in fine steps of 4, 0-192 (RAM; `leds save`) | led 500, 900, 28 |

`knob::KNOBS` lists the pairs. One engine runs every pair, independently; only the pulse that presses a usage is
shared, so steps take turns. Held modifiers stay in the keyboard report (Shift+volume, see `docs/USAGE.md`). Bound by
default: the Fn layer's F2 F3 (volume) and F7 F8 (brightness), U I (LED brightness), and the nav layer's Y U I O (scroll). Scroll is whole
notches on the mouse interface; no high-resolution wheel (it needs a Resolution Multiplier feature report the mouse interface does not have, and it
would change the units of the mouse keys' wheel too).

- A step is the usage (consumer or key) down for 4 ms, then at least 4 ms without one (125 steps/s at most); a wheel notch is sent at once.
- **Press:** crossing the actuation point is one step, always. The key is up again above its release point; rapid
  trigger is ignored while it is down.
- **Rate:** `depth_curve * onset * lift`. `depth_curve` is 0 down to `zero`, then
  `rate * ((d - zero) / (full - zero))^power` steps/s, `rate` from `full` (power 2; arrows 3). Rate times time is summed
  and each whole step sent.
- **Onset:** `(t / onset)^shape` (shape 1 to 4 in halves) up to 1, `t` since the key got deeper than `zero` (linear; 400 ms, scroll 300;
  arrows square over 300, so steps at 0, ~131, ~165, ~189 ms; 0 = off). It does not restart while the key stays in the zone; it does after the shallow part or a release.
  At 30/s and 400 ms linear the steps fall at 0, 163, 231, 283 ms.
- **Lift:** `1 - (v / cut)^4`, 0 from `v = cut`, with `v` the key's upward speed over 2 ms and `cut` `knee` percent
  (70) of the speed its spring returns it at (per key, `KnobSettings::speeds`; 100 units/ms when not measured). Slow,
  controlled lifts are almost unscaled.
- **Hold:** a due repeat step (not the press) is sent `hold` ms later (3, per pair, 0-10), so a release that has started
  cancels it. No step goes out in the first `hold` ms after a key starts rising (10 or more in 2 ms): a
  spring has cancelled it by then, a controlled ease has not. Only a release beginning in the last millisecond before a
  step goes out still gets that step.
- **Both keys:** `rate(up) - rate(down)`; the sign is the direction. Zero when the depths are equal.
- The sum is dropped when the net rate is zero or changes sign, and when a key is let go; nothing is queued after that.
- **Stab:** travel from the shallowest depth in the 4 ms before the press to the deepest in the 5 ms after of 850 or
  more adds one step. `KNOB_STAB_RISE = 0` turns it off.

Host-tested only (`common/tests/knob.rs`).

Settings and calibration (`common/src/protocol_knob.rs`, page format and byte layout in its module comment): vendor
commands 0xD0 Get, 0xD1 Set, 0xD2 Save, 0xD3 Defaults, 0xD4 Speeds (`lykboard-calib knob ...`; a firmware without them
answers `UnknownCommand`). The tunings and the 76 spring speeds live in a 179-byte page of the store image, after the
LED page. Tunings outside their limits (zero < full <= 1000, rate 1-125, power 1-4, knee 10-100 %, onset <= 5000 ms,
shape 1-4 in halves, hold 0-10 ms) are refused. The recovery combo resets the tunings, not the speeds.

Spring speed (`common/src/calib.rs`): during the press phase of calibration, each reading goes through a median of 3;
a return from 80 % to 20 % of travel taking 1-12 ms is timed, and the second fastest of the fastest three counts (one,
if there is only one). Travel is linear in the Hall reading between rest and bottom (the firmware has no
linearisation), so the speeds are in those units, the same ones the knobs read.

## Rest tracking

The rest level of every key follows slow drift (temperature) instead of staying at the value in the calibration page:
`common/src/frontend.rs`. Near rest it follows with a time constant of about 5 s; a reading above rest, where no key
can be, is followed in about 0.15 s; a pressed key (more than 3 % of travel) holds its rest level still, and the
correction is limited to 12.5 % of the key's span either way. The span is kept. Tracking pauses during `calib`.
`DRIFT_*` in `settings.rs`; `DRIFT_TRACKING = false` turns it off. The constants are starting points: measure the
warm-up drift on the bench (`lykboard-bench noise` cold and warm) before trusting them.

## Protocol 5: keymaps, layers, mod-tap, key modes, events (`common/src/protocol_keymap.rs`)

Host-tested only (`common/tests/{switching,keyboard,keymaps}.rs`, `keyengine/tests`, `calib/src/keymaps.rs`). A
report the old decoder does not know is tried here. Slots 0-3, layers 0-5 (base, fn, mouse, nav, nohrm, cmd), keys 0-75.

| code | name | request (after byte 0) | answer |
|---|---|---|---|
| 0x61 | StreamFilter | `[1..2]` deadband (0 = filter off), `[3..4]` heartbeat ms (0 = none) | ack |
| 0x62 | HostHeartbeat | none | `[2]` active slot, `[3]` bit 0 override, bit 1 raw keys with host, bit 2 switch pending, bit 3 dry mode on, `[4]` pending slot (0xFF), `[5]` keymap page status |
| 0x63 | GetKeymap | `[1]` slot, `[2]` layer, `[3]` first key | `[2]` slot, `[3]` layer, `[4]` first, `[5]` count (1..14), `[6..]` count x action |
| 0x64 | SetKeymap | `[1]` slot, `[2]` layer, `[3]` first, `[4]` count (1..14), `[5..]` count x action | ack, detail = count; all or nothing |
| 0x65 | GetLayers | `[1]` slot | `[2]` slot, `[3]` layer count (6), `[4..9]` priorities, `[10]` layers on now (bitmap, active slot only) |
| 0x66 | SetLayer | `[1]` slot, `[2]` layer 1-5, `[3]` priority | ack |
| 0x67 | GetModTap | `[1]` slot | `[2]` slot, `[3..26]` settings |
| 0x68 | SetModTap | `[1]` slot, `[2..25]` settings | ack (status 8 if a value does not validate) |
| 0x69 | GetKeyModes | `[1]` slot | `[2]` slot, `[3..21]` 2 bits per key (0 normal, 1 stream, 2 raw) |
| 0x6A | SetKeyModes | `[1]` slot, `[2]` mode, `[3..12]` key bitmap | ack, detail = keys |
| 0x6B | GetTapStats | `[1]` first key | `[2]` first, `[3]` count (1..7), per key 4 x u16: average tap (0.1 ms), samples, threshold ms, mod-tap threshold ms |
| 0x6C | KeymapDefaults | `[1]` slot | ack (RAM only) |
| 0x6D | Dry | `[1]` 0 off, 1 on (refused for 5 s after the escape gesture), 2 only ask, 3 beat (keeps it on, never turns it on), 4 on after the user typed (ends the refusal); other values `BadArgument` | ack, detail bit 0 dry is on afterwards, bit 1 it was left by the escape gesture |
| 0x6E | GameMode | `[1]` 0 off, 1 on, 2 only ask; other values `BadArgument` | ack, detail = the game mode flag afterwards. Never picks a profile: in steno and raw only the flag changes (also under an on-board override); typing and gaming are one profile with the flag off / on, so there the board moves between them, override unchanged. Older firmware answers `UnknownCommand` |
| 0x6F | HostWasd | `[1]` 0 clear, 1 set, 2 only ask; a set: `[2]` slot, `[3]` WASD mode (0 digital, 1 analog), `[4]` WASD map (`GetExtras`' byte 11 encoding); bad slot `BadSlot`, other values `BadArgument` | `[2]` 1 while one is set, `[3]` its slot, `[4]` mode, `[5]` map. keymux's WASD for the game in front: while that slot is active its WASD keys run with this mode and map instead of the slot's own (only the gaming slot's WASD runs, so a set on another slot is kept and answered but changes nothing), switching like Fn+G (keys handed over silent). RAM only and never part of the slot: `GetExtras` and `SaveProfile` see the slot's own. A set counts as a heartbeat; it ends on a clear, 3 s without a heartbeat (`modes::HEARTBEAT_TIMEOUT_MS`), Fn+G on that slot (which flips from the host's mode), the recovery combo or a restart. Older firmware answers `UnknownCommand` |

Everything is RAM only until `SaveProfile`. A keymap edit applies to keys pressed afterwards (held keys keep what
they latched).

**Action** (4 bytes: kind, 3 argument bytes, unused bytes 0): 0 transparent, 1 nothing, 2 key `[usage]`, 3 key with
modifiers `[usage, HID modifier byte]`, 4 consumer `[u16]`, 5 Fn (= MO 1), 6 mouse layer (= MO 2), 7 bootloader, 8
WASD toggle, 9 mouse `[code: 0-7 left right up down wheel-up wheel-down pan-left pan-right, 0x11-0x15 buttons]`, 10 MO
`[layer]`, 11 TG, 12 TO, 13 mod-tap `[tap usage, hold usage]`, 14 tap-dance (two 12-bit parts: kind 0 key, 1 MO, 2
TG, 3 TO, 4 one-shot; 8-bit argument), 15 one-shot `[modifier usage]`, 16 `CMD` `[u16 id]`, 17 profile toggle
`[slot]`, 21 analog knob `[code]` (see "Analog knobs").

**Mod-tap settings** (24 bytes): u16 tapping term, roll window, chord window, double-tap window, adaptive margin,
tap-dance window, one-shot timeout; u8 multi-mod threshold; flags (bit 0 permissive hold, 1 same-hand roll, 2
opposite-hand chord, 3 multi-mod, 4 adaptive, 5 predictive, 6 double-tap hold, 7 cross-hand unwrap); flags (bit 0 a
hold that did nothing types the tap, bit 1 learn); u8 tap length in scans; 6 bytes 0. Defaults are keymux's (term
130 ms, windows 150 / 50 / 300 ms, margin 30, tap-dance 250 ms, one-shot 5 s); learning is off in the gaming slot.

**Semantics** (keymux, `keyengine`): layers stack by priority (base 0, Fn 2, the rest 1; equal priority: newest on
top); a key's action is looked up when it goes **down** and kept until it comes up. Mod-tap: permissive hold, same-hand
roll = tap, opposite-hand chord = hold, multi-mod, hold that did nothing = tap, double-tap then hold, cross-hand
unwrap, adaptive threshold (EMA of the key's taps + margin, 50-500 ms). Tap-dance: tap after the window, hold past the
term, second action on a double tap; another key decides it at once. One-shot: tapped = armed for the next key (5 s),
held or used = plain modifier. Engine-made events are sent in order, one report step per scan, a tap held 8 scans.

**Switching**: a profile switch (host or board) happens only when no key is down. An on-board `profile:N` key switches
and sets the override (host `ActivateProfile` refused, status 12, unless marked as a focus change); the next on-board
toggle of the overriding slot hands control back without switching, another slot's key switches and keeps it.
`profile:N/L` also turns every layer off but L; `profile:1` means gaming while the game mode is on. A release sends no event: the host
learns of it from the heartbeat's override bit or its next accepted `ActivateProfile`.

**Actions added for the default keymaps** (4 bytes): 17 profile `[slot, layer]`, 18 SOCD `[usage, opposing]` (the
one pressed last is the only one down; decides no mod-tap), 19 game mode on / off.

**Default keymaps** (`keymap::slot_defaults`): the tables are in `../../docs/USAGE.md`.

**Key status of a raw key**: `KeyStatus` bit 0 (pressed) is what the fingers hold (the rapid-trigger result), not what was typed, so a raw key (test mode) still shows pressed and keeps reporting `distance`. A key with no calibration reports `distance` from its learned range with flag bit 5 (`LEARNED`, rest and bottom the learned ones, set from its first accepted press; before that it already types on the default span, `rest` is the rest in use and `bottom` 0) and, live, its measured rest noise and held-down noise in `noise` / `noise_bottom` (0 = not measured yet).

**Range learner** (`common/src/learn.rs`; no protocol version change: an older board answers `UnknownCommand`, an older host ignores the spare bits):

- `KeyStatus` flag bits 6-7 = the learner state of a key without a calibration: 1 learning (fewer than 3 presses), 2 confident, 3 clamped (its own estimate is outside the sanity bounds, the bound is used); 0 for a calibrated key (locked in by the learner or calibrated by hand: flag `CALIBRATED`) or a disabled one. `flag::learn_state` reads them.
- `LearnStatus` 0x56 `[first]`: answer `[0x56, status, first, count, median u16]` then `count` (at most 4) entries of 13 bytes: state u8 (0 disabled, 1 learning, 2 confident, 3 clamped, 4 locked), direction u8 (bits 0-1: 0 unknown, 1 rising, 2 falling; bit 6: misfit, a stored or manual calibration whose presses past the actuation point no longer type, kept and only flagged; bit 7: rest trusted, clear while a key held at plug-in is waited for), rest u16, span in use u16, the key's own estimate u16, accepted presses u16, rest noise u8, held-down noise u8 (LSB p2p over a 9.5 ms window, saturating), spring speed u8 (thousandths of travel per ms from 80 % to 20 %; 0 = not timed). `median` = the board's median span of the confident and locked keys, 0 below 8 of them. Bottom = rest + span (rising) or rest - span (falling). Live: every value is the one in use at the time of the request, so a page can poll it.
- `CalWipe` 0x57 `[key | 0xFF]`: one key (or every key, the same as `CalReset`) back to learning; stored at once (`Ack` `FlashError` if the store could not be written; RAM changed anyway).
- **Keys with no switch fitted** (protocol 10): `CalNoSwitch` 0x16 `[flags, rest mV u16, bottom mV u16, key bitmap (10 bytes)]`, flags bit 0 = clear, bit 1 = force (other bits: `BadArgument`; empty bitmap or bits past the last key: `BadKey`). Set: the keys get a fixed calibration, rest and bottom converted from mV with the 3V3A the firmware measured at boot (3.3 V if that is missing or outside 3.0-3.6 V); the host's default is 1500 / 400 mV (1888 / 503 counts at 3.254 V), so a bare sensor (about half the supply, 2000-2200 counts on the first board) reads past the rest, depth 0, and only a magnet held to the sensor (the pole that pulls the reading down) moves it. All or nothing: a key whose filtered reading is not at least `calib::NO_SWITCH_MARGIN` (64 counts, about 50 mV) past that rest, away from the bottom, refuses the request (`BadKey`, detail = the key) unless force; `BadArgument` when the voltages make no plausible entry (beyond the supply, under `MIN_SPAN` apart); `WrongPhase` while a calibration runs. Clear: the keys of the bitmap that have no switch go back to learning from their reading now. Stored at once (one store image a request); `Ack` detail = keys changed. On the page such a key's rest has bit 15 set (`calib::NO_SWITCH_FLAG`; a firmware from before rejects the page, as with `AUTO` entries). Nothing learns it, rest tracking and the boot seed leave its rest alone, it has no wireless noise floor and no depth-stroke noise reference, the boot key never counts as held with it; a partial save (`CalSaveDone`) keeps it unless its press finished, and `CalSave` (full or partial) does not count it as missing when it never registered and keeps its entry (a key pressed far enough is measured like any other). `KeyStatus`: flags `CALIBRATED` and `flag2::NO_SWITCH`, rest and bottom the fixed ones; `LearnStatus` state 5 (`LearnEntry::STATE_NO_SWITCH`).
- `CalSaveDone` 0x15 (no arguments): the partial save. Ends a manual calibration early (the page's Partial save button, Ctrl-C or `calibrate save` in the CLI) and keeps only what finished (`calib::keep_measured`): once the rest phase has finished, every calibrated key takes the new rest and rest noise (span and held-down noise kept: the bottom moves with the rest); every key whose press finished (`Calibrator::key_leant`: pressed at least `MIN_SPAN` and leant on at the bottom for a counted held-down window) takes its whole new entry and the spring speed timed for it; a key only tapped keeps its old bottom; keys still learning (`AUTO`) or disabled keep what they had unless their press finished. Stored at once when anything changed. `Ack` detail = keys with a new rest << 8 | keys with a new bottom; `WrongPhase` before the rest phase has finished (nothing is measured; the run goes on and the host sends `CalAbort`). `CalAbort` still discards the run. `CalProgress`'s bitmap (`Progress::done`) still marks keys pressed at least `MIN_SPAN` (`key_done`).
- Presses are judged by whether they typed: the firmware tells the learner after every scan which keys actuated by their own thresholds (rapid trigger after the noise floor, the slot in use; before SOCD, the Fn gestures or the radio take keys out) and each key's actuation point. A press that did not type counts as missed only when it went clearly past the actuation point on the board's median span (`learn::MISS_MARGIN_PM`), so brushes and half presses never count; only missed presses shrink a learning key or unlock a key the learner locked in; a stored or manual calibration is never unlocked by presses, only flagged (`LearnStatus` bit 6). Automatic saves happen only after 5 s without a key down or a press in progress (the 16 KB erase stalls the scan), on the vendor task's own 2 s beat. `LearnStatus` state 4 = locked; why a learning key is not locked yet is `Frontend::lock_wait` (not on the wire).
- The calibration page holds `AUTO` entries (rest = bottom = 0xFFFE) for keys still learning; keys that lock in are written as ordinary entries (rest noise and held-down noise measured). A firmware from before this rejects a page with an `AUTO` entry and every key learns there.
- **Millimetres**: depth 1000 = the switch's 3.50 mm travel (`settings::TRAVEL_MM100` = 350, linear; Gateron Jade 3.5 +/-0.2 mm). Hosts show and take mm (`calib profile set --actuation 1.40mm`, decimals in the config file); the wire, the pages and the board stay in thousandths, so `mm = thousandths x 3.5 / 1000` (0.01 mm = 2.86 thousandths).

**The WebHID page's live view** (`docs/webhid/index.html`) needs no extra field: the active layers are `GetLayers` `[10]` (the board's own layer stack, polled each sweep), the legends are `GetKeymap` pages of the active slot (each layer re-read every 6 s), the active slot is `ProfileInfo` `[4]`. The learner's per-key state is `LearnStatus` (0x56, read every 0.5 s; millimetres are computed from `TRAVEL_MM100`), its wipe buttons send `CalWipe` (0x57), whose `Ok` ack repeats the key (`0xFF`: all) in `detail`, so another program's wipe is not taken for the page's.

**Dry mode** (0x6D, `common/src/dry.rs`): the board runs as normal (actuation, rapid trigger, mod-taps, layers, Fn / MO / TO / TG, profile switches, LEDs, depth stream, key status and its pressed flags) but sends nothing to the host: no keyboard, NKRO, consumer, gamepad, mouse or Plover HID reports, no steno strokes (the keys pass as plain keys, no chords are formed), no `Cmd` events, no remote wakeup. The vendor interface keeps answering. RAM only, never saved. It lasts 2 s (`dry::TIMEOUT_MS`) after the last `Dry` on or beat, so a host sends a beat about every 0.7 s; without one typing is back. **Escape gesture:** while dry, the Esc key (the physical key, or any Esc usage) five times or Fn five times within 2 s with no other key in between ends dry on the board; a plain on is then refused for 5 s (`dry::LOCKOUT_MS`) unless it is mode 4. A USB reset, suspend or replug clears it at once. Status: `HostHeartbeat` answer `[3]` bit 3, and the `Dry` answer's detail. Entering dry sends one all-released report (nothing sticks). Leaving it (off, expiry, reset) keeps the output empty until every finger is up, so a key that is still held does not type until it is pressed again (no phantom keys). `lykboard-calib dry on [--seconds N] | off | status`; the WebHID page turns dry on only after a key typed into it, and off when it loses focus. It replaces the page's old "quiet" (every key set `raw`).

**Key modes**: `stream` keys (and `raw` keys) drive the stream's activity filter; `raw` keys send nothing from the
board while the host's heartbeat (0x62) came within 3 s, and act as normal keys again once it stops. A key keeps the
mode it went down with: a change (a profile switch, an edit, the heartbeat coming or going) reaches the keys that are
up at once and the held ones when they are let go (`modes::Modes::update`).

**Events** (board to host, unasked, byte 1 = 0; a host waiting for an answer skips them):

| code | event | bytes |
|---|---|---|
| 0x70 | profile switched | `[2]` slot, `[3]` source (0 host, 1 board key, 2 recovery), `[4]` override on |
| 0x71 | `CMD` key | `[2..3]` id, `[4]` 1 down / 0 up |
| 0x72 | raw keys | `[2]` 1 = with the host, 0 = back to the board |

**Depth stream frame** (protocol 5): 178 bytes, the 170 of protocol 4 plus `[170..173]` board time in us, `[174]` why
(bit 0 activity, bit 1 heartbeat), 3 bytes 0. With a deadband, a paced scan becomes a frame only if a watched key
moved more than the deadband or changed state since the last frame, or the heartbeat (100 ms default) passed.

**Recovery**: R2C1 + R2C13 held at plug-in: every profile and keymap back to its default and saved (calibration kept),
event 0x70 with source 2.

## Protocol 6: steno and tag-team (`protocol/src/tagteam.rs`, `hands/src/tagteam.rs`)

Host-tested only (`protocol/tests/link.rs`, `brain-core/tests/{two_chips,offload}.rs`, `calib/src/brain.rs`: the
host tool against the board's handler, the SPI link with corrupted frames, the brain's updater and a simulated ESP32
ROM loader). Requests get one answer `[cmd, status, ...]`; the board's unasked reports (0x81, an 0x82 question,
0x86) and the host's 0x82 answer get none. A host waiting for an answer skips reports with another command byte.
Without a brain (firmware built without `brain`) the board still answers: hello (its own caps), status (not
fitted), `NoBrain` (15) to updates and the ROM loader. Without keymux nothing waits on it.

| code | name | request (after byte 0) | answer |
|---|---|---|---|
| 0x80 | Hello | `[1]` version (2) `[2..6]` caps `[6..14]` 0 `[14..18]` 0 `[18]` len `[19..41]` host version | the board's hello: `[1]` version `[2..6]` caps `[6..14]` solver blob id `[14..18]` dictionary version `[18]` len `[19..41]` board fw `[41]` len `[42..64]` brain fw |
| 0x81 | Unicode | (board to host) `[1..3]` id `[3]` more `[4]` len `[5..]` UTF-8 | none |
| 0x82 | Offload | question (board to host): `[1..3]` id `[3]` 0 `[4]` bit 0 name lane `[5]` outline len `[6]` context len `[7..]` outline, context; answer (host to board, the old hold-and-wait offload, no brain asks for it now): `[1..3]` id `[3]` 1 `[4]` len `[5..]` UTF-8 (empty: none); verified answer (host to board, the race): `[1..3]` id `[3]` 2 `[4]` 1 a reading, 0 none `[5]` len `[6..14]` solver blob id `[14..]` UTF-8 (at most 50 bytes; blob id 0: declined) | none |
| 0x83 | BrainUpdate | `[1]` part (0 image, 1 dict, 2 lexicon) `[2]` op (0 begin, 1 chunk, 2 commit, 3 abort) `[3..7]` offset (begin: total size) `[7]` len `[8..64]` data (begin: CRC-32, version) | `[2]` brain ack code `[3]` part `[4]` op `[5..9]` bytes taken |
| 0x84 | BrainStatus | none | `[2]` flags (bit 0 fitted, 1 up, 2 in ROM loader, 3 updating) `[3]` state `[4]` app slot `[5..7]` detail `[7..11]` brain caps `[11..19]` blob id `[19..23]` dict version `[23..27]` link errors `[27..31]` strokes dropped `[31..35]` caps agreed with the host `[35]` len `[36..58]` brain fw |
| 0x85 | RomLoader | `[1]` op (0 enter, 1 data, 2 read, 3 exit, 4 baud) `[2..6]` baud `[6]` len `[7..64]` data | `[2]` op `[3]` len `[4..64]` data (read) |
| 0x86 | StenoCommand | (board to host) `[1]` more `[2]` kind (0 engine) `[3]` len `[4..]` UTF-8 (`run:browser`) | none |
| 0x87 | UnicodeMode | `[1]` 0 ascii, 1 linux, 2 windows, 3 mac, 0xFF only ask (saved on the board; used without keymux) | `[2]` mode |
| 0x88-0x8C | DictStatus, DictWrite, DictGet, DictList, DictClear | the brain's dictionary overlay: [`docs/board-sync.md`](../../docs/board-sync.md) "Reports" | `[2]` brain code `[3]` request id, then fields |
| 0x8D | SettingsFingerprint | `[1]` id | `[2]` 0 `[3]` id `[4..8]` FNV-1a hash of the stored settings (calibration excluded) `[8..12]` image sequence `[12]` bit 0 stored |
| 0x8F | StrokeEcho | (board to host, with `STROKE_ECHO` (cap bit 11) agreed; display only) `[1]` bit 0 more pieces, bit 1 key combination, bit 2 the board's Esc, bit 3 Esc came after the stroke (2 and 3 with `ESC_ECHO`, cap bit 18) `[2..6]` stroke bits `[6..8]` backspaces `[8]` len `[9..]` UTF-8 the stroke typed | none |
| 0x8E | Stroke | (board to host, during a full dictionary push with `STROKE_HANDOFF` agreed) `[2..6]` stroke bits `[6]` repeat `[7..11]` board ms | none |
| 0x90 | HostKeys | (host to board, with `HOST_KEYS` (cap bit 13) agreed) `[1]` len `[2..]` UTF-8 in the link's `keys` language: `\u{c}` focus moved, `\u{e}` a mouse click, for the brain's history | `[1]` status |
| 0x91 | HostLevels | (host to board, with `HOST_LEVELS` (cap bit 14) agreed) `[1]` known bits (volume, microphone, display) `[2]` muted bits `[3..9]` three levels, 0-1000 LE, for the knob meters | `[1]` status |

**Capabilities** (hello `[2..6]`; a job runs only when both sides set its bit): bit 0 `CMD` keys, 1 profile
events, 2 Unicode, 3 steno on the board (the brain is up with a dictionary: keymux passes the board's keys
through), 4 solver offload, 5 brain update, 6 ROM loader; tag-team version 3 adds 7 dictionary overlay, 8 board
keymap (the board's typing is final: keymux backs off), 9 stroke handoff, 10 settings sync, 11 stroke echo, 12 keys mirror
(the steno keys also on Plover HID while keymux asks, for its overlay; `docs/board-sync.md`), 13 host keys (keymux tells the
brain when the focus moved or the mouse clicked), 14 host levels, 15 stroke capture, 16 solver race (below; it replaces bit 4,
which no brain offers now), 17 text entry, 18 Esc echo (Esc in steno clears keymux's overlay). keymux counts as there for 3 s after any request or
heartbeat (0x62); then the agreed set is 0 and the brain is told so.

**Updates** (0x83): begin, then chunks of up to 56 bytes in order (`offset` = bytes sent before), then commit. The
board gathers four chunks into one SPI frame of 224 bytes: three of four are answered at once, the fourth when the
brain has written the frame; begin when the brain accepted the size, commit when it has read the whole partition
back for its CRC (in pieces between SPI transfers, so the link stays up) and made it live (an image: the slot just
written becomes the next boot slot; the brain restarts once the commit's ack is delivered). If that ack is lost, the
brain coming back with the new version (new slot, the dictionary's version, the lexicon's blob id) is the answer: OK.
Status `Busy` (16): send the same report again; `WrongPhase` (2) with `[5..9]` = the offset the board expects;
`BrainRefused` (17) with `[2]` the reason (3 CRC, 4 flash, 5 too big, 6 rejected, 7 not supported: the lexicon, while
the brain's caps lack `LEXICON_UPDATE`, link bit 5: its flash driver does not write above 16 MB yet, so `lexicon push`
is refused before any data is sent). A step the brain refuses ends the update on both sides (the board tells the brain
to drop its half); an abort is always passed on. While an update runs the brain still types strokes (an image
update), without the solver (a lexicon update) or as raw keys (a dictionary update). `lykboard-calib brain flash IMAGE`,
`dict push DICT`, `lexicon push FILE`.

**Solver race** (0x82, cap 16): a brain with a lexicon races keymux on every solver question it cannot read in its first go
(5 ms while keymux answers, else 30 ms): the question goes to keymux at once and the brain reads it on in slices meanwhile;
whichever reads it first types it. keymux reads the question as its lyk plugin would (the outline in lyk's notation, the
context: the end of the text before, cut to fit, the name lane flag) on the plugin's own instance and answers with the id
of the blob the plugin reads (FNV-1a of its `05-lyk-solver.bin`, which the plugin's source names). The brain takes the
answer only when that id is its own lexicon's and the question is one it asked; a question whose context, cut to fit,
would end on another word is not sent. keymux asks for the race only while its blob is the one the board's hello names
(`keymux board` says why not otherwise: usually a `lexicon push` the board has not had). The brain never waits for keymux;
a keymux that does not answer in 30 ms (`brain-core` `OFFLOAD_WAIT_MS`) twice in a row ends the short budgets until it
answers again. Every keymux reading typed is read again by the brain in its idle time: one that differs turns the race
off until the brain restarts. Counters: the brain status's offload page (`lykboard-calib brain status`). The F723
declines a question at once (blob 0) when keymux is not there or the outbox is full. Link kind 0x26 (`RaceAnswer`), sent
only to a brain with link cap 7 (`SOLVER_RACE`).

**ROM loader** (0x85, recovery): enter (the board stops the SPI link, holds GPIO0 low and pulses EN: the brain starts
its mask-ROM loader; USART2 opens at `baud`), data (bytes for the UART as they are; `Busy` when its 512-byte buffer
has no room), read (what the loader sent since the last read, up to 60 bytes), baud (the board's UART follows the
loader after `CHANGE_BAUDRATE`), exit (GPIO0 high, pulse EN: a normal boot, the SPI link starts again). The host
speaks Espressif's serial protocol through it (`protocol/src/esp_rom.rs`: SLIP, `SYNC`, `SPI_ATTACH`,
`SPI_SET_PARAMS`, `FLASH_BEGIN` / `DATA` / `END`): `lykboard-calib brain recover IMAGE` writes a merged image
(bootloader, partition table, app) at 0 and erases `otadata`. The ROM loader reaches the first 16 MB only.
