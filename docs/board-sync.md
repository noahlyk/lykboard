# Board sync: keymux and the lykboard over the handshake

Status: phase 1 (lykboard repo: brain, F723, `lykboard-calib`) implemented and host-tested
(`brain-core/tests/overlay.rs`, `brain-core/tests/update_blocks.rs`, `calib/src/brain.rs` tests through the board's
handler, the SPI link and the brain, `protocol/src/dict.rs`, `common/tests/store.rs`); not yet run on the board.
Phase 2 (keymux) is to be written against this. Tag-team version 3. All numbers little-endian.

What it covers, in the order keymux runs it on connect:

1. **Hello** on the vendor interface (tag-team `0x80`).
2. **Back-off**: keymux stops grabbing and remapping the board's own keyboard, automatically.
3. **Settings sync**: the `lykboard: ( ... )` block of keymux's `config.ron` onto the board's settings, only the
   difference.
4. **Dictionary sync**: keymux's `~/.config/keymux/steno/*.json` onto the brain: small edits into an overlay in
   milliseconds, large ones as a background full push.

The board works without keymux at every step: nothing on the board waits for it.

## 1. Detection and hello

A device is a lykboard when its USB id is `1209:0001` (pid.codes, `steno_common::usb::VID` / `PID`) and its vendor
HID interface (interface 2, 64-byte reports, no report id) answers the tag-team hello (`0x80`) with a valid hello
(`firmware/docs/hid-profiles.md`, "Protocol 6"). keymux sends its hello with version 3 and every cap it implements;
the board answers with its own. A job runs only when both sides set its bit.

| tag-team cap bit | name | set by the board when |
|---|---|---|
| 0-6 | `CMD_KEYS`, `PROFILE_EVENTS`, `UNICODE`, `STENO_ON_BOARD`, `SOLVER_OFFLOAD`, `BRAIN_UPDATE`, `ROM_LOADER` | as before (protocol 6) |
| 7 | `DICT_OVERLAY` | the brain is up and reports link cap `DICT_OVERLAY` (it has an overlay) |
| 8 | `BOARD_KEYMAP` | always: the board's typed output is final (it runs the owner's keymaps, layers, mod-taps itself) |
| 9 | `STROKE_HANDOFF` | the firmware drives a brain: while the brain cannot translate it sends strokes to keymux (below) |
| 10 | `SETTINGS_SYNC` | always: the board answers `0x8D` (settings fingerprint) |
| 11 | `STROKE_ECHO` | the firmware drives a brain: it reports what each stroke typed (`0x8F`, below) |
| 12 | `KEYS_MIRROR` | the firmware drives a brain: the steno keys are mirrored on Plover HID for keymux's overlay (below) |
| 13 | `HOST_KEYS` | the firmware drives a brain: keymux tells it when its history forgets or distrusts what is on screen (`0x90`, below) |
| 14 | `HOST_LEVELS` | always: keymux sends the PC's volume, microphone and display brightness for the knob meters (`0x91`, below) |
| 15 | `STROKE_CAPTURE` | the firmware drives a brain: keymux takes the strokes while its lookup or add window is open (`0x92`, below) |
| 16 | `SOLVER_RACE` | the brain races keymux on solver questions (`0x82`) |
| 17 | `TEXT_ENTRY` | the firmware drives a brain: while keymux's window takes typed text the steno keys are plain keys (`0x92` `[1] = 2`, below) |
| 18 | `ESC_ECHO` | the firmware drives a brain: it tells keymux of Esc in steno, for the overlay (`0x8F` bits 2 and 3, below) |

**The caps are not fixed for a connection.** `STENO_ON_BOARD`, `DICT_OVERLAY` and `SOLVER_OFFLOAD` follow the brain,
which is up seconds after the board and can reset on its own. keymux sends the hello again every second while
`STENO_ON_BOARD` is missing and every 5 s otherwise, and takes the new set and brain firmware as they come.

Version 3 adds bits 7-10 and the commands 0x88-0x8E. A version-2 peer sets none of them and ignores them; nothing
else in the hello changed. The vendor protocol stays 6 (these are additions in its tag-team range, as the LED
commands were).

keymux sends the heartbeat (`0x62`) at least once a second while connected (the board counts keymux as there for
3 s after any request) and treats the board's answer as the board's liveness.

## 2. Back-off (automatic)

When a device answers the hello, keymux **does not grab its HID keyboard**: it releases it if it had grabbed it,
and from then on neither remaps, layers, mod-taps nor translates (steno) anything that device types. The board
already does all of it with the owner's settings (step 3 keeps them in step), and with the brain also steno; keymux
doing it again doubled it (seen on the board: `KC_A: MT(KC_A, KC_LGUI)` turned the brain's typed `A-` into `a-`).
No config entry is needed; the `enabled_keyboards` exclusion of the lykboard in the owner's `config.ron` is a stopgap
to remove once this ships.

- **Keyed by the device's USB serial** (`LYK-` and the STM32's 96-bit unique ID in hex, 28 characters, the same
  across firmware versions; firmware before 2026-12-28 sent its version there, so an older entry in keymux's
  `boards.json` named like `0.1.0+g...` is stale: `keymux board forget` it), remembered in keymux's state folder: a lykboard that ever answered hello
  stays backed off, also when a later hello fails, the heartbeat lapses or the vendor interface stops answering
  (its keyboard still types the owner's mirrored settings, so grabbing it would double them). Only a user command
  (`keymux board forget SERIAL`) undoes it.
- A device with the lykboard's id that never answered a hello (old firmware) is grabbed as today.
- What the board hands keymux on purpose is still keymux's to act on, over the vendor interface: `CMD` keys
  (`0x71`), raw-mode keys (on the stream, while keymux's heartbeat is there; event `0x72`), Unicode it cannot type
  (`0x81`), engine commands (`0x86`), solver offload (`0x82`), handed-off strokes (`0x8E`).
- keymux still reads its own journal of what the board typed where it needs one (window rules, context): from the
  hello on it learns the board's profile from the heartbeat answer (`[2]` active slot) and event `0x70`.

**Heartbeat lapse** (no answer to `0x62` for 3 s): keymux stops the jobs that need the board (sync, offload,
Unicode, stroke handoff), stays backed off, and sends a new hello every 2 s until one is answered, then runs steps 3
and 4 again. On the board's side 3 s without keymux drops the agreed set to 0: raw keys type as normal keys again,
the brain stops offloading and waits for no one.

## 3. Settings sync

**Source of truth**: the `lykboard: ( ... )` block in keymux's `config.ron`, in the board's settings-file format
(`firmware/calib/CONFIG-FORMAT.md`, `format_version: 1`; a slot block is a keymux config for that slot). Fields the
board shares with keymux's own settings (tapping term and the other mod-tap timings, `mt_config`, home-row mods in
`remaps`) are not written twice: where the `lykboard` block leaves one out, keymux fills it from its normal settings
before applying. Calibration is never applied (read only, as in the file format).

**Board side** (phase 1, implemented): everything was already readable and writable over the vendor protocol
(protocols 2-6, LEDs, knobs: the commands `lykboard-calib config apply` uses). Added: a fingerprint of the stored
settings.

| code | name | request | answer |
|---|---|---|---|
| 0x8D | SettingsFingerprint | `[1]` id | `[1]` status `[2]` 0 `[3]` id `[4..8]` fingerprint `[8..12]` the stored image's sequence number `[12]` flags (bit 0 an image is stored) |

The fingerprint is a 32-bit FNV-1a hash over the newest stored settings image's profile, keymap, LED and knob pages and its
board setting and flag bytes, without the calibration page and without the knob page's measured spring speeds and CRC
(the range learner writes speeds as keys lock in; they are measurements, not settings)
(`steno_common::store::settings_fingerprint`); 0 when
nothing is stored (not a CRC-32: each page ends in its own CRC-32, and a CRC-32 over data followed by its CRC is the
same for any data). It changes with every save that changes a setting, from any source (keymux, `lykboard-calib`, a
key on the board, the recovery combo), and not with RAM-only edits (keymux always saves).

**keymux side** (phase 2): it keeps per board serial `{fingerprint, block_hash}` from its last apply.

1. On connect, after back-off: `0x8D`. If the fingerprint and the hash of the `lykboard` block (with the shared
   fields filled in) equal the stored pair, nothing to do.
2. Else: the apply path of `lykboard-calib config apply --save` (the code in `firmware/calib/src/config.rs`: read
   the board, plan only the differences, check everything, then write; reuse it as a library or run the binary):
   only what differs is written and saved. Then `0x8D` again and store the new pair.
3. On a `config.ron` save while connected (inotify, 300 ms debounce): the same, within about a second.
4. Offline edits (keymux's file changed, or the board was changed on another computer): the pair differs at the
   next connect, step 2 runs. keymux's file wins; a board-side change (fingerprint changed while the hash did not)
   is logged with the board's dump before it is overwritten (`board-settings-<date>.ron` in keymux's state
   folder), so a change made on the board is never lost silently.

Nothing about settings is compiled into the firmware and no settings change needs a flash.

## 4. Dictionary sync

Goal: an outline edited in `~/.config/keymux/steno/*.json` (changed, added, deleted) is what the board types on the
next stroke, within well under 100 ms of keymux sending it, without re-pushing the 9.6 MB packed dictionary. keymux
stays the master of the files.

| piece | where | what |
|---|---|---|
| main dictionary | brain `dict` partition | the packed image (`steno-dict-pack`, `SDCT`), read in place, replaced only by a full push (`0x83`) |
| overlay | brain flash `0x11000`-`0x20000` (60 KB) | a log of put / delete / revert records over the main dictionary, persistent, power-loss safe |
| layered lookup | brain RAM | the overlay's live entries in front of the main dictionary for every lookup the engine makes |
| relay | F723 | passes overlay reports between USB and the SPI link unchanged, one in flight |
| sync | keymux | diffs its files against the base it pushed, writes the difference to the overlay, pulls board-origin entries back |

### Flash region (partition decision)

The overlay lives in the **unused gap between `otadata` and `ota_0`: flash `0x11000`, length `0xF000` (60 KB, 15
sectors)**, on both tables (64 MB and 128 MB): their first entries are the same and leave that gap.

- **No existing offset moves.** `dict`, `lexicon`, `nvs`, `otadata` and both app slots stay, so the owner's
  285k-outline dictionary stays and no `brain recover` is needed: the app-only `brain flash` is enough.
- Below 16 MB: written with 3-byte flash commands (`FLASH_4BYTE_WRITES` does not matter). A reserved tail of `dict`
  would lie above 16 MB on the 128 MB table; the lexicon is above 16 MB on both.
- Both CSVs list it (`overlay, 0x40, 0x03, 0x11000, 0xF000`) for the next table written. The brain uses the
  table's `overlay` entry when there is one; when the table on the chip predates it (every board today) it uses the
  gap at that fixed address, after checking that no partition in the table overlaps it.
- `brain recover` writes a merged image from offset 0 (espflash pads the gaps with 0xFF) and so **erases the
  overlay** (not the main dictionary). keymux rebuilds the host part at the next connect; board-origin entries not
  yet pulled are lost: pull before a recover.

Bank 0 at `+0x0000`, bank 1 at `+0x7000`, 7 sectors (28 KB) each; the 15th sector (`+0xE000`) is reserved.

```text
bank header (first 32 bytes of a bank)
  [0..4]   magic "LYOV"
  [4..6]   format 1
  [6..8]   0
  [8..12]  generation (the bank with a valid header and the highest generation is live)
  [12..16] base seq (the overlay seq before the bank's first record; a clear raises it)
  [16..28] 0
  [28..32] CRC-32 of bytes 0..28

record (from bank offset 32, back to back, each a multiple of 4 bytes)
  [0]       0xA5 (a record; anything else ends the log)
  [1]       op: 1 put (outline -> text), 2 delete (a tombstone: hides the main dictionary's entry),
                3 revert (drops the overlay's entry: the main dictionary shows again)
  [2]       flags: bit 0 origin board (0 host), bit 1 last record of its batch
  [3]       strokes n (1..=10)
  [4..6]    text length t (0..=1024; 0 for delete and revert)
  [6..8]    0
  [8..12]   seq (the overlay's sequence number after this change)
  [12..16]  time (unix seconds of the change, 0 unknown)
  [16..16+4n] strokes, keymux's stroke bits, u32 each
  [..+t]    text, UTF-8
  zero padding to a multiple of 4
  CRC-32 of every byte of the record before it
```

**Writing**: a batch's records are appended in one go after the live bank's last valid record. **Replay at boot**:
the live bank's records in order; a batch counts only once its record with the "last" flag is read (a power cut in
the middle of a batch drops the whole batch); the log ends at the first record that is not `0xA5`, does not fit the
bank, or fails its CRC. Anything but erased flash after the last good record (a torn write) is followed by a
compaction at boot, so nothing is ever programmed over half-written bytes.

**Compaction** (a batch does not fit the live bank, a torn tail, or a clear): erase the other bank, write the live
entries (puts and deletes; reverts drop out) as one batch keeping their seq, origin and time, then that bank's
header with generation + 1, last. A power cut before the header leaves the old bank live; after it, the new one. If
the batch still does not fit, the request fails with `FULL` and nothing changes. Erasing 7 sectors takes about
0.3 s (45 ms a sector typical, 400 ms max): the one slow case.

Capacity: 28,640 bytes of records per bank. A record is 16 + 4n + t bytes rounded up to 4, plus its 4-byte CRC: a 2-stroke outline
with a 10-letter text is 40 bytes, about 700 live entries.

### Lookup

The brain's engine reads a layered dictionary (`steno_brain_core::overlay::Layered`): for an outline, the overlay's
live entry decides when there is one (a put: its text; a delete: nothing, the main entry is hidden); otherwise the
main dictionary. The longest key is the larger of the two, so the translator's longest match tries overlay outlines
longer than any main one, and multi-stroke overlay outlines are found exactly as main ones. A change applies from
the next stroke after the reply (what was typed stays; undo works as ever). Metadata keys (a first stroke of
`0xFFFFFF00` or above) and stroke 0 are refused: the overlay cannot change the packed notation or options.

### Link and caps

- SPI link cap bit 6 `DICT_OVERLAY` (brain, in `HelloReply`): the brain has an overlay region and answers
  `DictRequest`. **`LINK_VERSION` stays 3**: the new kinds `0x25 DictRequest` (F723 to brain) and `0x96 DictReply`
  (brain to F723), each one 64-byte tag-team report, go only to a brain that set the cap, so either chip can be
  updated first (a version bump would stop the link until both are, and `brain flash` runs over that link).
- New tag-team status **19 `UNSUPPORTED`**: the brain's firmware has no overlay.

### Reports (host to board, one answer each)

Every answer: `[0]` command `[1]` status (0 OK, 5 bad argument, 15 no brain, 16 busy: another overlay request is in
flight, send it again; 17 the brain refused, `[2]` says why; 18 timeout: no answer from the brain in 3 s; 19
unsupported) `[2]` brain code (0 with status OK) `[3]` the request's id `[4..]` fields. `[1]` of every request is
an id the host picks.

| code | name | request | answer `[4..]` |
|---|---|---|---|
| 0x88 | DictStatus | `[2..6]` host unix time (0: none) | `[4]` format 1 `[5]` flags (bit 0 overlay region present, bit 1 main dictionary loaded, bit 2 a torn tail was repaired at boot) `[6..10]` seq `[10..12]` live puts `[12..14]` live deletes `[14..18]` bytes used in the live bank `[18..22]` bytes free `[22..26]` main dictionary version `[26..30]` main dictionary CRC (header word 17: CRC-32 of the image after its header) `[30..34]` main dictionary length `[34..38]` main entry count `[38..42]` generation `[42..46]` board-origin high-water seq (0: none) |
| 0x89 | DictWrite | `[2]` flags (bit 0 first piece of a batch, bit 1 last) `[3]` len (0..=60) `[4..4+len]` batch bytes | not last: `[4..6]` batch bytes taken; last: `[4..6]` bytes taken `[6..10]` new seq `[10..12]` items applied `[12..16]` bytes free |
| 0x8A | DictGet | `[2..4]` text offset `[4]` strokes n (1..=10) `[5..5+4n]` strokes | `[4]` where (0 nowhere, 1 overlay put, 2 overlay delete: hidden, 3 main dictionary) `[5]` origin `[6..10]` the overlay record's seq (0: main) `[10..12]` text length `[12..14]` this piece's offset `[14]` piece length `[15..64]` text piece (49 bytes at most) |
| 0x8B | DictList | `[2..6]` after seq `[6]` filter (0 all, 1 host origin, 2 board origin) | `[4]` 1 an entry, 0 none left `[5]` op (1 put, 2 delete) `[6]` origin `[7..11]` seq `[11..15]` time `[15]` n `[16..18]` text length `[18]` text bytes here `[19..19+4n]` strokes, then the start of the text (the rest with DictGet) |
| 0x8C | DictClear | `[2..6]` only if the seq is this (0: always) | `[4..8]` new seq |

**Batch bytes** (DictWrite, the pieces' bytes concatenated): `[0..4]` unix time of the changes (0 unknown), then
items: `[0]` op (1 put, 2 delete, 3 revert) `[1]` origin (0 host, 1 board) `[2]` n (1..=10) `[3..5]` text length
(0..=1024; 0 for delete and revert) `[5..5+4n]` strokes `[..]` text. At most 2048 batch bytes. Checked whole and
applied atomically (flash and RAM) at the last piece; a first piece starts a new batch; a piece without a first
piece before it ends the batch with `BATCH`. Each item takes the next seq; the answer gives the last. One small
edit is one report (flags first and last).

**List** gives the live entries (latest per outline, puts and deletes; reverted outlines are gone) in seq order,
one per answer: the one with the smallest seq above `after`. `after = 0`, then each answer's seq, walks them all;
`after = S` gives what changed since S and is still live. About 1 ms per entry: 700 entries in under a second.

**Brain codes** (`[2]` with status 17): 1 bad request (malformed, bad UTF-8, stroke 0 or a metadata key), 2 full
(does not fit even after compaction), 3 flash error, 4 conflict (DictClear's seq did not match), 5 no overlay
region, 6 batch order, 7 too long (n over 10, text over 1024, batch over 2048).

**Sequence numbers**: `seq` (u32) starts at 0 on an empty region and rises by one with every applied item and with
every clear; it never goes down (a clear stores the new base in the bank header). Equal seq and generation, equal
overlay. **Time**: host items carry keymux's clock; board-origin items carry the brain's estimate (the last host time
it was given in DictStatus or DictWrite plus its uptime since; 0 when it has had none since it booted).

### Timing

| step | time |
|---|---|
| USB report to the board | at most 125 us (vendor interface polled every microframe) |
| F723 to brain | the next SPI transfer, under 1 ms |
| brain applies a small batch | the RAM map plus one flash append, about 1 ms per 256 bytes programmed |
| answer back to the host | the next transfer and IN report, under 1 ms |
| **one edit, end to end** | **about 2-5 ms** (computed); a compaction adds about 0.3 s, once per ~28 KB of edits |

The F723 gives a request 3 s before answering `TIMEOUT`, and keeps the SPI link patient meanwhile (a brain busy
compacting is not a lost brain). Strokes struck during a compaction wait for it.

### Board-side edits

With keymux there, `{:add_translation}` is keymux's window, which saves to `00-user.json`; the sync writes it to the
overlay (origin host). Without keymux the brain's own add window ("Engine commands and keymux's windows" below)
writes it with `Brain::board_put` (origin board, the brain's time estimate), and keymux pulls it back at the next
connect. `lykboard-calib dict put --board` makes a board-origin entry for testing.

### keymux's sync (phase 2)

keymux keeps per board serial: `base` = `{crc, version, length}` of the image it last pushed plus a snapshot of the
merged map it packed (outline -> text, after the priority merge and deletions); `last_seq`; and its copy of the
overlay.

1. `DictStatus` (with keymux's time), if `DICT_OVERLAY` is agreed. Without it a full push stays the only way.
2. **Pull**: if the board-origin high-water seq is above `last_seq`: `DictList` from `last_seq`, filter board. Each
   entry goes into `00-user.json` (backed up first, once per sync, into keymux's backup folder) unless the conflict
   rule keeps keymux's; every pulled entry and conflict goes to `board-sync.log` (state folder: outline, both texts,
   both times, the winner).
3. **Base**: board CRC different from `base.crc` (another computer pushed, a recover, lost state): the board's base
   is unknown, so a full push (6). Else the base is the snapshot.
4. **Diff**: wanted overlay = every outline whose merged translation differs from the snapshot (a put) or is gone (a
   delete). Against what the overlay holds (`DictList` from 0 when seq or generation are not what keymux last saw,
   else its copy): send the puts and deletes that differ and reverts for entries no longer wanted, in batches of up
   to 2048 bytes.
5. **Threshold**: more than 300 wanted entries, or more than 14 KB of records (half a bank): a full push instead.
6. **Full push** (background): pack (`steno-dict-pack`, keymux's version number), push through `0x83`, wait for the
   brain to come back with that version, `DictClear` with the seq read just before the push began (a board edit
   during the push makes it `CONFLICT`: pull, then clear), then 4 for what changed during the push.
7. **While connected**: on a change to the files (inotify, 200 ms debounce), 4-5; a `DictStatus` every 10 s and after
   a `0x86 add_translation` to see new board edits.

**Conflict rule**: an outline changed on both sides since `last_seq`: the later time wins; a board time of 0 (made
on a computer without keymux) counts as newer. The loser stays in the log. **Offline edits**: the overlay keeps the
board's state on any computer; board edits are pulled at the next connect, file edits go out in step 4.

### Steno while the brain cannot translate: stroke handoff

The brain cannot translate while it boots or is reset, while it is silent, without a dictionary, and while `dict` is
rewritten. With `STROKE_HANDOFF` agreed, the board sends each stroke to keymux and keymux translates it with its own engine
and types the result through its own virtual keyboard (the board's keyboard is not grabbed):

| code | name | board to host, unasked, no answer |
|---|---|---|
| 0x8E | Stroke | `[1]` 0 `[2..6]` stroke bits (keymux's bits, as on the SPI link) `[6]` repeat (0 struck, 1 first repeat, 2 later) `[7..11]` the board's clock, ms |

The board withdraws `STENO_ON_BOARD` from the agreed set for the push (`BrainStatus` `[31..35]`) and hands strokes
over from the first stroke after the push's begin to the last before the brain comes back; strokes queued for a brain
that was lost go too. keymux types nothing of the board's otherwise. Without keymux, the steno keys are plain keys
while the brain is down, as before.

### The keys as they go down: keymux's overlay

With `KEYS_MIRROR` agreed the steno profile's Plover HID mode `off` (the default) acts as `mirror`: the brain
translates and types as ever, and every change of the steno keys is also a Plover HID report on USB interface 7
(`firmware/docs/hid-profiles.md`), sent from the scan that saw it. keymux reads that interface on a thread of its own
for its overlay only: each key lights as it goes down and the chord stays lit when it comes up, until the stroke's
0x8F echo puts what it typed on the tape. keymux types nothing from the reports.

- keymux asks for the bit only while its reader has the board's Plover HID node open, and says hello again without it
  when it stops; keymux gone (3 s without a request) turns the mirror off too.
- Starting or stopping mid-chord splits nothing: a key already down when the reports start stays out until it is up,
  and stopping sends one all-up report. The brain's strokes are the same with or without the mirror.
- The mirror carries the board's lyk keys, not only Plover's 23: the join key `+` on `T`/`G` as `X1`/`X2`, the vowel
  key `ə` on `Q` as `X3`, every `*` and `#` as their key (`steno_common::plover::MAP`). keymux maps them onto its lyk
  layer's keys, so the overlay draws the chord in lyk notation exactly as for keymux's own steno (W E R F with the
  thumbs and J: `FLOUR`, not `TPHROUR`); `hands/tests/scankeys.rs` checks every key against `StenoMap::LYK`, and
  keymux's `lykboard::mirror` tests the rendering.
- A steno profile set to `machine` or `mirror` on the board (`lykboard-calib stroke plover set`, for Plover on another
  PC) keeps that mode.
- The board's profile switches reach keymux at once as event `0x70` (`[2]` the slot), on the vendor interface:
  keymux shows the overlay's steno layer on a switch into the steno slot and hides it on a switch out, without
  waiting for its heartbeat.

### What the board's strokes typed: keymux's overlay

With `STROKE_ECHO` agreed the board sends, after it has queued the typing, what the brain's answer did:

| code | name | board to host, unasked, no answer |
|---|---|---|
| 0x8F | StrokeEcho | `[1]` bit 0 more pieces follow, bit 1 the text is a key combination, bit 2 no stroke but the board's Esc, bit 3 Esc was pressed since the stroke (bits 2 and 3 only with `ESC_ECHO`) `[2..6]` stroke bits (0: not known) `[6..8]` backspaces `[8]` length `[9..]` UTF-8 (55 bytes a report) |

keymux only shows it (overlay tape and keyboard); it types nothing from it. Each stroke's answer is one echo: every
piece but the last has bit 0 set, a key combination's too, and a stroke that types nothing (a mode change, a capital
for the next word, an engine command) still ends with one empty echo, so keymux's preview translator strikes every
board stroke exactly once. Engine commands come as `0x86`, and keymux runs the overlay's own (`overlay_control:...`)
itself. The overlay shows the steno layer while the heartbeat reports the steno profile.

**Esc.** In steno the board's Esc types nothing and is the brain's `{:normal}` (link key `ESCAPE`). With `ESC_ECHO`
agreed keymux hears of it too: one `0x8F` with bit 2 and nothing else, as the key goes down. Its overlay then does what
Esc on keymux's own steno layer does: no key lit, no last stroke, no preview; the tape keeps its lines and gets none.
Keys still down show nothing until every key has been up (the board makes no stroke of them).

- The report may come between the pieces of an answer and is none of them.
- The brain may still owe answers to strokes from before the Esc (a slow solver reading). They come with bit 3: keymux
  writes their tape line and lights nothing, so the keyboard stays clear.
- While keymux has the strokes (`0x92`, or the brain down) Esc is the `0x8E` with stroke bits 0 instead, never both.
- The top-left key and Esc in the brain's own window count as Esc here, as they do for the brain. Fn+Esc (Caps Lock)
  and an Esc a keymap or layer binds do not.
- Without the bit on either side nothing is sent and the overlay keeps the last stroke, as before.

### What reached the PC besides the board: keymux to the board

keymux's steno history forgets what is on screen when the focus moves to another window and distrusts it after a mouse
button goes down. The board's brain keeps a history of its own, so with `HOST_KEYS` agreed keymux tells it the same:

| code | name | host to board | answer |
|---|---|---|---|
| 0x90 | HostKeys | `[1]` length `[2..]` UTF-8 in the SPI link's `keys` language: `\u{c}` the caret may have moved (focus), `\u{e}` the screen may not be what was typed (a click); characters and `\u{8}` (backspace) are kept in the history as typed by hand | `[1]` status (`NO_BRAIN` while the brain is not up) |

### The PC's levels: keymux to the board

The board's volume, microphone (volume with Shift) and display brightness knobs send key presses; the PC changes the
level. With `HOST_LEVELS` agreed keymux tells the board the levels, and the board shows the knob's meter on row R5 from
them (`firmware/docs/leds.md`, brightness knob):

| code | name | host to board | answer |
|---|---|---|---|
| 0x91 | HostLevels | `[1]` known (bit 0 volume, 1 microphone, 2 display brightness) `[2]` muted (bit 0 volume, 1 microphone) `[3..5]` volume `[5..7]` microphone `[7..9]` display brightness, 0-1000 permille, little endian (over 1000 is full) | `[1]` status (`BAD_ARGUMENT` for a bit past 2) |

keymux sends it when a level changes and again every second. The board shows a level for 3 s after it came, so
without keymux (or with a level keymux cannot read) that knob shows no meter.

The board passes it to the brain in order with its strokes, as its own hand typing. Without keymux the board cannot
know about a focus change on the PC, as a Plover machine cannot: its own arrows, shortcuts and mouse buttons still
fence or distrust its history.

## Engine commands and keymux's windows

What only the PC can do reaches keymux as `0x86` engine commands, never as typed text: `{:lookup}` (and
`{PLOVER:LOOKUP}`), `{:add_translation}`, `{:lookup:open|close|toggle}`, `{:overlay:...}`, `{:keyboard:...}`,
`{:tape:toggle|clear}` and `{:run:NAME}`. keymux runs them as for its own strokes. `{:tape:peek}` types nothing on the
board and takes no history; keymux shows the tape from the mirrored keys (`KEYS_MIRROR`). `{:shell:...}` never leaves
the board; `{:engine:toggle|suspend}`, `{:normal}`, the outline, surround and retro metas run on the board.

keymux's windows take no keyboard focus, so while one is open keymux (a) grabs the board's keyboard nodes and types what
they send into the window (taken and released only with every key up) and (b) has the board hand its strokes over:

| code | name | host to board | answer |
|---|---|---|---|
| 0x92 | Capture | `[1]` 1 strokes to keymux, 2 plain keys (`TEXT_ENTRY`), 0 to the brain | `[1]` status |

With `[1] = 1` every stroke is a `0x8E` and the board types nothing for it; keymux translates it, into the window's
outline or into its query or text field. The board's Esc (which the board types nothing for) is then a `0x8E` with
stroke bits 0. Capture ends with `[1] = 0`, a hello without the bit, or keymux gone (3 s).

With `[1] = 2` (both sides have `TEXT_ENTRY`; refused with `BAD_ARGUMENT` otherwise) the window takes typed text: the
lookup's query, the add window's translation (its outline is struck: `[1] = 1` then). Once every key is up the
board's steno keys go through the typing profile's keymap, on the typing profile's key settings (actuation, release
point, rapid trigger: `Engine::set_text_keys`), instead of making strokes (`ScanKeys` `Mode::Text`,
`ProfileService::set_text_keys`; the profile stays steno), keymux reads them from the board's keyboard nodes it grabbed,
and the brain's record of hand typing does not follow them (they never reach the screen). The board's Esc is the
`0x8E` with bits 0, as above, and steno again at once (until keymux asks anew). keymux sends `[1] = 2` again every
second while it lasts; 3 s without it (keymux stuck, its closing lost) the board takes it as `[1] = 0`. Steno comes
back once every key is up, with the brain's text and modes as they were (no `ENTERED`). keymux closes a window opened
from the board when the focus moves to another window (the `0x90` fence).

### Without keymux: add and lookup on the board

While the brain's window is up at all every frame has link flag `WINDOW` (bit 4): the F723 ends it with link key `FENCE`
when the gaming or raw profile comes on (nothing is erased). While the brain's window takes typed text (the lookup's word, the add window's translation) every frame it sends has
link flag `TEXT_ENTRY` (bit 3): the F723 makes the steno keys plain keys through the typing profile's keymap, as for
keymux's window, and keeps Esc (link key `ESCAPE`: the prompt is erased) and Enter (link key `CONFIRM`, `U+0010`: the
prompt is confirmed) from the PC, in any profile. Either goes out after the letters of the keys still down with it, which
are let go for it; after Esc the keys are strokes again at once. What the keys type reaches the screen and the prompt as
hand typing; a key is never held long enough for the PC to repeat it (a held Backspace repeats on the board). Output for
no stroke (`stroke_seq` unknown or 0) that only erases first drops what the typer has not typed yet. A frame without
the flag, or the brain lost, is steno again. An older F723 ignores the flag (the window then takes strokes).

With no keymux (`STENO_ON_BOARD` not agreed) `{:add_translation}` and `{:lookup}` open the brain's own windows: a short
prompt typed into the focused field and taken back (`brain-core/src/prompt.rs`). The new entry goes into the overlay
(origin board), survives power-off, and keymux pulls it into `00-user.json` when it next connects.

## Full pushes faster

Today about 4.6 minutes for 9.6 MB (computed: 171,000 chunk reports at about 1 ms each, the vendor interface polled
every 1 ms, plus 2,350 sector erases of 45 ms each, 106 s, during which the brain stalls).

Phase 1 (implemented, not measured on hardware):

- The brain erases 64 KB blocks where the image covers a whole aligned block (150 ms each, typical): 147 blocks,
  22 s instead of 106 s.
- The vendor interface is polled every microframe (bInterval 1 at high speed, 125 us, as the keyboard interface):
  the report-answer round trip drops from about 1 ms to about 0.3 ms.
- Same reports, same `lykboard-calib dict push`. Computed for 9.6 MB: about 1.5-2.5 minutes (171,000 x 0.3 ms of
  USB, 43,000 link frames at 0.5-1.5 ms, 22 s of erases).

Phase 2 (proposed): an unanswered `0x83` op 4 `Stream`: the host sends chunks back to back, the F723 buffers 4 KB,
sends full 237-byte link frames and reports progress every 4 KB; the host keeps at most 4 KB unacknowledged and
rewinds to the last reported offset on an error. Computed: about 250 KB/s (link and flash bound), about 40 s for
9.6 MB. With the overlay a full push is rare, so it waits.

## Trying it before keymux has it

```
lykboard-calib dict overlay status
lykboard-calib dict put KAT cat              # outline in keymux's notation, then the text
lykboard-calib dict put KAT/HROG catalog
lykboard-calib dict get KAT
lykboard-calib dict del KAT                  # a tombstone: hides the main dictionary's KAT
lykboard-calib dict revert KAT               # the main dictionary's KAT again
lykboard-calib dict list [--after SEQ] [--board|--host]
lykboard-calib dict overlay clear [--if-seq SEQ]
lykboard-calib settings fingerprint
```
