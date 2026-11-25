# HANDOFF: steno-board PCB (phase 3: routing, PARTIAL)

Read this first, then `PLAN.md`, `BUILD-REPORT.md` (current facts and sources), `research.md`, `../firmware/research.md` (why AT32F405 + libhmk). Work only under `/home/fib/code/noahlyk/steno-board/pcb/`. Do not touch `../layout/` or `layout.json` by hand. No sudo, no system installs (python venv under `~/.cache` is fine), nothing ordered or paid, no commits or pushes (the main session commits). `nice -n 10`, at most 4 threads, scratch in `$CLAUDE_JOB_DIR/tmp` or `~/.cache` (never `/tmp`), delete scratch and `*.lck` files when done.

## 1. Goal
One-piece 76-key ortholinear analog magnetic keyboard PCB, KiCad 10.0.8. 18 mm pitch, 240 x 125 mm board, 4 thumb keys tilted +-20 degrees. One TMR sensor per key, muxes into the MCU ADC, 8 kHz USB HS, NKRO, USB-C, black mask. **Current decisions (user, via coordinator):** MCU AT32F405RCT7 (libhmk firmware); **whole board hand-soldered** by the user (no factory assembly): every part on the bottom, switches only on top, leaded packages, 0805 (0603 min) passives; LEDs are DNP footprints for now; 4-layer 1.2 mm (user is being asked about 2-layer); no routing yet.

## 2. Phase 3 brief (coordinator, condensed)
Fully routed board (DRC: 0 unconnected, only the known library/silk warnings), regenerable: `tools/route.py` after `generate.py` scripts the regular parts (76 sensor lines in channels, mux select bus, plane vias, USB HS pair 0.27/0.15 length-matched, no stubs, over GND), Freerouting (scripted DSN -> CLI -> SES) only for the rest with scripted copper fixed; analog lines away from select bus/crystal/USB, GND continuity; `tools/check_usb.py`; renders; docs.

**Status: PARTIAL, stopped at the session usage limit.** Done and tested: generator changes for routing, per-key local wiring, USB pair, select bus, 9 of 10 mux outputs. Written but NOT yet run to completion: sense lines, power nets, fan-out vias, LED_5V, Freerouting, final fill. Renders were NOT regenerated (the ones in `kicad/renders/` are from phase 2 and out of date).

## 3. State of files (uncommitted, on top of `f08fb4f`)
- `tools/generate.py` changed for routing (placement of keys untouched; `layout.json` untouched):
  - planes: **In1 and In2 both solid GND** (no +3V3A plane, no island), **F.Cu = +3V3A pour** (was LED_5V) outside the MCU/USB corner and the left rim; LED_5V is now traces.
  - per-key passive order Cflt -6.4 / Rflt -3.2 / Cdec 0 / LED R +3.2 (was Cdec/Rflt/Cflt/LED R at -3.2/0/3.2/6.4); Cflt pads swapped (SENSE bottom), LED R pads swapped (LEDA top, LED_5V bottom). `check_bottom.py` still 0 hits.
  - key -> mux: 24 keys right of x 162 (cols 10-13) on U208-U210, the other 52 on U201-U207 (8,8,8,7,7,7,7; spares = Y7 of U204-U207 to GND). `libhmk-analog.json`/`netlist.md` regenerated from it.
  - left mux pitch 10.0 (was 10.5); USB corner: U303 rot 180 at (221, 111), R330 (218.4, 108.6) rot 0, C322 (217.45, 113.3); MCU west: C324 (201.4, 108.6) rot -90, C326 (192.3, 113.85) rot 180, crystal Y1 (196.9, 116.2) with pad 1 = HEXT_OUT / pad 3 = HEXT_IN (non-polar), C327 (198.4, 119.6) rot 90, C328 (193.2, 115.5) rot 180, C323 (194.6, 120.6), R331 (191.0, 118.4) rot 90; SWD J2 (186, 109.6); TP1/TP2 east of the MCU (219.6, 118.0)/(218.2, 119.6), TP3/TP4 north-west (196.0/193.6, 107.6).
  - netclass vias 0.6/0.3 (board min drill is 0.3).
- New `tools/route.py` (stages 1-5, see its docstring), `tools/gridroute.py` (A* grid router, 0.25 mm grid, clearance 0.15), `tools/check_usb.py`.
- `kicad/`: regenerated + partially routed `steno.kicad_pcb`, `drc-report.txt`, `erc-report.txt`; `renders/` stale.

## 4. What route.py does now (default run, ~12 s)
1. Per-key local wiring as fixed key-local geometry (rotates with thumbs): VCC->Cdec, VOUT->2.2k round the west side, SENSE node, LEDA, one GND via per GND pad, one +3V3A via per key; LED_5V B.Cu row buses (rows 1-5) + F.Cu spine on the left rim.
2. USB pair fixed geometry (B.Cu over In2 GND, flow-through the ESD pads, one via on D+ to cross D-, D+ into A6 on F.Cu, 45-degree bump on D- for matching).
3a. Select bus: fixed snake through each mux group (trunk y 105.1-106.0 above the muxes, dive between pad rows, out through pins 9-11), left->right link along the bottom edge under the thumbs, right group -> MCU pins 9-11 along a cleared corridor (y 111.95-112.95). B.Cu only.
3b. Mux outputs by the grid router (analog cost map, F.Cu preferred, penalties near digital copper / crystal / USB corner): 9 of 10 routed, **MUX7_OUT -> U300.26 fails**.
Then it fills zones and saves. `--full` runs the untested rest: 3c sense lines (longest first), 3d VBUS/+3V3/LED_GATE trees, 3e +3V3A in the MCU corner, 3f GND/+3V3A fan-out vias, 3g LED_5V, 4 Freerouting (`-mp 40 -mt 4`, inner layers marked power, all scripted copper locked = `(type fix)`), 5 fill with island removal, ratsnest print. **The one `--full` attempt was stopped after >5 min in 3c** (a failing A* search can expand 4 M states; add a per-net progress log and a lower `limit` first).

## 5. Commands and last output
```
cd /home/fib/code/noahlyk/steno-board/pcb
nice -n 10 python3 tools/generate.py && nice -n 10 python3 tools/route.py        # partial, tested
nice -n 10 python3 tools/route.py --full          # whole pipeline, NOT yet run to the end
cd kicad && nice -n 10 kicad-cli pcb drc --severity-all -o drc-report.txt steno.kicad_pcb
nice -n 10 kicad-cli sch erc --severity-all -o erc-report.txt steno.kicad_sch
cd .. && python3 tools/check_bottom.py && python3 tools/check_usb.py [--solve]
find kicad -name '*.lck' -delete
```
Last results (default run): **ratsnest 271 unrouted** (pcbnew); DRC: unconnected_items 271, via_dangling 77 (76 per-key +3V3A vias + the ESD VBUS via: the F.Cu +3V3A pour has no feed yet, so island removal drops it), track_dangling 3 (select-bus snake start ends at U201, harmless stubs of 2-4 mm; trim later), silk_edge_clearance 2 (USB-C overhang, known); no clearance/short/courtyard errors. ERC 0. check_bottom 0 hits. check_usb: widths 0.27 ok, D+ = D- = 17.406 mm (mismatch 0.000), stubs only the A->B receptacle jumpers (1.60 mm), **2 FAILs**: coupled gap 0.23 mm in the 2 mm MCU exit (pins are 0.5 mm pitch; expected, tighten or accept), and 12 of 90 sample points not over filled In1/In2 GND (likely the via/pad antipads at the D+ via and the connector pins; not yet inspected).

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
1. Make 3c (sense lines) finish: log per net, `limit` ~1.5 M, then look at which nets fail; if channels clog, try shortest-first or rip-up. Ideas tested in thought only: F.Cu vertical / B.Cu horizontal channels with LED_5V buses on top of each B.Cu channel.
2. Fix MUX7_OUT (MCU north pins are 0.5 mm pitch under the row-6 key at x 207: escape inward under the MCU body to vias, F.Cu above).
3. Run `--full`; check that the +3V3A pour is fed (FB1 via) and stays one piece (via_dangling must go to 0), then Freerouting for the MCU corner (crystal, SWD, NRST, BOOT0, FS pads, CC1/CC2, decoupling). Iterate DRC to 0 unconnected; report the pcbnew ratsnest.
4. Inspect the check_usb reference-plane FAIL points; decide on the MCU-exit gap.
5. Regenerate renders (top, bottom, per-layer) and look at them; update BUILD-REPORT "Routing".
6. Then the old list: Gateron drawing -> placeholders (re-run generate + route), 2- vs 4-layer decision (the router assumes 4 layers), JLC impedance check, gerbers. No commits by agents.
