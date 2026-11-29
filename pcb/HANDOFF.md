# HANDOFF: steno-board PCB

Current state: **4 copper layers, 1.2 mm, about 254.8 x 132.8 mm, routed (2669 track segments, 723 vias), 0 DRC violations / 0 unconnected, ERC 0, all checks pass** (`make check`). Nothing is ordered or built. What is verified, what is open and what the owner decides: `../docs/STATUS.md`. Part numbers, sources and numbers behind each design choice: `BUILD-REPORT.md` (a design record; its 2-layer phase sections 4b to 4g are history). `design-review.md`, `review-2.md`, `research.md`, `sensor-alternatives.md` and `flush-back-notes.md` are historical records (they still discuss the dropped TMR sensor, the LEDs and 2 layers).

Rules for work under `pcb/`: do not touch `../layout/` or `layout.json` by hand (`make layout` regenerates it); no sudo, no system installs (a python venv or a user-space JRE under `~/.cache` or `~/.local` is fine); nothing is ordered, uploaded or paid without the owner's yes; `nice -n 10`, at most 4 threads, scratch in `~/.cache` (never the RAM-backed `/tmp`), delete scratch and `*.lck` files when done.

## 1. What the board is

One-piece 76-key ortholinear analog Hall-effect keyboard PCB, KiCad 10.0.8. 19.29 mm pitch (`layout.json`), 4 thumb keys tilted 20 degrees, one linear Hall sensor per key (Semiment SC4702SO, SOT-23; PJSEMI AH49HSC selectable with `STENO_SENSOR`), 10 x SN74LV4051A analog muxes into the STM32F723VET6 ADCs (LQFP-100, on-chip USB High-Speed PHY, Rust firmware with embassy), USB-C GCT USB4105-GF-A-060 (LCSC C3025063) at the back centre, black mask, ENIG, no LEDs, no buttons.

- **Outline**: a true offset of the keys, 2.5 mm to the nearest keycap (2.0 mm beyond the 19.29 mm key cells), arcs round the cap corners, 1 mm fillets in the inside corners, the pockets beside the thumb pairs and the V between the middle thumbs filled in. `check_outline.py`: margin 2.50-2.74 mm (the upper end is inside the fillets).
- **All electronics under the keys on the underside** (MCU, muxes, LDO, USB-C, 76 sensor stages, passives; 384 parts on the bottom). The top carries only the 76 switches and the 21 standoff holes. Nothing may poke out of the top: `tools/check_tht_tops.py` (the USB4105-GF-A-060 has 16 SMT contacts and 0.6 mm shield stakes that stay inside the 1.2 mm board; the stake length is from a distributor listing, see `../docs/STATUS.md` 2.1).
- **Stackup** (JLC04121H-7628): F.Cu signals + GND pour, 0.21 mm prepreg, In1 solid GND (reference plane), 0.6 mm core, In2 +3V3A plane (sensor and mux supply) with GND islands under the USB pair, 0.21 mm prepreg, B.Cu signals + GND pour. The 4-layer stackup is the only supported one (`generate.py` asserts it; 2 layers did not route once the electronics moved under the keys).
- **USB pair**: 0.27 mm / 0.15 mm gap, 89.6 ohm differential calculated by `tools/diffpair.py` for the 0.21 mm prepreg (not measured; JLC impedance control is a vendor option to ask for).
- **Mounting**: 21 M2 holes (`tools/place_standoffs.py`; two hidden in the gaps between T1/T2 and T3/T4). The plate (`plate.kicad_pcb`, made by `tools/plate.py`) has the same 21 holes and 76 windows of 14.00 mm.
- **Flashing and recovery**: J2 is an unpopulated 1x5 SWD pad row (`3V3 DIO CLK RST GND`), PP1 is the BOOT0-3V3 pad pair, PP2 the NRST-GND pair, TP13 / TP14 are the full-speed USB pads FS+ / FS- (PA12 / PA11) and TP15 / TP16 the USART1 RX / TX pads. USB D+/D- of the connector are on PB14/PB15 (pins 56/57, OTG_HS_DM/DP, internal PHY), where ST's ROM USB loader does not run, so the first flash (and recovery) is a cut USB cable on TP1 / TP4 / TP13 / TP14 with PP1 bridged (`../firmware/README.md`, "First time, over USB"); SWD (J2) and the ROM UART loader are alternatives. The bootloader key is R1C1 (mux 0 channel 0, read on PA0).
- **Test points**: TP1 VBUS, TP2 +3V3, TP3 +3V3A, TP4/TP5/TP12 GND, TP6-TP8 mux selects, TP9/TP10 mux 0 and 9 outputs, TP11 scan strobe, TP13 / TP14 FS USB, TP15 / TP16 UART (`kicad/netlist.md`).
- **Silk label** `steno-board rev 2 g<hash>` must name a real commit (no `.dirty`). After committing any board change: `python3 tools/relabel.py`, `make check`, commit the board.

## 2. Commands (from the repository root)

```
TMPDIR=~/.cache/tmp make check          # DRC, ERC, plate DRC, USB pair, bottom holes, nothing through the top, standoffs, outline margin, BOM
make fab                                # Gerbers + drills into pcb/fab/ (not committed; never upload without the owner's yes)
make cad && make fabpack                # cad/ checks, then the ready-to-send folder cad/fab/ (docs/manufacturing.md)
python3 -I pcb/tools/check_tht_tops.py  # one check alone; the others are check_*.py in pcb/tools/
```

Other tools: `tools/standoffs_for_pitch.py` (only after a pitch change in `layout.json`), `tools/check_standoffs.py --suggest` (candidate hole points), `tools/ldo_thermal.py` (LDO temperature model, about 10 s), `tools/render_outline.py` (`make outline`), `tools/relabel.py` (board label to HEAD). Run KiCad with `kicad-cli pcb drc --severity-all --refill-zones` if you want the raw report. After a run of `generate.py`, `git checkout kicad/steno_fp.pretty` (it only rewrites UUIDs there) and `find kicad -name '*.lck' -delete`.

## 3. Regenerating and re-routing the board

`make pcb` (= `python3 pcb/tools/generate.py`) writes an **unrouted** board over `pcb/kicad/steno.kicad_pcb`: commit first. Parameters at the top of `generate.py` (`RIM`, pitch-dependent positions derive from `layout.json`, `STANDOFFS`, sensor, finish, mask). Then route with the one-command pipeline:

```
(cd pcb/router && cargo build --release)              # the Rust maze router, once
nice -n 10 pcb/tools/route_all.sh ~/.cache/steno-route   # result: ~/.cache/steno-route/final.kicad_pcb, check log: drc.log
```

`route_all.sh` stages (read the script, it is the reference): `route.py --scripted-only` (USB pair, CC2, GND and +3V3A fan-out vias, MCU pin fan-out) -> the Rust router on the delicate local MCU nets first (crystal, reset, REXT, VCAP, VDD12OTGHS, BOOT0, ADC nets, CC1/CC2), locked -> `route.py --resume --lock-existing` (Freerouting for the bulk, 5 passes) -> `strip_pad_vias.py` (removes every via whose disc touches SMD pad copper, and the track pieces hanging on it; plane fan-out vias are kept) -> the Rust router for the rest (it does not put vias inside SMD pads) -> `repair.py` (clearance repair loop) -> `planefix.py` -> `gnd_pad_vias.py` (MCU pads 49 and 99, J1 A1/A12: a stub and a GND via next to the pad; on MCU pads 49 and 99 the via centre still ends up inside the pad) -> `gnd_islands.py` -> `finalize.py` (dangling copper removal, zone refill) -> up to 3 more Rust passes (the third may use `--allow-pad-vias`: a via in a pad beats an open net) -> `check_drc.py --pcb`. If nets are still open after that, the Freerouting step is repeated on the same pre-routed board, up to 3 attempts in all (`ATTEMPT`, `retry.log`). The nothing-through-the-top check (`check_tht_tops.py`) is not part of the script: it runs in `make check` after you copy the result. Copy `final.kicad_pcb` to `pcb/kicad/steno.kicad_pcb` only after `drc.log` shows 0 unconnected, then `python3 pcb/tools/relabel.py` and `make check`. Freerouting is not deterministic: a re-run gives a different board, so a tiny change is better applied as a delta on the committed board than by re-routing.

**Keep-outs.** Tracks and vias stay 1.6 mm from the centre of each of the 21 standoff holes: the 1.1 mm hole radius plus 0.5 mm of mask-covered land (`router/export_board.py`, `tools/fr_roundtrip.py`). A standoff head reaches about 2.3 mm, so a track may pass under a head as long as the mask covers it.

**Reproducibility.** `make layout`, `make outline`, `make print` and `tools/plate.py` give byte-identical files on a rerun. `generate.py` writes `bom.csv`, `netlist.md`, the schematic, symbols, `libhmk-analog.json` and `plate-outline.json` identically too, but KiCad assigns fresh UUIDs on every save, so `steno.kicad_pcb` and `steno_fp.pretty/*.kicad_mod` differ in bytes from run to run (placement and nets do not).

**Freerouting setup** (checksum-verified, user space, no sudo): the native `freerouting-cli` 2.5.0 crashes (`BoardSnapshotManager.serialize`, a missing GraalVM serialization config); use the jar `freerouting-2.5.0.jar` (GitHub asset digest `sha256:f6f51bb02245e8e717f9359bd260cc9c5c0b1bc0acc8b7cb2cd5b8ffeb5de3c7`) in `~/.local/share/freerouting/2.5.0/` with the Temurin JRE 25.0.5.1 unpacked in `~/.local/share/freerouting/jre25` (class version 69: JRE 21 fails; Adoptium checksum `2edef9e4f81ec5ee426d023336d4cfbd7b4644e99884e7a73a6a867b70b17acf`). Headless flags `-Djava.awt.headless=true --gui.enabled=false` are required or the jar aborts after the fanout stage. `tools/fr_roundtrip.py` does board -> Specctra DSN (GND released as `Ground`, inner zones dropped) -> jar -> SES import -> refill; it writes into `~/.cache/steno-fr/`, never into `kicad/` unless `--out` says so. The router details: `router/README.md`.

## 4. Lessons that still hold

- Freerouting must not see GND as net-less copper (it routes through it): GND is its own class `Ground` and is passed `-inc Ground`; `fr_roundtrip.py` renames the DSN class `Ground,Default` to `Ground` for KiCad 10. With inner GND planes in the DSN (`type power`) Freerouting flags every other-net via and crawls (over 50 minutes): drop the inner zones from the DSN.
- `pkill -f <pattern>` inside the same shell command kills the shell (exit 144). Two background solver runs overwrite each other's `tools/usb_pair.json` entries (read-modify-write): run `diffpair.py --fit` one at a time.
- Positions in the strip tables are dx from `USB_X`, dy from the back edge (`SWD_POS` was once added to `USB_X` twice).
- KiCad zone thermal spokes can starve between close parts; the 4-layer GND zones use full pad connection. A rim stitching via next to a part trips the clearance rule (vias are skipped near courtyards).
- KiCad compares courtyards only on the same side (`check_bottom.py` covers the switch holes). `FOOTPRINT.Duplicate()` returns a bare `BOARD_ITEM`. Keep one board per python process when you remove zones (SWIG object errors otherwise). Run `check_all.sh` with `TMPDIR=~/.cache/tmp` (it uses `mktemp`).
- ST's site and Artery's download URL time out (use the LCSC mirror); the JLC parts API (`jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList`) gives LCSC numbers, stock, prices and datasheet links.
- A pitch change is `standoffs_for_pitch.py`, `generate.py`, the routing pipeline, copy, checks, `make cad`.

## 5. Unverified numbers on the board

The authoritative list with the way to settle each is `../docs/STATUS.md` section 2. The ones that belong to this directory:

| Item | Status | What settles it |
|---|---|---|
| Switch footprint (pegs 1.70, centre hole 5.20, sensor 4.30 mm off centre, 71 switches turned 180 degrees, R1C7 and T1-T4 not) | from the Gateron drawing, not a sample | caliper and fit tests (`../docs/bringup.md` A1-A3) |
| Field at the sensor through 1.2 mm of PCB; SC4702 above 72.5 mT; "-N" polarity | UNVERIFIED | bench test (A5) |
| USB-C: 0.6 mm stake length, 3.31 mm height | distributor listing and datasheet maximum | sample and the GCT drawing |
| 3 GND vias in SMD pads (U301 pad 1, U300 pads 49 and 99; count method in `../docs/STATUS.md` section 1), none plugged or capped; +3V3 feed width 0.15-0.2 mm; no In2 GND island under the crystal; MCU supply decoupling 2.0-6.9 mm from the pins (VDD pin 11, VDD12OTGHS cap the longest) | design choices, not measured | `../docs/STATUS.md` 2.2 |
| VDDA ramp (VDDA through 0.47 ohm and a ferrite), LDO +46 C at 0.65 W, 12 pF crystal load caps, 48 us scan | models and arithmetic | first board, `../docs/bringup.md` B3-B5, B9 |
| USB pair 89.6 ohm and its length match | calculated by `diffpair.py`, `check_usb.py` | TDR on a sample, or error-free transfers under load |
| STM32F723VET6, SN74LV4051ADR, USB4105-GF-A-060 stock (0 at LCSC); ferrite `C1017` not listed at LCSC | open | distributor stock check; pick a replacement ferrite |
| embassy USB High-Speed on a real F723 (the PHY code has never run on hardware) | UNVERIFIED | STM32F723E-DISCO test before ordering |
| Datasheet audit: PTC F1 derates to 0.35 A at 60 C (load about 250 mA), crystal ESR 30 vs 40 ohm, about 250 mA drawn before enumeration, USB-C board edge 0.575 mm more overhung than the GCT drawing, TVS clamp above the LDO's 6.5 V (accepted) | open | `../docs/STATUS.md` 2.1 and 2.2 |

## 6. Open decisions for the owner

See `../docs/STATUS.md` section 3 (JLC upload, PTC part, USB-C board edge and plug pocket, partial assembly, case process, plate material, keycaps, flash-save stall and the 16 KB profile sector, boot-slot semantics, USB-C part) with a recommendation for each. Stencil and reflow (recommended) versus iron only: a 254.8 x 132.8 mm board needs a large hot plate, hot air or an oven.
