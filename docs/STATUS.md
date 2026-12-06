# Status: what is done, what is open, what the owner decides

Last full re-verification: 2026-12-05 on rev B, branch `revb-decoupling` (`make check`, `make test`; `make cad` and `make fabpack` rerun on rev B 2026-12-05, branch `revb-cad`: ALL CHECKS PASSED, 0 FAIL). Later commits that only touch docs do not change these results. Nothing is ordered, uploaded or built. The board has never been powered and the firmware has never run on hardware. Everything marked "verified" below means a script or tool run on this checkout; "read" means taken from a datasheet or drawing and not measured. What changed since the first routed board: `docs/CHANGELOG.md`.

Run from the repository root unless a path says otherwise. `TMPDIR=~/.cache/tmp` keeps scratch off the RAM-backed `/tmp`.

Each open item is listed once, in section 2 (hardware, with how to verify it) or section 3 (owner decisions). Other documents point here instead of repeating the numbers. How the parts fit together and what is planned (two-chip steno, keymux tag-team, firmware roadmap): `docs/ARCHITECTURE.md`.

## 1. Done and verified

| Claim | Verify with | Result on this commit |
|---|---|---|
| 4 copper layers (F.Cu, In1 GND plane, In2 +3V3A plane with GND islands under the USB pair, B.Cu), 1.2 mm, about 254.8 x 132.8 mm, 76 keys, 22 standoff holes; rev B adds the ESP32-S3 brain (`pcb/README.md` 2b) | `make check` (prints `DRC`, `Outline margin`, `Standoffs`), `cad/out/summary.json` | DRC 0 violations / 0 unconnected (4 USB-C pad-under-switch notes allowed by the checker), ERC 0, plate DRC 0 |
| Outline is 2.50 mm from every keycap (2.00 mm beyond the key cells) | `python3 -I pcb/tools/check_outline.py` | `outline margin ok: 2.50-2.74 mm` (the upper end is inside the 1 mm fillets) |
| All electronics on the underside, only switches and standoffs on top | `make cad` (check `PCB layers / parts on the underside`) | 407 parts on the bottom (rev A 384 + 23 brain parts), 0 on the top (top side = 76 switches + 22 standoffs); 405 modelled (J2, J400 not fitted). Rev B parts clear the case floor by 1.20 mm at least (U402 SOT-223 1.80; ESP32-S3 0.90, WSON 0.80, 0402 0.60); the case, posts and USB-C pocket needed no change (`cad/ASSEMBLY.md` "Rev B brain parts") |
| Nothing pokes out of the PCB top (USB-C stakes included) | `python3 -I pcb/tools/check_tht_tops.py` (also a step of `make check`), `make cad` (`USB-C leads above the PCB`) | 0 protrusion; J1 is allowed only with the stated 0.6 mm stake length, see 2.1 |
| USB pair length match and coupling | `python3 -I pcb/tools/check_usb.py` | `all USB pair checks passed`: D+ 132.23 mm, D- 132.18 mm (0.05 mm apart), 90.53 mm coupled at 0.15 mm gap, 190 of 190 samples over the GND plane; the 89.6 ohm figure is calculated, not measured |
| No bottom part sits under a switch hole, standoffs spaced and clear | `check_bottom.py`, `check_standoffs.py` (both in `make check`) | 0 hits, 0 violations (nearest-neighbour 19.5 to 40.7 mm) |
| BOM matches the board | `python3 -I pcb/tools/check_bom.py` | passed. FB1 is Sunlord GZ2012D601TF (`C1017`, 600 ohm, 500 mA, 0.3 ohm DCR; an earlier lookup returned no product, a 2026-11-29 search lists it): check stock in the LCSC upload, fallback ZE ZECB201209A601-0A500 (`C18734493`, same ratings) |
| Case and stack: 22 posts, thinner stack (3.0 mm lower standoff + 1.30 spacer, M2x5 button top screws, countersunk M2x3 bottom screws, 1.0 mm feet), 20.05 mm total | `make cad` (needs the venv in `cad/README.md`; writes `cad/out/check-report.txt`) | 49 PASS, 0 FAIL, 3 WARN, 6 INFO (WARN: peg fit, spacer reading, USB-C plug mating depth; all three are listed in 2.1) |
| USB-C plug fits through the wall: mouth 0.97 mm behind the wall face, mated overmould face 0.88 mm outside it, 9.24 x 3.46 opening and 12.74 x 6.96 x 0.87 cable relief, both the shell's rounded outline grown evenly (0.15 / 1.9; port 0.10 behind the relief floor; the relief notches the case bottom) | `make cad` (checks `USB-C opening clears the connector`, `USB-C plug pocket`, `USB-C plug mating depth`), `cad/ASSEMBLY.md` "USB-C plug fit" | all PASS (2026-12-03); real cables untested: 2.1 |
| Routing pipeline is reproducible | `pcb/tools/route_all.sh` (steps in `pcb/README.md` 3); the committed board was produced by it | re-routed 2026-11-30 to `pcb/fab_spec.json` (`python3 pcb/tools/check_spec.py`: 0 violations); 3220 track segments and 766 vias, ratsnest 0; since then J1 moved 0.75 mm out and 19 trespass hops added (`pcb/tools/fix_trespass.py`): 2394 segments, 804 vias on 2026-12-02. Rev B routed as a delta on that board (`pcb/tools/route_delta.sh`, rev A copper locked and unchanged): 2783 segments, 893 vias on 2026-12-05 |
| Rev B brain decoupling: each cap at its pin, GND via at each | `python3 -I pcb/tools/check_decap.py --list` (in `make check`) | 11 caps (0402): 0.1 uF, flash and 22 pF 1.13-1.88 mm from their pins (limit 2.0), 1 / 10 uF 1.62-2.59 mm (limit 3.0), pad centre to pad centre; GND via 0.65 mm from each GND pad. Were 2.7-13.1 mm |
| Fab pack | `make fabpack` after `make cad` | writes `cad/fab/` (git-ignored) with `MANIFEST.md` (SHA-256 of every file). The `MANIFEST.md` of a pack records the commit it was made from and says `+ uncommitted changes` if the tree was dirty: **regenerate on a clean tree at the commit you order from** |
| Firmware host tests and lints | `cd firmware && cargo test && cargo clippy --all-targets -- -D warnings && cargo fw-clippy && cargo fmt --all --check` | 2026-12-05 (`fw-roadmap`): `cargo test` 364 passed / 0 failed (keyengine 54, common 292, calib 11, bench 7; was 269), host clippy and `cargo fw-clippy` clean, `cargo fmt --all --check` clean, release app 84,252 bytes flash of 448 KB (52 KB static RAM), bootloader 20,292 of 32 KB |
| Firmware audit fixes (all host-tested) | `firmware/README.md` | Fn media key no longer freezes the keyboard reports, instruction cache on, boot-key read waits 500 us for the key's RC filter, remote wakeup, mux settle 1 us (scan about 48 us, calculated), ADC DMA buffer in SRAM1, `flash.sh` accepts only the 320 KB app region. Open firmware items: 2.5 |
| Firmware features merged: live profiles (4 slots), SOCD (8 pairs per slot), measurement mode (protocol 3), `lykboard-bench`, bootloader asks for 500 mA, unused GPIOs parked in analog mode, recovery by SWD or the ROM UART bootloader | `firmware/README.md`, `firmware/docs/hid-profiles.md`, `firmware/docs/benchmarking.md`; `cargo run -p lykboard-bench -- --selftest` | host-tested against a simulated board only (`--selftest`: sweep, repeat, scan and rate PASS) |
| First flash and recovery over a plain USB cable (the chip's ROM USB loader only listens on PA11/PA12, so FS+ / FS- test pads TP13 / TP14 carry them; the USB-C is on the HS pins PB14/PB15) | `firmware/README.md` "First time, over USB" | cut USB cable on TP1 (VBUS) / TP4 (GND) / TP13 (FS+, PA12, pin 71) / TP14 (FS-, PA11, pin 70) with PP1 (BOOT0 to 3V3) bridged, `dfu-util`; also SWD via J2 or the ROM UART loader (TP15 RX = PA10, TP16 TX = PA9; PP2 = NRST to GND). Pad names, nets and pins checked against `pcb/kicad/steno.kicad_pcb` and `tests/test_pcb_pads.py`; none run on a board |
| Generated files are reproducible | rerun `make layout`, `make outline`, `make print`, `python3 pcb/tools/plate.py`, `make cad` (STEP, STL, renders) | byte-identical (`git status` clean after each). `generate.py` rewrites `bom.csv`, `netlist.md`, the schematic, symbols and tables identically, but KiCad gives `steno.kicad_pcb` and `steno_fp.pretty/*.kicad_mod` fresh UUIDs on every run (`make pcb` also overwrites the routed board) |
| CI is ready, not run | `.github/workflows/check.yml` | 5 jobs: `test`, `pcb`, `cad`, `firmware`, `slow`; the repository is private; the commits after `78e64fe` (2026-11-28, the last one on `origin`) are local only, and the workflow has not run on a real runner. Pushing needs the owner's yes |

Counts that depend on the counting method (read this before quoting them): vias whose **centre** lies inside an SMD pad (pcbnew hit test) were **3** of the 723 when counted on 2026-11-30 (the board now has 893 vias: recount), all GND: U301 pad 1 and U300 pads 49 and 99 (this count was 39 on the previous board and 31 before that); none sits in a 0603 / 0805 / SOT-23 pad. A stricter rule, any via disc touching SMD pad copper, is what `python3 -I pcb/tools/strip_pad_vias.py pcb/kicad/steno.kicad_pcb /dev/null --list` reports: 0 to remove, 203 kept plane fan-out vias (2026-12-05: +3V3A 93, GND 108, MUX_S0 / MUX_S1 1 each, placed beside the sensor and mux pads) and 4 shell-stake overlaps on J1. The number depends on the definition: recount with the rule you care about before quoting it. The board setup tents vias and asks for no plugged, filled or capped vias; see the via row in 2.2.

## 2. Open: unverified numbers and hardware gates

### 2.1 Mechanical and part numbers (cheap, do first; none needs the PCB)

| Item | Why it is open | How to verify |
|---|---|---|
| USB4105-GF-A-060 shield stake length 0.6 mm | Taken from a distributor listing; the GCT drawing for the -060 was not confirmed. If longer than the 1.2 mm board minus mask, a stake would poke through the top under the R1C7 switch | Read GCT's drawing; with a sample measure the stake with calipers. `python3 -I pcb/tools/check_tht_tops.py` has the number in `ALLOWED` |
| USB-C height 3.31 mm | Datasheet maximum, no 3D model | Caliper the sample; rerun `make cad`. The floor pocket leaves only 0.79 mm of floor under it |
| USB-C board-edge distance and plug fit | GCT's drawing puts the board edge 2.60 mm in front of the front shell stakes; the KiCad footprint has 2.025 mm, and J1 sits 0.75 mm further out since 2026-12-02 (`USB_EDGE_FROM_A_ROW` 6.03 mm in `pcb/tools/generate.py`, footprint mark 6.78). Model: mouth 0.97 mm behind the wall face, mated overmould face (GCT: 1.85 mm minimum in front of the mouth) 0.88 mm outside it; if the part sits as deep as the drawing says, 1.55 mm and 0.30 mm. The spec overmould size, shell size and your cables were not measured | First 3D print: seat the cables you use, caliper the real mouth-to-face distance and check the shell sits centred in the 0.15 mm gap (`cad/ASSEMBLY.md` "USB-C plug fit", open question 0). A mouth deeper than 1.85 mm would need the board edge changed before ordering |
| Peg holes 1.70 for 1.70 +-0.05 pegs | Line to line, up to 0.025 mm interference per side (`make cad` WARN `switch peg / post fit`) | Test-fit a sample switch (`docs/bringup.md` A3); if tight, set the NPTH holes to 1.75 in the footprint (`pcb/tools/generate.py`) and rerun `make check` |
| Spacer 1.30 mm vs the other drawing reading | 1.30 = 2.50 - 1.20 assumes the 1.20 board in Gateron's section is the PCB and the case bottom rests on it; the sheet also gives 1.20 as latch to shoulder (`make cad` WARN `OPEN: upper spacer reading`) | Switch clipped into a 1.2 mm plate on a 1.2 mm scrap board; measure board top to plate top (`docs/bringup.md` A2). Trim with 0.3 mm washers |
| 0.50 mm post clearance under a 3.0 mm standoff | The switch post ends 2.50 below the PCB; 0.50 mm air is the minimum, 0.45 mm worst case with +0.05 post tolerance | Caliper the post length on a sample; if short, use a 3.5 mm standoff (costs 0.5 mm of height) |
| Stem height 3.6 mm, bottom-out margin 0.10 mm | Scaled off a drawing, +-0.2 mm; the margin may be negative | Measure stem top to housing on a sample (`docs/bringup.md` A4) |
| Switch body 14.00 +-0.05 in a 14.00 +0.05 / -0.02 window | Possible 0.035 mm press fit per side; an FR4 plate is routed to +-0.2 mm | Fit all samples in the plate before ordering more (`docs/manufacturing.md` section 3) |
| Plate edge held by tape only | Farthest edge point is 40.2 mm from a screw | Test-fit with real tape (`docs/bringup.md` C) |
| Sensor side of the switch | The Hall sensor sits 4.30 mm from the switch centre; which side (logo side or the other) is read from the drawing, so 71 switches are modelled turned 180 degrees and 5 (R1C7, T1 to T4) not | Look at a sample switch against a board (`docs/bringup.md` A1) |
| Case and part assumptions | Bottom part heights are datasheet maxima (no 3D models); standoff hex size 3.5 mm across flats (tightest 0.43 mm to the PP1 pads); feet are 6 pads 1.0 mm high; the film tape product and bond; the 0.8 / 1.0 mm lap joint printing | Test-fit print with real standoffs, tape and feet (`docs/bringup.md` C, `cad/ASSEMBLY.md` open question 8) |
| F5 cap: black blank availability, price, stem fit, skirt clearance | Not seen on a real Jade; SP Keyboards pages could not be fetched | Order 5 caps with the samples (`docs/bringup.md` A4, `docs/keycaps.md`) |

### 2.2 Electrical gates (need the board or the discovery board)

The datasheet audit of 2026-11-29 (ST DS11853 Rev 8 read through a mirror, TI SCLS428K, the GCT USB4105 drawing, Diodes AP2114, Bourns, Semiment SC4702) found no blocker. Its open items are the rows marked "audit".

| Gate | Why it is open | How to verify |
|---|---|---|
| USB High-Speed on the F723 internal PHY, 8 kHz | The PHY firmware (`firmware/board/src/usb.rs`, written from ST's sources) has never run on hardware. The whole MCU choice depends on it | STM32F723E-DISCO: `lsusb -t` shows 480M, reports 125 us apart (`docs/bringup.md` A7), again on the board (B7, B8) |
| VDDA ramp | VDDA is also the sensor supply, behind 0.47 ohm and a ferrite; the ramp is modelled, not measured | Scope TP2 (VDD) and TP3 (VDDA) together at plug-in; VDDA must not exceed VDD by more than a diode drop (B3) |
| MCU supply decoupling (audit) | Each MCU supply pin has its 100 nF or 2.2 uF cap 2.0 to 6.9 mm away (pad centre to pad centre, measured here; the audit counts 4 to 8 mm of copper, not re-measured), through the planes. Longest: VDD pin 11 (6.2 mm, C320) and the VDD12OTGHS cap C314 (6.9 mm). VDD pin 100 shares C320 (4.1 mm) | Scope the supply at those pins during the first scan and for resets under load (B3, B9) |
| +3V3 feed width 0.2 mm | The +3V3 routing to the MCU is 0.15 to 0.2 mm wide tracks (counted from the board: 132 segments at 0.2, 8 at 0.15; +3V3A tracks are 0.25 to 0.4 mm) because In2 is the +3V3A plane, not +3V3. Estimated drop is small at about 0.23 A typical, not measured | Compare TP2 against the MCU VDD pins under full scan load (B2, B9) |
| HSE crystal (audit, decided 2026-11-29) | Replaced the Yajingxin TAXM25M4RDBCCT2T (datasheet ESR 30 ohm, LCSC listing 40 ohm) with the YL (Failong) 3S25000068, LCSC C516567, ESR 30 ohm on its listing: gm_crit 0.50 mA/V against the MCU's 1 mA/V limit (2x margin). Its own datasheet PDF was not read, only the LCSC listing summary. The 12 pF load caps are estimates. In2 is the +3V3A plane with GND islands only under the USB pair, so there is no GND island under the crystal (In1 is the solid GND reference); not simulated | Read the YL datasheet's ESR and C0 when it arrives; measure start-up cold
| PTC F1 hold current (audit, decided 2026-11-29) | Replaced the 0.5 A MF-NSMF050-2 (derates to 0.35 A at 60 C) with the 0.75 A MF-NSMF075-2, LCSC C89653, same 1206 footprint. It is rated 6 V (USB 5.25 V max) and trips at 1.5 A. The load is about 250 mA (budget: 229 mA typical, 333 mA planning, `pcb/README.md` 5.4) | Measure the real current on a bench supply (B2) and the PTC temperature after 10 minutes at full scan (B4)
| Pre-enumeration current (audit) | USB 2.0 allows 100 mA before enumeration; the board draws about 250 mA. Most hosts allow it; a strict hub or host may refuse the port. The bootloader and app ask for 500 mA | Plug into a bench supply with a 100 mA limit and into a few real ports and hubs (B2, B7); note any that do not enumerate |
| VBUS TVS clamp (audit, accepted) | The SMF5.0A clamps above the AP2114's 6.5 V absolute maximum on a large surge. Accepted for a desk keyboard | none planned; revisit if the board is used with an unknown supply |
| Vias in SMD pads | 3 GND vias are centred in SMD pads (U301 pad 1, U300 pads 49 and 99); none on 0603 / 0805 / SOT-23 pads; 203 plane fan-out vias have their disc touching a pad edge (counting methods: section 1). The board tents vias, no plugging, filling or capping | Ask the fab whether vias at pad edges need anything; inspect the first board's pads under magnification (`docs/bringup.md` B1) |
| Sensor range, clipping, polarity | SC4702 (+-72.5 mT linear) under a Jade magnet through 1.2 mm FR4 | `docs/bringup.md` A5, then `lykboard-calib status` (B10) |
| LDO heat | +46 C open air at 0.65 W is a model | Thermometer after 10 minutes at full scan (B4) |
| Scan time 48 us | Arithmetic (8 x (1 us settle + 4 us ADC1 + 1 us overhead)); the 1 us settle is a computed need of about 150 ns | Measure TP11 (PE10) (B9) |

### 2.3 Board bookkeeping

- The silkscreen label is `lykboard rev 2 g<hash>` (now `g0418fa1`, a real commit); it must name a real commit without `.dirty` (read it with pcbnew or on the silk). After committing any board change run `python3 pcb/tools/relabel.py`, `make check`, and commit the board.
- `pcb/kicad/drc-report.txt` is from the current board; it lists 5 raw notes (2 `pth_inside_courtyard` and 2 `npth_inside_courtyard` for the USB-C under the R1C7 switch, and 1 library-footprint mismatch), which `check_drc.py` allows by design, so it differs from the "0 violations" that `make check` prints. `pcb/kicad/erc-report.txt` and `plate-drc-report.txt` are from 2026-11-28; `make check` is the current ERC and plate DRC.
- `pcb/kicad/netlist.md` line 5 says "22n C0G" for the per-key filter capacitor; the BOM part is X7R 0805 (`bom.csv`, C107147; C0G 0805 is not stocked). The text is written by `pcb/tools/generate.py` (the `Per-key sensor nets` line): fix the literal there and regenerate `netlist.md` without touching the routed board (`STENO_OUT=~/.cache/gen-out make pcb`, then copy the file).
- `cad/fab/` is generated and git-ignored: run `make cad` then `make fabpack` after the final board commit and check its `MANIFEST.md` before any upload.

### 2.4 Prices, stock and vendor facts

None of these are verified live except the LCSC lines marked LIVE in `docs/shopping-list.md`: Mouser, DigiKey, SP Keyboards, kit and Pinecil prices are snapshots; there is no price at all for the PCB, plate, shipping, duty, print services or feet. The vendor limits in `docs/manufacturing.md` were read from vendor pages on 2026-11-28. Get live quotes before treating any total as a budget.

### 2.5 Firmware (host-tested only; the 13-item "Hardware gate" list in `firmware/README.md` is the full set)

| Item | State | How to verify |
|---|---|---|
| Scan is not tied to the USB start-of-frame | The scan runs on its own 125 us ticker, not locked to the host's microframes, so the phase between a scan and the IN slot that sends its report is arbitrary and can walk; the added latency then lies anywhere between 0 and one period | `lykboard-bench scan --seconds 300` (`report_latency_us`, `start_jitter_us`) and the PE10 / TP11 pulse against the bus (`firmware/docs/benchmarking.md` tests 4 and 5); decide on SOF alignment only if the numbers matter |
| Profile save stalls USB and keys | Done on branch `fw-roadmap` (2026-12-05): A/B store in two 16 KB sectors, a save erases 16 KB (a few hundred ms, not measured) instead of 128 KB (about 2 s) | Time a `lykboard-calib profile save` on the board (`firmware/README.md` hardware gate 11) |
| Suspend current cannot meet 2.5 mA | The 76 sensors alone draw about 53 mA typical and stay powered; remote wakeup is on. A host or hub that enforces the suspend limit may cut the port | Suspend the PC with the keyboard plugged in: it must stay enumerated and wake the host on a key (`docs/bringup.md` B13); measure the suspended current |
| Bring-up checks not yet possible | The scan loop restarts the ADCs and DMA silently when a step times out (`app/src/scan.rs`, no counter yet); no code reads the OTG core ID | First power-up: scope PE10 (TP11) for a steady 125 us period and a pulse of about 48 us with no missing or stretched pulse; `lykboard-bench scan` shows `missed_scans` 0; read the OTG core ID register at start-up (not implemented yet) to prove the USB core answers |
| Everything in `firmware/README.md` "Hardware gate" | Unrun: clocks, ADC levels, flash sector map (taken from stm32-metapac, not RM0431), DFU path, bootloader entry, HID on real hosts, power, profiles, measurement mode. Also the `probe-rs` chip name `STM32F723VETx` | the item list there |

## 3. Owner decisions

| Decision | Recommendation |
|---|---|
| May the Gerber pack go to JLCPCB (quote and order)? | Yes, but only after the sample checks in `docs/bringup.md` A1 to A9 pass and the label is refreshed; upload exactly the files in `cad/fab/MANIFEST.md` and record the SHA-256 |
| PTC F1 and HSE crystal | Decided 2026-11-29: PTC is the 0.75 A MF-NSMF075-2 (C89653), the crystal is the YL 3S25000068 (C516567). `pcb/kicad/bom.csv`, `pcb/tools/generate.py` and `docs/order/lcsc.csv` are updated; the board layout is unchanged (same footprints) |
| USB-C board edge (0.575 mm more overhang than the GCT drawing) and plug pocket (`USB_POCKET_OPEN_BOTTOM`) | Keep the footprint edge (the plug mates by 0.125 mm only because of it) and test your own cables on the first print; turn on the open-bottom pocket if one stops short, and revisit the edge only if the real mouth measures deeper than 1.85 mm behind the face |
| Partial assembly at the fab (SMT only: MCU, muxes, passives), switches and USB-C by hand? | No for board 1: a hand-built first board lets you power the chain and check B1 to B5 before 76 sensors are on it. Revisit for a second board (`cad/fab/BOM-CPL-NOTE.md`) |
| Case process: home FDM two halves, MJF nylon, or CNC? | Home FDM fit print of one half first, then MJF PA12 for the final; MJF shrink (+-0.4 %) is the risk for the 0.3 mm PCB gap (`docs/manufacturing.md` 3b) |
| Plate material: FR4 from the PCB fab or metal? | FR4 as a fit test first (cheapest, same order as the PCB); go to laser-cut metal only if the 14.00 windows fail the fit |
| Keycaps: F5 flat caps now or a cheap blank set first? | Cheap blank set first; the F5 stem fit on the Jade is unverified until a sample cap is pressed on (`docs/keycaps.md`) |
| Flash-save stall: `SaveProfile` erased a 128 KB sector, USB and keys dead for up to about 2 s | Implemented on branch `fw-roadmap`: bootloader 48 -> 32 KB, store A/B in sectors 2-3 (calibration + profiles + keymaps), app 448 KB (`docs/ARCHITECTURE.md` 3.4). Owner to confirm on merge |
| Boot-slot semantics: the slot active at `SaveProfile` becomes the boot slot (`firmware/docs/hid-profiles.md`) | Keep it (no separate boot-slot command); `typing` stays the fallback when the page is invalid |
| Lock the scan start to the USB start-of-frame (firmware): the scan runs from a free-running 125 us ticker, so 8 kHz supply noise lands at a drifting phase | Decide after the 3V3A ripple measurement (`docs/bringup.md` 10a). If the 8 kHz ripple is about 1 count or more, lock the scan to SOF so the error becomes a constant per-key offset that rest calibration removes; it needs the OTG-HS SOF interrupt in `firmware/board` (hand-written PHY code) and is untestable without the hardware |
| Per-key rest tracking and a bottom-out ratchet (firmware): there is explicit calibration only, so temperature drift of a few counts is not followed | Build it after the board shows real drift (`docs/bringup.md` 10a): a slow tracker on rest values while a key is up and stable, opt-in per profile; pure logic in `firmware/common`, host-testable |
| VREFINT and temperature slot (firmware, about 18 us every 16 to 64 scans) | Optional diagnostic only: VDDA cancels in the ratio, so it is not needed for correction |
| USB-C part: GCT USB4105-GF-A-060 has 0 stock at LCSC | Buy 1 from Mouser; the XKB clone is the cheap fallback only after measuring its stakes |

## 4. Exact next commands

```
# 1. Sample checks, no PCB needed: order the parts in docs/shopping-list.md section 1 ("Buy first"), then follow docs/bringup.md section A.

# 2. Re-verify everything on the commit you are about to send (from the repo root)
TMPDIR=~/.cache/tmp make check
make cad                      # venv: cad/README.md; writes cad/out/check-report.txt
make fabpack                  # writes cad/fab/ and MANIFEST.md; nothing is uploaded

# 3. Only if the board must be regenerated and re-routed (make pcb overwrites the routed board: commit first)
make pcb
(cd pcb/router && cargo build --release)
nice -n 10 pcb/tools/route_all.sh ~/.cache/steno-route    # result: ~/.cache/steno-route/final.kicad_pcb, DRC summary in drc.log (several minutes; retries Freerouting up to 3 times; needs the Freerouting jar and JRE 25, see `pcb/README.md`)
# copy final.kicad_pcb to pcb/kicad/steno.kicad_pcb, then:
python3 pcb/tools/relabel.py && TMPDIR=~/.cache/tmp make check

# 4. Firmware (from firmware/)
CARGO_BUILD_JOBS=4 nice -n 10 cargo test
CARGO_BUILD_JOBS=4 nice -n 10 cargo fw-clippy
```

## Parts availability notes (2026-11-29)

- **SN74LV4051ADR mux:** Mouser shows no stock and a 26-week factory lead time (expected 2026-12-31 at the earliest). Search snapshots show it in stock at LCSC (C128414, about 1.7k to 3.5k pieces, minimum 5) and at DigiKey (one regional page shows 6,071; another says backorder): check live stock, order 10 from LCSC first, DigiKey as the fallback. A pin-compatible fallback exists, the Nexperia 74HC4051D (LCSC C9386, in stock, minimum 5), but its on-resistance at 3.3 V is higher and different between listings (80 to 120 ohm): do not use it without re-checking the scan settle time in `firmware/common/src/timing.rs`.

## Layout notes (from the 2026-11-29 research review; measured on the board)

- **`MUX1_OUT` near the USB pair: fixed 2026-11-29** (`562f2cc`). It ran 0.25 to 0.53 mm from the pair for about 7 mm on F.Cu (TI's USB layout note asks 0.76 mm). The two stretches were ripped up and re-routed with the pair as a keep-out: closest approach now 0.71 mm, the net is 117.3 mm (was 117.5) with the same 8 vias, DRC 0/0 and the USB pair checks pass. Whole-net re-routing was tried first and the maze router cannot close this net from scratch (it needs the Freerouting result), so only the stretches near the pair were redone.
- **Firmware:** the mux select pins and the strobe now use MEDIUM instead of HIGH edge speed (`firmware/app/src/scan.rs`), which cuts coupling into the sense lines; the 3 us settle leaves a large margin. Builds and clippy pass; not run on hardware.
- **Left for rev B, deliberately not changed:** D- has 5 vias and D+ 2 on the USB pair (TI asks to equalise; the length check already counts via delay, so this only affects mode conversion), C314 (VDD12OTGHS, 2.2 uF) is 6.9 mm from its pin (no documented limit), the +3V3 feed to the MCU is 0.15 to 0.2 mm tracks (measure TP2 against the MCU VDD pins first), and an NTC on a spare mux channel for temperature drift. Each needs a re-route of a crowded area for a small gain, so they wait for the first board.
- **Second research pass (2026-11-29, `notes-private/pcb-performance-research-2.md`):** keep the SN74LV4051A (the TMUX1308 has about 20x lower leakage but is not footprint-compatible, gain under 2 LSB; fallback CD74HC4051M96, LCSC C132065); keep the SC4702 (every pin-compatible 3.3 V alternative read draws 6 to 8 mA against 0.7 mA, over the USB budget for 76 keys); ADC settings (27 MHz clock, 15 sampling cycles, three ADCs on different channels) are right; a separate low-noise 3V3A regulator is rev B only if the 8 kHz ripple measurement still shows more than about 1 mV peak. Sources that could not be opened (st.com PDFs, RM0431, AN4073) are listed in the notes file; those claims are marked UNVERIFIED there.
