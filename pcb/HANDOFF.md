# HANDOFF: steno-board PCB (phase 4c: ROUTED on 2 layers, DRC 0 unconnected / 0 shorts; key-silhouette outline 237.0 x 137.5 mm, 15.74 mm strip, MCU STM32F723VET6)

Read this first, then `PLAN.md`, `BUILD-REPORT.md` (current facts, sources and numbers), `../firmware/rust-feasibility.md` (why STM32F723 + Rust/embassy; `research.md` there covers the earlier AT32F405 + libhmk choice). `design-review.md`, `research.md` and `sensor-alternatives.md` are historical records (they still discuss the dropped TMR sensor and the LEDs). Work only under `/home/fib/code/noahlyk/steno-board/pcb/`. Do not touch `../layout/` or `layout.json` by hand. No sudo, no system installs (python venv under `~/.cache` is fine), nothing ordered or paid, no commits or pushes (the main session commits). `nice -n 10`, at most 4 threads, scratch in `$CLAUDE_JOB_DIR/tmp` or `~/.cache` (never `/tmp`), delete scratch and `*.lck` files when done.

## 1. Goal
One-piece 76-key ortholinear analog Hall-effect keyboard PCB, KiCad 10.0.8. 18 mm pitch, 4 thumb keys tilted +-20 degrees, one linear Hall sensor per key (Semiment SC4702SO, SOT-23), muxes into the STM32F723 ADCs, 8 kHz USB HS, NKRO, USB-C, black mask, **no LEDs**. **Decisions (user, via coordinator):** MCU STM32F723VET6 (LQFP100, on-chip USB HS PHY, Rust firmware with embassy; was AT32F405RCT7 + libhmk); whole board hand-soldered (all parts on the bottom, leaded packages, 0805 / 0603 passives); **2 copper layers by default** (cost; 4 selectable); board = tight rectangle around the key area (rim 1.5 mm) plus a back strip with all the electronics, USB-C centred on the back edge, as small as possible; easy flashing without buttons (unpopulated SWD pad row, BOOT0 and NRST pad pairs); sensor selectable (SC4702SO default, AH49HSC fallback).

## 2c. What phase 4c did (2026-11-27; details in BUILD-REPORT "Routing status")
- **Routed, 2 layers**: `kicad/steno.kicad_pcb` ratsnest 0; DRC (`--refill-zones`) 0 unconnected, 0 errors, only the 2 known `silk_edge_clearance` (USB-C overhang). ERC 0, `check_usb.py` all passed, `check_bottom` 0, `check_standoffs` 0, plate DRC 0. Verdict: **2 layers**; 4 layers not routed (not needed; see BUILD-REPORT for the trade-off).
- **`tools/route.py` scripts nearly everything** (1774 segments, 536 vias): planar mux fan-in (lanes in x order, river-routed jogs in the band y 0.6-7.0, nested pin entry), under-SOIC COM/select/VCC vias, F.Cu COM / select / +3V3A rail bus in the strip, a 9-line F.Cu bus to vias under the MCU's south pins, right COMs to a via column east of the MCU, +3V3A key network (column trunks + front rail + 3 feeds), +3V3 corridor between the USB-C shell legs, MCU +3V3 under the body, crystal / NRST / VDDA / VCAP / REXT / BOOT0 corner, VBUS_RAW, test-pad links. Freerouting (one 4-pass run, ~4 min) does only the local rest (power chain, CC, SWD/UART/FS pads).
- **`tools/generate.py`**: 6 + 4 muxes at `MUX_X` (no sense line under the MCU), keys dealt to mux pins in lane order (`MUX_LEFT_PINS`/`MUX_RIGHT_PINS`, `MUX_SPARES`; R1C1 still the bootloader key on mux 0 Y0), mux 100 nF east of the select pins, MCU pins: muxes 0-5 -> 30-35 (PA6, PA7, PC4, PC5, PB0, PB1), 6-9 -> 22-25 (PA0-PA3), PA4 free; LDO x 72 and power row reordered; standoffs H1/H2 moved; select pull-downs and TP5-TP10 moved to the bus ends; crystal pads 1/3 swapped, VDDA/VREF+/NRST/VCAP1/VCAP2 caps re-oriented or moved; USB run 0.4 mm north (`USB_RUN_DY`); USB-C GND pins solid to the pours.
- **Fixes**: `fr_roundtrip.py` renames the DSN class `Ground,Default` -> `Ground` (KiCad 10; before this `-inc Ground` matched nothing and Freerouting routed GND); `route.py` edge keepout for the router, drops dangling router vias, D+ length bump; `check_usb.py` 2-layer aware, `--pcb`.
- Renders regenerated (`kicad/renders/`: top, bottom, plate with `kicad-cli pcb render`; bottom-and-courtyards from an SVG export of B.Cu/B.CrtYd/Edge.Cuts; outline).

## 2b. What phase 4b did (2026-11-25; details in BUILD-REPORT "Board shape", "Routing status", "Power budget")
- **Outline follows the keys**: straight back edge and sides, front = key silhouette + 1.5 mm rim with the pockets filled (`|_ _| \_/`): steps at y 109.5 in to x 67.8 / 148.2, 20 degree edges along the thumbs, flat 12.8 mm at y 121.8. **237.0 x 137.5 mm, 302.5 cm2** (was 237.0 x 140.3, 332.5). Drawing: `kicad/renders/outline.png` (`tools/render_outline.py`). GND ring, stitching vias, zones, plate, `check_standoffs.py` follow the polygon.
- **Strip 19.14 -> 15.74 mm**: toe 0.5 -> 0.3 mm (courtyard 18.14) and the MCU 3.0 mm into the band in front of the strip (`MCU_PROTRUDE`). Free space beside the thumbs measured (19 x 19 / 21 x 21 mm squares, the MCU fits) but **not used** (USB pair ~115 mm and 13 control lines through the key area): question 6 below.
- **Power**: AP2114H-3.3TRG1 (1 A, SOT-223, C150716; pins 1 GND, 2 VOUT/tab, 3 VIN from the datasheet) with a +3V3 copper area under the tab; 0.65 W planning -> about +35-50 C (estimate). R333 0.47 ohm (C25040): 28 mV drop. BOM, schematic (generated), netlist updated.
- **Routing**: `tools/route.py` rewritten (scripted key-area copper + USB pair + strip GND vias + Freerouting), `gridroute.py` deleted, `fr_roundtrip.py` gains `--planes` and `-inc Ground`. Best results: 4 layers 43 opens, 2 layers 60 (+ shorts, fixed since). **Not routed.** 16 standoffs, moved out of the lanes. USB probe pads now sit on the pair (narrow on-trace pads).

## 2. What phase 4 did (details and sources in BUILD-REPORT.md)
- **Board 237.0 x 140.3 mm** = key area 234 x 119.642 + `RIM` 1.5 + `BACK_DEPTH` 19.14 (strip depth = the F723's 18.54 mm hand-solder LQFP-100 courtyard + 0.6 to the edge, asserted; +3.54 mm vs the AT32). Parameters `RIM`, `BACK_DEPTH`, `USB_X`, `STRIP_FRONT`, `CORE_X0/X1` at the top of `tools/generate.py`; the plate follows (`plate.py` reads `RIM`/`BACK_DEPTH`).
- Muxes in one row at the mean x of their keys (pushed out of the core x 105-160), core (USB-C, ESD, MCU, crystal) in the gap, power chain / flashing pads / test pads in the 4 mm band behind the muxes. 0 parts moved into the key rows (BUILD-REPORT "Board shape").
- Must-fix: 22 nF C0G per-key filter (0805 C0G stock at LCSC is 1 pc: order elsewhere), BOOT0 pull-down (10 k for the F723) + 470 ohm to the pad pair, 15 M2 standoffs (webs, none in the rim, `tools/check_standoffs.py`), plate holes match. Should-fix: TPS7A2033PDBVR, PTC + TVS + 1 uF at VBUS, 1 ohm with the ferrite, 3 x 100 k select pull-downs, test pads, UART / FS / D+ / D- pads, 0.8 mm GND rim ring + stitching vias. F723 HS PHY: REXT 3.0 k 1 %, VDD12OTGHS 2.2 uF, VDDPHYHS 100 nF + 1 uF.
- Flashing: SWD 1x5 pad row J2 (DNP), PP1 BOOT0-3V3, PP2 NRST-GND. USB D+/D- on PB14/PB15 = pins 56/57 (OTG_HS_DM/DP, internal PHY, no ULPI); PA11/PA12 (70/71, FS / ROM DFU) and PA9/PA10 (USART1) are test pads. Bootloader-entry key R1C1: the select pull-downs keep the muxes on Y0 from reset, so a bootloader reads MUX0_OUT (PA7) once. Pin map and DS11853 pages: BUILD-REPORT section 1.
- Stackup parameters: `BOARD_THICKNESS` (1.2 / 1.6), `SURFACE_FINISH` (ENIG / HASL), `MASK_COLOUR`, `COPPER_LAYERS` (2 / 4), `SENSOR` (SC4702SO / AH49HSC; env `STENO_SENSOR`). USB pair width/gap come from `tools/diffpair.py` through the cache `tools/usb_pair.json` (2-layer CPW 0.47 / 0.20 / ground gap 0.20 = 90.2 ohm at 1.2 mm, 90.3 at 1.6 mm; 4-layer 0.27 / 0.15 = 89.6). Adding a new stackup runs a solve (minutes).
- Removed: LEDs (footprints, resistors, MOSFET, LED_5V, LED windows, `LED_*` parameters), the BOOT button, the TMR sensor.

## 3. State of files (uncommitted, on top of `ca053d2`)
- `tools/generate.py` (rewritten sections), `tools/plate.py`, `tools/check_bottom.py`, `tools/check_usb.py` (reads the net class), `tools/diffpair.py` (+ `--fit`, `--cpw`, cache), new `tools/usb_pair.json`, new `tools/check_standoffs.py`, `tools/route.py` (only the "keep rim vias" patch).
- `kicad/`: regenerated `steno.kicad_pcb` (unrouted), `.kicad_pro`, `.kicad_sch/.kicad_sym`, `netlist.md`, `bom.csv` (new `note` column), `libhmk-analog.json` (mux table in libhmk layout + `adc` channels + `bootloader_key`), `plate.kicad_pcb`, `drc-report.txt`, `erc-report.txt`, `plate-drc-report.txt`, `renders/` (top, bottom, bottom-and-courtyards, plate; regenerated and looked at).
- `layout.json` untouched. Docs: `BUILD-REPORT.md`, `PLAN.md`, this file rewritten; banners on `design-review.md`, `research.md`, `sensor-alternatives.md`.

## 4. (history, phase 4) route.py and gridroute.py were stale; route.py is rewritten in 4b, gridroute.py deleted
`generate.py` writes an unrouted board and **`tools/route.py` has not been run on the new board and will not work as it is**. It was written for the old placement (parts in the bottom band of the key area, 4-layer, LED_5V). Tied to the old design:
- Constants `BX0, BY0, BOARD_W, BOARD_H = 40, 40, 240, 125` (line ~80) and the grid extents (`EX0/EX1`, `-2.5 .. 122.25`): now the board is 237.0 x 140.3 with the strip at negative key-area y.
- USB pair (`DM_PTS`, `DP_B`, `DP_F`, ESD pad coordinates, "A6/A7 row", `USB_W/GAP` 0.27/0.15): the connector is on the back edge, the pair is 0.47 / 0.20 CPW on B.Cu (2-layer) with GND pours 0.20 away; read the widths from the `USB_HS` net class instead.
- Select bus "snake" (`SEL`, trunk y 105-106, `X7`, link under the thumbs, corridor y 111.95-112.95, MCU pins 9-11 from the west), `ANALOG_KEEPOUT` boxes (crystal, USB corner), `POUR_F` band y >= 104 / x >= 191, the key -> mux assumptions (7 left + 3 right muxes), stage 3g/LED_5V and every LED reference, the +3V3A pour feed.
- Per-key stage 1 (VCC->Cdec, VOUT->2.2k, SENSE node, one GND via per pad, one +3V3A via per key) is still valid in key-local coordinates except the LED anode / LED_5V parts, and the +3V3A via goes to a pour that no longer exists on 2 layers (the +3V3A trunk is a wide bottom trace, net class `Analog_3V3A` 0.8 mm).
- Stage 4 (Freerouting): **the native CLI 2.5.0 crashes before routing** (BUILD-REPORT section 10); needs the jar or another router.
- `check_usb.py`: plane check assumes In1/In2; for 2 layers it must check the F.Cu pour under the pair and the B.Cu pours either side.
- Rim stitching vias (GND, 0.6 / 0.3 within 2.2 mm of the edge) are kept by the patched delete loop.
Intent for the new routing: sense lines straight up their key columns on B.Cu (0.2 / 0.2), +3V3A trunk 0.8 mm on B.Cu, select bus on F.Cu in the strip (jumpers across the mux outputs), mux outputs to the MCU south pins, one GND via per sensor / decoupling pad into the top pour, USB pair short (about 20-25 mm from the ESD part to MCU pins 34/35) with the pours both sides, D+/D- test pads on the path, no stubs.

## 4b. Routing in phase 4b: what runs, what is left
```
cd /home/fib/code/noahlyk/steno-board/pcb
nice -n 10 python3 tools/generate.py                                    # or COPPER_LAYERS=4 STENO_OUT=~/.cache/x ...
nice -n 10 python3 tools/route.py --scripted-only                       # scripted copper only -> ~/.cache/steno-fr/scripted.kicad_pcb
nice -n 10 python3 tools/route.py --in <board> --out <routed> --passes 3   # + Freerouting (5-26 min); never point --out at kicad/ until 0 opens
```
- Scripted copper (DRC-clean on 2 layers): per-key wiring and 3 GND vias, sense lanes left of each column (x -7.4 - 0.45 k, col 1 0.15 mm at 0.3 pitch, lower rows outer) up to y 7.0, +3V3A (2L: 0.4 mm trunk per column at local x +3; 4L: a via per key into the F.Cu pour), USB pair (D+ leaves A6 on F.Cu and drops to the ESD by one via: the only D+/D- crossing; A-B jumpers 0.25 mm one per layer; ESD GND and VBUS vias between the lines; straight run over the on-trace probe pads; neck 0.25 mm into pins 57/56), a GND via beside every strip GND pad (search, 91 placed on 2L), F.Cu keepout over the key area.
- Freerouting must not see GND as net-less copper (it routes through it: 55 shorts): GND is its own class `Ground` and is passed `-inc Ground`. With inner GND planes in the DSN (`type power` + planes) Freerouting flags every other-net via and crawls (> 50 min): drop the inner zones from the DSN.
- (phase 4c: done, see 2c) **Left: 43 (4L) / 60 (2L) opens, mostly sense lines at the mux pins (y -1..-6) and the MCU.** Next step: script the mux fan-in (lines into the inner side of each SOIC row, 3 mm between rows), or turn/spread the muxes; then Freerouting for MCU + power only; then DRC to 0, `check_usb.py`.

## 4a. Router: how to run it end to end (updated after the routing session; STILL NOT ROUTED)
**Freerouting works now, through the jar on Java 25.** Diagnosis: the native `freerouting-cli` 2.5.0 dies with `UnsupportedFeatureError: SerializationConstructorAccessor class not found for ... ComponentOutline` in `BoardSnapshotManager.serialize` (GraalVM native image lacks the serialization config) and the process then hangs at 0 % CPU. The jar (`freerouting-2.5.0.jar`, GitHub asset digest `sha256:f6f51bb02245e8e717f9359bd260cc9c5c0b1bc0acc8b7cb2cd5b8ffeb5de3c7`, verified) is class version 69, so the installed jre21 fails (`UnsupportedClassVersionError`); a user-space Temurin JRE 25.0.5.1 (Adoptium API checksum `2edef9e4f81ec5ee426d023336d4cfbd7b4644e99884e7a73a6a867b70b17acf`, verified) is unpacked in `~/.local/share/freerouting/jre25`, jar in `~/.local/share/freerouting/2.5.0/`. Without `-Djava.awt.headless=true --gui.enabled=false` the jar starts GUI classes and aborts after the fanout stage with a NullPointerException.
```
cd /home/fib/code/noahlyk/steno-board/pcb
nice -n 10 python3 tools/fr_roundtrip.py --passes 5       # board copy -> DSN -> jar -> SES -> import -> refill -> ratsnest
# writes ~/.cache/steno-fr/routed.kicad_pcb (never kicad/ unless --out says so); log in ~/.cache/steno-fr/work/freerouting.log
kicad-cli pcb drc --severity-all -o ~/.cache/steno-fr/drc.txt ~/.cache/steno-fr/routed.kicad_pcb
```
`tools/fr_roundtrip.py` strips GND from the DSN (net-less obstacles, zones removed; Freerouting otherwise declares the GND pour a plane on both layers and cannot route B.Cu) and imports the SES into the full board. It is tested (1 pass, 49 s, ratsnest 236). `route.py` stage 4 uses the same jar but stages 1-3 are still the old placement (banner at its top). Pcbnew gotcha: keep one board per python process when you remove zones (SWIG object errors otherwise). Scratch is `~/.cache/steno-fr` (delete when done).

**Evidence so far (2-layer, 1.2 mm, AT32F405 placement; unaided Freerouting, no scripted copper, GND released):** fanout stage escapes 671/681 SMD pins; pass 1 (34 s) leaves 67 of 508 nets unrouted, later passes oscillate at 181-211 unrouted and the job returns the best (67); after the import and zone fill the pcbnew ratsnest is 236 (the rest are GND pads that need vias) and DRC reports about 65 real signal connections open: 37 SENSE, 13 +3V3A, 11 mux outputs / selects, a few USB, crystal, SWCLK. **They sit in the back strip (y -15..6 key-area mm) and around the 4 thumb keys**, not in the regular key area. Strip analysis: muxes 6-8 have a 10.4-10.6 mm pitch with the 100 nF between them, so there is no vertical lane between them on B.Cu; F.Cu in the strip is free (no parts, GND pour) and has to carry the crossings. Verdict so far: **2 layers are not routable by an unaided Freerouting run; whether scripted lanes + F.Cu in the strip make it routable is UNPROVEN** (not done: stopped by the MCU change). **4 layers were not routed** (not attempted); expected to be easier (planes, two signal layers) but unproven.
Plan I had for the next session (works for any MCU): (1) per-key scripted copper in key-local coordinates (the stage-1 `LOCAL` table minus LEDs): sense feed at local y +6.6 west to a vertical lane left of the column (lane x -8.4 - 0.5 (row-1) mm, lower rows outermost, so no crossings), +3V3A trunk 0.8 mm vertical at local x +3.0 with 0.3 mm spurs, GND vias at the sensor (1.9, 0), Cdec (1.55, 5.15), Cflt (-6.4, 2.1); lanes end at key-area y 6; standoffs sit in the same webs: drop a lane segment that hits a standoff and let the router redo that net; verify scripted copper with a DRC pass and delete offenders; (2) DSN keepout on F.Cu over the key area (y > 6.5) so only the strip uses F.Cu; (3) Freerouting for the strip, thumb keys and MCU; (4) post-route GND via fan-out for the strip pads (`route.py` `fanout()` exists, untested); (5) USB pair scripted (see below).
**USB pair notes (AT32 placement, will change with the new MCU):** connector A6 DP west / A7 DM east, ESD U303 (rot -90) has DM west / DP east, MCU pins 34 DM / 35 DP with DP north: exactly one D+/D- crossing is unavoidable (USB-C A-row pin order vs MCU pin order); do it with two vias and a short F.Cu hop, or rotate U303 by 180 and cross after the ESD. The B-row pads cannot be reached from the south (A pads 0.15 mm apart): A-B jumpers in the 0.65 mm channel need 0.25 mm tracks (a 0.47 mm track does not fit); the 0.5 mm MCU pin pitch needs a taper to about 0.2 mm at the pins (so `check_usb.py` must allow necks within about 1 mm of the pads). The sensor lines of columns 7-9 must pass the core in the band y 0-6, 2-8 mm from the pair: the "20 mm away from USB" goal cannot be met with a 15.6 mm strip (say so in the review).
**F723 re-run (one 5-pass `fr_roundtrip.py`, 147 s):** 67 of 523 nets unrouted after pass 1 (passes 2-5: 206-225), pcbnew ratsnest 245 after import = 67 real opens (40 SENSE, 12 +3V3A, 6 MUX_S, 4 +3V3, MUX0_OUT x2, MUX8_OUT, USB_DM, VBUS) + GND pads; 36 in the strip (~10 at the MCU), 26 in the key area (SENSE of columns 8-11, +3V3A trunk), 4 at the thumbs. Same as the AT32 numbers below. F723 USB: connector A6 DP west / A7 DM east, ESD U303 at x 117, MCU pins 56 DM (south) / 57 DP (north) on the west side at about x 132.5, i.e. ~15 mm ESD -> pins; the crossing question is the same (not re-analysed). **Results specific to the AT32 MCU area (superseded by the line above where it overlaps):** all strip congestion numbers, the 67 / 236 / 65 counts, the USB crossing and pin-pitch notes, the core x range 105-160 (`CORE_X0/X1`) and the mux positions next to it. **Independent of the MCU:** the Freerouting diagnosis and the jar / Java 25 round trip, the GND-release trick, the key-area lane plan, the mux pitch / cap problem between muxes (a mux row of 10.5 mm pitch with a 100 nF between), F.Cu as a strip routing layer.
Note: `kicad/steno.kicad_pro` shows as modified in git (rewritten with all default fields by KiCad or kicad-cli around 14:28, not by me; net classes intact). `generate.py` rewrites it anyway.

## 5. Commands and last output
```
cd /home/fib/code/noahlyk/steno-board/pcb
nice -n 10 python3 tools/generate.py                 # 2-layer 1.2 mm ENIG black, SC4702SO; ~1.5 min
COPPER_LAYERS=4 STENO_THICKNESS=1.6 STENO_SENSOR=AH49HSC STENO_OUT=$HOME/.cache/x python3 tools/generate.py   # variants
cd kicad && nice -n 10 kicad-cli pcb drc --severity-all -o drc-report.txt steno.kicad_pcb
nice -n 10 kicad-cli sch erc --severity-all -o erc-report.txt steno.kicad_sch
cd .. && python3 tools/check_bottom.py && python3 tools/check_standoffs.py && python3 tools/plate.py
python3 tools/check_standoffs.py --suggest           # candidate hole points -> ~/.cache/steno-scratch/standoff-cands.json (path in the script)
# routing (4c): generate overwrites kicad/steno.kicad_pcb unrouted, so always route afterwards
nice -n 10 python3 tools/route.py --scripted-only    # scripted copper only -> ~/.cache/steno-fr/scripted.kicad_pcb (~5 s)
nice -n 10 python3 tools/route.py --out ~/.cache/steno-fr/final.kicad_pcb   # + Freerouting (~5 min), check, then copy to kicad/
cd kicad && nice -n 10 kicad-cli pcb drc --severity-all --refill-zones -o drc-report.txt steno.kicad_pcb
cd .. && python3 tools/check_usb.py [--solve]       # --pcb <file> for scratch boards
git checkout kicad/steno_fp.pretty                  # generate.py only rewrites UUIDs there
find kicad -name '*.lck' -delete
```
Last results (phase 4c, 2026-11-27, routed `kicad/`): ratsnest 0; DRC 0 unconnected pads, 2 violations = `silk_edge_clearance` (USB-C overhang); ERC 0; `check_usb` all passed (D+ 25.04 / D- 25.03 mm, mismatch 0.014 mm, coupled 12.4 mm at 0.20 mm, run 55/55 referenced, breakout 19/45, coplanar 48/84 side points), `check_usb --solve` Zdiff 90.2 ohm (0.47 / 0.20 mm, coplanar GND 0.20 mm, 10 um solve; the check now solves the coplanar case on 2 layers, before it solved a plain microstrip: 101.4 ohm); `check_bottom` 0 hits; `check_standoffs` 0 violations; plate DRC 0; ERC 0. The line below is history.
Last results (phase 4b, 2026-11-25, unrouted `kicad/`): **board 237.0 x 137.5 mm, 302.5 cm2**; ERC 0; DRC `unconnected_items` 499 (cap; ratsnest 756), `isolated_copper` 24 + `starved_thermal` 1 (U300 pad 99) (unrouted pour fragments), `silk_edge_clearance` 2 (USB-C overhang); `check_bottom` 0 hits (152 holes, 385 courtyards); `check_standoffs` 0 violations (16 holes, NN 18.5-47.8 mm); plate DRC 0; `check_usb` 4 FAIL (no pair: unrouted). Also `python3 tools/render_outline.py` for the outline drawing.

## 6. Placeholders and UNVERIFIED facts
| item | status | what settles it |
|---|---|---|
| Switch footprint, pegs, plate opening, courtyard (now 15 mm), `SENSOR_OFFSET` | PLACEHOLDER | Gateron LP Magnetic Jade drawing or samples; then re-run generate + checks |
| Field at the sensor through 1.2 mm of PCB; SC4702 behaviour above 72.5 mT (68 mT -> 3.08 V worst case, 75 mT clips 0.05-0.12 V); "-N" polarity | UNVERIFIED | bench: switch + SC4702 on a breakout, ADC log |
| SC4702 ICC maximum (not in the datasheet; planning 2 x typ), sensitivity tolerance, output impedance | UNVERIFIED | sample measurement / Semiment |
| USB bMaxPower 500 mA (the board draws ~229 mA typ, ~333 mA planning with the F723; > 100 mA before enumeration) | UNVERIFIED | firmware descriptor, start on a low clock |
| STM32F723VET6 supply (JLC/LCSC 0 in stock, $23) | open | ST distributor |
| Crystal C0 (gm_crit 0.83 of 1 mA/V at C0 3 pF), 12 pF load caps | estimate | crystal datasheet, first board |
| embassy USB HS on a real F723 | UNVERIFIED | STM32F723E-DISCO test before ordering |
| F723 ROM DFU on PA11/PA12 only (AN2606 not read) | UNVERIFIED | AN2606 |
| 22 nF C0G 0805 supply (LCSC 1 pc) | open | Digi-Key/Mouser quote, or a 1206 footprint (Walsin C880899) |
| 2-layer USB pair 90 ohm (no JLC impedance control), pair length | calculation only | JLC DFM / TDR on a sample |
| 2-layer vs 4-layer price, 1.2 / 1.6 mm and black-mask surcharges | UNVERIFIED | order page |
| Routability | 2 layers: ROUTED, DRC-clean (4c); 4 layers: not routed | - |
| Pin map change PA6 = ADC12_IN6 (mux 0) | from DS11853 Table 10 as read in phase 4, not re-read | DS11853 Table 10 |
| USB-C/ESD breakout without solid reference (about 4 mm, D+/D- swap on both layers) | design compromise | TDR on a sample, or 4 layers |
| LDO temperature with the 9 x 5.6 mm tab copper (estimate +35-45 C at 0.65 W) | estimate | thermocouple on the first board at full scan load |
| USB4085 annular ring (0.125 mm vs JLC 2-layer 0.18 min) and overhang | UNVERIFIED | GCT drawing, JLC DFM |
| 3 us mux settle and 91 us scan; HS ROM bootloader; PTC derating | arithmetic / datasheet only | scope SCAN_STROBE (TP), first board |

## 7. What did not work / lessons
- The native Freerouting CLI 2.5.0 crashes in `BoardSnapshotManager.serialize` (GraalVM SerializationConstructorAccessor) before the first pass: use the jar (section 4a). The zero-CPU hang looked like a stuck run; run it directly with `timeout` and read the log.
- `pkill -f <pattern>` inside the same shell command kills the shell itself (exit 144); two background solver runs also overwrote each other's `tools/usb_pair.json` entries (read-modify-write): run `diffpair.py --fit` one at a time.
- `SWD_POS` was added to `USB_X` twice (the header was off the board in the earlier layout): positions in the strip tables are dx from `USB_X`, dy from the back edge.
- KiCad zone thermal spokes can starve between close parts (spoke 0.3 / gap 0.25 fixes it on 2 layers; the 4-layer GND zones use full pad connection); a rim stitching via next to a part trips the clearance rule (vias are skipped near courtyards).
- A mux pitch of 12 mm left and right of a narrow core made 22 sense lines cross one x position; muxes at the mean x of their keys fix that (6), pushing them out of the core costs 12.
- Earlier lessons still hold: ST's site and Artery's download URL time out (use the LCSC mirror); the JLC parts API (`jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList`) gives LCSC numbers, stock, prices and datasheet links (`dataManualFileAccessIdUrl`); KiCad compares courtyards only on the same side (`check_bottom.py` covers the switch holes); `FOOTPRINT.Duplicate()` returns a bare `BOARD_ITEM`.

## 8. Open decisions for the user
1. 2 layers vs 4 layers: 2 layers route cleanly (4c). Recommendation: stay on 2 layers; 4 layers would only add solid planes under the 4 mm USB-C breakout and JLC impedance control.
2. 22 nF C0G source: 0805 from Digi-Key/Mouser (~$0.24 each) or a 1206 footprint (~$0.11 each, LCSC stock).
3. Stencil + reflow (recommended) vs iron only; a 237 x 140.3 mm board needs a large hotplate, hot air or an oven.
4. Order samples (switches, SC4702 and AH49HSC) to settle the placeholders and the clipping question. Nothing is ordered by agents.
5. (done in 4b) LDO -> AP2114H-3.3 SOT-223 1 A, R333 -> 0.47 ohm.
6. Strip depth (4b: 15.74 mm with the MCU 3.0 mm into the band). Further -4.6 mm only by moving the MCU into a pocket beside the thumbs (fits: 19 x 19 / 21 x 21 mm free), at the cost of a ~115 mm USB HS run and 13 lines across the key area: only sensible on 4 layers. Recommendation: keep it in the strip.
7. The repo README (outside `pcb/`) still says TMR switches and the research / review / alternatives documents still discuss TMR and LEDs; update or keep as history.

## 9. Next steps (in order)
1. Bench-test sensor + switch (field at the sensor, clipping, polarity, ICC); fix `SENSOR_OFFSET` and the switch footprint from the Gateron drawing; re-run generate and the checks.
2. (done in 4c) Script the mux fan-in in `route.py` (section 4b), re-run Freerouting for the MCU/power rest, DRC to 0 unconnected, `check_usb.py` (its plane check still assumes 4 layers), renders. Decide 2 vs 4 layers from that result (today 43 vs 60 opens: the layer count is not the limit).
3. JLC DFM / impedance check (4-layer only), annular ring of the USB-C, gerber review, then order.
4. Firmware (Rust / embassy on the F723): mux table + ADC split in `libhmk-analog.json` (generated), bootloader key R1C1, sign setting for the sensor polarity, USB bMaxPower 500 mA, crosstalk correction from the grounded spare channels (4c: mux 0 Y2, mux 6 Y3, mux 9 Y0 and Y3; was Y7 of U207-U210), `analog.delay: 3`.
