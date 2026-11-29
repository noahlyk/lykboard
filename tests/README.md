# Tests

Regression tests for the design files. Standard library `unittest` only (nothing installed); `pytest tests` also works if you have it.
Tests that need an optional tool (pcbnew, numpy, node, the CAD venv, kicad-cli, cargo) skip with a message when it is missing.

| Command | What | Time |
|---|---|---|
| `make test` | unit + consistency + CAD report + interference negative control | about 30 s |
| `make test-all` | the above plus `check_all.sh`, `make cad` (full rebuild and 45+ geometry checks), firmware `cargo test` | many minutes |

## What is covered

| File | Checks |
|---|---|
| `test_diffpair.py` | field solver (closed form, trends in gap / width / er / mask), `usb_pair.json` cache plausibility |
| `test_layout.py` | `pcb/layout.json`: 76 keys, unique ids, pitch 19.29 / cap 18.29 and every grid key on the pitch grid, no overlapping caps, `export-layout.js` on `layout.html` reproduces the committed JSON, board switch footprints = layout keys |
| `test_artifacts.py` | plate: 76 windows on the switches, 21 standoff holes = board holes = `generate.py` = CAD; BOM: part numbers, refs = board, footprints; `libhmk-analog.json` vs `generate.py` pin map, MCU pad nets, matrix vs board mux nets, 4/3/3 ADC balance; `cad/params.json` vs `cad/src/model.py` and the board outline |
| `test_interference.py` | reads `cad/out/check-report.txt` (any `FAIL` fails, 45+ PASS rows, named interference checks present); negative control: a deliberately overlapping synthetic part is caught, contact and a pin in its hole are not |
| `test_slow.py` | `pcb/tools/check_all.sh`, `cargo test` in `firmware/` (build dir `~/.cache/steno-fw-target`) |

`make cad` regenerates the report that `test_interference.py` reads (`cad/out/` is not committed), so run it first on a fresh checkout.

## Known failing check

`test_artifacts.KeyTable.test_matrix_numbers_are_layout_json_order` is an `expectedFailure`: `generate.py` numbers the keys in its own sorted order (row, x, y) but the firmware reads them in `layout.json` order. They differ for 10 keys. When that is fixed the test reports an unexpected success: delete the decorator.
