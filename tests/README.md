# Tests

Regression tests for the design files. Standard library `unittest` only (nothing installed); `pytest tests` should also work (pytest is not installed on the dev machine, so this was not tried).
Tests that need an optional tool (pcbnew, numpy, node, the CAD venv, kicad-cli, cargo) skip with a message when it is missing.

| Command | What | Time |
|---|---|---|
| `make test` | 181 tests (8 skip: 4 need `STENO_SLOW=1`, 4 need `make cad` output; 5 expected failures = open board findings): unit + consistency + CAD report + interference negative control | about 170 s |
| `make test-all` | the above plus `check_all.sh`, `make cad` (full rebuild and the 58-row geometry report: 49 PASS, 3 WARN, 6 INFO today), firmware `cargo test` (200 tests today) | many minutes |

## What is covered

| File | Checks |
|---|---|
| `test_diffpair.py` | field solver (closed form, trends in gap / width / er / mask), `usb_pair.json` cache plausibility |
| `test_layout.py` | `pcb/layout.json`: 76 keys, unique ids, pitch 19.29 / cap 18.29 and every grid key on the pitch grid, no overlapping caps, `export-layout.js` on `layout.html` reproduces the committed JSON, board switch footprints = layout keys |
| `test_artifacts.py` | plate: 76 windows on the switches, 21 standoff holes = board holes = `generate.py` = CAD; BOM: part numbers, refs = board, footprints; `libhmk-analog.json` vs `generate.py` pin map, MCU pad nets, matrix vs board mux nets, 4/3/3 ADC balance; `cad/params.json` vs `cad/src/model.py` and the board outline |
| `test_jlc_assembly.py` | JLCPCB BOM / CPL (`make_jlc_assembly.py`): JLC's headers, every populated part once and nothing else (no DNP, switches, holes, test pads), coordinate and rotation convention against pcbnew, `--exclude` / `--basic-only`, the parts snapshot `pcb/jlc_parts.json` covers the BOM; offline |
| `test_interference.py` | reads `cad/out/check-report.txt` (any `FAIL` fails, at least 45 PASS rows (49 today), named interference checks present); negative control: a deliberately overlapping synthetic part is caught, contact and a pin in its hole are not |
| `test_fab_spec.py` | the manufacturing copper spec (`pcb/fab_spec.json`, `check_spec.py`): synthetic boards with copper far too close, a track too narrow, a via with too little ring, copper at the board edge and a via hole near a track are all reported (negative controls), a clean board and the boundary value pass, the MCU courtyard exception is limited to the courtyard, the spec is sourced and stricter than the fab minimums, and the routed board has zero violations |
| `test_silk.py` | silkscreen (`silk.py`, the fab's Legend limits: text >= 1.0 mm, stroke >= 0.15 mm): the real board passes its own check, all 76 keys have exactly one name label, every chip keeps its reference, at most 8 passives unlabelled, no top silk; negative controls: text 0.8 mm high, a 0.10 mm stroke, a label on a pad, a missing key label, a label on the board edge, a J2 leader on the wrong pad and a missing pin-1 dot are each caught, and the layout step repairs them |
| `test_3d_models.py` | KiCad 3D models: every `${KIPRJMOD}/3d/` model the board points at exists, all 76 switches carry housing + stem + cap and all 22 standoffs their model, every file has colours, cap / stem heights are the CAD's; the showcase copy has PLATE / CASE / HARDWARE, drops the standoffs' own models and leaves the real board byte-identical |
| `test_pcb_pads.py` | MCU pins vs nets (USB, FS+ / FS- pads TP13 / TP14, UART TP15 / TP16), BOOT0 / NRST / SWD pads exist, `check_tht_tops.py` passes and (negative control) fails without its exception |
| `test_pcb_connectivity.py` | `check_connectivity.py`: 0 unrouted connections, 0 dangling track ends, 0 stub vias (connected on < 2 layers), 0 floating zone pieces on the real board; negative controls (synthetic boards): an open net, a stub track, a one-layer via and an empty zone piece are each reported |
| `test_pcb_parity.py` | `check_parity.py`: the netlist `kicad-cli` exports from the schematic equals the board (409 components, 1220 pins, 0 differences); negative controls on a copy of the real board: a wrong net, a lost net, a missing / extra footprint and a swapped footprint are reported |
| `test_pcb_mfg.py` | `check_mfg.py` and the `mfg` limits of `fab_spec.json` (JLCPCB capability page): drill range (plated >= 0.15, unplated >= 0.5, < 6.3 mm) and <= 10 tools, 9 plated-hole rings >= 0.15 mm, solder-mask web >= 0.13 mm (KiCad DRC at that web), no doubled segment, 1 closed outline, Gerber + drill export whose drill hits equal the holes of the board (1166 today), no solid through-hole pad (J1 shield excepted); pinned known findings and 3 `expectedFailure`s (acid traps, via holes in pads, solid SMD pads); negative controls for every rule |
| `test_pcb_via_pad.py` | `check_via_pad.py`: every via ring >= 0.15 mm from every SMD pad (explicit exceptions only, none stale); negative controls, and `via_off_pads.py` moves an offending via out and keeps it joined |
| `test_pcb_power.py` | `check_power.py`: IPC-2221 formulas (1 A = 0.30 mm), a solved resistor network of the real copper (ohm's-law negative controls: 49.1 mV for 100 mm x 0.1 mm at 0.1 A), VBUS widths for 0.5 A, +3V3A drop to the farthest sensor 0.42 mV < 10 mV, +3V3 drop to the MCU 30.3 mV < 33 mV, 76 sensor stages (100n / 2.2k / 22n), MCU supply caps within 5 mm (3 pins are an `expectedFailure`) |
| `test_pcb_si.py` | `check_si.py` + `check_usb.py`: analog nets beside noisy nets (5 mm limit, 4 known victims pinned, 1 `expectedFailure`), crystal keep-out, GND / +3V3A reference under every analog track, USB mismatch <= 0.15 mm and unbroken plane; synthetic negative controls for each |
| `test_slow.py` (slow) | `pcb/tools/check_all.sh`, `cargo test` of the host crates in `firmware/` (build dir `~/.cache/steno-fw-target`); the CAD rebuild is `test_interference.FullCadCheck` |

`make cad` regenerates the report that `test_interference.py` reads (`cad/out/` is not committed), so run it first on a fresh checkout.

Five tests are `expectedFailure` on purpose: each is an open board finding with its measured value in the docstring (acid traps, via holes in pads, solid SMD pads, MCU supply caps > 5 mm, analog lanes beside select lines); known findings are pinned by `pcb/audit_known.json` so a new one fails.
