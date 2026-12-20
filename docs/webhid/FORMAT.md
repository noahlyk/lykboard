# The settings file (`lykboard-config`, version 1)

One plain text file holds the board's profile settings. `lykboard-calib config dump` writes it, `config apply` and
`config pull` read it, and the WebHID page (`docs/webhid/index.html`) reads and writes the same text. The CLI parser
(`firmware/calib/src/config.rs`) and the page's parser (`firmware/tools/webhid/lib.js`) are held to the same cases:
`firmware/calib/golden/config-cases.txt` and the default dump `firmware/calib/golden/config-default.toml`
(checked by `cargo test -p lykboard-calib` and `node firmware/tools/check-webhid.js`).

## Syntax (a small subset of TOML, one line per entry)

- `# comment` to the end of the line; blank lines are free.
- `[section]` headers; `key = value` lines. Keys are letters, digits and `_` (key ids like `R1C1` fit).
- Values: whole numbers (`400`), `true` / `false`, `"strings"` (no quotes or backslashes inside),
  and `{ name = value, name = value }` tables on ONE line (a trailing comma is fine).
- No arrays, no multi-line values, no floats.

## Content

```toml
format = "lykboard-config"
version = 1                       # both required, at the top

[profile.typing]                  # slot names: gaming, typing, steno, practice
R1C1 = { actuation = 400, release_point = 360, rapid_trigger = false, rt_press = 60, rt_release = 60, top_deadzone = 30, bottom_deadzone = 30 }

[socd.gaming]                     # pair0 .. pair7
pair0 = { a = "R3C2", b = "R3C4", mode = "neutral", hysteresis = 0 }   # mode: off neutral last first depth

[wasd.gaming]
mode = "digital"                  # digital or analog
w = "R3C3"
a = "R4C2"
s = "R4C3"
d = "R4C4"
tap_scans = 64

[calibration]                     # read only
R1C1 = { rest = 1990, bottom = 3100, noise = 4, noise_bottom = 12 }   # or { disabled = true }, { uncalibrated = true }
```

- Travel values are thousandths of the calibrated travel (0 to 1000), as in `lykboard-calib profile`.
- A profile line sets all seven fields of that key. A section or line that is left out leaves the board as it is, so a
  file may hold only the keys you want to change. A `[socd.*]` or `[wasd.*]` section sets what it names.
- The whole file is checked before anything is written (same rules as the firmware: release below actuation, dead
  zones, sensitivities not zero, four different WASD keys, no key in two active SOCD pairs). One error stops it, with
  the line number.
- `[calibration]` is never written to the board: only `lykboard-calib calibrate` (or the page's Calibrate) does that.
  `apply` says how many keys differ.
- Not in the file (use the CLI): keymaps and layers, stroke settings, depth binds, LEDs, knobs.

## Where files live

- The page downloads `lykboard-config-<YYYYMMDD-HHMMSS>.toml` into your browser's download folder.
- `lykboard-calib config pull` takes the newest such file from the XDG download folder (`xdg-user-dir DOWNLOAD`, else
  `~/Downloads`; `--dir` overrides), checks it, prints what changes on the board, asks `y` (or `--yes`), applies it
  (RAM only; `--save` keeps it in flash and makes the active slot the boot slot), then moves it to
  `$XDG_CONFIG_HOME/lykboard/config.toml` (default `~/.config/lykboard/config.toml`); the file there before becomes
  `config.toml.prev`. Nothing is created until you run it.
- Before applying, `pull` and `apply` compare the board with that saved `config.toml`; if the board has changes that
  are not in it (someone used `profile set`), they are listed under "WARNING" and you are asked before they are
  overwritten. There is no merge.
