# HANDOFF: steno-board PCB (phase 1 + phase 1b)

Read this first, then `PLAN.md`, `research.md`, `BUILD-REPORT.md`. Work only under `/home/fib/code/noahlyk/steno-board/pcb/`. Do not touch `../layout.html`. No sudo, no system installs (a python venv under `~/.cache` is fine), nothing ordered or paid, no pushes. Use `nice -n 10`, at most 4 threads, scratch in `$CLAUDE_JOB_DIR/tmp` or `~/.cache` (never `/tmp`), delete scratch when done.

## 1. Goal
One-piece 76-key ortholinear keyboard PCB, KiCad 10.0.8 (`kicad-cli`, python `pcbnew`). 18 x 18 mm pitch, key area 234 x 119.6 mm, flat, 4 thumb keys (T1..T4) tilted +-20 degrees. Analog magnetic sensing, one analog sensor per key, no diode matrix. Full NKRO, 8 kHz USB polling (USB High-Speed), USB-C, no RGB, all-black PCB (black mask), 4 layers, 1.6 mm. Board outline 240 x 125 mm. Target BOM (research.md): Gateron LP Magnetic Jade switch (footprint UNVERIFIED), MDT TMR2617S-AAC SOT-23 sensor (fallback TI DRV5056), STM32F723ZET6 LQFP144, 5x CD74HC4067 mux, separate low-noise 3.3 V analog LDO, HRO TYPE-C-31-M-12, USBLC6-2SC6, 5.1 k CC, 90 ohm USB pair.

Phase 1 deliverables (done, committed as `81fdd04`): `tools/generate.py` regenerates the board from `layout.json`; placeholder switch footprint; placement; nets; DRC; renders; BUILD-REPORT.md.

## 2. Phase 1b brief (the coordinator's words, close to verbatim)
"Add simple per-key LEDs to the PCB generator, then re-run DRC and update the report. Design (decided by the user, keep it dumb): one white LED per key, all identical, all driven together. No data chain, no RGB, no per-key control. The user only wants a little light to find keys at night.
1. LED part: white 0603 LED on the top side, one per key (all 76, including the 4 tilted keys), at a single parameter LED_OFFSET (mm, in the key's own rotated frame, default north of the switch centre) with a TODO that the real Gateron switch LED window position is unknown. Rotate it with the key.
2. Series resistor per LED, 0402, on the bottom side near the sensor, value as a parameter (default 2.2 kOhm from 5 V, about 1 mA each). Put the maths and the USB current budget in the report.
3. Supply: a net LED_5V fed from the 5 V USB rail through ONE high-side P-channel MOSFET (SOT-23) switched by an MCU GPIO that firmware will PWM; add its gate pull-up. LED return goes to the GND plane. Do not feed the LED rail from the analog 3.3 V rail. Keep the LED_5V distribution away from the sensor analog nets as far as the placement allows and say how you did it.
4. A parameter LED_POPULATED (default True) that marks all LED and resistor footprints do-not-populate when False.
5. Update kicad/netlist.md, re-run kicad-cli pcb drc, regenerate kicad/renders/, update BUILD-REPORT.md. Report honestly: expected new DRC items are unrouted nets only. Say clearly that the LED position is a placeholder and whether any LED courtyard collides with the switch placeholder or the standoffs.
6. Do not commit or push."

**Phase 1b status: COMPLETE in the generator and verified; all items 1-5 done.** It is uncommitted (see section 3).

## 3. State of files (commit status)
Main session committed phase 1 as `81fdd04`. Everything below that changed after it is **uncommitted**:
- `tools/generate.py`: phase 1b code added (LED params, LED + LED resistor per key, notched switch courtyard, Q1/R400/C400 LED supply block, netlist header text). Runs without errors.
- `kicad/steno.kicad_pcb`, `kicad/netlist.md`, `kicad/drc-report.txt`, `kicad/renders/*` (top.png, bottom.png, top-layers.png/.svg, bottom-and-courtyards.png/.svg): regenerated with LEDs.
- `BUILD-REPORT.md`: has a "Phase 1b: per-key LEDs" section and a DRC-count correction (see 7).
- `HANDOFF.md`: this file.
- Unchanged since phase 1: `kicad/steno.kicad_pro`, `layout.json`, `PLAN.md`, `research.md`.
No scratch files remain (`~/.cache/steno144`, `~/.cache/dnp` deleted).

## 4. generate.py structure
Run with system python (needs `pcbnew`): `python3 tools/generate.py`. Reads `layout.json`, writes `kicad/steno.kicad_pcb`, `kicad/steno.kicad_pro`, `kicad/netlist.md`. No schematic is generated (decision: do not fake one; `netlist.md` documents connectivity).

### Parameters (top of file) with current values
| name | value | meaning |
|---|---|---|
| `SWITCH` | plate_opening 14.0, mount_positions (-5,0),(5,0), mount_drill 1.6, courtyard 17.0 | PLACEHOLDER switch footprint (drawing unknown). NPTH holes + courtyard + Dwgs.User plate outline |
| `SENSOR_OFFSET` | (0.0, 0.0) | PLACEHOLDER sensor centre, key-local mm, rotates with key |
| `SENSOR_SIDE` | "B" | sensor + passives on bottom |
| `PASSIVE_ROW_DY`, `PASSIVE_DX` | 4.2; Cdec -3.2, Rflt 0, Cflt +3.2 | per-key passive row, key-local |
| `SENSOR_PINS` | 1 +3V3A, 2 GND, 3 OUT | DRV5056 convention as stand-in, UNVERIFIED for TMR2617 |
| `LED_POPULATED` | True | False sets DNP + exclude-from-BOM on LEDs, LED resistors, Q1, R400, C400 (tested once in scratch: works) |
| `LED_OFFSET` | (0.0, -6.0) | PLACEHOLDER LED centre, key-local, north of centre |
| `LED_SLOT_HALF_W`, `LED_SLOT_BELOW` | 1.7, 0.9 | notch in the switch courtyard holding the LED |
| `LED_R_VALUE`, `LED_R_DX` | "2.2k", 6.4 | LED series R value; its key-local dx from sensor (bottom, at the passive row) |
| `PITCH`, `BOARD_W/H`, `BX0/BY0` | 18, 240, 125, 40, 40 | board outline and sheet origin; key-area origin is board origin + ((240-234)/2, (125-119.642)/2) |
| `STANDOFF_DRILL`, `STANDOFFS` | 2.7; (63,99),(153,99),(95,92),(121,92) key-area mm | M2.5 holes in free cells of the thumb area; no top/corner holes |
| `MCU_PACKAGE`, `MCU_POS` | env var, default "LQFP100"; (18, 113.2) | `MCU_PACKAGE=LQFP144` forces the 144 variant (fails DRC) |
| `MUX_PINS`, `MUX_POS` | recalled pinout; 5 positions in the bottom band | CD74HC4067 SOIC-24W pinout from memory, UNVERIFIED |
| `MCU_PINS_LQFP100` | PA0-PA4 = pads 34,35,36,37,40 -> MUX0..4_OUT; PE0-PE3 = pads 97,98,1,2 -> MUX_S0..S3 | recalled F4 table, provisional |
| `MCU_PINS_LQFP144` | {} | nothing assigned |

### Main pieces
- `local(key, lx, ly)`: key-local -> key-area coordinates, rotation matrix with y down (clockwise positive as in layout.json). `place(fp, x, y, rot_cw, side, ref, value, hide_text)` adds the footprint to the board first (Flip on an unattached footprint segfaults), flips to B with `FLIP_DIRECTION_LEFT_RIGHT`, then `SetOrientationDegrees(-rot_cw)` (pcbnew is counter-clockwise positive, hence the negation). `P(x,y)` converts key-area mm to nm on the sheet.
- `switch_placeholder(ref, key_id)`: builds a footprint in code (2 NPTH holes, F.CrtYd polygon = 17x17 square with a notch for the LED opening to the north edge, 14 mm plate outline on Dwgs.User, text hidden).
- Library footprints are loaded from `/usr/share/kicad/footprints/*.pretty` with `pcbnew.FootprintLoad`.
- `net(name)`, `conn(fp, pad, net)`: create nets lazily, assign pad nets and record them for `netlist.md`.
- Per key loop (KEYS sorted by (row, x, y); index i): switch (F) `SW{i+1}`, sensor `U{n}`, `R{n}` 2.2k series, `C{n}` 100n decoupling, `C{100+n}` 4.7n filter, LED `D{n}` (F), LED resistor `R{100+n}` (B). Nets per key: `RAW_<id>` (sensor OUT -> R), `SENSE_<id>` (R -> C -> mux input), `LEDA_<id>` (LED resistor -> LED anode); global `+3V3A`, `GND`, `LED_5V`.
- Mux channel map: `mux = i // 16`, `channel = i % 16`; mux pad `Yk` gets `SENSE_<KEYS[m*16+k].id>`; Z -> `MUX<m>_OUT`; S0..S3 shared `MUX_S0..3`; E and GND to GND; VCC to `+3V3A`. 76 of 80 channels used.
- Other parts: MCU `U300`, crystal `Y1` (nets HSE_IN/HSE_OUT, not connected to MCU), LDOs `U301` (digital +3V3) / `U302` (analog +3V3A), ferrite `FB1`, bulk caps `C301-304`, LED P-FET `Q1` (G=LED_GATE pad1, S=VBUS pad2, D=LED_5V pad3), `R400` 100k gate pull-up to VBUS, `C400` 4.7u on LED_5V, USB-C `J1` (HRO TYPE-C-31-M-12, right edge, bottom side), ESD `U303`, CC resistors `R301/R302`.
- Board outline: four Edge.Cuts segments. 4 copper layers; stackup text with Black solder mask is patched into the saved file (checked: loads back, black in 3D render with `--use-board-stackup-colors`). `steno.kicad_pro` is written as plain JSON (net classes; USB_HS class for `USB_D*`, width/gap are placeholders).
- UUID non-determinism: KiCad assigns random UUIDs on each Save, so the `.kicad_pcb` bytes differ run to run (md5 differs). Geometry, refs and nets are identical. Do not rely on byte-identical diffs; if it matters, post-process UUIDs.

## 5. Commands and last output
```
cd /home/fib/code/noahlyk/steno-board/pcb
nice -n 10 python3 tools/generate.py        # prints: wrote .../kicad/steno.kicad_pcb keys 76 nets 249
cd kicad
nice -n 10 kicad-cli pcb drc --severity-all -o drc-report.txt steno.kicad_pcb
# renders
for s in top bottom; do nice -n 10 kicad-cli pcb render --side $s --quality basic --use-board-stackup-colors --zoom 1.6 --width 2400 --height 1300 -o renders/$s.png steno.kicad_pcb; done
nice -n 10 kicad-cli pcb export svg --layers "F.Cu,F.CrtYd,F.SilkS,Dwgs.User,Edge.Cuts" --mode-single --page-size-mode 2 --exclude-drawing-sheet -o renders/top-layers.svg steno.kicad_pcb
nice -n 10 kicad-cli pcb export svg --layers "B.Cu,B.CrtYd,B.Fab,Edge.Cuts,F.CrtYd,Dwgs.User" --mode-single --page-size-mode 2 --exclude-drawing-sheet -o renders/bottom-and-courtyards.svg steno.kicad_pcb
cd renders; rsvg-convert -w 2400 bottom-and-courtyards.svg -b white -o bottom-and-courtyards.png; rsvg-convert -w 2400 top-layers.svg -b white -o top-layers.png
```
Final run in this session (after the last generate): `Found 80 violations`, `Found 499 unconnected items`. By type: `lib_footprint_issues` 80 (warning: library `steno_placeholder` not configured), `unconnected_items` 499 (error). Zero courtyards_overlap, clearance, copper_edge, silk, hole violations. Note: 499 is a DRC-report cap, not the real count: it was 499 before and after adding 78 LED nets, and pcbnew's ratsnest count is 924 (`board.GetConnectivity().RecalculateRatsnest(); GetUnconnectedCount(False)`). ERC: none (no schematic).
Courtyards on different sides (switch top, sensor/passives bottom) are not compared by KiCad; bottom parts avoid the switch NPTH holes only by chosen positions. LED courtyards: no collision with the switch courtyard (thanks to the notch; without it all 76 collide), with each other, or with the standoffs.

## 6. Placeholders and UNVERIFIED facts (and what settles each)
| item | status | what settles it |
|---|---|---|
| Switch footprint (pins, holes, housing size, plate opening 14 mm, 17 mm courtyard) | PLACEHOLDER; real Gateron LP Magnetic Jade drawing/STEP unknown | Gateron drawing (spec hub returned 403; sheet likely KS-33C-003) or measured samples |
| `SENSOR_OFFSET` | PLACEHOLDER (0,0) | magnet position on the stem, from the drawing + bench test |
| `LED_OFFSET`, notch size | PLACEHOLDER; Gateron LED window position unknown | switch drawing; if the switch has no LED window, LEDs need a different place |
| White LED Vf 3.0 V and 0.9 mA | typical, UNVERIFIED for any part | pick an LED, read its datasheet |
| Sensor pinout (TMR2617S-AAC SOT23-3) | DRV5056 convention used as stand-in | MDT datasheet v1.1.3 (dowaytech.com) |
| CD74HC4067 SOIC-24W pinout | from memory | TI datasheet |
| MCU: LQFP100 (VET6) vs LQFP144 (ZET6) | LQFP144 courtyard (~23 mm) does not fit (see 7); HS PHY availability on LQFP100 UNVERIFIED (forum posts conflict) | ST datasheet pin table (STM32F723xE) |
| MCU pins | ADC/select pads provisional (recalled F4 table); **USB_DP/USB_DM not connected to any MCU pad; MCU power/ground pads not connected; HSE crystal nets not connected; LED_GATE not connected to an MCU pad** | datasheet pin table (HS PHY pins, VDD/VSS/VDDA/VCAP, 5 V-tolerant open-drain pin for LED_GATE, HSE frequency for PHY) |
| LDO parts, ferrite, Q1 part, USBLC6 and HRO pin maps | generic footprints, TBD parts | pick parts, read datasheets; HRO: check the stock KiCad footprint against the HRO drawing |
| USB_HS net class width/gap, stackup thicknesses | placeholders | JLC impedance tool for their real 4-layer stackup |
| Sample values 2.2k / 4.7n / 100n | from research.md (Giris notes) | bench test |

## 7. What did not work
- **LQFP144 MCU:** free bottom-side area (no sensor/hole keep-out) tops out at about 20 mm square; LQFP144 needs about 23 mm; with 22 mm no solution exists. Forced run: 52 extra violations (clearance, courtyards, copper-edge, mask bridge, silk). So default is LQFP100.
- **Bottom MCU inside the key grid:** every 22 mm square overlaps switch mounting holes or per-key parts.
- **Sensors on top:** would sit inside the 17 mm switch courtyard (overlap); hence sensors on the bottom.
- **LED on top:** same overlap problem (1 mm gap between keys); solved by notching the placeholder courtyard (first try with half-width 1.4 collided with the LED courtyard, 1.7 works).
- **Datasheet:** fetching the ST datasheet PDF (`st.com/resource/en/datasheet/stm32f723ze.pdf`) via WebFetch timed out (60 s); not retried. Nothing from the datasheet was read.
- **Standoffs "near the middle":** keys cover the area with 1 mm gaps, so no hole fits mid-board; holes are in the thumb-area free cells. No holes near top edge/corners (3 mm rim).
- First `place()` crashed (segfault) when flipping a footprint before adding it to the board; fixed by adding first.
- Python `pcbnew` cannot read the stackup list (SWIG object), so the stackup is patched as text after save.
- The earlier BUILD-REPORT said 499 unconnected items were "expected"; that figure is capped (see 5). Already corrected in the report.

## 8. Open decisions for the user
1. Routing method: interactive in the KiCad editor works now; autorouting needs Freerouting, which needs Java (JRE 17+), not installed (do not install without asking).
2. Sensors (and LED resistors, all passives) on the bottom, switches on top: needs double-sided assembly (JLC Standard PCBA, more expensive) or hand-soldering 76 SOT-23. Alternative needs the real switch geometry.
3. MCU: accept LQFP100 (if HS PHY confirmed) or change the layout/outline to make room for LQFP144.
4. Standoffs: no top-edge or corner holes; accept, enlarge the rim, or move keys.
5. Order samples (10 LP Jade switches, TMR2617 / DRV5056 breakouts) for measuring; nothing may be ordered by the agent.
6. LED current vs USB budget (about 69 mA at full duty): keep LEDs off before enumeration, request 500 mA, and cap PWM; firmware's job.

## 9. Next steps (in order)
1. Read the STM32F723 datasheet pin table (ST or a mirror; the earlier fetch timed out, try again or ask the user for the PDF). Verify: HS PHY pins and LQFP100 vs LQFP144 availability, ADC pins, VDD/VSS/VDDA/VCAP, 5 V-tolerant pin for open-drain LED_GATE, HSE frequency. Verify by quoting pin numbers in `BUILD-REPORT.md` with the source.
2. Update `MCU_PINS_*` in `generate.py` (add power, ground, USB_DP/DM, HSE, LED_GATE); decide LQFP100/144. Verify: re-run generate + DRC, and check no pad of U300 that should carry a net is unconnected (inspect `drc-report.txt`).
3. Read the CD74HC4067 and TMR2617S-AAC datasheets; fix `MUX_PINS`, `SENSOR_PINS`. Verify: DRC unchanged, netlist.md pin lists match the datasheet.
4. Get the Gateron drawing/STEP (or measure samples); update `SWITCH`, `SENSOR_OFFSET`, `LED_OFFSET`, notch size. Verify: DRC 0 courtyard/clearance errors; check renders by eye; for bottom parts vs switch holes check manually (KiCad does not compare across sides).
5. Optionally generate a schematic or draw one from `kicad/netlist.md`; run `kicad-cli sch erc`. Verify: ERC count in the report (none exists today).
6. Add GND (In1) and power (In2, with a separate LED_5V region) planes and fill; set USB 90 ohm width/gap from JLC's impedance tool and update the `USB_HS` class. Verify: DRC with filled zones.
7. Route (KiCad editor, or Freerouting after the user approves Java). Verify: `kicad-cli pcb drc` shows 0 unconnected items and 0 violations other than the lib-link warning.
8. Export gerbers, drill, pick-and-place, BOM for JLC; pick LDOs/Q1/LED parts with LCSC numbers; get a real JLC quote. Verify: gerber viewer pass, JLC DFM check. Do not order; user approves.
9. Update `BUILD-REPORT.md` after each step; keep unverified facts flagged. Do not commit or push; the main session commits (conventional prefixes).
