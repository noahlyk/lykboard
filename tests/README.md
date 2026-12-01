# Tests

Regression tests for the design files. Standard library `unittest` only (nothing installed); `pytest tests` should also work (pytest is not installed on the dev machine, so this was not tried).
Tests that need an optional tool (pcbnew, numpy, node, the CAD venv, kicad-cli, cargo) skip with a message when it is missing.

| Command | What | Time |
|---|---|---|
| `make test` | 81 tests (4 of them skip unless `STENO_SLOW=1`): unit + consistency + CAD report + interference negative control | about 60 s |
| `make test-all` | the above plus `check_all.sh`, `make cad` (full rebuild and the 58-row geometry report: 49 PASS, 3 WARN, 6 INFO today), firmware `cargo test` (200 tests today) | many minutes |

## What is covered

| File | Checks |
|---|---|
| `test_diffpair.py` | field solver (closed form, trends in gap / width / er / mask), `usb_pair.json` cache plausibility |
| `test_layout.py` | `pcb/layout.json`: 76 keys, unique ids, pitch 19.29 / cap 18.29 and every grid key on the pitch grid, no overlapping caps, `export-layout.js` on `layout.html` reproduces the committed JSON, board switch footprints = layout keys |
| `test_artifacts.py` | plate: 76 windows on the switches, 21 standoff holes = board holes = `generate.py` = CAD; BOM: part numbers, refs = board, footprints; `libhmk-analog.json` vs `generate.py` pin map, MCU pad nets, matrix vs board mux nets, 4/3/3 ADC balance; `cad/params.json` vs `cad/src/model.py` and the board outline |
| `test_interference.py` | reads `cad/out/check-report.txt` (any `FAIL` fails, at least 45 PASS rows (49 today), named interference checks present); negative control: a deliberately overlapping synthetic part is caught, contact and a pin in its hole are not |
| `test_fab_spec.py` | the manufacturing copper spec (`pcb/fab_spec.json`, `check_spec.py`): synthetic boards with copper far too close, a track too narrow, a via with too little ring, copper at the board edge and a via hole near a track are all reported (negative controls), a clean board and the boundary value pass, the MCU courtyard exception is limited to the courtyard, the spec is sourced and stricter than the fab minimums, and the routed board has zero violations |
| `test_silk.py` | silkscreen (`silk.py`, the fab's Legend limits: text >= 1.0 mm, stroke >= 0.15 mm): the real board passes its own check, all 76 keys have exactly one name label, every chip keeps its reference, at most 8 passives unlabelled, no top silk; negative controls: text 0.8 mm high, a 0.10 mm stroke, a label on a pad, a missing key label and a label on the board edge are each caught, and the layout step repairs them |
| `test_3d_models.py` | KiCad 3D models: every `${KIPRJMOD}/3d/` model the board points at exists, all 76 switches carry housing + stem + cap and all 22 standoffs their model, every file has colours, cap / stem heights are the CAD's; the showcase copy has PLATE / CASE / HARDWARE, drops the standoffs' own models and leaves the real board byte-identical |
| `test_pcb_pads.py` | MCU pins vs nets (USB, FS+ / FS- pads TP13 / TP14, UART TP15 / TP16), BOOT0 / NRST / SWD pads exist, `check_tht_tops.py` passes and (negative control) fails without its exception |
| `test_slow.py` (slow) | `pcb/tools/check_all.sh`, `cargo test` of the host crates in `firmware/` (build dir `~/.cache/steno-fw-target`); the CAD rebuild is `test_interference.FullCadCheck` |

`make cad` regenerates the report that `test_interference.py` reads (`cad/out/` is not committed), so run it first on a fresh checkout.

No test is an expected failure at present.
