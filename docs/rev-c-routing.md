# Rev C: routing handoff

Delete this note when the polish below is done.

## State

- Routed: DRC 0 violations (silk included), 0 unconnected; parity, power, LEDs, BOM, silk checks pass.
- `make check` / `make test` do not pass yet. Open:
  - `check_routing.py`: joint / jog / 90 degree counts above the limits, and via count / total length above main's limits
    (new hardware; the limits were not changed).
  - `check_si.py`: one MUXn_OUT runs more than 5 mm beside MUX_S0 / SCAN_STROBE.
  - `check_trespass.py`, `check_via_pad.py`, `check_bottom.py` findings; `check_mfg.py` one acid trap.
  - `check_tht_tops.py`: J800 (THT, not fitted) pad 1 is under SW69.
- Not regenerated: order lists (`docs/order`), fabpack, CAD.
- Router: scratch PathFinder in `~/.cache/tmp/wl/pf/` (`pf.cpp`, `route.py`, `cfg.json`); `s/build.sh` + `s/draw.py` +
  `s/fan.py` make its input from main's board.
