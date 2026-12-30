# The settings file (`format_version: 1`)

The board is the only place its settings live. The settings file is a generated view of it: `lykboard-calib config
dump` writes it, `config edit` opens it in your editor and applies what you changed, `config apply FILE` applies a
saved copy. There is no copy to keep in step and nothing to merge: every `dump` and every `edit` starts from what the
board has right now.

It is written like keymux's `config.ron` (RON: one `( ... )` struct, named fields, `//` comments, trailing commas),
and a slot block is a keymux config for that slot, so a block can be copied between the two files. The code is
`firmware/calib/src/config.rs`; key actions are `kc.rs`; the reader is `ronlite.rs`.

## Commands

```
lykboard-calib config dump [FILE]              print the board's settings (or write FILE); pipes
lykboard-calib config edit [--save] [--yes]    dump to a private temp file, open $VISUAL / $EDITOR (vi), check the
                                               whole file on save, show the diff, apply on y; unchanged, invalid or
                                               declined = the board is not touched
lykboard-calib config apply FILE [--dry-run] [--save]
```

- Everything is checked before anything is written; a mistake names its line.
- Writes go to RAM; `--save` also saves each changed slot (and the LEDs and knobs) to flash, which makes the active
  slot the boot slot.
- `edit` keeps its temp file in `$XDG_RUNTIME_DIR` (else `$XDG_CACHE_HOME`, else `~/.cache`), mode 0600, and deletes
  it. If your edit does not check out, the file is kept and the message gives its path so you can fix it and use
  `config apply`.

## Reading rules

RON as keymux uses it, read by a small reader in `ronlite.rs` (the workspace has no `ron` or `serde` dependency, and
the calibration tool stays without them): `//` and `/* */` comments, trailing commas, `name: value` fields,
`{ key: value }` maps, `[lists]`, `(tuples)`, `"strings"`, whole numbers (decimal or `0x` hex), `true` / `false`,
bare words (`KC_A`, `Neutral`, `None`) and calls (`MT(KC_A, KC_LGUI)`, `Some((...))`). Not read: characters (`'x'`),
raw strings, attributes. A field written twice, or one the board does not know, is an error with its line (unless it
is a keymux field, below).

## Layout

```ron
(
    format_version: 1,
    slots: {
        "typing": (            // gaming, typing, steno, raw
            tapping_term_ms: 130,  double_tap_window_ms: 250,  oneshot_timeout_ms: 5000,
            tap_scans: 8,  learn: true,                              // keyboard only
            mt_config: ( permissive_hold: true, enable_roll_detection: true, ... ),
            remaps: { R1C1: Profile("typing"), R3C4: MT(KC_E, KC_LCTL), ... },  // the base layer, every key
            layers: { "fn": ( priority: 2, remaps: { R1C2: KC_MUTE } ), "nav": (...), ... },
            key_modes: { R1C2: Raw },                                // keyboard only
            rapid_trigger: auto,                                    // optional: every key of the slot, before `keys`
            keys: { R1C1: (actuation: 400, release_point: 360, rapid_trigger: auto, rt_press: 60,
                           rt_release: 60, top_deadzone: 30, bottom_deadzone: 30), ... },
            socd: [ (a: R3C2, b: R3C4, mode: Neutral, hysteresis: 0), ... ],   // 8 pairs, in order
            wasd: (mode: Digital, w: R3C3, a: R4C2, s: R4C3, d: R4C4, tap_scans: 64, map: "stick"),
            binds: [ Some((key: R3C3, depth: 500, usage: KC_A, mute: false, when: Down)), None, ... ],  // 12
            stroke: ( enabled: false, plover: Off, reach: { R4C2: 80, ... } ),  // crack: ( TS: 60 ) when crack assist is on
        ),
    },
    leds: ( enabled: true, brightness: 160, mode: Reactive, idle_minutes: 10, sync: Gapped, cap_ma: 120, base_curve: "50:40", effect_curve: "50:100",
            colors: { "gaming": "ff1800", ... } ),
    knobs: {                   // the analog knobs' tunings: volume, mic, brightness, scroll, hscroll, arrows, led
        "volume": (socd: DepthVelocity, velocity_gain: 100, velocity_decay_ms: 150, zero: 500, full: 900, rate: 15,
                   power: 2, knee: 70, onset_ms: 400, shape_halves: 2, hold_ms: 3, stab: true), ...
    },
    calibration: { R1C1: (rest: 1990, bottom: 3100, noise: 4, noise_bottom: 12), R1C2: Disabled,
                   R1C13: NoSwitch(rest: 1888, bottom: 503), ... },  // read only
)
```

- **Keys are positions** (`R1C1` .. `R5C13`, the ids of `pcb/layout.json`), not what they send. keymux's `KC_` names
  go on the right of the colon.
- **Partial files are fine.** What a file leaves out is not changed. In maps (`remaps`, `layers`, `key_modes`,
  `keys`, `reach`) only the listed keys are touched; in lists (`socd`, `binds`) entry *n* is pair/bind *n* and a
  shorter list leaves the rest. `dump` lists every key of `remaps` and `keys`, but only the keys that are not
  default in the other layers (not `Transparent`) and in `key_modes` (not `Normal`): to clear one, write
  `Transparent` or `Normal`; deleting its line changes nothing.
- **Layers** are the board's six: `base` (the `remaps` field), `fn`, `mouse`, `nav`, `nohrm`, `cmd`. Names cannot be
  added; `priority` is a number (higher sits above, base is 0).
- **Knobs** (`docs/USAGE.md` "Analog knobs"): a tuning or field left out keeps the board's value, so files written
  before the section still apply. `socd`: `Off`, `Depth`, `DepthVelocity`; the rest are `knob set`'s numbers
  (`shape_halves`: the spin-up exponent times 2). The measured spring speeds are not settings and are not in the file.
- **Calibration is read only.** `apply` and `edit` never change it; if the file's numbers differ from the board's
  they say "calibration: N keys differ; not applied". The board writes it itself as keys lock in
  (`docs/USAGE.md` "Calibration"); `lykboard-calib wipe`, `calibrate` and `calibrate noswitch` change it on purpose.
  `NoSwitch(rest, bottom)` is a key marked as having no switch fitted (a fixed calibration, never learned; `calibrate
  noswitch --clear KEY` undoes it).
- **Depths** (`actuation`, `release_point`, `rt_press`, `rt_release`, `top_deadzone`, `bottom_deadzone`, a bind's
  `depth`) are millimetres when written with a decimal point (`1.40`, 0.00-3.50: the Jade's 3.5 mm travel, linear
  over each key's calibrated or learned range) or thousandths of the key's travel when written as a whole number
  (`400`, 0-1000; older files). Both mean the same: `1.40` = `400`. A dump writes thousandths (exact) with the same
  values in mm in a comment at the end of each key's line (`// mm: 1.40 1.26 ...`, in field order);
  `reach` is a percent of travel (30-100).
- SOCD `mode`: `Off`, `Neutral`, `LastInputWins`, `FirstInputWins`, `DepthWins`. WASD `mode`: `Digital`, `Analog` (only the gaming slot's runs; another slot's is applied and kept but its W A S D type). WASD `map` (optional, `"stick"` when left out): `"stick"`, `"racing"`, `"rocket"` (Rocket League mode with `Analog`: A/D on the stick, W/S type) or `"W=RT,A=LX-,S=LT,D=LX+"` (each key its own stick direction, `RT`, `LT` or `none`: not on the pad, the key types).
  Bind `when`: `Down`, `Up`, `Held`. Key mode: `Normal`, `Stream`, `Raw`. LED `mode`: `Solid`, `Reactive`, `Breathe`,
  `Dark`; `sync`: `Gapped`, `Free`; `base_curve` / `effect_curve`: `"AT:LEVEL"` in percent (`../docs/leds.md` "Brightness curves"); `brightness` 24-192 and `cap_ma` at most 120 (a file with more, up to 255 / 250, or a brightness under 24, still applies: the values are clamped; off is `enabled: false`); colours are `"rrggbb"`.

## Key actions (keymux's notation)

| Written | Means |
|---|---|
| `KC_A`, `Key(KC_A)`, `KC_NO`, `Transparent` | a key (keymux names; `Key(...)` is accepted), nothing, fall through |
| `MULTI([KC_LCTL, KC_LSFT, KC_T])` | a key with modifiers: every key but the last is a modifier |
| `MT(KC_F, KC_LSFT)`, `MT(KC_TAB, MO("nav"))` | mod-tap; the hold can be a layer (`MO` or `TO`) |
| `MO("nav")`, `TG("nav")`, `TO("base")` | layer on while held; toggle; switch to (all others off) |
| `DT(KC_B, KC_C)`, `DT(KC_ESC, MO("nav"))` | tap dance; each part is a key, `MULTI`, `MO/TG/TO` or `OSM` |
| `OSM(KC_LSFT)` | one-shot modifier |
| `SOCD(KC_W, [KC_S])` | of the two, the key pressed last is the only one down |
| `HID(0x2c)`, `Consumer(0xe2)` | a usage with no keymux name; media keys that have one are written `KC_MUTE`, `KC_VOLU`, ... |
| `Fn`, `Boot`, `Wasd`, `MouseLayer`, `GameMode` | board keys |
| `HostCmd(42)` | send command id 42 to the host (keymux's `CMD("...")` runs a shell command on the computer; the board only sends the id) |
| `Profile("typing")`, `Profile("steno", "nav")` | on-board profile switch (and the layer it turns on) |
| `Led("toggle")`, `Knob("volup")`, `Mouse("left")` | LED key, analog knob end, mouse key (names as in `lykboard-calib keymap`) |

## keymux field -> firmware setting

| keymux | here | note |
|---|---|---|
| `tapping_term_ms` | slot `tapping_term_ms` | same |
| `double_tap_window_ms` (top level) | slot `double_tap_window_ms` | the tap-dance window |
| `oneshot_timeout_ms` | slot `oneshot_timeout_ms` | same |
| `mt_config.permissive_hold` | `mt_config.permissive_hold` | same |
| `enable_roll_detection` (`same_hand_roll_detection`) | same name | both spellings read; written as `enable_...` |
| `enable_chord_detection` (`opposite_hand_chord_detection`) | same | |
| `enable_multi_mod_detection` (`multi_mod_detection`), `multi_mod_threshold` | same | |
| `enable_cross_hand_unwrap` (`cross_hand_unwrap`) | same | |
| `enable_double_tap_hold` (`double_tap_then_hold`), `mt_config.double_tap_window_ms` | same | |
| `enable_adaptive_timing` (`adaptive_timing`), `enable_predictive_scoring` (`predictive_scoring`) | same | |
| `roll_threshold_ms` (`roll_detection_window_ms`), `chord_threshold_ms` (`chord_detection_window_ms`) | same | |
| `target_margin_ms` (`adaptive_target_margin_ms`) | same | |
| `hold_do_nothing_emits_tap` | same | |
| `remaps` | slot `remaps` | keys are positions; the board writes every key |
| `layers` (`priority`, `remaps`) | slot `layers` | only the board's layers: fn, mouse, nav, nohrm, cmd |
| key actions (`KC_*`, `MT`, `MO`, `TG`, `TO`, `DT`, `OSM`, `SOCD`, `MULTI`) | same notation | see the table above |

**Rapid trigger mode** (`rapid_trigger`, per key in `keys` and optionally once per slot): `auto` (the default `dump`
writes; steno writes `off`), `on`, `off`. `auto` turns rapid trigger on for keys whose binding is a plain tap key
(letters, numbers, punctuation, space, backspace, enter, arrows, F-keys, volume steps, mouse and SOCD keys) and off for
modifiers, mod-taps, layer keys, profile / LED / media keys, one-shots, host commands; the table is in
`docs/USAGE.md`. `on` and `off` force it. Files written before auto mode say `true` / `false`: they still apply, as
`on` / `off`. The slot-wide line sets every key of the slot first; per-key lines then win for the keys they list.
To convert a file: replace `rapid_trigger: true` with `rapid_trigger: auto`.

**Board-only (no keymux field):** `tap_scans`, `learn`, `key_modes`, `keys`, `socd`, `wasd`, `binds`, `stroke`,
`leds`, `calibration`. (keymux pauses learning in game mode; here `learn` is per slot and the gaming slot has it off.)

**keymux fields with no firmware equivalent.** `apply` reads them, prints `note: line N: X ignored: ...` and goes on;
nothing fails silently:

| keymux field | why |
|---|---|
| `enabled_keyboards`, `keyboard_groups`, `per_keyboard_overrides`, `per_keyboard_inherits_global_layout`, `per_keyboard_merges_layers` | the board is one keyboard |
| `hot_config_reload`, `default_layer`, `overlay`, `commands`, `trusted_dictionaries`, `unicode_output` | settings of the computer-side daemon and overlay |
| `game_mode` | the board has game mode as slots (the gaming slot) and the `GameMode` key, not a second keymap |
| `mt_config.pause_learning_in_game_mode`, `ema_alpha`, `auto_save_interval_secs` | the board's learning is per slot (`learn`) and fixed |
| layer `kind` (steno layers), `disabled_in_game_mode` | steno layers run on the computer |

keymux actions that cannot be copied: `CMD("...")`, `MM` and `MMX` (mod-morph) are refused with a message (use
`HostCmd(n)`; mod-morph has no firmware equivalent yet). A pasted keymux `remaps` is refused until its `KC_` keys
become positions, with the reason in the message. A whole keymux file pasted at the top level is refused with a hint
to put it inside `slots: { "typing": ( ... ) }`.

## Checks

`cargo test -p lykboard-calib` round-trips every section on the simulated device (dump, edit, apply, dump), checks
the keymux notation both ways for every default key action, and runs `edit` with a fake `$EDITOR` for changed,
unchanged, invalid, declined and failing-editor cases (the board is untouched unless the edit is applied). Nothing
here has run on a real board.
