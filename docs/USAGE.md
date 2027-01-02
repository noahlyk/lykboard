# Using the lykboard

**Host-tested only. None of this has run on a board.** Sources: `firmware/common/src/keymap.rs`,
`firmware/hands/src/capture.rs`, `lykboard-calib help`.

## Setup (once, from the repo root)

```
sudo cp firmware/tools/50-lykboard.rules /etc/udev/rules.d/ && sudo udevadm control --reload && sudo udevadm trigger
```

Without it the host tools find no board and `cargo fw-flash` waits for ever.

Or install the host tools as a package (Arch; `lykboard-calib`, `steno-dict-pack`, `steno-lexicon-pack` on PATH and
the udev rule, no firmware images), from the repo root:

```
makepkg -si                                     # firmware/Makefile has build / install / pkg too
lykboard-calib --version                        # 0.1.0+g<hash>: the commit it was built from
```

Otherwise host tools run from `firmware/`. `calib` below means `cargo run -p lykboard-calib --` (or the installed
`lykboard-calib`):

```
cargo run -p lykboard-calib -- help
```

## Power-up combos

| Hold while plugging in | Does |
|---|---|
| top-left (R1C1) | DFU bootloader (`1209:0002`) |
| `` ` `` + `=` (both ends of the number row) | all profiles and keymaps back to defaults, saved; calibration kept |
| PP1 pads bridged (underside) | STM32 ROM loader (`0483:df11`), for the first flash or a dead bootloader |

## Power button (SW700, back wall)

A latching button: each press flips it between **in = on** and **out = off**. Press it as often and as fast as you
like: the keyboard always ends in the state of the **last** press (host-tested: spam at 20 to 100 presses a second,
presses during the boot and during a shutdown, contact bounce, with and without a cell).

| Power | Button out | Button in |
|---|---|---|
| cell only | off at once (the button cuts the supply) | boots |
| USB, default (`calib radio switch-off-usb off`) | stays the wired keyboard, cell charging | the wired keyboard |
| USB, `calib radio switch-off-usb on` | off: USB disconnects, cell keeps charging, LED1 dim red / green charge light | boots again |
| charger, no host | radio off, charging | wireless while charging |

Timing of a single press (no extra delay on top):

- **Out**: 30 ms with a cell (up to 40 ms on USB). With **no cell fitted** on USB 30 ms to 0.7 s: the charger's
  battery detection pulls the sense low for about 250 ms twice a second, so a low is trusted only once the cell
  side reads high (its next high phase) or after 0.7 s. Fitting a cell makes it 30 ms always.
- **In**: 50 ms held, then a normal boot (the off state wakes on the press itself).
- Bounce and glitches shorter than those are ignored.
- **Brain writing flash** (a `dict push`, an overlay edit, a brain update): switched off on USB, the keyboard waits for
  the step in flight, **at most 3 s**, then goes. Meanwhile it keeps typing and refuses new brain writes (`BUSY`);
  pressed back in meanwhile, nothing happens. The overlay survives any cut. A `dict push` cut half way (off after
  the 3 s, or the cable pulled) leaves the dictionary partition erased in part, but the brain writes the first 4 bytes (the `SDCT` magic) last,
  after the CRC of the whole is checked, so a cut push is never opened as a half dictionary: at the next boot the brain has
  no dictionary (`calib brain status` says so, steno types strokes as their keys) until you push again. The old
  dictionary is not kept either, it was already erased in place. The lexicon (`LYKF`) is kept: its partition is two banks and a `lexicon push` writes the one not in use, so a push cut half way (or ended by another update) leaves the old lexicon whole and in use, and the new one is used from the restart after its CRC is checked (`calib brain status`, the solver line, says which bank, and why when there is none). Only a lexicon too long for a bank (over 40 MB; over 24 MB on the 64 MB table) is written in place like the dictionary. One update at a time: a second `brain flash`, `dict push` or `lexicon push` started meanwhile waits for the first to end (it says so) instead of the two ending each other. On the cell the button cuts the power in hardware, so nothing can wait there.
- Plugging or unplugging restarts the keyboard after the same wait (unplugging: half a second without USB power first).
- **Supply dips** (the cell cut by a press while the chip still runs, a weak cell): when the 3.3 V rail falls below
  2.85 to 2.99 V the F723 locks its flash, drops to 16 MHz, turns the LEDs off and waits; once the rail is back
  above 2.96 to 3.10 V for 50 ms it restarts (about the same as a replug). Below that it stays waiting until the
  chip's own power-down reset at about 1.7 V. So a dip never runs the 216 MHz code or a flash write out of spec
  (both need 2.7 V). No option byte is changed: the chip's brown-out reset stays as shipped (off). Host-tested
  logic, **not tried on a board**.

## Typing (boot default)

It behaves like the owner's keymux config (Glove80 overrides), so it is the same on any computer.

```
 Base* F1*  F2   F3   F4   F5   F6   F7   F8   F9*  F10  F11  Steno*
 `     1    2    3    4    5    6    7    8    9    0    -    =
 Tab*  Q    W    E    R    T    Y    U    I    O    P    [    ]
 Esc   A/Su S/Al D/Ct F/Sh G    H    J/Sh K/Ct L/AG ;/Su '    \
 LSft  Z    X    C    V    B    N    M    ,    .    /    CMD* PgUp
 LCtl  LSup NAV* ............................  RAlt Fn   RCtl PgDn
 thumbs:  Space  Enter  |  Del  Bksp
```

| Key | Does |
|---|---|
| `A S D F` / `J K L ;` held | Super Alt Ctrl Shift (left) / Shift Ctrl AltGr Super (right) |
| top-left (R1C1, "Base") | the **base profile** (typing, or gaming while the game mode is on) with every layer off, in every profile, steno and raw included. It types nothing: it is no longer Esc or Caps Lock, and it is the one key that can never be steno. Esc is the `Esc` key; Caps Lock is Fn+Esc |
| left Alt (NAV) held | nav layer |
| right Shift (CMD) held | command layer. It is not a Shift |
| F1 | back to base: every layer off |
| F9 | no home-row mods. There F9 types F9; F1 or the top-left key leaves |
| top-right (R1C13, "Steno") | **steno**, from typing or gaming (a no-op in steno). F12 is Fn + it |
| F8 / F10 | plain F8 / F10 (they used to switch to practice / steno) |
| Fn + Space, 3 times in a row | the [raw profile](#raw) (Fn + Space once leaves it) |
| key left of Q | tap = Tab, hold = [mouse layer](#mouse-layer-hold-the-key-left-of-q). Home-row mod rules: another key = mouse layer, held alone = Tab, tap then hold = Tab repeats. Fn + it is Tab too |

Home-row mods: term 130 ms, another key = hold, no roll detection (a fast same-hand roll is a modifier), a hold that
did nothing types the letter, tap then hold within 100 ms repeats the letter, adaptive (margin 15 ms), predictive,
cross-hand unwrap, chord window 50 ms. Fn is the key under the right pinky (R6C11). No right Super.

**Nav** (left Alt held; other keys as in typing):

| Keys | Give |
|---|---|
| `A S D F` | Super Alt Ctrl Shift |
| `H J K L` | Left Down Up Right |
| `Y U I O` | scroll left, down, up, right ([analog](#analog-knobs-volume-brightness-scroll-arrows)). Home / End are Fn+Y / Fn+O, PgUp / PgDn their own keys |
| `P`, `N` / `M` | Del / Enter |
| `, . /` | Vol-, Vol+, Mute |
| Bksp | command 1 |

**Command** (right Shift held): Space, Bksp, `a`-`z`, `1`-`9`, `0` send command ids 2-39 in that order (a = 4, z = 29,
1 = 30, 0 = 39). A PC with keymux maps ids to commands; without one nothing happens.

## The layer stack

There is one rule, in every profile. The layers that are on form a stack; for each key, **the highest layer that binds
it wins, and a layer that leaves it transparent lets it fall through** to the one below.

| Level (top first) | On while | Notes |
|---|---|---|
| Fn, mouse, nav, command, layers 3-5 | held, or toggled (`TG` / `TO`) | ordered by priority, the newest on top at equal priority. By default Fn is above the others |
| the profile's base layer | always | in **steno** the stroke capture is part of it: a steno key that nothing above binds goes into the chord |

A key's action is fixed when it goes down and lasts until it is up, whatever the layers do meanwhile.

The rules are keymux's (`layer_stack.rs`, `actions/layer.rs`, `HeldAction`); `firmware/keyengine/tests/keymux_parity.rs`
replays keymux's own output for the same key sequences (`tests/golden/keymux_layers.txt`, written by keymux's
`lykboard_parity` test) and must match it event for event.

| Rule | keymux | board |
|---|---|---|
| Lookup | layers on, top down; first non-transparent binding wins; then the game mode remaps; then the base | the same; the gaming profile's base layer is typing's with the game mode remaps in it |
| Order of the layers on | by priority (base 0, default 1), newest on top among equal priority; a layer turned on again is raised | the same (`LayerStack::activate`) |
| `MO(l)` (Fn, nav, command, mouse) | on at key-down, off at that key's release | the same |
| `TG(l)` | toggles at key-down, release does nothing | the same |
| `TO(l)` | every layer off (a held `MO` layer too), `l` on and staying on | the same |
| Action of a key | latched at key-down (`HeldAction`); its release lets go of that action, whatever the layers are then | the same; a layer key let go before its key leaves the key's action alone |
| Fires | once per key-down: a toggle, a profile key, the game mode key never fire on release or again while held | the same; the rapid-trigger engine adds no key-down of its own (below) |
| Game mode on / off (keymux: `set_game_mode`, a base layer switch) | only the base remaps change: layers on stay on, held keys keep their action | typing <-> gaming: the same, layers and held keys untouched |
| Other profile switches (steno, raw; keymux: `TO` a steno layer) | `TO` turns a held `MO` layer off | every layer off **except** a layer a key still holds (Fn held through the switch stays on until it is let go); held keys keep their action |
| A key held through a switch (board only: depth) | - | judged by the thresholds of the profile it went down in until it is fully up, then the new profile's: a switch never lets a held key go and never presses it again |

Board gestures sit above the whole stack and are not keymap bindings: `Fn`+`Space` (raw), `Fn`+thumb keys (wireless),
calibration and test mode.

## Fn layer (hold Fn)

Keys not listed do what they do without Fn. A key keeps the action it had when it went down.

| Keys | Fn gives |
|---|---|
| F1 F2 F3 | Mute, Vol-, Vol+ (F2 F3: [analog knob](#analog-knobs-volume-brightness-scroll-arrows)) |
| F4 F5 F6 | Prev, Play, Next |
| F7 F8 | Brightness -, + (analog knob) |
| F9 F10 F11 | PrtSc, ScrLk, Pause |
| top-right | F12 |
| Esc | Caps Lock |
| top-left | game mode on / off |
| PgUp | Menu (the Application key; it was on the top-right key, which is F12 now) |
| 1 ... 0 - = | F13 ... F24 |
| key left of Q | Tab, at once |
| Q W E R T | Rewind, Stop, Fast-forward, Eject, Record |
| Y O P | Home, End, Insert |
| [ ] | Zoom out, in |
| A S D F | Super, Alt, Ctrl, Shift (plain modifiers) |
| ; | right Super |
| G | the gaming profile's WASD mode, from any profile, one step a press: off (digital) -> analog stick -> Rocket League -> off (G dim white while off, gold on the stick, purple in Rocket League mode). It runs only in gaming: in typing, steno and raw W A S D always type |
| H J K L | Left, Down, Up, Right |
| \ | Lock screen |
| Z X C V | Mail, Files, Calculator, Task manager |
| B | **bootloader** (with the computer asleep it may do nothing: press it again once it is awake; a press more than a second old is forgotten) |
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

4 slots (`0 gaming`, `1 typing`, `2 steno`, `3 raw`), each with its own key settings and keymap. Travel in % of
calibrated travel.

| Slot | Actuation | Release | Rapid trigger (press / release) |
|---|---|---|---|
| gaming | 12 % | 8 % | 4 / 4 % |
| typing (boot default) | 40 % | 35 % | 6 / 6 % |
| steno | 90 % | 85 % | off (optional [depth strokes](#depth-strokes-optional-off) judge the keys by depth and speed instead) |
| raw | 50 % | 45 % | 10 / 10 % |

**Gaming** = typing with keymux's game mode:

| Keys | In gaming |
|---|---|
| `W`/`S`, `A`/`D` | SOCD: the one pressed last wins, the other comes back |
| `A S D F`, left Alt | plain (no home-row mods, no nav) |
| `J K L ;` | home-row mods stay on, as in keymux |
| key left of Q | plain Tab (no mouse layer) |
| everything else | as typing (Esc, F1, F9, command layer; F8 and F10 are plain keys) |

<a id="raw"></a>**Raw**: the most basic profile, for when nothing clever may happen under the fingers. One layer, the plain
QWERTY-position keys: no layers (the Fn key turns on an empty one), no home-row mods, mod-tap or tap-dance, no nav,
mouse or command layer, no SOCD, no depth binds, no depth strokes, no steno, no game mode, no LED keys. Tab is Tab and
the top-right key is F12. Actuation 50 %, release 45 %, rapid trigger on (10 / 10 %): a little less sensitive than typing,
still rapid. LED colour white.

- **Enter:** tap `Fn` + `Space` **three times in a row**, from typing, gaming or steno. "In a row" is a plain counter, no
  clock: any other key going down in between starts the count again (the Fn key alone does not, and neither does waiting).
  `Fn` may stay down for all three taps. The taps type no space. Entering is an on-board switch: it takes control from the
  PC, so `calib profile activate` and even keymux's window changes are refused while you are in raw.
- **Leave:** one `Fn` + `Space`, back to the profile you came from (typing, or gaming while the game mode is on; steno if
  you came from steno), and control goes back to the PC. Leaving resets the counter: three more taps to enter again. The
  top-left key leaves too (to the base profile; it is the only other key that does anything but type).
- **Wireless:** `Fn` + `Space` is also the "the dongle is the live host" chord ([Wireless](#wireless-the-dongle-and-three-bluetooth-hosts)).
  Outside raw it keeps working: it is idempotent when the dongle is already live, and means nothing on the cable. The
  third tap of the three is taken by raw, so it does not also select the dongle, and in raw the chord leaves raw instead.
  On a keyboard live on **Bluetooth**, the **first tap of the triple still switches to the dongle**: pick the dongle
  first (or use the cable), then tap three times.

**Steno**: see [Steno](#steno).

### Switching on the board

"Base" = typing, or gaming while the game mode is on.

| Key | in typing / gaming | in steno | in raw |
|---|---|---|---|
| top-left | base, all layers off (types nothing) | base | base |
| F1 | base, all layers off | base | F1 |
| F9 | no home-row mods | base + no home-row mods | F9 |
| top-right | steno | nothing | F12 |
| F8, F10 | plain keys | nothing | plain keys |
| Esc | Esc | `{:normal}`, as Escape on keymux's steno layer (below) | plain keys |
| Fn+top-left | game mode on / off | mode only, no switch | nothing |
| Fn+Esc | Caps Lock | Caps Lock | nothing |
| Fn+Space x3 | raw | raw | (leaves raw with one tap) |

- F1, F9 and the top-left key cannot be typed (F9 can, on its own layer). Fn on F1 and F9 is still Mute and PrtSc.
- Without keymux the game mode follows no window: Fn+top-left turns it on and off.
- With keymux it follows the game window, and **Fn+top-left wins**: see [Leaving game mode](#leaving-game-mode).
- **A switch happens at once**, as in keymux. A key that is down keeps what it did when it went down (its action, and
  whether it was a raw-mode key) until you let go of it; a layer key that is down (Fn, nav, command) keeps its layer
  on; keys you press after the switch use the new profile. A held key also keeps the actuation, release point and rapid
  trigger of the profile it went down in until you let go of it (a light press in gaming is not let go by typing's
  deeper release point and pressed again at typing's actuation, which made Fn + top-left change the game mode twice),
  so nothing sticks and nothing is pressed or released twice. Typing <->
  gaming keeps the F9 layer. Steno is the one exception: strokes start and end only when every key is up. Switching
  **into** steno with keys held, they make no stroke until let go and pressed again; switching **out** of steno with a
  stroke held drops it.
- **Control:** a profile key takes control from the PC, so `calib profile activate` is refused. A keymux window or game
  change takes it back (it sends the focus flag), except in raw, where only Fn+Space (or the top-left key) takes the
  board out. So does pressing the key of the profile you are on, or a replug.
- These are defaults. A saved keymap replaces them (also one saved by older firmware, which still has the old Caps / Esc
  / F8 / F10 keys: `calib keymap reset <slot>` or the recovery combo brings the new ones); slot 3 of an older saved
  profile or keymap page is read as the new `raw` profile.

### Leaving game mode

**Fn+top-left** ("Game mode" on the [web page](#settings-config-edit-and-the-webhid-page)) always leaves game mode: you
are in typing at once, from the gaming profile and whatever layer is on. Press it again to go back. The top-left key
*without* Fn does not leave: it goes to the base profile, which is gaming while the game mode is on.

With keymux, which turns game mode on while a game window is in front:

- after Fn+top-left, keymux keeps the game mode off **for that game**, through alt-tabs and reconnects, until the
  game's window closes (seen under niri) or Fn+top-left is pressed again;
- **in steno or raw, keymux leaves you there**: it sets only the game mode flag, so the top-left key goes to gaming
  instead of typing while the game is in front (`keymux board` says `on (background, profile steno)`). This needs
  keymux and board firmware with the game mode command (0x6E); older firmware switches to gaming as before;
- another game still gets game mode; a `keymux gamemode window` or `global` command drops what the key said;
- keymux reads the key from the board's heartbeat: an alt-tab within half a second of the press still counts it;
- `keymux board` says `left on the board (Fn+top-left)`.

## Another computer

- Nothing to install: keymaps, layers, mod-tap, SOCD and (with the brain) steno run on the board.
- **BIOS / boot menu** (boot protocol): a plain keyboard, so F1-F12 type, the key left of Q is Tab, no home-row mods, 6 keys at once, whatever profile is on (steno too). The same behind a KVM switch that reads only boot reports. A 2-minute check for a new computer: [COMPATIBILITY.md](COMPATIBILITY.md).
- Media and volume keys are standard consumer usages (any OS); NKRO in the OS.
- macOS: Super is Cmd, Alt is Option. A non-US host layout moves characters, and right Alt may be AltGr.
- Windows, macOS, Linux: one USB configuration asking 100 mA, a plain composite device, nothing to install. Works
  through any hub, bus-powered ones too ([Hubs](#hubs)).
- Needs a PC with keymux: command ids, window / game detection, the solver race (keymux reads the solver's hard strokes too; the first answer is typed, the same text either way). Steno characters US QWERTY lacks work
  without it, as far as the PC allows ([Unicode modes](#text-on-another-computer)).

## Hubs

- Any hub or port: the board asks 100 mA (one unit load), what every host grants a bus-powered hub's port, so Linux,
  Windows and macOS configure it there. (At 500 mA, firmware before this, Linux rejected it there and Windows left it
  unstarted: dark, no typing.)
- **It draws more than it asks**: about 320 mA, 440 mA with the LEDs at their cap (estimates, not measured; plus up to
  500 mA for a cell that charges). A hub does not cut a port at its budget; what runs short is the hub's own supply.
- **Low-power profile, automatic:** if the supply sags under 3.10 V, or the brown-out guard trips (VDD under about 2.9 V,
  the board resets itself), the board comes back with its **LEDs off** (their supply too) for the rest of that plug-in.
  Typing, steno and the scan are unchanged. Unplug and plug in again to try full power. `lykboard-calib diag`, line
  `usb power`: `LOW-POWER PROFILE since ...`, the brown-outs this plug-in, and VDD.
- Keeps going low behind a hub: plug the hub's power supply in, or use a computer port.
- **Firmware updates through a bus-powered hub do not work**: the bootloader still asks 500 mA (changing it needs the
  ST-Link). Update from a computer port or a powered hub.
- `lykboard-calib usb hubmode` (2026-12-29, two configurations) is gone; the stored flag is ignored.

## keymux on your own PC

- Do **not** add the board to `enabled_keyboards`: keymux would remap what the board already remapped.
- Branch `lykboard-experimental` (not merged) must:
  - send `ActivateProfile` with **byte 2 = 1** for window / game switches, only when the wanted slot differs from the
    last one it sent (else any alt-tab ends steno or raw); 0 for everything else;
  - map `devices.commands` ids 1-39 to your commands.

## Analog WASD

W A S D become a gamepad and send no letters; how deep a key is pressed is how far the axis goes. **Only in the gaming
profile**: Fn+G steps the gaming profile through off, analog and Rocket League mode (below; RAM) from whichever profile
you are in, and the gamepad takes over W A S D only while gaming is the profile the keys use. The pad has two sticks and two analog triggers, like an Xbox pad; the slot's **map** says where
each key goes:

| map | W | A | S | D | for |
|---|---|---|---|---|---|
| `stick` (default) | left stick up | left stick left | left stick down | left stick right | games that walk with the left stick |
| `racing` | right trigger (throttle) | left stick left | left trigger (brake / reverse) | left stick right | driving games, Rocket League on the pad alone |
| `rocket` | types `w` | left stick left | types `s` | left stick right | **Rocket League mode** (below): W/S drive as keys, A/D steer analog |
| your own | `--map W=RT,S=LT,A=LX-,D=LX+`: each key its own stick direction (`LY-` `LX-` `LY+` `LX+`), `RT`, `LT` or `none` (not on the pad: the key types as usual); keys not listed stay on the stick | | | | |

```
calib wasd set gaming analog --map racing && calib profile save gaming
calib wasd get gaming            # mode, keys, map: "map racing (W=RT A=LX- S=LT D=LX+)"
```

- **Gaming only.** The gamepad runs while the gaming profile is active: the game mode key (Fn+top-left), keymux's game
  mode (a game window in front, its game mode flag). In typing, steno (also with the game mode on in the background)
  and raw, W A S D always type. Another profile's stored mode (`calib wasd set typing analog`, an older save) is kept
  but never runs; `calib wasd get <profile>` warns about it (`"runs":false` with `--json`).
- **Fn+G** steps the gaming profile through **off -> analog -> Rocket League -> off** from any profile, one step a
  press, at once (no counting, no waiting), in RAM: a replug or power cycle brings back what is saved. `calib wasd
  toggle` is one step (`gaming WASD is now analog`).
- **To make it stick**, save the gaming profile: `calib profile save gaming` (or `calib wasd set gaming analog && calib
  profile save gaming`), from any profile.
- **How you see it:**
  - in gaming, on: the keys on the pad steady gold (`ffc800`; all four with `stick` and `racing`) in every look, also
    held Fn and in the depth view at rest; off (WASD digital): nothing extra. Rocket League mode: A and D purple
    instead. In typing, steno and raw the keys never show it, until you hold Fn.
  - held Fn, in any profile: G bright gold when gaming's is on (purple in Rocket League mode), dim white when off, and
    the keys on the pad in the mode's colour (gold W A S D, or purple A D): a preview of what gaming will do.
  - each Fn+G: to analog the four keys pulse gold twice, to Rocket League A and D pulse purple twice, to off one
    white flash, under 0.4 s; on the Fn layer in any profile (Fn held), and in gaming also without Fn (`wasd toggle`).
  - `calib heartbeat` says gaming's `analog WASD on` / `off`, and in another profile `W A S D type (the gaming
    profile's analog WASD on ..., in gaming only)` (`"analog_wasd"` is whether the keys are the pad now,
    `"wasd_mode"` gaming's mode, with `--json`); `calib wasd get <profile>` for any profile; the WebHID page lists
    the gaming profile's.
- The LEDs off, the low-power profile or an unconfigured USB show nothing, as for every indicator.

### Stick SOCD (fast switch)

While both keys of one stick axis are down (A and D, or W and S), the axis points the way an SOCD rule says and goes
**as far as the deeper of the two keys**. Holding D and pressing A jumps straight to full left (D's depth), with no
sag through the middle: the stick behaves like keyboard SOCD, with the depth of an analog stick. The triggers
(`racing`) are not paired: each is its own key's depth.

```
calib wasd set gaming analog --socd last && calib profile save gaming
calib wasd get gaming            # "... stick SOCD last ..." (auto: "stick SOCD auto (X last, Y last)")
```

| `--socd` | while both keys are down |
|---|---|
| `auto` (default) | the rule of the profile's SOCD pair on those two keys (`calib socd set`), `last` when they are no pair |
| `last` | the key that took the stick last (below): the switch you want when rolling from one key to the other |
| `first` | the key that had the stick keeps it while it is down |
| `neutral` | stick centred while both are past actuation |
| `depth` | the deeper key; the other must be deeper by more than the band to take over |
| `classic` | no SOCD, the old way: right minus left (holding both centres, a roll dips through 0) |

How `last` decides, every scan ("down" = past actuation and not let go by rapid trigger):

- **A pressed key beats a touched one.** A key only touched (past the dead zone, short of actuation) never takes the
  stick from a held key, so brushing A while D is held does not flip it.
- **A press takes it:** the other key's press past actuation, or its **rapid-trigger re-press** while still held
  (lift it by the rapid trigger release distance, 4 % in gaming, and push again).
- **Rising past takes it:** the other key going deeper than the one with the stick by more than the band (it moves;
  the winner lifting above a still key does not count).
- **Letting go hands it back at once:** the key with the stick back at 0, or lifted by its rapid trigger release
  distance (even if still deep), gives the stick to the other key if it is down, at the deeper key's depth.
- One key alone is always its own depth, whatever the rule.

The band is the SOCD pair's hysteresis when the two keys are a pair, never under 3 % (30), so two keys at nearly the
same depth never flicker the stick. A profile saved before this reads as `auto`: `last`, the new behaviour; use
`--socd classic` for the old one. `calib heartbeat` shows `stick SOCD <rule>` while analog WASD is on (`"stick_socd"`
with `--json`); the WebHID page lists it in the settings; `calib config` has `socd:` in `wasd: (...)`.

### Rocket League mode

Rocket League reads the keyboard and a controller at the same time, so the board can drive with W and S as plain keys
(the game's keyboard throttle and reverse) and steer analog with A and D on the gamepad stick (how deep a key is
pressed is how hard you steer). That is the map `rocket` in analog mode.

- **On:** **Fn+G** steps off -> analog -> **Rocket League** -> off: from off, press it twice (Fn held, G G); from the
  plain analog stick, once. Each press acts at once, from any profile. Only the gaming profile changes, in RAM, and
  it steers only while gaming is active.
- **Off:** the next **Fn+G** goes to plain digital WASD and puts back the map the profile had before (`stick` if it was
  saved in rocket mode); the press after that is analog with that map, as always.
- **Keep it:** `calib profile save gaming` (or set it from the host: `calib wasd set gaming rocket`).
- **The LEDs:** A and D steady **purple** (`7800ff`), W and S not lit by it; held Fn, G is purple. On: A and D pulse
  purple twice; off: one white flash. With the plain gamepad all four keys are gold, with WASD digital (game mode
  without the pad) none of them are lit by it.
- `calib wasd get gaming` says `WASD rocket (Rocket League: A D steer on the stick, W S type)`, `calib heartbeat`
  says `analog WASD rocket` (`"wasd_mode":"rocket"` with `--json`), the WebHID page says ROCKET LEAGUE.

In the game, keep the keyboard bindings for throttle and reverse on W and S and steer with the controller's left
stick (Steam Input as below if the game does not see the pad).

**Rocket League on the pad alone:** use `racing`. On a controller the game drives with the triggers (RT throttle, LT
brake and reverse); the left stick's up and down only pitch the car in the air. With `stick`, A and D steer but W and
S do nothing on the ground. `racing` leaves the stick's up/down empty (no air pitch from W/S). Linux: Steam and Proton see
the board as a gamepad with the triggers in place (SDL maps it by itself); Windows: Steam Input with "Generic Gamepad
Configuration Support" on, then map the pad once in Steam's controller setup (Rocket League does not read a plain
DirectInput pad itself).

**Test the pad** (board in analog mode):

- Browser: https://gamepad-tester.com (or https://hardwaretester.com/gamepad), press a key. Axes 0/1 are the left
  stick (A/D on 0, W/S on 1 with `stick`). With `racing` W and S are two more axes (on Linux usually axis 5 = right
  trigger, axis 2 = left trigger); a trigger at rest reads -1 there and 1 fully pressed, not 0.
- Linux: `evtest` (pick "lykboard ... gamepad" from the list; may need `sudo` or the `input` group). `ABS_X`/`ABS_Y`
  = left stick (-32767 ... 32767), `ABS_Z` = left trigger, `ABS_RZ` = right trigger (0 ... 32767). Or
  `jstest-gtk`, or Steam > Settings > Controller > the pad's "Test Device Inputs".
- Windows: `joy.cpl` (Game Controllers > Properties): X/Y axis = left stick, Z axis = left trigger, Z rotation =
  right trigger.
- Nothing moves at all: gaming is digital (`calib wasd get gaming`, Fn+G) or another profile is active (only the
  gaming profile drives the pad: Fn+top-left, or keymux's game mode).

The keys keep rapid trigger and SOCD for typing; in analog mode the keys on the pad send no keyboard output. On the stick
rapid trigger and the SOCD rule pick which way each axis points ([Stick SOCD](#stick-socd-fast-switch)); the triggers
are not paired (W and S both held in `racing` is throttle and brake at once: the game decides). The BIOS / boot keyboard path is unchanged.

**Per game, with keymux:** a rule in keymux's `config.ron` (`game_mode.apps`, by the game window's app_id) sets the
gaming profile's WASD while that game is in front, and gives the profile its own back when it is not:

```ron
game_mode: ( apps: { "steam_app_252950": (board_wasd: Rocket) } ),   // Rocket League
```

- keymux sends it over the vendor link (`HostWasd`, 0x6F): RAM only, never saved, `calib wasd get` and
  `profile save` see the profile's own setting.
- It applies only in gaming: kept in steno or typing during the game, the board is not touched; the top-left key into
  gaming picks it up.
- It ends when the game is not in front (alt-tab, the overview, Fn+top-left), when keymux stops, within 3 s of
  keymux's heartbeat stopping (a crash, an unplug, the PC asleep) and on a restart; keymux sets it again when the
  board reconnects. **Fn+G** ends it too, for that time in front, and steps on from what the keys did (keymux's
  Rocket League: to off; keymux's plain stick: to Rocket League, the profile's own in RAM).
- The keys show it as they show the profile's own (A and D purple for `Rocket`, gold W A S D for the plain pad, in
  gaming or with Fn held); keymux's WASD for another profile is kept and answered but does nothing;
  `calib heartbeat` adds `(keymux's for the game in front, RAM only)` (`"host_wasd":true` with `--json`);
  `keymux board` says `game WASD: ...`.

## Steno

Needs all of:

1. F723 firmware with `brain` (the default `cargo fw-flash`).
2. Brain firmware on the ESP32, from the same version as the F723's (link version 3: flash both together). Blank
   brain, through the board (from the repo root `make brain-image`, then):
   `calib brain recover brain/target/brain-merged.bin`
3. Dictionary (and lexicon for the solver), below.
4. The steno profile active.

Without a live brain the steno profile types plain letters (so keymux or Plover can do steno on the PC).

### Stroke map (lyk)

```
 1..0 = #
 Q ə    W T-   E P-   R H-   T +    Y *    U -F   I -P   O -L   P -T   [ -D
 A S-   S K-   D W-   F R-   G +    H *    J -R   K -B   L -G   ; -S   ' -Z
 Z #
 thumbs:  Space A   Enter O   |   Del E   Bksp U
```

As the owner's keymux steno layer has it (its `layout_overrides`, the Glove80's too): `+` is the join key, `ə` (on `Q`)
is lyk's vowel key, `S-` is `A` alone and `Z` is a second `#`. A stroke is sent when all its keys are up. Text is typed as US QWERTY keycodes
([other characters](#text-on-another-computer)).

As in keymux:

- **Sticky `+`:** hold it, and each stroke goes as its other keys come up.
- **First-up:** entries with `{:firstup}` go when the first key comes up, with `{:firstup:except=KEYS}` when the
  first key outside KEYS does (lifting an exempt key first sends nothing). The keys still down stay in the chord:
  hold `*` and tap letters, hold the right hand of a modifier chord and tap the left. Tapping the same key again
  is not asked about again, so it goes the moment the key is up.
- **Hold to repeat:** tap a stroke, press it again within 300 ms and hold 300 ms: it repeats every 40 ms, or as
  fast as its text is typed when that is slower (a long word: about 110 ms each), so no repeat is cut. One `*`
  takes the whole run back. A command stroke runs once for the held press, at 300 ms.
- **How fast text is typed:** up to 7 characters at once (a report a scan), a long text at about 500 characters a second: never
  more than 48 input events in 16 ms, which is what the PC keeps unread for whoever reads the keyboard (the same
  budget as keymux's own typing). Letters missing on screen: [check every layer](#if-letters-go-missing).
- **Hand typing** on this keyboard (any profile but gaming, the Tab tap in steno included) is followed: spacing carries
  on, `*` takes it back.
- History, capitals and spacing survive a profile switch. The top-left key is also `{:normal}`.
- `{:outline:...}`, `{:surround:...}`, `{:normal}`, `{:retro_join}`, `{:retro_space}`, `{:engine:toggle}`, key combos and media keys
  work with no software on the PC.

### While in steno

- Keys that are not steno keys type nothing, as on a keymux steno layer (F row, `` ` - = ] \ ``, bottom row,
  modifiers, PgUp, PgDn).
- Still work: F1, F9, the top-left key, and every [layer](#the-layer-stack): hold `Fn` and the steno keys do their Fn
  things (`Fn`+`U`/`I` LED brightness, `Fn`+`H J K L` arrows, `Fn`+number row F13-F22), hold the Tab / mouse key and
  they move the pointer. A key with nothing on that layer still strokes (the thumbs, except `Fn`+`Space`, the raw
  profile's gesture). Who a key belongs to is fixed when it goes down: one already down stays in its chord when `Fn`
  comes on, one pressed under `Fn` keeps its Fn action until it is up and never joins a chord. The steno slot's
  actuation point applies to the Fn actions of steno keys too (press deep). F8, F10 and the top-right key do
  nothing here.
- **Esc** is keymux's Escape on a steno layer: it types nothing and lets go of the stroke in progress (keys still down
  type nothing), the outline modes, an armed wrap and whatever the last word armed for the next (capital, join,
  prefix). Text and undo are kept. With a lookup or add window open it closes that instead. A saved steno keymap that
  binds Esc keeps its own binding. Fn+Esc is Caps Lock.
- **Leave:** the top-left key (the one that always works), F1 or your `{:engine:toggle}` stroke (base), or replug. A
  stroke still held is dropped. Esc, F8, F10 and Fn+Esc no longer leave. (Fn+Space three times goes to the raw profile.)

### Plover HID (optional, off)

The board can tell the PC which steno keys are down, on its own USB interface (the one Plover calls "Plover HID": usage page
`0xFF50`, usage `0x4C56`, report ID `0x50`, one 64-bit bitmap sent whenever a key goes down or up; the PC builds the strokes).
The 8 bytes are one big-endian number with `S1-` as the top bit, as Plover and QMK read them: `S- T- K-` (`A W S`) is
`50 E0 00 00 00 00 00 00 00`, `*` on `Y` is `50 00 40 00 00 00 00 00 00`.
Plover can then do the steno, or a tool can show the hand (keymux's diagram) while the brain does the steno on the board. Off
until you turn it on, and **nothing here has run on a board or against a real Plover**.

| Mode | Set with | What happens |
|---|---|---|
| `off` | `calib stroke plover set off` | nothing is reported (today) |
| `mirror` | `calib stroke plover set mirror` | the keys are reported and the board still types steno through the brain |
| `machine` | `calib stroke plover set machine` | the keys are reported and the board types **nothing** from the steno keys; the brain is not used, and Plover on the PC does the steno. Keys that are not steno keys (Tab, the Fn layer, the profile keys) work as before |

- **Double typing:** in `mirror` the board already types every stroke. If Plover on the PC is set to "Plover HID" with the
  steno profile in `mirror`, every stroke is typed twice. Use `mirror` for tools that only watch; use `machine` for Plover.
- Only the steno profile reports. Leaving it (or turning the mode off) sends one all-keys-up report, so the PC never sees a
  stuck key; keys already down when you enter steno wait until you let go of them.
- With depth strokes on, the reported keys are the ones the depth engine has counted (so a diagram shows what the engine
  counts); otherwise a key counts past 90 % of the travel, as for the brain.
- `calib stroke plover get` shows the mode, `profile save steno` keeps it, `calib config dump` has it as `plover:` in each
  slot's `stroke` block (only the steno slot's counts), the WebHID page shows it (read only).

Which board key is which Plover HID key:

| Board keys | Plover HID key |
|---|---|
| `A` (`S-`) | `S1-` |
| `W S E D R F` | `T- K- P- W- H- R-` |
| thumbs `Space Enter` / `Del Bksp` | `A- O-` / `-E -U` |
| `Y` / `H` `*` | `*1` / `*2` |
| `U J I K O L P ; [ '` | `-F -R -P -B -L -G -T -S -D -Z` |
| `1` .. `0`, `Z` | `#1` .. `#9`, `#A`, `#B` (Plover treats every `#` as its number key) |
| the join keys `T` / `G` (`+`) | `X1` / `X2` (Plover leaves them unmapped; the board's engine owns what `+` means) |
| the vowel key `Q` (`ə`) | `X3` (unmapped too) |

keymux reads the `X` keys once its `plover_hid` keys name them: `"X1": "+", "X2": "+", "X3": "ə"`.

### Tuning the steno keys: `stroke practice`

`lykboard-calib stroke practice` is a session of a few minutes you type through, made of your own steno: the
one-stroke outlines of common words in your dictionaries (`~/.config/keymux/steno`, or `--dict DIR`), picked so that
together they press every key. Each word is written six times in a row first (shown with its outline: `people
PAOEPL x6`), then two words in turn, runs of four words and runs of eight as the check. The board is dry while it
runs (it types nothing; Esc x3 on the board ends it). A prompt starts counting once every key has been up for a
moment, and each one says whether the board made exactly that, or what it made instead.

After each round the tool fits every steno key to how it moved: its actuation between its deepest brush (its depth
while a neighbour is pressed in a prompt that means neither it nor anything of the prompts around; 99th percentile,
plus 60) and its shallowest intended press (5th percentile, less 60), its release below the lowest a held press
settled (less 60) and otherwise as high as that allows, so rolled strokes come apart sooner. A key whose brushes reach
its presses is called UNSAFE and left alone (look at its keycap, switch, the PCB flexing). Every change is replayed on
the recording and put back if it makes more errors; depth strokes are replayed too and switched on only when clearly
better. The changes go to the steno slot in RAM, with the reason, and the next round runs on them. At the end you get
the accuracy of each round, how the keys moved (depths, speeds, chord spreads), a question before anything is saved to
flash, and the lines keymux's `config.ron` needs so its settings sync keeps them (the tool never edits that file).
`--rounds N` goes through the rounds N times; `--crack` runs only the two rounds of one finger on two keys (below).

The recording (depths and key states only, no text) is kept in `~/.cache/lykboard/practice/<time>/`, readable by you
only; `lykboard-calib stroke practice-report DIR` reads one again and writes nothing to the board.

### Keys pressed on the crack: crack assist

One finger on two keys (`T`+`K`, `P`+`W`, `-T`+`-S`, the thumbs' `AO` and `EU`, the number bar over the top row) splits
its force, so one of the two often stops short of its actuation. With crack assist on for a pair, a short key counts
when its partner is pressed, it is past the pair's level (a percentage of its own actuation) and both landed within
50 ms. Never a key of another finger; off by default. `S`, `*` and `+` need none (either key is enough).

```sh
lykboard-calib stroke practice --crack     # only the two crack rounds, fits each pair's level, asks before saving
lykboard-calib stroke crack                # the levels (pairs TK PW HR FR PB LG TS DZ AO EU num)
lykboard-calib stroke crack set TS 60      # or: all 60, TS,FR off (RAM; `profile save steno` keeps it)
```

The practice fit turns a pair on only when a key stopped short and the replay has fewer errors with it; a level stays
above what comes along when the partner is pressed alone. In `config.ron`: `stroke: ( crack: ( TS: 60 ) )`. Not used
while depth strokes are on. Needs firmware that has it; nothing here has been tried on a board yet.

### Depth strokes (optional, off)

Today a steno key counts when it is pressed past 90 % of the travel, and a stroke is sent when every key is up. Depth
strokes judge the whole hand instead: how deep each key is, how fast it moves, and how much of the stroke has let go.
They apply **only in the steno profile while the brain is alive**; typing, gaming, raw, and steno without a brain use
the keys exactly as before. Off until you turn them on (`calib stroke set steno --enable on`); nothing here has been tried
on a real board yet.

**There is nothing to tune.** No dial, preset, window or policy. How fast, how hard and how deep you type reaches the engine
only through `calib calibrate`, which you already run.

What it does, in words:

- **A key is in the stroke when it gets as deep as this key normally goes** (its *reach*: the outer columns, the number row
  and the stretches start lower than the home row). Slow is fine: a slow press that reaches that depth counts. A press that
  is already slowing down counts a little early, by the distance it still has to stop in; a fast press shows its intent sooner.
- **A gentle stroke counts as a whole.** Once a stroke is under way, the next key only has to be as deep as the lightest key
  already in it. A lone light touch beside a firm chord is left out; so is a brush. Keys that are held still together and add up to
  one normal press (a gentle chord) are in.
- **The stroke is sent when half of it has let go.** Each key counts in proportion to how deep it went; it is let go as it falls back
  by more than a held key settles, or falls at the speed its own spring returns it. One finger lifting early does not send the
  stroke; a general release does; a finger that lingers does not hold it back (it goes out with the stroke, and joins no later one
  until you have let go of it and pressed it again).
- **A key that lands before the stroke is sent is in it, however slowly; one that lands after starts the next.** There is no
  timing window. A bounce at the bottom does not count as a release.

What you do: calibrate (`lykboard-calib calibrate`). In the press step, press each key to the bottom and **lean on it for about a
second** before letting go: that is how the board learns how much your bottom wobbles. A key you only tap works, with a stated
guess in place of that. Then:

```
calib stroke set steno --enable on
calib stroke get steno          # every steno key's reference frame, and what is missing or odd
calib profile save steno        # RAM only until saved
```

`calib status` shows the rest noise and the held-down noise of every key and flags what is missing. **Reach** starts at the layout's
guess; to refine it, type normal strokes for a minute while `calib stream --csv > cap.csv` runs (you start and stop it), then
`calib stroke reach-from cap.csv --apply steno`, or set a key yourself with `calib stroke reach-set steno R4C2=88`.

To see what it would do before trusting it: `calib stroke replay cap.csv --from steno` runs a capture through the engine and prints, per
stroke, which keys were in, how each arrived and what was asked of it, and at what share the stroke was sent. To measure it on your
own hands, optionally: write the strokes you meant, one a line with the key ids (`R4C2 R3C3`), and
`calib stroke score cap.csv targets.txt --from steno` counts splits, merges, dropped and extra keys and the delay for the engine
and for the plain all-keys-up rule. [The pictures page](steno-depth-explainer-simple.html) explains the reasoning (open it in a
browser); [the engine demo](steno-depth-explainer.html) runs the real decision logic on canned traces. The design note, with
every constant and what is proved: `firmware/docs/depth-strokes.md`.

### Text on another computer

Text is typed as **US QWERTY** keycodes: set the PC to a US layout (keymux assumes the same). With keymux connected,
keymux types the characters that layout lacks (`—`, `é`, `π`). Without it the board follows its Unicode mode, saved
on the board; the default, **auto**, goes by the OS it detects from USB enumeration.

| Mode | Stroke (`#` + all left keys + `*` + ...) | What is typed | Enable on the PC |
|---|---|---|---|
| auto (default) | `-G` | Linux: as linux. Windows: Western characters (Windows-1252), the rest spelled. macOS, iOS, unknown: spelled | nothing |
| linux | `-F` | everything, by `Ctrl+Shift+U` | GTK or IBus apps only; Qt apps without IBus and several terminals show the hex digits instead |
| windows | `-R` | Windows-1252 by `Alt`+`0nnn`; other characters up to U+FFFF by `Alt`+`+`hex; emoji spelled | for the hex ones: `reg add "HKCU\Control Panel\Input Method" /v EnableHexNumpad /t REG_SZ /d 1`, then sign out and in |
| mac | `-P` | everything, by `Option`+hex | System Settings > Keyboard > Input Sources: add **Unicode Hex Input** and keep it selected (it is a US layout) |
| ascii | `-B` | spelled: `—` as `--`, `é` as `e`; no spelling, nothing | nothing |

- `lykboard-calib unicode [auto|linux|windows|mac|ascii]` sets or shows the mode, with the detected OS. Any entry of
  yours on those strokes wins; `{:board:unicode:mac}` puts the command on your own.
- A mode picked by hand stays on every computer until you pick again: back to `-G` after a borrowed Mac.
- Wrong characters on Windows: its system code page is not Western (Alt codes follow it); use `ascii`.
- Android and Chrome OS are detected as Linux; if hex digits appear, use `ascii`.
- BIOS and boot menus: spelled, whatever the mode.
- Modifiers you hold are released while it types (a held Alt or Super may open its menu); Caps Lock (Linux) and
  Num Lock (Windows) are switched and put back.
- Untested on hardware: the OS detection and every sequence on a real PC.

`{:add_translation}` and `{:lookup}` work with and without the PC. **While their window takes a word or a translation
the board types QWERTY**: the steno keys go through the typing profile's keymap (letters, Shift, Backspace, Enter, its
layers and home-row mods) on the typing profile's key settings (its actuation, release point and rapid trigger, not
steno's deep actuation with rapid trigger off: a light, fast press types as it does in the typing profile) and make
no strokes. The profile stays steno (its LEDs, its stroke settings), and the keys are steno again, where steno was (no
word, capital or join forgotten), as soon as the window is done. The switch waits for every key to be up, both ways (a
key still part-way down keeps its steno thresholds until it is up, so the switch itself types nothing). Esc on the
board always ends it at once and closes the window.

- **With keymux** its lookup window opens, as from keymux's own steno layer; type the word, Up / Down / Tab move in the
  rows, Enter or Esc closes it, and so does a switch to another window. The add window: stroke the outline (steno),
  move on with Enter or your new-line stroke, type the translation (QWERTY), Enter saves. keymux reads the typed keys
  from the board's keyboard while the window is open, so nothing reaches the application; it says the window is still
  open every second, and if it stops (keymux quit, the closing lost) the board is steno again by itself within 3 s. A
  keymux without the board's `text-entry` cap gets the strokes as before (strike the word in steno).
- **Without keymux** the board types its own prompt into the focused field and takes it back:
  - add: `outline? ` then stroke the outline (`*` takes a stroke back), confirm with your new-line stroke or the add
    stroke again, `text? ` then type the translation (QWERTY, Backspace takes a letter back), Enter saves it (the board
    keeps the Enter: nothing reaches the application). Saved on the board (kept over power-off, copied to
    `00-user.json` when keymux next connects). Esc, or `*` with no stroke left, cancels.
  - lookup: `lookup? ` then type the word (QWERTY), Enter: `lookup? word = OUTLINE, OUTLINE ` (four at most), erased
    by the next stroke, as its first key comes up (steno again by then). The dictionary is searched while you type the
    word. Esc cancels.
  - Esc in the steno profile closes either window at once: while the outline is struck, the word or translation typed,
    the word searched, the answer shown, or the board still typing any of it. What the window typed is erased, no Esc
    reaches the application, and the next key is a steno key, also one pressed before Esc is up. In another profile Esc
    and Enter are the window's while it takes typed text (not with the answer on screen).
  - A key held in the window does not repeat on the PC: a letter is let go after 0.16 s, a held Backspace repeats on the
    board (the board must know how many characters are on screen to erase them). With nothing typed Backspace does
    nothing: the prompt and your text before it stay, and the window too.
  - A click or window switch ends either one without erasing what it typed (and the keys are steno again).
  - So does switching to the gaming or raw profile: nothing is typed into the game to erase it, every key is the game's
    at once, and what the window had typed stays where it was (delete it yourself).

Only with the PC (they type nothing without it):

| You lose | Why |
|---|---|
| `{:run:NAME}` (your screenshot stroke) | the command runs on the PC; the name goes to keymux when connected |
| `{:shell:...}` | never leaves the board |
| `{:add_translation}` (your add stroke) | keymux opens its add window and saves the entry; the board sync brings it back to the board |
| suggestions, tape, overlay, preview strokes, `{:tape:peek}` | no screen |
| forgetting text on window change or mouse click | the board sees only its own keys: after clicking elsewhere, `*` and `{:retro_join}` still think the old text is there; tap an arrow key to clear it |

### Dictionary and lexicon

Needs lyk. Pack your keymux steno folder (the one `lyk deploy` writes; `00-user.json` wins, as in keymux), from
`firmware/`:

```
cargo run --release -p steno-brain-tools --bin steno-dict-pack -- -o dict.bin STENO_FOLDER
cargo run --release -p steno-brain-tools --bin steno-lexicon-pack -- STENO_FOLDER/05-lyk-solver.bin -o lexicon.bin
calib dict push dict.bin
```

It reads what keymux reads: folder priority, RTF, `.keymux-notation.json` (lyk's alias keys included), the word
list, `disabled_*` names. Settings keymux keeps in `config.ron` are flags: `--spaces-after`, `--start-capitalized`,
`--space-first-word`. Further folders or files can be given; the earlier wins.

Then the lexicon (34 MB; the brain's solver needs it), over the link too:

```
calib lexicon push lexicon.bin        # or lyk's 05-lyk-solver.bin as it is: flattened here first
```

It lands at its partition above 16 MB (0x3000000, 0x1000000 on the 64 MB table), written with the flash chip's
4-byte commands and read back piece by piece, then checked whole (CRC) before the brain restarts into it. Computed
6-9 minutes (about 610,000 reports, 523 block erases of 150 ms, a 5-10 s check at the end; not measured on the board
yet); keep the board plugged in, typing goes on meanwhile. Cut off half way, the old lexicon stays in use (or none, if
the erase reached it): push again. `calib brain status` says `lexicon-update yes` when the brain can take it; a brain
firmware from before 2026-12-28, or one whose 4-byte check at start failed (`calib brain bootlog`), says `no` and the
push is refused before anything is sent. Then write it over the brain's own USB instead (TP17 D-, TP18 D+, GND; leave
5 V unconnected):

```
espflash write-bin 0x3000000 lexicon.bin      # 64 MB flash: 0x1000000
```

The same brain takes a dictionary over 10.9 MB over the link (up to its 42.9 MB partition, 10.9 MB on the 64 MB
table); an older one refuses it (`espflash write-bin 0x520000 dict.bin`).

### Editing the dictionary live

An edit does not need a new `dict push`: the brain keeps a small overlay in front of the packed dictionary (about 700
entries, kept through power-off) and types an edited outline from the next stroke. keymux will do this by itself from
your steno folder when it supports it (`docs/board-sync.md`); until then, by hand:

```
calib dict put KAT/HROG catalogue     # outline as in your dictionary files, then the text
calib dict del TKOG                   # hide an outline (also the packed dictionary's)
calib dict revert TKOG                # back to the packed dictionary's
calib dict get KAT/HROG               # what it types now, and from where
calib dict list                       # every overlay entry, oldest first
calib dict overlay status             # entries, room left, which packed dictionary is under it
calib dict overlay clear              # after a new dict push that has the edits
```

One edit takes a few milliseconds. When the overlay is full (`full` from `put`), pack and `dict push` again, then
`dict overlay clear`. `brain recover` clears the overlay too.

## Wireless: the dongle and three Bluetooth hosts

**Written from the design and host tests. Nothing here has run on a board; the keys, the blinks and the timings below are
what the firmware is built to do, not what was seen.** The cable always wins: with a USB host plugged in the keyboard is
wired and none of this applies. Details and the reasons: `docs/wireless.md` section 10.

The wireless keyboard has one **live** host at a time: the 2.4 GHz **dongle**, or **Bluetooth slot 1, 2 or 3**. Keys go
only to the live one. Every chord holds the physical `Fn` (right pinky), on the thumb keys, and changes no layout:

| Keys | Does |
|---|---|
| `Fn` + `Space` (tap) | the dongle is the live host (the radio restarts, about a second). Not in the [raw profile](#raw): there it leaves raw; and the third of three taps in a row enters raw instead |
| `Fn` + `Enter` (tap) | Bluetooth, on the slot that was live last |
| `Fn` + `Enter` held, then `1` / `2` / `3` | Bluetooth slot 1 / 2 / 3 is the live host (from the dongle too) |
| `Fn` + `Del` held 2 s | pair a **new** host into the live slot |
| `Fn` + `Del` held, then `1` / `2` / `3`, keep holding to 2 s | pair a new host into that slot |
| `Fn` + `Backspace` | LEDs on the cell, on / off (unchanged) |

The digit is taken only while `Enter` or `Del` is held with `Fn` (and not while a host is asking for its passkey): a digit
alone, or `Fn` + digit (F13 to F24), does what it did.

**Pair a host** (once per host): put the host's Bluetooth in pairing / "add device" mode, then hold `Fn` + `Del`, press the
slot's digit, and keep holding for 2 s. The slot's LEDs blink **magenta** that many times; pairing stays open for **one
minute**. Choose `lykboard 1` (or 2, 3) on the host; if it shows six digits, type them on the keyboard's number row and
`Enter`. When it connects the LEDs blink **green**. A slot with a host already in it keeps that host until the new one has
paired: if the minute runs out, or the pairing fails, the old host comes back and the LEDs blink red. The same host cannot
sit in two slots (red blink; forget the other slot first: `radio forget-slot N`). Selecting a slot that is empty never
opens pairing (red blink): pair it first.

**Switch**: `Fn` + `Enter` held, press the slot's digit. The old host is let go of cleanly (nothing stays pressed on it),
the new slot's LEDs blink **blue** while the keyboard looks for its host, then **green** when it is connected. Keys that
are still held when you switch do not carry over to the new host: let go and press again.

**When a host is off or out of reach**: the keyboard searches for it for 5 minutes (fast at first, then gently), then goes
quiet to save the cell. The next key press starts the search again, and so does choosing the slot again. A host that comes
back on its own while the keyboard is searching reconnects; after the 5 minutes press a key.

**From a program** (`calib` below means `cargo run -p lykboard-calib --`, keyboard on the cable):

```
calib radio hosts                  the three slots: paired or empty, which is live (*), the last 3 address bytes, the last problem
calib radio host 2                 slot 2 live (also: host dongle)
calib radio pair-slot 3            open pairing in slot 3 (hold Fn+Space 2 s when asked)
calib radio forget-slot 3          empty slot 3 (hold Fn+Space 2 s when asked)
calib radio forget                 pair a new host into the live slot (as before)
calib radio swd-flash --dry-run    first flash of the radio module without a probe: connect, print the chip's ID, part, flash size and
                                   lock state, change nothing (hold Fn+Space 2 s when asked; never run on a chip: firmware/docs/swd-flash.md)
calib radio swd-flash --bootloader B --app A   erase everything, write, read back every byte, reset the module (B, A: .bin or ELF)
calib radio swd-recover            full erase of the module, a locked one too
```

| LEDs (all keys, a few seconds) | Means |
|---|---|
| N blue blinks | slot N is live, looking for its host |
| N green blinks | slot N connected |
| N magenta blinks | pairing is open in slot N |
| red blinking | something failed: `calib radio hosts` says what |

They show even with the cell LEDs off, unless the LEDs are disabled in the LED settings or the cell is too low for LEDs.

## Key LEDs

Most keys have an RGB LED (60 of 76; host-tested firmware, **not run on hardware**). It stays off until the PC has set the keyboard up,
glows with how far you press (a short fading tail), and shows the profile by colour: gaming red, typing blue, steno green,
raw white. **Steno has its own look** (below). Holding Fn (or the nav, command or mouse layer) lights the keys that do something there, in the layer's
colour (Fn cyan, mouse magenta, nav yellow, no home-row mods light green, command orange), the rest dim. **The special
keys of a layer each get a colour of their own**, a little brighter:

| key (Fn held) | colour |
|---|---|
| Esc (Caps Lock) | amber |
| top-right (F12) | lime |
| top-left (game mode) | bright pink: game mode is on; dim white: it is off |
| volume, brightness, LED brightness, scroll keys (analog knobs) | violet |
| a key that switches profile | that profile's colour (blue base, green steno) |
| Space (the raw gesture) | raw's colour, white |

Caps Lock **on** (as the PC reports it) lights the Esc key amber on every layer: the key that toggles it, since the
top-left key no longer does.

**Game mode on** lights the top-left key (R1C1) steady pink, on every layer, profile and look (steno, `dark`, the
dimmest brightness and the depth view at rest included); off, the key looks normal. It shows game mode however it came on:
Fn+top-left, keymux's game window, or keymux's background game mode in steno or raw, all the same pink. Toggling it
flashes the key: on, two pink pulses; off, one white flash (under 0.4 s). With the LEDs off or in the low-power profile
nothing shows.

**No calibration yet** (or after `calib reset`): T3 (right inner thumb) blinks amber twice every 2 s, five times, after
plug-in, then only pulses softly to a dim amber every 4 s until you run `calib calibrate`. The rest of the board looks
normal. `calib info` shows the state.

| keys | |
|---|---|
| Fn + U / Fn + I | dimmer / brighter: one step a press, deeper repeats ([analog knob](#analog-knobs-volume-brightness-scroll-arrows)); 42 fine steps from the dimmest to the brightest (24-192, default 160; never off). At the top everything is as bright as the current limit allows; in the upper half the resting look dims while pressed keys, the stroke and hints stay full; in the lower half both dim; at the bottom both are very dim, the light glides between them in quarter steps of the LED's own (dithered, so the dim end does not jump). While you edit, the board shows the edited brightness even if it was off, idle or dark; row R5 is a meter of it; T3 blinks while you push past an end (harder the deeper you press) |
| Fn + `'` | next look: solid, reactive, breathe, dark, wave, aurora, ripple (the last three: pastel effects over the whole board) |
| Fn + `` ` `` | LEDs on / off |
| tap Fn twice, then press it again and hold | lost in the dark: the Fn layer lights up dimly (LED keys white) even with the LEDs off, until you let go; the LED keys work meanwhile (on / off brings the LEDs back for good; brighter / dimmer only changes the brightness) |
| T3 blinking magenta / black | the board is being updated (brain flash or recover, about to enter the bootloader, or in the bootloader's DFU mode) |

**In steno** only the steno keys are lit, in the colours of keymux's steno overlay; everything else is off. At rest
they are dim: the left hand (and ə on Q) amber, the vowels (A O E U) blue, the right hand purple, star, `+` and the
number keys green (the number keys dimmer). As you build a stroke, every key in it lights up in its colour at your
brightness and stays lit, even if you lift it, until all keys are up; then it fades out in 0.3 s. Holding Fn shows the Fn hints. `lykboard-calib leds set --steno-look off` turns this off
(`leds save` keeps it).

**Depth view** (off by default, not saved): every key shows how far it is pressed, red at rest to green at the bottom;
a dim blue key has no depth yet (no calibration and not pressed to the bottom once since plug-in, or a disabled
sensor). `lykboard-calib leds depth on` /
`off`, or bind `led:depth` to a key with `keymap set` (none has it by default).

```
lykboard-calib leds get                       settings and state
lykboard-calib leds set --brightness 120 --mode breathe --idle 5 --color steno=00ff40
lykboard-calib leds save                      the keys and `set` change RAM only; `save` keeps them
lykboard-calib leds test walk                 one white LED walks the chain (order check); `leds test stop`
```

After 10 idle minutes they fade out (`--idle 0` = never) and any key wakes them. The LEDs together draw at most 120 mA
(the board's supply has no more to spare without a cell); over that the resting look is dimmed first, then the pressed keys. The two curves are tunable: `leds set --base-curve 50:40 --effect-curve 50:100` (knee place : level there, percent; `leds save` keeps them). Behind a bus-powered USB hub use
`leds set --cap 40`. In steno they work the same (the [layer stack](#the-layer-stack)). Details, colours and
limits: `../firmware/docs/leds.md`.

## Analog knobs (volume, brightness, scroll, arrows)

A pair of keys can work as a knob that turns faster the deeper it is pressed. The pairs are independent of each other,
the two keys of one pair work together ([Two keys together](#two-keys-together)), and nothing depends on how long a
press takes.

| Pair | Keymap actions | By default |
|---|---|---|
| mouse wheel | `knob:scrollup` `knob:scrolldown` | nav layer U (down), I (up) |
| horizontal wheel | `knob:scrollleft` `knob:scrollright` | nav layer Y, O |
| volume | `knob:volup` `knob:voldown` | Fn+F3, Fn+F2 |
| display brightness | `knob:briup` `knob:bridown` | Fn+F8, Fn+F7 |
| arrows | `knob:up` `knob:down` `knob:left` `knob:right` | not bound: the arrow keys stay ordinary keys |
| key LED brightness (on the board) | `knob:ledup` `knob:leddown` | Fn+I, Fn+U |

Bind them per slot with `keymap set` ([Everything else](#everything-else)). Analog arrows are one arrow per press and
repeat only from three quarters down; to have them on the nav layer's H J K L in the typing slot:

```
calib keymap set typing nav R4C7 knob:left
calib keymap set typing nav R4C8 knob:down
calib keymap set typing nav R4C9 knob:up
calib keymap set typing nav R4C10 knob:right
```

| Do | Result |
|---|---|
| press, or a quick tap | exactly one step (a wheel notch, an arrow) |
| stay down shallower than the repeat zone, however long | nothing more |
| stay in the repeat zone | repeats, spinning up: the gaps shrink until the depth's rate is reached |
| go deeper / come up a little | faster / slower at once |
| let go | stops |
| very hard stab (bottomed out in about 10 ms) | one extra step (volume and brightness) |

| Pair | repeat zone from, full at | top rate | spin-up |
|---|---|---|---|
| volume (with Shift: `mic`) | 50 %, 90 % | 15/s (10/s) | 0.4 s |
| brightness | 50 %, 90 % | 10/s | 0.4 s |
| scroll (sideways) | 45 %, 95 % | 40/s (30/s) | 0.3 s |
| arrows (square spin-up) | 75 %, 95 % | 120/s | 0.3 s |
| led (42 fine steps bottom to top, about 1.5 s held at the bottom; the shown brightness glides between them; stops at both ends) | 50 %, 90 % | 28/s | 0.4 s |

Letting go is told from easing off by speed: a key rising near the speed its own spring would throw it back at sends
nothing; slower, the finger is in control and the rate just follows the depth. How much
one step changes is the host's step. Rapid trigger does not apply to these keys while they are down. The numbers are
not tried on hardware, so expect to tune them.

### Two keys together

Every pair (volume, mic, brightness, scroll both ways, arrows, LED brightness) makes **one** signed rate from its two
keys, so the opposite key is a brake and a fine adjustment:

| Do, while one key repeats | Result |
|---|---|
| touch the other key shallower than the repeat zone | one step back (its press), the speed unchanged |
| rest the other key lighter, inside the repeat zone | slower, at once |
| press both equally deep | stands still |
| press the other one deeper | turns round |
| stab the other key quickly | for about 150 ms it counts for up to twice as much: a harder nudge back |
| lift either key fast | its weight is gone at once |

The rate is `curve(up) - curve(down)`, each key through the pair's own `zero` / `full` / `power` curve. The second key
skips the spin-up: it shares the first one's. While both are in the repeat zone, a key's rate is multiplied by
`1 + boost`, where `boost` = `velocity-gain` x its downward speed / its spring speed (at most 1), fading linearly to 0
over `velocity-decay-ms`. A key alone is never boosted, so one tap stays one step. The LED meter and the end-of-range
blink follow the same net result.

| `knob set <name> ...` | Default | |
|---|---|---|
| `--socd off\|depth\|depth+velocity` | `depth+velocity` | `off`: each key repeats on its own |
| `--velocity-gain` 0-400 (percent) | 100 | extra weight at spring speed |
| `--velocity-decay-ms` 10-1000 | 150 | how long it lasts |

These are not tried on hardware yet.

### Tuning

Every pair has its own numbers (`volume`, `mic`, `brightness`, `scroll`, `hscroll`, `arrows`, `led`), changed without
reflashing:

```
calib knob get
calib knob set arrows --rate 90 --onset 400 --shape 2   # top rate (steps/s), spin-up time (ms, 0 = off), its curve
calib knob set scroll --zero 400 --full 900 --power 2   # where repeat starts and tops out (1000 = bottom), curve
calib knob set volume --knee 60 --stab off              # when a lift counts as let go (% of spring speed), stab step
calib knob set arrows --hold 3                          # ms a repeat waits so that letting go can cancel it
calib knob set scroll --velocity-gain 200 --velocity-decay-ms 120   # or --socd depth / off
calib knob save                                          # until then the change is RAM only
```

### Microphone volume: Shift + the volume keys

There is no standard USB usage for microphone gain, so the board sends none. Hold Shift: it stays in the keyboard
report while the volume steps go out, and the PC sees Shift+VolumeUp / Down. Bind that there. niri
(`~/.config/niri/config.kdl`, inside `binds`; not added for you):

```kdl
Shift+XF86AudioRaiseVolume allow-when-locked=true { spawn "wpctl" "set-volume" "@DEFAULT_AUDIO_SOURCE@" "5%+"; }
Shift+XF86AudioLowerVolume allow-when-locked=true { spawn "wpctl" "set-volume" "@DEFAULT_AUDIO_SOURCE@" "5%-"; }
```

Other desktops: bind the same two chords to the same `wpctl` commands. Not tried with the board.

## Calibration

```
calib learn         # per key, live: learning / confident / clamped / locked, rest, bottom, span, noise, spring speed
calib wipe R1C1 T2  # these keys learn again (lock in again on their own); `calib wipe` alone: every key
calib status        # per key; a clipping margin near 0 = sensor saturates
calib info          # firmware version, calibration state, scan time
calib calibrate     # optional fast path: hands off about 4 s, press every key to the bottom once, then flick keys
calib calibrate save  # partial save of a running calibration: every rest, the bottoms of keys pressed and leant on
calib calibrate noswitch R1C13 R3C3   # keys with no switch fitted: a fixed calibration, never type without a magnet
calib calibrate noswitch --clear R1C13  # a switch was fitted: the key learns again
calib reset         # erase the calibration (same as `calib wipe` for every key)
```

**Calibration is automatic.** Just type. Every key without a stored calibration learns its range from your real
presses, and once it is sure it **locks in**: the values are saved and the key stops learning. Nothing to run.

- **From the first keystroke** a key types: until its first press is learned it uses a default range (about half of a
  real key's, either direction past a small dead zone), so a full press always actuates and a light touch does not.
- **Learning** uses whole presses only: down, a stay of at least about 20 ms, back up. A single glitch, a bump, a
  magnet near the board, many keys moving at once, a finger resting on a key or a key held for seconds teaches
  nothing. Most presses on these switches stop part way, so the bottom is taken from your *deepest* presses (the
  ceiling of the last 8 deep ones; two or three hard hits cannot stretch it), not from typical ones. A press that
  typed never makes the range smaller, however light: light typing and rapid-trigger gaming leave it alone. Only
  presses that did not type (3 in a row) pull it in, so the next one types. A key's range stays inside physical limits
  (and, once 8 keys are sure, within a quarter to twice the board's typical one; `calib learn` says `clamped` then).
- **Lock-in** needs evidence of the switch's floor: at least 16 presses, the 8 deepest agreeing within 10 %, hardly
  any press past them, the range at least three quarters of the board's typical one, the rest noise and the held-down
  noise measured. The key then keeps the median of its deepest presses, plus its noise and spring speed, and the board
  saves them: batched (it waits a minute for the keys that lock in with it, saves at most every 10 minutes and 12
  times a power-up, only after 5 s with no key down: a save stalls the keyboard for a fraction of a second). After a
  replug the key is calibrated straight away. `calib learn`
  says what a key still waits for.
- **Unlocking** happens only when a key the board locked in itself fails you: 3 presses in a row that went clearly
  past its actuation point (judged on the board's typical key) and did not type, 2 presses the other way, or a rest
  half a minute at the drift limit send it back to learning, sized so those presses type. Brushes and half presses
  never count, and a press that typed never unlocks a key. A stored or manual calibration (every calibrated key
  after a replug) is never thrown away by presses: `calib learn` says "calibration no longer fits" instead; calibrate
  or `calib wipe` that key. When 3 of your last 8 presses go more than an eighth past a locked key's range (it was
  locked shallow), the range grows, an eighth at most per press, and is saved again. The rest level follows
  temperature drift but never more than an eighth of the travel from the calibrated one. A key you hold down, however
  lightly, is not taken for drift; one that a magnet holds down lets go after a full press (with rapid trigger at
  once, without 10 s later; a shallow tap does not do it), or mostly by itself after a minute. The price: a key held just
  past its press point by a **perfectly** still finger lets go after a minute; an ordinary finger is not that still.
- **Noise sets the thresholds.** Each calibrated key's measured rest noise raises its top dead zone, rapid-trigger
  sensitivity, release hysteresis and actuation to what its noise needs (never lowers them, wired and wireless), so
  noise cannot actuate or chatter.
- `calib wipe KEY...` sends keys back to learning (stored at once); `calib wipe` with no key, or `calib reset`, all of
  them. The manual `calib calibrate` still works and writes the same store. Ending it early is a **partial save**:
  once the hands-off rest step has finished, the page's Cancel button reads Partial save, and it, `Ctrl+C` in
  `calib calibrate` and `calib calibrate save` keep the rest level and rest noise of every key and the bottom of every
  key whose press finished (pressed to the bottom and leant on; a key only tapped keeps its old bottom). A key whose
  new rest is noisy (over 48 counts) or moved more than an eighth of its travel (a hand near it) keeps its stored
  rest and is not counted in "rest for N keys". Every other
  key keeps its stored calibration (a key still learning keeps learning); nothing else is overwritten. Both say what
  was kept ("Partial save: rest for 76 keys, bottom for 12; the rest keep their old calibration"). Cancelled during
  the countdown or the rest step, nothing is saved. If too many keys never register, the page and `calib calibrate`
  do a partial save the same way. The last key gets the same 1.5 s lean as the others before a full save.

**Keys with no switch fitted** (a partly built board): `calib calibrate noswitch KEY...` (or "No switch fitted" in a
key's details on the WebHID page) gives them a fixed calibration, rest 1.5 V and bottom 0.4 V (`--rest-mv`,
`--bottom-mv`; converted with the board's measured 3V3A). A bare sensor reads about half the supply, above that rest,
so the key reads no depth and never types; only a magnet held right at the sensor (the pole that pulls the reading
down) moves it into its travel. It is stored at once, nothing learns it, its rest level never drifts, `calib calibrate` does not wait for it
(press it there with a switch fitted and it is measured like any other key), and a partial save keeps it. A key that
reads within about 50 mV of that rest or below it (a switch or a magnet is there) is refused unless `--force`; when
its bare reading is only a little above 1.5 V the refusal names a lower `--rest-mv` that fits it (the page offers
"Mark it with a 1.40 V rest").
`calib calibrate noswitch --clear KEY...` (or untick it on the page) sends it back to learning once a switch is in.
`calib status` and `calib learn` show "no switch", `calib config dump` writes `NoSwitch(rest: .., bottom: ..)`.

A key whose plug-in reading is not a fitted sensor's (below 1300 or above 2648 counts, or noisier than 48 counts) is
`DISABLED` until the next plug-in. A key held down while plugging in stays silent until it is let go (or has sat still
for about 10 s).

**Millimetres.** The Jade's travel is 3.5 mm (+-0.2 mm, Gateron's drawing). Every depth (actuation, release, rapid
trigger, dead zones, binds) can be given in mm: `calib profile set 2 --actuation 3.15mm`, or a decimal in the config
file (`actuation: 1.40`); a whole number is still thousandths of the key's travel (1000 = 3.50 mm). The mapping is
linear over each key's calibrated or learned range (the magnet's field curve is not published): 0.01 mm = 2.9
thousandths. The board stores thousandths, so old settings files and pages are unchanged.

A dead sensor does not block calibration: after 30 s without a new key (8 or fewer left, `calib calibrate` names
them) the rest is saved and those keys are disabled. Keys stay silent while calibrating.

`calib status` shows keys still learning as `learned` (with `learning`, `confident` or `clamped`) and locked ones as
calibrated. Until the board has a stored calibration T3 pulses soft amber ([Key LEDs](#key-leds)).

Last step, optional: press keys to the bottom and let go as fast as you can, as often as you like, then Enter. This
measures how fast each key's spring throws it back, which the [analog knobs](#analog-knobs-volume-brightness-scroll-arrows)
use to tell letting go from easing off. Slow releases are ignored; a key without a fast one uses a default
(100 units/ms, the whole travel in 10 ms). Each calibration replaces the values; `calib knob speeds` shows them.

## Settings: `config edit`, and the WebHID page

The board is the only copy of its settings. A text file is a view of it, generated when you ask, in the style of
keymux's `config.ron`: timing, remaps and layers in keymux's names, plus the keyboard-only parts (keys and rapid
trigger, SOCD, analog WASD, depth binds, depth strokes, key modes, LEDs) and the calibration (read only). Every
setting has a comment that says what it does and what is recommended.

```
calib config edit [--save] [--yes]      # opens $VISUAL / $EDITOR (vi) on the board's settings; on save it checks the
                                        # whole file, shows the diff against the board and asks; y applies
calib config dump [FILE]                # print the settings (pipes: calib config dump | grep ...)
calib config apply FILE [--dry-run] [--save]
```

`edit` does nothing if you leave the file unchanged, if it does not check out (it names the line and keeps your file so
you can fix it), or if you answer no. Writes go to RAM; `--save` also writes flash. There is no settings file to keep:
`edit` always starts from the board, so there is nothing to drift. The format, the key notation and the keymux field
mapping (and the keymux fields the board ignores, with a note on apply) are in `firmware/calib/CONFIG-FORMAT.md`.

`docs/webhid/index.html` is one static page (no server, no network) for Chrome or Edge. Open it with
`xdg-open docs/webhid/index.html`, or from a terminal in the repo `python3 -m http.server 8000 --directory docs/webhid`
and `http://localhost:8000/`. WebHID needs a secure context: `file://` and `localhost` both count in Chrome, but
`file://` was not tried on a real board (see `docs/STATUS.md`); use the localhost address if the Connect button does
nothing. On Linux the hidraw node needs the udev rule `firmware/tools/50-lykboard.rules` (it already covers the
board, 1209:0001), and the browser's device chooser lists only the vendor interface. The page shows what
`lykboard-calib info` and `status` show, runs the same calibration as `calibrate` (rest, then every key to the
bottom; progress per key on the key map, live depth of pressed keys, a result per key with the held-down noise) and
reads the active profile (read only). It also shows what the board has learned about each key, live: the state
(learning, confident, clamped, locked, no switch, or "calibration no longer fits") in the table, and in a key's details
the travel now in mm (3.50 mm full travel), the learned range, rest and held-down noise (LSB and mm), spring speed and
presses since plug-in (what `calib learn` prints). **Wipe this key** (key details) and **Wipe all keys** (above the
table) send keys back to learning, as `calib wipe` does; a second click on the same button confirms. Unlike the CLI's
`calib wipe` without a key, the page never takes a "no switch" mark off: with marks set, "Wipe all keys" wipes only the
keys with a switch, one by one (disabled keys are left alone), and a marked key has no "Wipe this key" (untick "No
switch fitted" instead). It does not read, download or write the settings file. The page's calibration
and the CLI's are the same flow, except that the page leaves out the optional spring-speed step.

**Live view and dry mode.** The key map is the main view: each key has a thin bar on its right edge that fills from
the bottom as the key goes down (the board's calibrated depth, rest to bottom; no bar at rest) and a blue tint while the
board counts it as held. Keys that are uncalibrated or disabled show no bar (there is no travel to measure); a disabled
one has a small `×` in the cap. Calibrated and uncalibrated keys otherwise look alike, with no warning outlines: what is
worth knowing about a key (noisy, clipping, held-down noise) is in its details and in the table. While calibrating, a
`✓` marks each key that has registered. Each key shows what it does on the layers that are on now, and the legend follows the board
live (hold Fn and the keys change): the big line is what the key sends, a small second line the extra (a mod-tap shows its
tap key big and its hold mod small, a layer key the layer name over "hold / toggle / go to", a profile key the profile
name). Every action has a word for a legend (never a code or a key position; `check-webhid.js` fails otherwise). In the
steno profile the steno keys show their sounds (`S- T- K- ... -Z`, `#`, `*`, `+`, `ə`) from the board's own stroke map,
whatever layer is on; `—` is a key that does nothing. A command key reads "PC cmd" with the key it sits on by default:
what it runs is set on the computer. Key positions (`R3C12`) are only in the details and the tables. Long legends shrink to fit the cap; hover a key for the full text, click it for the details. Legend
text cannot be selected.

**Dry mode** turns on only when you type a letter (or Enter, Backspace, an arrow) into the page; loading it, clicking
it or alt-tabbing into it never takes the keyboard (modifiers, Tab, Esc and shortcuts do not count). While dry the yellow
pill reads "dry: keyboard sends nothing" and the page says "Dry: the board sends nothing to the PC. Esc x3 or Fn x5 to
leave": the board works exactly as normal, layers, Fn, mod-taps, profile switches, LEDs and the live view all update,
but it sends no keys, mouse or steno to the computer. Ways out:

- **Esc three times, or Fn five times, within 2 s** (no other key in between). The board does this itself, so it works
  with a hung page (Fn needs five because `Fn+Space` three times, the raw profile gesture, presses Fn three times). It then refuses a plain "on" for 5 s; the page goes dry again only on your next typed letter.
- **Switch away** (alt-tab, another tab, minimise), Disconnect or leave the page: the page sends "off" at once.
- A tab that crashes or hangs: dry ends 2 s after the last beat. A USB reset or replug clears it too.

Dry mode is RAM only and changes no key settings. It needs firmware with the on-board escape (builds before 2026-12-30 want Esc five times); on older firmware the page
says so and stays live without going dry. From a terminal: `lykboard-calib dry on [--seconds N]`, `dry off`,
`dry status`. **Calibrate** starts at
once, with no dialog: hands off for 3 s, then every key to the bottom. **Cancel** works during the 3 s countdown and the
rest measurement: it tells the board to stop and nothing is saved ("Cancelled, nothing saved"). After that the button
reads **Partial save**: it keeps every key's rest and the bottom of each key pressed and leant on, says so, and every
other key keeps its old calibration.

## Everything else

Edits are RAM only until `calib profile save <slot>`. Key ids are `R<row>C<column>`, thumbs `T1`-`T4`.

| Feature | One command |
|---|---|
| Actuation, rapid trigger | `calib profile set typing --actuation 300 --release-point 250 --rt-press 50` |
| Rapid trigger mode (`auto`, `on`, `off`) | `calib profile set typing --rapid-trigger auto` (all keys) or `--keys R3C4,R3C5 --rapid-trigger off`; `calib profile get typing` shows per key whether it is active and why |
| Game keys on the least travel their noise allows | `calib gametune` (dry run), `calib gametune on`: [below](#game-keys-on-the-least-travel-gametune) |
| Per key | `calib profile set gaming --keys R3C3,R4C2 --actuation 100 --release-point 70` |
| SOCD (A / D, last wins) | `calib socd set gaming 0 R4C2 R4C4 last` |
| Depth bind (2nd action deeper) | `calib bind set gaming 0 R3C3 800 shift --when held` |
| Remap | `calib keymap set typing base R4C1 caps` |
| Mod-tap | `calib keymap set typing base R4C5 mt:f/lshift` |
| Layer-tap | `calib keymap set typing base R3C1 lt:tab/mouse` |
| SOCD in the keymap | `calib keymap set gaming base R4C2 socd:a/d` |
| Tap-dance | `calib keymap set typing base R4C1 dt:esc/caps` |
| One-shot modifier | `calib keymap set typing base R5C1 osm:lshift` |
| Extra layer (3-5) | `calib keymap set typing base R6C10 mo:3` |
| Mod-tap timing | `calib modtap set typing --term 150` |
| Plain volume key instead of the [knob](#analog-knobs-volume-brightness-scroll-arrows) (host auto-repeat) | `calib keymap set typing fn R1C3 consumer:0xea` (up: `R1C4 consumer:0xe9`) |
| Knob rates and curves | `calib knob set arrows --rate 90`, then `calib knob save` |
| Host command key (keymux) | `calib keymap set typing fn R4C12 cmd:1` |
| Host reads keys raw | `calib mode set typing raw --keys R3C3,R3C4` |
| Live depth data | `calib stream --seconds 5 --csv` |
| Tap statistics | `calib taps` |
| Reset a keymap | `calib keymap reset typing` |
| Measurements | `cargo run -p lykboard-bench -- noise --key R3C4` |

Full syntax: `calib help`, `firmware/docs/hid-profiles.md`.

<a id="game-keys-on-the-least-travel-gametune"></a>
## Game keys on the least travel: gametune

Off until you turn it on; the gaming profile only; host-tested and simulated, **not tried on the keyboard**.

```
calib gametune                      # dry run for W A S D: present -> proposed per key, in mm, and the ms it buys
calib gametune --keys all           # the same for every key (or --keys R3C3,T1)
calib gametune on [--keys ...]      # use them now (RAM only; without --keys: W A S D)
calib gametune off                  # back to the profile's own numbers (a replug does the same until you save)
calib gametune save                 # keep it: stores the gaming profile (what the board boots into is said; never gaming)
```

- **What it does.** A press in gaming counts about 1.5 mm down. `on` lets each key count as early as its own measured
  noise allows, usually about 0.9 mm down. Both are **estimates** from a magnet's field curve that nobody has measured on
  this board; on the linear scale the other commands use they are 0.50 and 0.22 mm. The profile's numbers are not changed.
- **Only lower, only when sure.** A key that is still learning, has no rest noise measured or a high one, or does not run
  rapid trigger (Shift, Ctrl, layer keys) keeps the present values; the table says why. Rapid trigger steps change only
  on keys whose held-down noise is measured, and at the board's noise they stay as they are.
- **The limit is your finger,** as long as the measured noise is right (simulated). A finger that rests heavily on a key can press it. If a key fires while
  you only rest on it: `calib gametune off --keys <key>`.
- **A key that types twice** after a fast release may be bouncing at the top (from about 0.8 mm, estimated; not measured on
  this board): the same `off --keys` for it.
- **On and off** take effect on a key when it is up: a held key is neither let go nor pressed. Entering the profile, the
  tuned points wait the same way, but a key that is already past gaming's **own** press point (about 1.5 mm, estimated;
  0.50 linear) while it is still up in typing is pressed by the switch, tuned or not: gaming presses earlier than typing.
- **A magnet put down next to the board** can hold a tuned key down where the present thresholds would not notice. Press the
  key fully: it lets go at once (left alone, after about a minute).

## Rapid trigger: auto mode

Every key of the gaming, typing and raw profiles has rapid trigger mode `auto` (steno: `off`). In `auto` the board
decides per key from what the key does **right now** (the binding in the layers that are on when the key goes down):

| binding | rapid trigger | why |
|---|---|---|
| letters, numbers, punctuation, Space, Backspace, Enter, Tab, Esc, arrows, Home / End / Page keys, F-keys, Delete | on | tap keys you repeat; WASD and the gamepad keys are plain keys too |
| key with modifiers (Ctrl+C) | on | a tap, repeatable |
| volume up / down, mouse buttons / pointer / wheel keys, `SOCD` keys | on | repeated steps |
| modifiers (Shift, Ctrl, Alt, Super) | off | held, easing off must not release |
| Caps / Num / Scroll Lock | off | toggles |
| mod-tap, layer-tap, tap-dance, one-shot | off | hold / timing keys |
| `Fn`, `MO` / `TG` / `TO`, mouse layer | off | layer keys |
| `Profile`, game mode, `Boot`, WASD toggle | off | switches |
| LED keys, play / pause / mute / next / brightness (media) | off | toggles |
| host commands, knob keys, no binding | off | |

A layer change never alters a key that is down: it takes effect once the key is fully up. `on` / `off` force a key
whatever it is bound to; `calib profile get <slot>` shows `auto -> on (base: tap key)` or `auto -> off (base: modifier)`
per key, and `fn layer: ...` when another layer flips the answer. Older settings that say `true` / `false` mean `on` /
`off` and stay as they are until you convert them: `calib profile set <slot> --rapid-trigger auto` (live, then
`profile save`), or `rapid_trigger: auto` in the config (`docs` and `calib/CONFIG-FORMAT.md`).

## Updating and recovery

| Want | Do (from `firmware/`) |
|---|---|
| Update the keyboard | `cargo fw-flash` |
| Enter the bootloader | Fn+B, the top-left key at plug-in, or `calib bootloader` |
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

**Dark and typing nothing on Windows** (works on Linux): firmware from 2026-12-29 that offers two USB configurations
(`5a93cce` to `6dec350`, or hub mode on up to `0450ee4`): Windows loads no driver, never sets one, and the board waits
in its low-power state. Flash the current one, from Linux.

**Dark behind a hub**: firmware that asks 500 mA (up to `0450ee4`): Linux logs `rejected 1 configuration due to
insufficient available bus power`, Windows shows code 28. Flash the current one (asks 100 mA) from a computer port.

**LEDs went off by themselves, keys still type**: the low-power profile ([Hubs](#hubs)); `calib diag` says why. Replug,
and if it comes back, give the hub its power supply or use a computer port.

## How fast W A S D are

In the gaming profile, tapping W, A, S and D (nothing types anywhere: the tool holds the terminal; other windows do get the keys):

```
lykboard-calib latency wasd                 # each of the scan's switches in turn, 5 s of tapping each, then a table
lykboard-calib latency wasd set fast rc     # play with the fast path (RAM only)
lykboard-calib latency wasd off             # off again; so does a power cycle
```

The fast path takes over with the first key pressed after it is switched on (the board has to see when the computer asks
for a report), once W A S D are up again. `lykboard-calib diag` says whether it runs, and if not, why.

What the switches do and cost: `firmware/docs/wasd-latency.md`.

## If letters go missing

Text the board types passes the board's report hand-over, USB, the kernel, the compositor and the terminal. `typetest`
counts what each one got:

```
sudo lykboard-calib typetest watch --seconds 30    # types nothing: hold a stroke with a long word meanwhile
lykboard-calib typetest counters                   # the board's keyboard-report counters
sudo lykboard-calib typetest --count 20            # THE BOARD TYPES a test text 20 times: scratch terminal only
lykboard-calib typetest --elsewhere --delay 5      # the same into another window (an editor, a chat box you clear)
```

- `typetest` makes the board type `the Quick brown fff ssss Jumps over lazzy dogs 00112 xX ` (no Enter) into the
  focused window. Run it in a terminal with nothing else in it and keep that terminal focused: the tool switches
  the echo off and reads the text itself, so nothing is run. It asks before it starts (`--yes` skips that).
- It prints one line a layer: `board` (reports handed over, written to USB, lost), `usb` (hidraw), `kernel` (evdev,
  needs `sudo` or the `input` group), `terminal`: repeats whole, characters lost, extra. The first layer that is
  short is where they went; exit code 1 then.
- `watch` works with any firmware: `the same report twice` is a press that never left the board.
- Only counts are printed, never what was typed.
