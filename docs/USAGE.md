# Using the lykboard

**Host-tested only. None of this has run on a board.** Sources: `firmware/common/src/keymap.rs`,
`firmware/hands/src/capture.rs`, `lykboard-calib help`.

## Setup (once, from the repo root)

```
sudo cp firmware/tools/50-lykboard.rules /etc/udev/rules.d/ && sudo udevadm control --reload && sudo udevadm trigger
```

Without it the host tools find no board and `cargo fw-flash` waits for ever.

Host tools run from `firmware/`. `calib` below means `cargo run -p lykboard-calib --`:

```
cargo run -p lykboard-calib -- help
```

## Power-up combos

| Hold while plugging in | Does |
|---|---|
| Caps (top-left, R1C1) | DFU bootloader (`1209:0002`) |
| `` ` `` + `=` (both ends of the number row) | all profiles and keymaps back to defaults, saved; calibration kept |
| PP1 pads bridged (underside) | STM32 ROM loader (`0483:df11`), for the first flash or a dead bootloader |

## Base layer

QWERTY, every key a plain key (no tap-hold). Thumbs, left to right: Space, Enter, Del, Bksp. What differs:

- **The key left of Q is the mouse key**, not Tab.
- **Tab = Fn + that key** (Fn first). Alt+Tab: Alt, Fn, tap it.
- Fn is the key under the right pinky (R6C11). No right Super.
- **F1, F8, F10 switch profiles** instead of typing, except in gaming ([Profiles](#profiles)).

## Fn layer (hold Fn)

Keys not listed do what they do without Fn. A key keeps the action it had when it went down.

| Keys | Fn gives |
|---|---|
| F1 F2 F3 | Mute, Vol-, Vol+ |
| F4 F5 F6 | Prev, Play, Next |
| F7 F8 | Brightness -, + |
| F9 F10 F11 F12 | PrtSc, ScrLk, Pause, Menu |
| Esc | toggle typing / steno ([Profiles](#profiles)) |
| 1 ... 0 - = | F13 ... F24 |
| mouse key | Tab |
| Q W E R T | Rewind, Stop, Fast-forward, Eject, Record |
| Y O P | Home, End, Insert |
| [ ] | Zoom out, in |
| A S D F | Super, Alt, Ctrl, Shift (plain modifiers) |
| ; | right Super |
| G | analog WASD on / off |
| H J K L | Left, Down, Up, Right |
| \ | Lock screen |
| Z X C V | Mail, Files, Calculator, Task manager |
| B | **bootloader** |
| N M , . / | Back, Forward, Reload, Search, Browser home |

## Mouse layer (hold the key left of Q)

| Keys | Does |
|---|---|
| H J K L | pointer left, down, up, right |
| Y U I O | pan left, scroll down, scroll up, pan right |
| F D S | left, right, middle button |
| A G | back, forward |

Deeper press = faster. Other keys type as usual; Fn wins over the mouse layer.

## Profiles

4 slots, each with its own key settings and keymap. Travel in % of calibrated travel.

| Slot | Actuation | Release | Rapid trigger (press / release) |
|---|---|---|---|
| gaming | 12 % | 8 % | 4 / 4 % |
| typing (boot default) | 40 % | 35 % | 6 / 6 % |
| steno | 90 % | 85 % | off |
| practice | as typing | | |

```
calib profile list
calib profile activate gaming          # now, RAM only
calib profile save                     # write the active slot; it becomes the boot slot
calib profile save steno               # write another slot; boot slot stays the active one
```

### Switching on the board

| Key | in typing | in steno | in practice | in gaming |
|---|---|---|---|---|
| F1 | typing | typing | typing | types F1 |
| F10 | steno | steno | steno | types F10 |
| F8 | practice | practice | practice | types F8 |
| Fn+Esc | steno | typing | typing | typing |
| Esc | types Esc | typing | typing | types Esc |

- **practice** (steno practice on the PC): the typing layout, but the thumbs send `C V N M` (the steno `A O E U`
  keys). The board captures no steno in it.
- F1, F8 and F10 cannot be typed outside gaming. Fn on them is still Mute, Brightness+, ScrLk.
- Gaming has no key of its own: `calib profile activate gaming` or keymux.
- A switch waits until all keys are up.
- **Any of these keys takes control from the PC**: `profile activate` and keymux's window / game switching are
  refused. To hand control back, press the key of the profile you are already on (F1 in typing, F10 in steno, F8 in
  practice), or replug. No LEDs show which state you are in, and F1 in typing takes control again if the PC had it.
- These are defaults. A saved keymap replaces them (also one saved by older firmware); `calib keymap reset <slot>`
  or the recovery combo brings them back.

## Analog WASD

W A S D become a gamepad left stick and send no letters. Fn+G toggles it on the active slot (RAM).

```
calib wasd set gaming analog && calib profile save gaming
```

## Steno

Needs all of:

1. F723 firmware with `brain` (the default `cargo fw-flash`).
2. Brain firmware on the ESP32. Blank brain, through the board (from the repo root `make brain-image`, then):
   `calib brain recover brain/target/brain-merged.bin`
3. Dictionary (and lexicon for the solver), below.
4. The steno profile active.

Without a live brain the steno profile types plain letters (so keymux or Plover can do steno on the PC).

### Stroke map (lyk)

```
 1..0 = #
 Q S-   W T-   E P-   R H-   T +    Y *    U -F   I -P   O -L   P -T   [ -D
 A S-   S K-   D W-   F R-   G +    H h    J -R   K -B   L -G   ; -S   ' -Z
 thumbs:  Space A   Enter O   |   Del E   Bksp U
```

`+` is the join key. `H` and `-` are not steno keys: they type normally. A stroke is sent when all its keys are up.
Text is typed as US QWERTY keycodes; other characters go through keymux, else become an ASCII spelling.

### While in steno

- Not usable: the keys in the map, including **Space, Enter, Del, Bksp and the digits**.
- Their Fn and mouse functions go too: arrows except Fn+H (Left), Home / End / Insert, Fn modifiers, Q-T transport,
  Fn+G, F13-F22, and the mouse layer except H.
- Still work: F row (F1, F8, F10 and Fn+Esc switch profiles), `` ` ``, `-`, `=`, `]`, `\`, the bottom letter
  row, Shift / Ctrl / Super / Alt, PgUp, PgDn, Fn+B.
- **Leave:** Esc, F1 or Fn+Esc (typing), F8 (practice), or replug (boots the saved slot).

### Dictionary and lexicon

Needs lyk. From `firmware/`:

```
lyk build --raw --out DIR
cargo run --release -p steno-brain-tools --bin steno-dict-pack -- --layout lyk --keymux-order -o dict.bin \
  $(ls DIR/0[23]-*.json | grep -v backups)
cargo run --release -p steno-brain-tools --bin steno-lexicon-pack -- DIR/05-lyk-solver.bin -o lexicon.bin
calib dict push dict.bin
```

The lexicon cannot go over the link yet (`lexicon push` is refused: it lies above 16 MB). Write it over the brain's
own USB (TP17 D-, TP18 D+, GND; leave 5 V unconnected):

```
espflash write-bin 0x3000000 lexicon.bin      # 64 MB flash: 0x1000000
```

Not ported from keymux: lookup, plugins `06`/`07`, held-run repeats, send-early / first-up.

## Calibration

```
calib info          # firmware version, calibration state, scan time
calib calibrate     # hands off about 4 s, then press every key to the bottom once; saves
calib status        # per key; a clipping margin near 0 = sensor saturates
calib reset         # erase the calibration
```

A dead sensor does not block calibration: after 30 s without a new key (8 or fewer left, `calib calibrate` names
them) the rest is saved and those keys are disabled. Keys stay silent while calibrating.

## Everything else

Edits are RAM only until `calib profile save <slot>`. Key ids are `R<row>C<column>`, thumbs `T1`-`T4`.

| Feature | One command |
|---|---|
| Actuation, rapid trigger | `calib profile set typing --actuation 300 --release-point 250 --rt-press 50` |
| Per key | `calib profile set gaming --keys R3C3,R4C2 --actuation 100 --release-point 70` |
| SOCD (A / D, last wins) | `calib socd set gaming 0 R4C2 R4C4 last` |
| Depth bind (2nd action deeper) | `calib bind set gaming 0 R3C3 800 shift --when held` |
| Remap | `calib keymap set typing base R4C1 caps` |
| Mod-tap | `calib keymap set typing base R4C5 mt:f/lshift` |
| Tap-dance | `calib keymap set typing base R4C1 dt:esc/caps` |
| One-shot modifier | `calib keymap set typing base R5C1 osm:lshift` |
| Extra layer (3-5) | `calib keymap set typing base R6C10 mo:3` |
| Mod-tap timing | `calib modtap set typing --term 150` |
| Host command key (keymux) | `calib keymap set typing fn R4C12 cmd:1` |
| Host reads keys raw | `calib mode set typing raw --keys R3C3,R3C4` |
| Live depth data | `calib stream --seconds 5 --csv` |
| Tap statistics | `calib taps` |
| Reset a keymap | `calib keymap reset typing` |
| Measurements | `cargo run -p lykboard-bench -- noise --key R3C4` |

Full syntax: `calib help`, `firmware/docs/hid-profiles.md`.

## Updating and recovery

| Want | Do (from `firmware/`) |
|---|---|
| Update the keyboard | `cargo fw-flash` |
| Enter the bootloader | Fn+B, Caps at plug-in, or `calib bootloader` |
| Keymap locked you out | `` ` `` + `=` at plug-in |
| Bootloader dead | PP1 / SWD / UART: `firmware/README.md` "Flash" |
| Update the brain | `calib brain flash brain-app.bin` (how to make it: `firmware/brain/README.md`) |
| Brain dead | `calib brain recover brain/target/brain-merged.bin` |
| Brain state | `calib brain status` |

A crash or hang resets the board (watchdog); three in a row and it waits in the bootloader until the next replug. A
brain that stops answering is reset up to three times.

## If keys stop working

`cargo run -p lykboard-calib -- info` shows `scan errors` (0 is healthy). A scan that keeps failing releases every key and
keeps USB up.
