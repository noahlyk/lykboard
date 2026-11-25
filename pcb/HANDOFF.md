# HANDOFF: steno-board PCB (phase 2: datasheet pin maps, AT32F405, hand assembly, schematic, planes)

Read this first, then `PLAN.md`, `BUILD-REPORT.md` (current facts and sources), `research.md`, `../firmware/research.md` (why AT32F405 + libhmk). Work only under `/home/fib/code/noahlyk/steno-board/pcb/`. Do not touch `../layout/` or `layout.json` by hand. No sudo, no system installs (python venv under `~/.cache` is fine), nothing ordered or paid, no commits or pushes (the main session commits). `nice -n 10`, at most 4 threads, scratch in `$CLAUDE_JOB_DIR/tmp` or `~/.cache` (never `/tmp`), delete scratch and `*.lck` files when done.

## 1. Goal
One-piece 76-key ortholinear analog magnetic keyboard PCB, KiCad 10.0.8. 18 mm pitch, 240 x 125 mm board, 4 thumb keys tilted +-20 degrees. One TMR sensor per key, muxes into the MCU ADC, 8 kHz USB HS, NKRO, USB-C, black mask. **Current decisions (user, via coordinator):** MCU AT32F405RCT7 (libhmk firmware); **whole board hand-soldered** by the user (no factory assembly): every part on the bottom, switches only on top, leaded packages, 0805 (0603 min) passives; LEDs are DNP footprints for now; 4-layer 1.2 mm (user is being asked about 2-layer); no routing yet.

## 2. Phase 2 brief (coordinator, condensed)
Steps 1, 2, 3, 5, 6 of the old section 9: datasheet pin facts with sources; MCU pin map and power/USB/HSE/ADC/select/LED_GATE nets; mux and sensor pinouts from datasheets; a real schematic that passes `kicad-cli sch erc`; GND/power planes with a separate LED_5V region; USB class from a stated stackup; DRC. Mid-task changes, in order: (a) 1.2 mm stackup and a single thickness parameter, with the sensor-distance evidence; (b) switch MCU to AT32F405 following libhmk's LE75HE board, scan faster than 125 us, SWD header, FS USB pads, BOOT0, 12 MHz crystal, timer pin for LED_GATE, check stock; (c) all SMD parts on the bottom, reverse-mount LEDs through holes, check bottom parts vs switch keep-out; (d) LEDs DNP, cost focus; (e) **no factory assembly**: hand-solder rules (no QFN/0402, SOIC over TSSOP, extended MCU toes, hand-solderable USB-C, parts list with joint counts, stencil advice). Out of scope: routing, the real switch footprint, ordering, sensors on top.

**Status: all done.** Uncommitted; see section 3.

## 3. State of files
Last commit `06dc46c` (phase 1b). Changed since, uncommitted:
- `tools/generate.py` (rewritten for AT32F405, SOIC muxes, hand-solder footprints, bottom-only placement, reverse-mount LED, planes, stackup, project libs, BOM, libhmk table, schematic call).
- New tools: `tools/schematic.py` (schematic + symbol lib writer), `tools/diffpair.py` (2D field solver for the USB pair), `tools/check_bottom.py` (bottom parts vs switch through-holes).
- `kicad/`: `steno.kicad_pcb`, `steno.kicad_pro`, `steno.kicad_dru` (LED window rule), `steno.kicad_sch`, `steno.kicad_sym`, `sym-lib-table`, `fp-lib-table`, `steno_fp.pretty/` (switch placeholder, reverse-mount LED, standoff, hand-solder LQFP-64), `netlist.md`, `bom.csv`, `libhmk-analog.json`, `drc-report.txt`, `erc-report.txt`, `renders/` (top.png, bottom.png, top-layers, bottom-and-courtyards, in2-planes as .svg + .png).
- `BUILD-REPORT.md`, `HANDOFF.md` rewritten; `PLAN.md` "Settled" updated. `research.md` unchanged (historical; BUILD-REPORT supersedes its MCU/mux picks).
Scratch (`$CLAUDE_JOB_DIR/tmp`: datasheets, LE75HE/libhmk clones) deleted.

## 4. generate.py structure
`python3 tools/generate.py` (system python with `pcbnew`) prints `wrote ... keys 76 nets 261 parts 508 mcu rot 0`. All parameters at the top:

| name | value | meaning / status |
|---|---|---|
| `SWITCH` | 14 mm plate, pegs (+-5, 0) 1.6 mm NPTH, 17 mm courtyard | PLACEHOLDER (Gateron drawing unknown); also carries the LED window NPTH |
| `SENSOR_OFFSET`, `SENSOR_PINS` | (0,0); 1 VCC, 2 VOUT, 3 GND | offset PLACEHOLDER; pins VERIFIED (MDT v1.1.3) |
| `PASSIVE_ROW_DY`, `PASSIVE_DX`, `LED_R_DX` | 4.2; -3.2/0/3.2; 6.4 | per-key 0805 row under each sensor (bottom) |
| `LED_POPULATED` | False | LEDs, LED resistors, Q1/R400/C400 DNP and out of `bom.csv` |
| `LED_OFFSET`, `LED_PAD`, `LED_PAD_DX`, `LED_HOLE` | (0,-6); 1.5x2.3; 1.8; 2.05x1.8 | LTW-C230DS reverse-mount (datasheet pads); offset PLACEHOLDER |
| `BOARD_THICKNESS`, `STACKUP`, `COPPER_LAYERS` | 1.2; JLC04121H-7628; 4 | `COPPER_LAYERS=2` env var works as an experiment |
| `USB_PAIR_WIDTH/GAP` | 0.27 / 0.15 | 89.6 ohm by `tools/diffpair.py` |
| `MCU_*`, `MUX_INPUT_PINS`, `MUX_SELECT_PINS`, `MCU_PINS` | AT32F405RCT7 at (209.5, 113.2), rot 0, bottom | pins VERIFIED (Artery DS v2.02 + LE75HE) |
| `MCU_TOE_EXTRA` | 0.5 | pads lengthened for drag soldering; saved as `steno_fp:LQFP-64_10x10mm_P0.5mm_HandSolder` |
| `MUX_*` | 10 x SN74LV4051ADR SOIC-16, 7 left + 3 right in the bottom band | pinout VERIFIED (TI SCLS428K) |
| `MCU_SUPPORT`, `XTAL_*` | explicit 0603 positions left/right of the MCU; 12 MHz 3225 + 2 x 30 pF | values from AT32 DS |
| `POWER_PARTS`, `LED_SUPPLY_PARTS` | ME6211 LDO, ferrite, caps; Q1 block; middle free zone above the thumbs | |
| `USB_FOOTPRINT`, `USB_EDGE_FROM_A_ROW` | GCT USB4085 (all THT), 6.1 | front set by the footprint's "PCB Edge" mark |
| `SWD_*`, `BOOT_POS`, `TEST_PADS` | 2x5 1.27 SMD header, TS-1187A button, 4 pads | SWD pinout UNVERIFIED (ARM standard from memory) |
| `LCSC` | supplier numbers per (value, footprint) | feeds `kicad/bom.csv` |

Key pieces: `local()` key-local -> key-area coords; `place()` adds then flips (flip before add segfaults) and sets orientation (negated: pcbnew is CCW); `add()` loads + places + registers for the schematic + connects pads; `register()/conn()` build `parts` (for `schematic.write`) and `netlist`; key -> mux: keys sorted left to right in groups of 8, channel by y; `matrix[input][select]` written to `libhmk-analog.json`. Zones are created with island removal off and filled with `ZONE_FILLER`. Stackup is patched into the saved file as text (python cannot edit it). Generated footprints are written to `steno_fp.pretty` via `PCB_IO_MGR.FindPlugin(KICAD_SEXP).FootprintSave` (the plain `pcbnew.FootprintSave` returned None here). UUIDs change on every save.

## 5. Commands and last output
```
cd /home/fib/code/noahlyk/steno-board/pcb
nice -n 10 python3 tools/generate.py
cd kicad
nice -n 10 kicad-cli pcb drc --severity-all -o drc-report.txt steno.kicad_pcb
nice -n 10 kicad-cli sch erc --severity-all -o erc-report.txt steno.kicad_sch
python3 -c "import pcbnew;b=pcbnew.LoadBoard('steno.kicad_pcb');c=b.GetConnectivity();c.RecalculateRatsnest();print(c.GetUnconnectedCount(False))"
cd .. && nice -n 10 python3 tools/check_bottom.py          # optional margin arg, default 0.5 mm
nice -n 10 python3 tools/diffpair.py --w 0.27 --s 0.15     # ~1 min per 5 um solve
# renders: see BUILD-REPORT; same kicad-cli render / export svg commands as phase 1, plus In2.Cu
find kicad -name '*.lck' -delete                           # LoadBoard leaves lock files
```
Last results: DRC unconnected_items 499 (cap; ratsnest **1023**), isolated_copper 2 (warning, planes without vias), silk_edge_clearance 2 (warning, USB-C overhang); nothing else. ERC **0**. check_bottom **0 hits** (380 at 3 mm, so the check works). 2-layer variant: same DRC minus the planes (tested in scratch).

## 6. Placeholders and UNVERIFIED facts
| item | status | what settles it |
|---|---|---|
| Switch footprint, pegs, plate opening; `SENSOR_OFFSET`; `LED_OFFSET` | PLACEHOLDER | Gateron LP Magnetic Jade drawing (sheet likely KS-33C-003) or measured samples; then re-run DRC and `check_bottom.py` |
| Field gain from 1.2 vs 1.6 mm | illustration only (~1.5x at z = 3 mm, dipole) | bench test: switch + TMR2617 breakout |
| 3 us mux settle (`analog.delay`) and 91 us scan | arithmetic from datasheets, ~1 us IRQ overhead estimated | scope `SCAN_STROBE` (PB9, TP3) |
| JLC 1.2 mm 4-layer layer values; 90 ohm pair | third-party mirror of JLC API; own field solve | JLC impedance calculator / order page |
| SWD header pinout, AO3401A pinout, USBLC6 pinout | from memory / KiCad symbol | the datasheets |
| USB4085 overhang (6.1 mm from A row) | KiCad footprint fab mark | GCT drawing USB4085.pdf |
| TMR2617 price and availability | not at LCSC; ~$1.3 estimate | MDT / Digi-Key quote |
| AT32 HS PHY current; LED Vf at 1 mA | not stated / not read | measure |
| Bootloader over HS | DS Table 5 says yes, Giris says no | try it on the first board (FS pads are the fallback) |

## 7. What did not work / lessons
- ST's site times out for curl and WebFetch; the F723 datasheet came from a mirror (Rev 6), ST's pin data from GitHub. Artery's download URL returns HTML to curl; the LCSC mirror works. LCSC search API is blocked (Akamai); the JLC parts API (`jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList`, POST JSON keyword) works and gives LCSC numbers, stock, prices and datasheet links.
- KiCad compares a through-hole-ish placeholder's top courtyard with parts on the same side only; the earlier "overlaps" with the power block were parts accidentally left on F. Cross-side checks need `check_bottom.py`.
- Custom DRC rule conditions: `A.Parent.Value` is not accepted; `A.memberOfFootprint('D*')` works.
- An LED window inside the LED's own courtyard gives `npth_inside_courtyard`; fixed by putting the window in the switch footprint and splitting the LED courtyard per pad. Rotated keys needed a 0.025 mm narrower window to avoid a rounding overlap.
- `FOOTPRINT.Duplicate()` returns a bare `BOARD_ITEM` in python; build library copies from the builder functions instead.
- The old generator had two LDO outputs tied through the ferrite; the old recalled F7 ADC pins were F4 numbers; the old sensor pin map (DRV5056 order) was wrong. All fixed.

## 8. Open decisions for the user
1. 2-layer vs 4-layer (coordinator is asking): 2-layer breaks USB HS impedance and the ground under the analog lines (BUILD-REPORT section 4).
2. Routing method: interactive KiCad, or Freerouting (needs Java, not approved).
3. LEDs later? Footprints and holes are ready; `LED_POPULATED = True`.
4. Stencil + reflow (recommended) vs iron only; a 240 x 125 mm board needs a large hotplate, hot air or an oven.
5. Order samples (switches, TMR2617, DRV5056 fallback) to settle the placeholders. Nothing is ordered by agents.
6. Standoffs: still no top-edge or corner holes.

## 9. Next steps (in order)
1. Get the Gateron drawing / measure samples; update `SWITCH`, `SENSOR_OFFSET`, `LED_OFFSET`. Verify: DRC clean except unrouted, `check_bottom.py` 0 hits, renders by eye.
2. Decide 2- vs 4-layer; if 2, redo the USB pair (coplanar with ground) and analog grounding before routing.
3. Route (KiCad interactive, or Freerouting after the user approves Java). Priorities: USB pair 0.27/0.15 on B.Cu over the In2 GND island with no stubs; vias from planes to every power/GND pad; 4.7 nF/2.2 k close to each sensor; select bus and mux outputs over unbroken In1 GND. LED_5V: keep routable, no effort while DNP. Verify: DRC 0 unconnected; isolated-copper warnings disappear.
4. Firmware handoff: `kicad/libhmk-analog.json` is the `analog.mux` block; set `analog.delay` 3, `hse_value` 12000000, `usb.port` "hs", driver `at32f405xx`.
5. Before ordering: JLC impedance calculator for the pair, gerbers/drill, a parts cart from `kicad/bom.csv` (check stock: AT32 163, SN74LV4051ADR 228 on 2026-11-25), stencil quote. User approves; agents do not order.
6. Update BUILD-REPORT.md after each step; keep UNVERIFIED flags; conventional commit prefixes; no commits by agents.
