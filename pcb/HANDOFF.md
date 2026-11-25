# HANDOFF: steno-board PCB (phase 4: new board shape, 2 layers, Hall sensor; NOT routed)

Read this first, then `PLAN.md`, `BUILD-REPORT.md` (current facts, sources and numbers), `../firmware/research.md` (why AT32F405 + libhmk). `design-review.md`, `research.md` and `sensor-alternatives.md` are historical records (they still discuss the dropped TMR sensor and the LEDs). Work only under `/home/fib/code/noahlyk/steno-board/pcb/`. Do not touch `../layout/` or `layout.json` by hand. No sudo, no system installs (python venv under `~/.cache` is fine), nothing ordered or paid, no commits or pushes (the main session commits). `nice -n 10`, at most 4 threads, scratch in `$CLAUDE_JOB_DIR/tmp` or `~/.cache` (never `/tmp`), delete scratch and `*.lck` files when done.

## 1. Goal
One-piece 76-key ortholinear analog Hall-effect keyboard PCB, KiCad 10.0.8. 18 mm pitch, 4 thumb keys tilted +-20 degrees, one linear Hall sensor per key (Semiment SC4702SO, SOT-23), muxes into the AT32F405 ADC, 8 kHz USB HS, NKRO, USB-C, black mask, **no LEDs**. **Decisions (user, via coordinator):** MCU AT32F405RCT7 (libhmk); whole board hand-soldered (all parts on the bottom, leaded packages, 0805 / 0603 passives); **2 copper layers by default** (cost; 4 selectable); board = tight rectangle around the key area (rim 1.5 mm) plus a back strip with all the electronics, USB-C centred on the back edge, as small as possible; easy flashing without buttons (unpopulated SWD pad row, BOOT0 and NRST pad pairs); sensor selectable (SC4702SO default, AH49HSC fallback).

## 2. What phase 4 did (details and sources in BUILD-REPORT.md)
- **Board 237.0 x 136.7 mm** = key area 234 x 119.642 + `RIM` 1.5 + `BACK_DEPTH` 15.6 (strip depth = the MCU's 15.0 mm courtyard + 0.6 to the edge). Parameters `RIM`, `BACK_DEPTH`, `USB_X`, `STRIP_FRONT`, `CORE_X0/X1` at the top of `tools/generate.py`; the plate follows (`plate.py` reads `RIM`/`BACK_DEPTH`).
- Muxes in one row at the mean x of their keys (pushed out of the core x 105-160), core (USB-C, ESD, MCU, crystal) in the gap, power chain / flashing pads / test pads in the 4 mm band behind the muxes. 0 parts moved into the key rows (BUILD-REPORT "Board shape").
- Must-fix: 22 nF C0G per-key filter (0805 C0G stock at LCSC is 1 pc: order elsewhere), BOOT0 3.3 k + 470 ohm to the pad pair, 15 M2 standoffs (webs, none in the rim, `tools/check_standoffs.py`), plate holes match. Should-fix: TPS7A2033PDBVR, PTC + TVS + 1 uF at VBUS, 1 ohm with the ferrite, 3 x 100 k select pull-downs, test pads, UART / FS / D+ / D- pads, 0.8 mm GND rim ring + stitching vias, 12 k 0.1 % for OTGHS1_R.
- Flashing: SWD 1x5 pad row J2 (DNP), PP1 BOOT0-3V3, PP2 NRST-GND. USB D+/D- on the dedicated HS pins 34 / 35; PA11/PA12 are test pads only. PB8 (pin 61, was the LED gate) is free.
- Stackup parameters: `BOARD_THICKNESS` (1.2 / 1.6), `SURFACE_FINISH` (ENIG / HASL), `MASK_COLOUR`, `COPPER_LAYERS` (2 / 4), `SENSOR` (SC4702SO / AH49HSC; env `STENO_SENSOR`). USB pair width/gap come from `tools/diffpair.py` through the cache `tools/usb_pair.json` (2-layer CPW 0.47 / 0.20 / ground gap 0.20 = 90.2 ohm at 1.2 mm, 90.3 at 1.6 mm; 4-layer 0.27 / 0.15 = 89.6). Adding a new stackup runs a solve (minutes).
- Removed: LEDs (footprints, resistors, MOSFET, LED_5V, LED windows, `LED_*` parameters), the BOOT button, the TMR sensor.

## 3. State of files (uncommitted, on top of `ca053d2`)
- `tools/generate.py` (rewritten sections), `tools/plate.py`, `tools/check_bottom.py`, `tools/check_usb.py` (reads the net class), `tools/diffpair.py` (+ `--fit`, `--cpw`, cache), new `tools/usb_pair.json`, new `tools/check_standoffs.py`, `tools/route.py` (only the "keep rim vias" patch).
- `kicad/`: regenerated `steno.kicad_pcb` (unrouted), `.kicad_pro`, `.kicad_sch/.kicad_sym`, `netlist.md`, `bom.csv` (new `note` column), `libhmk-analog.json`, `plate.kicad_pcb`, `drc-report.txt`, `erc-report.txt`, `plate-drc-report.txt`, `renders/` (top, bottom, bottom-and-courtyards, plate; regenerated and looked at).
- `layout.json` untouched. Docs: `BUILD-REPORT.md`, `PLAN.md`, this file rewritten; banners on `design-review.md`, `research.md`, `sensor-alternatives.md`.

## 4. route.py and gridroute.py: stale, what is tied to old positions
`generate.py` writes an unrouted board and **`tools/route.py` has not been run on the new board and will not work as it is**. It was written for the old placement (parts in the bottom band of the key area, 4-layer, LED_5V). Tied to the old design:
- Constants `BX0, BY0, BOARD_W, BOARD_H = 40, 40, 240, 125` (line ~80) and the grid extents (`EX0/EX1`, `-2.5 .. 122.25`): now the board is 237.0 x 136.7 with the strip at negative key-area y.
- USB pair (`DM_PTS`, `DP_B`, `DP_F`, ESD pad coordinates, "A6/A7 row", `USB_W/GAP` 0.27/0.15): the connector is on the back edge, the pair is 0.47 / 0.20 CPW on B.Cu (2-layer) with GND pours 0.20 away; read the widths from the `USB_HS` net class instead.
- Select bus "snake" (`SEL`, trunk y 105-106, `X7`, link under the thumbs, corridor y 111.95-112.95, MCU pins 9-11 from the west), `ANALOG_KEEPOUT` boxes (crystal, USB corner), `POUR_F` band y >= 104 / x >= 191, the key -> mux assumptions (7 left + 3 right muxes), stage 3g/LED_5V and every LED reference, the +3V3A pour feed.
- Per-key stage 1 (VCC->Cdec, VOUT->2.2k, SENSE node, one GND via per pad, one +3V3A via per key) is still valid in key-local coordinates except the LED anode / LED_5V parts, and the +3V3A via goes to a pour that no longer exists on 2 layers (the +3V3A trunk is a wide bottom trace, net class `Analog_3V3A` 0.8 mm).
- Stage 4 (Freerouting): **the native CLI 2.5.0 crashes before routing** (BUILD-REPORT section 10); needs the jar or another router.
- `check_usb.py`: plane check assumes In1/In2; for 2 layers it must check the F.Cu pour under the pair and the B.Cu pours either side.
- Rim stitching vias (GND, 0.6 / 0.3 within 2.2 mm of the edge) are kept by the patched delete loop.
Intent for the new routing: sense lines straight up their key columns on B.Cu (0.2 / 0.2), +3V3A trunk 0.8 mm on B.Cu, select bus on F.Cu in the strip (jumpers across the mux outputs), mux outputs to the MCU south pins, one GND via per sensor / decoupling pad into the top pour, USB pair short (about 20-25 mm from the ESD part to MCU pins 34/35) with the pours both sides, D+/D- test pads on the path, no stubs.

## 5. Commands and last output
```
cd /home/fib/code/noahlyk/steno-board/pcb
nice -n 10 python3 tools/generate.py                 # 2-layer 1.2 mm ENIG black, SC4702SO; ~1.5 min
COPPER_LAYERS=4 STENO_THICKNESS=1.6 STENO_SENSOR=AH49HSC STENO_OUT=$HOME/.cache/x python3 tools/generate.py   # variants
cd kicad && nice -n 10 kicad-cli pcb drc --severity-all -o drc-report.txt steno.kicad_pcb
nice -n 10 kicad-cli sch erc --severity-all -o erc-report.txt steno.kicad_sch
cd .. && python3 tools/check_bottom.py && python3 tools/check_standoffs.py && python3 tools/plate.py
python3 tools/check_standoffs.py --suggest           # candidate hole points -> ~/.cache/steno-scratch/standoff-cands.json (path in the script)
find kicad -name '*.lck' -delete
```
Last results: **board 237.0 x 136.7 mm**; ERC 0; DRC `unconnected_items` 499 (cap; pcbnew ratsnest 736 = 421 signal + 315 GND pads), `silk_edge_clearance` 2 (USB-C overhang), `isolated_copper` 2 (warnings); `check_bottom` 0 hits (152 holes, 377 courtyards); `check_standoffs` 0 violations (NN spacing 16.6-49.2 mm); plate DRC 0; 2-layer 1.6 mm same; 4-layer 1.2 mm: 499 unconnected + 2 silk + 9 isolated warnings.

## 6. Placeholders and UNVERIFIED facts
| item | status | what settles it |
|---|---|---|
| Switch footprint, pegs, plate opening, courtyard (now 15 mm), `SENSOR_OFFSET` | PLACEHOLDER | Gateron LP Magnetic Jade drawing or samples; then re-run generate + checks |
| Field at the sensor through 1.2 mm of PCB; SC4702 behaviour above 72.5 mT (68 mT -> 3.08 V worst case, 75 mT clips 0.05-0.12 V); "-N" polarity | UNVERIFIED | bench: switch + SC4702 on a breakout, ADC log |
| SC4702 ICC maximum (not in the datasheet; planning 2 x typ), sensitivity tolerance, output impedance | UNVERIFIED | sample measurement / Semiment |
| USB bMaxPower 500 mA in libhmk (the board draws ~141 mA typ, ~204 mA planning) | UNVERIFIED | libhmk descriptor |
| 22 nF C0G 0805 supply (LCSC 1 pc) | open | Digi-Key/Mouser quote, or a 1206 footprint (Walsin C880899) |
| 2-layer USB pair 90 ohm (no JLC impedance control), pair length | calculation only | JLC DFM / TDR on a sample |
| 2-layer vs 4-layer price, 1.2 / 1.6 mm and black-mask surcharges | UNVERIFIED | order page |
| Routability of 2 layers (strip needs both layers; select bus crossings) | UNPROVEN | a real route (adapt route.py, or Freerouting jar) |
| USB4085 annular ring (0.125 mm vs JLC 2-layer 0.18 min) and overhang | UNVERIFIED | GCT drawing, JLC DFM |
| 3 us mux settle and 91 us scan; HS ROM bootloader; PTC derating | arithmetic / datasheet only | scope SCAN_STROBE (TP), first board |

## 7. What did not work / lessons
- The native Freerouting CLI 2.5.0 crashes in `BoardSnapshotManager.serialize` (GraalVM SerializationConstructorAccessor) before the first pass: no result. The zero-CPU hang looked like a stuck run; run it directly with `timeout` and read the log.
- `pkill -f <pattern>` inside the same shell command kills the shell itself (exit 144); two background solver runs also overwrote each other's `tools/usb_pair.json` entries (read-modify-write): run `diffpair.py --fit` one at a time.
- `SWD_POS` was added to `USB_X` twice (the header was off the board in the earlier layout): positions in the strip tables are dx from `USB_X`, dy from the back edge.
- KiCad zone thermal spokes can starve between close parts (spoke 0.3 / gap 0.25 fixes it on 2 layers; the 4-layer GND zones use full pad connection); a rim stitching via next to a part trips the clearance rule (vias are skipped near courtyards).
- A mux pitch of 12 mm left and right of a narrow core made 22 sense lines cross one x position; muxes at the mean x of their keys fix that (6), pushing them out of the core costs 12.
- Earlier lessons still hold: ST's site and Artery's download URL time out (use the LCSC mirror); the JLC parts API (`jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList`) gives LCSC numbers, stock, prices and datasheet links (`dataManualFileAccessIdUrl`); KiCad compares courtyards only on the same side (`check_bottom.py` covers the switch holes); `FOOTPRINT.Duplicate()` returns a bare `BOARD_ITEM`.

## 8. Open decisions for the user
1. 2 layers vs 4 layers after the first real routing attempt (BUILD-REPORT "Board layers"): if the strip does not route on 2 layers, 4 layers restore planes and JLC impedance control.
2. 22 nF C0G source: 0805 from Digi-Key/Mouser (~$0.24 each) or a 1206 footprint (~$0.11 each, LCSC stock).
3. Stencil + reflow (recommended) vs iron only; a 237 x 136.7 mm board needs a large hotplate, hot air or an oven.
4. Order samples (switches, SC4702 and AH49HSC) to settle the placeholders and the clipping question. Nothing is ordered by agents.
5. The repo README (outside `pcb/`) still says TMR switches and the research / review / alternatives documents still discuss TMR and LEDs; update or keep as history.

## 9. Next steps (in order)
1. Bench-test sensor + switch (field at the sensor, clipping, polarity, ICC); fix `SENSOR_OFFSET` and the switch footprint from the Gateron drawing; re-run generate and the checks.
2. Rewrite `route.py` for the back strip (section 4), get a router that runs, and route: count unrouted, DRC clean, `check_usb.py` adapted, renders. Decide 2 vs 4 layers from the result.
3. JLC DFM / impedance check (4-layer only), annular ring of the USB-C, gerber review, then order.
4. Firmware: `libhmk-analog.json` (generated), sign setting for the sensor polarity, USB bMaxPower 500 mA, crosstalk correction from the grounded spare channels (Y7 of U207-U210), `analog.delay: 3`.
