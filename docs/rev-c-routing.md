# Rev C: routing handoff

Delete this note when rev C is routed.

## State

- Placement is done and committed in `pcb/kicad/steno.kicad_pcb`. **The board is not routed**: the wireless nets are open
  and copper that sat under new pads is taken up (list below). `make check` and `make test` were not run on it and will
  fail until it is routed.
- Silk is laid out by `pcb/tools/silk.py`; its check now fails on silk over pads, holes and LED cut-outs, and on a board
  label under a part. One problem left: key label `R1C6` found no free spot.
- The schematic, netlist and BOM in `pcb/kicad/` are **not regenerated** yet.
- Thermistor removed (owner): R702 10 k, TS to GND.

## Rebuilding the board from `main`

Scratch scripts, not in git: `~/.cache/tmp/wl/s/`.

1. `build.sh`: take the board of 93df493, `prep.py` (cut VBUS where U301 leaves it), `generate.py`, `tools/add_parts.py
   --keep C311,C315 --renet --apply-moves`, `merge2.py` (In2 zone to +3V3S, antenna keep-out), `rip.py`. Result
   `ripped.kicad_pcb`. C311 / C315 differ between generator and board (hand repair): the board wins.
2. `draw.py` + `fan.py`: hand stubs out of the charger pins (0 clearance problems). `go.py`: SYS, VBUS, VBAT_CELL at
   0.5 mm route cleanly. `man.py`: PWR_SENSE escape, which moves a short piece of +3V3.
3. Routers: `rs.py` (the Rust router, everything locked except older digital copper at x 103..128, y 88..118) and
   `nego.py` (`rt.py` + `astar.c`, 45 degree maze router with rip-up).

## Where routing stands

Power from the charger is fine. The signals out of the F723 do not close: best runs leave 8 to 20 nets open
(RADIO_*, CHG_*, PGOOD_N, PWR_*, CC*_SENSE, VBAT, +3V3 / BOOT0 pieces). The LQFP surroundings are full, and neither
router converged with only local rip-up. Options, in the order to try:

1. Drop `CHG_EN1`, `CHG_EN2`, `CC1_SENSE`, `CC2_SENSE` (4 long nets, R711 / R712): input stays at 500 mA from
   resistors. Costs the 700 mA input mode: **owner's decision**.
2. Move the slow status signals (CHG_N, PGOOD_N, SENS_OFF) to F723 pins on the side they leave from.
3. Widen the rip-up area and let the Rust router run longer, then clean the joints.

PE2 to PE6 are boxed in, so the radio signals moved to PB9, PB6, PD7, PD4, PD3 (`docs/wireless.md` 9.2).

## Still to do after routing

- `check_power.py`, `check_si.py`, `check_routing.py` (`PLANES`) and the clean-up tools still treat `+3V3A` as the sensor
  rail; it is `+3V3S` now, and `+3V3A` is a routed net (R333 to the F723).
- GND via at Q700 pad 1 (LED_EN passes under it).
- Router tests (`cargo test` in `pcb/router`) were not run after the `skip_nets` change.
- Regenerate schematic / netlist / BOM, order lists, then `make check`, `TMPDIR=~/.cache/tmp make test`.
