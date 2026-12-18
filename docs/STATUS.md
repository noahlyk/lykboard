# Status: what is done, what is open, what the owner decides

Last full re-verification: 2026-12-05 on rev B, branch `revb-decoupling` (`make check`, `make test`; `make cad` and `make fabpack` rerun on rev B 2026-12-05, branch `revb-cad`: ALL CHECKS PASSED, 0 FAIL). Board numbers refreshed 2026-12-07 on `main` (`check_usb.py`, `check_via_pad.py`, `check_decap.py`, `make cad`). Nothing is ordered, uploaded or built. The board has never been powered and the firmware has never run on hardware. Everything marked "verified" below means a script or tool run on this checkout; "read" means taken from a datasheet or drawing and not measured. What changed since the first routed board: `docs/CHANGELOG.md`.

Run from the repository root unless a path says otherwise. `TMPDIR=~/.cache/tmp` keeps scratch off the RAM-backed `/tmp`.

Each open item is listed once, in section 2 (hardware, with how to verify it) or section 3 (owner decisions). Other documents point here instead of repeating the numbers. How the parts fit together and what is planned (two-chip steno, keymux tag-team, firmware roadmap): `docs/ARCHITECTURE.md`.

## 1. Done and verified

| Claim | Verify with | Result on this commit |
|---|---|---|
| 4 copper layers (F.Cu, In1 GND plane, In2 +3V3A plane with GND islands under the USB pair, B.Cu), 1.2 mm, about 254.8 x 132.8 mm, 76 keys, 22 standoff holes; rev B adds the ESP32-S3 brain (`pcb/README.md` 2b) | `make check` (prints `DRC`, `Outline margin`, `Standoffs`), `cad/out/summary.json` | DRC 0 violations / 0 unconnected (4 USB-C pad-under-switch notes allowed by the checker), ERC 0, plate DRC 0 |
| Outline is 2.50 mm from every keycap (2.00 mm beyond the key cells) | `python3 -I pcb/tools/check_outline.py` | `outline margin ok: 2.50-2.74 mm` (the upper end is inside the 1 mm fillets) |
| All electronics on the underside, only switches and standoffs on top | `make cad` (check `PCB layers / parts on the underside`) | 409 parts on the bottom, 0 on the top (top side = 76 switches + 22 standoffs); 407 modelled (J2, J400 not fitted). Rev B parts clear the case floor by 1.20 mm at least (U402 SOT-223 1.80; ESP32-S3 0.90, WSON 0.80, 0402 0.60); `cad/ASSEMBLY.md` "Rev B brain parts" |
| Nothing pokes out of the PCB top (USB-C stakes included) | `python3 -I pcb/tools/check_tht_tops.py` (also a step of `make check`), `make cad` (`USB-C leads above the PCB`) | 0 protrusion; J1 is allowed only with the stated 0.6 mm stake length, see 2.1 |
| USB pair length match and coupling | `python3 -I pcb/tools/check_usb.py` | `all USB pair checks passed`: D+ 130.95 mm, D- 130.95 mm (0.001 mm apart) through U304, 79.21 mm coupled at 0.15 mm gap, 239 of 239 samples over the GND plane; the 89.6 ohm figure is calculated, not measured |
| No bottom part sits under a switch hole, standoffs spaced and clear | `check_bottom.py`, `check_standoffs.py` (both in `make check`) | 0 hits, 0 violations (nearest-neighbour 19.5 to 40.7 mm) |
| BOM matches the board | `python3 -I pcb/tools/check_bom.py` | passed. FB1 is Murata BLM21AG601SN1D (`C85837`, 600 ohm, 700 mA, 0.21 ohm DCR; 2026-12-07, the Sunlord `C1017` was delisted) |
| Case and stack: 22 posts, thinner stack (3.0 mm lower standoff + 1.30 spacer, M2x5 button top screws, countersunk M2x3 bottom screws, 1.0 mm feet), 20.05 mm total | `make cad` (needs the venv in `cad/README.md`; writes `cad/out/check-report.txt`) | 52 PASS, 0 FAIL, 2 WARN, 6 INFO (WARN: peg fit, spacer reading; both in 2.1) |
| USB-C plug fits through the wall: mouth 0.97 mm behind the wall face, mated overmould face 0.88 mm outside it, 9.24 x 3.46 opening and 12.74 x 6.96 x 0.87 cable relief, both the shell's rounded outline grown evenly (0.15 / 1.9; port 0.10 behind the relief floor; the relief notches the case bottom) | `make cad` (checks `USB-C opening clears the connector`, `USB-C plug pocket`, `USB-C plug mating depth`), `cad/ASSEMBLY.md` "USB-C plug fit" | all PASS (2026-12-03); real cables untested: 2.1 |
| Routing pipeline is reproducible | `pcb/tools/route_all.sh` (steps in `pcb/README.md` 3); the committed board was produced by it | re-routed 2026-11-30 to `pcb/fab_spec.json` (`python3 pcb/tools/check_spec.py`: 0 violations); 3220 track segments and 766 vias, ratsnest 0; since then J1 moved 0.75 mm out and 19 trespass hops added (`pcb/tools/fix_trespass.py`): 2394 segments, 804 vias on 2026-12-02. Rev B routed as a delta on that board (`pcb/tools/route_delta.sh`, rev A copper locked and unchanged): 2783 segments, 893 vias on 2026-12-05. Vias then moved off the SMD pads on that board (`pcb/tools/via_off_pads.py`, now the last step of both pipelines): 3089 segments, 894 vias on 2026-12-06; 893 after the audit fixes of 2026-12-07; the USB switch added its runs and 26 needless hop vias came out: 3173 segments, 896 vias on 2026-12-07 |
| Rev B brain decoupling: each cap at its pin, GND via at each | `python3 -I pcb/tools/check_decap.py --list` (in `make check`) | 11 caps (0402): 0.1 uF, flash and 22 pF 1.13-1.88 mm from their pins (limit 2.0), 1 / 10 uF 1.62-2.59 mm (limit 3.0), pad centre to pad centre; GND via 0.75 to 0.92 mm from each GND pad. Were 2.7-13.1 mm |
| Fab pack | `make fabpack` after `make cad` | writes `cad/fab/` (git-ignored) with `MANIFEST.md` (SHA-256 of every file). The `MANIFEST.md` of a pack records the commit it was made from and says `+ uncommitted changes` if the tree was dirty: **regenerate on a clean tree at the commit you order from** |
| Firmware host tests and lints | `cd firmware && cargo test && cargo clippy --all-targets -- -D warnings && cargo fw-clippy && cargo fmt --all --check` | run it for the current count. 890 host tests pass (2026-12-18). Release app 143.1 KB of 448 KB flash (125.7 without `brain`, 159.6 with `wireless`; 151.5 / 166.6 before the SRAM move: .data is no longer carried in flash), DTCM 30.1 KB = 46 % (wired), 33.0 KB = 50 % (wireless) of 64 KB (was 57.9 / 60.7), bootloader 22.5 of 32 KB; radio firmwares 197 KB (keyboard) and 36 KB (dongle) of 1 MB, brain 1.73 MB of its 2.5 MB slot: `firmware/BUILD-STATUS.md` |
| Firmware audit fixes (all host-tested) | `firmware/README.md` | Fn media key no longer freezes the keyboard reports, instruction cache on, boot-key read waits 500 us for the key's RC filter, remote wakeup, mux settle 1 us (scan about 48 us, calculated), ADC DMA buffer in SRAM1, `flash.sh` accepts only the 448 KB app region. Open firmware items: 2.5 |
| Firmware features merged: live profiles (4 slots), SOCD (8 pairs per slot), measurement mode, `lykboard-bench`, bootloader asks for 500 mA, unused GPIOs parked in analog mode, recovery by SWD or the ROM UART bootloader | `firmware/README.md`, `firmware/docs/hid-profiles.md`, `firmware/docs/benchmarking.md`; `cargo run -p lykboard-bench -- --selftest` | host-tested against a simulated board only (`--selftest`: sweep, repeat, scan and rate PASS) |
| First flash and recovery over the board's own USB-C (the ROM USB loader only listens on PA11/PA12; the switch U304 puts the connector there while BOOT0 is high) | `firmware/README.md` "First time, over USB" | bridge PP1, plug in, `dfu-util`. Fallbacks: cut cable on TP1 / TP4 / TP13 / TP14, SWD via J2, ROM UART loader (TP15 RX = PA10, TP16 TX = PA9; PP2 = NRST to GND). Nets and pins checked against the board; none run on a board |
| Generated files are reproducible | rerun `make layout`, `make outline`, `make print`, `python3 pcb/tools/plate.py`, `make cad` (STEP, STL, renders) | byte-identical (`git status` clean after each). `generate.py` rewrites `bom.csv`, `netlist.md`, the schematic, symbols and tables identically, but KiCad gives `steno.kicad_pcb` and `steno_fp.pretty/*.kicad_mod` fresh UUIDs on every run (`make pcb` also overwrites the routed board) |
| CI is ready, not run | `.github/workflows/check.yml` | 5 jobs: `test`, `pcb`, `cad`, `firmware`, `slow`. `main` is pushed to the private `origin`; the workflow runs on pull requests, pushes to other branches and by hand, **not on pushes to `main`**, and has not run on a real runner |

Vias against pads (2026-12-06, `python3 -I pcb/tools/check_via_pad.py`): of 896 vias none has its ring closer than 0.15 mm to an SMD pad's copper (hole: 0.25 mm), same net or not; the one exception is the 9 vias of the ESP32-S3 exposed pad (part of its footprint). The USB-C shield stakes (J1 SH, through-hole) still have two GND vias in their ring. The board setup tents vias and asks for no plugged, filled or capped vias.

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
| MCU supply decoupling (audit) | Each MCU supply pin has its 100 nF or 2.2 uF cap 2.0 to 4.6 mm away (pad centre to pad centre, measured on the board), through the planes. Longest: pin 19 (GND side, C324, 4.6 mm) and VDD pin 75 (C310, 4.0 mm) | Scope the supply at those pins during the first scan and for resets under load (B3, B9) |
| +3V3 feed width | In2 is the +3V3A plane, so +3V3 is tracks: mostly 0.4 mm, some 0.15 to 0.35 mm (counted from the board: 4 at 0.15, 3 at 0.18, 13 at 0.2 mm). Drop to the MCU 30.3 mV against 33 mV allowed (`pcb/tools/check_power.py`, calculated) | Compare TP2 against the MCU VDD pins under full scan load (B2, B9) |
| HSE crystal | Yajingxin TAXM25M4RDBCCT2T, LCSC C403946 (2026-12-07; the YL 3S25000068, C516567, had no stock). ESR 40 ohm on the listing, 30 max in its datasheet: gm_crit 0.67 mA/V at 40 ohm against the MCU's 1 mA/V limit (1.5x). The 12 pF load caps are estimates. In2 is the +3V3A plane with GND islands only under the USB pair, so there is no GND island under the crystal (In1 is the solid GND reference); not simulated | Measure start-up cold on board 1; tune the load caps |
| PTC F1 hold current (audit, decided 2026-11-29) | Replaced the 0.5 A MF-NSMF050-2 (derates to 0.35 A at 60 C) with the 0.75 A MF-NSMF075-2, LCSC C89653, same 1206 footprint. It is rated 6 V (USB 5.25 V max) and trips at 1.5 A. The load is about 250 mA (budget: 229 mA typical, 333 mA planning, `pcb/README.md` 5.4) | Measure the real current on a bench supply (B2) and the PTC temperature after 10 minutes at full scan (B4)
| Pre-enumeration current (audit) | USB 2.0 allows 100 mA before enumeration; the board draws about 250 mA. Most hosts allow it; a strict hub or host may refuse the port. The bootloader and app ask for 500 mA | Plug into a bench supply with a 100 mA limit and into a few real ports and hubs (B2, B7); note any that do not enumerate |
| VBUS TVS clamp (audit, accepted) | The SMF5.0A clamps above the AP2114's 6.5 V absolute maximum on a large surge. Accepted for a desk keyboard | none planned; revisit if the board is used with an unknown supply |
| Vias beside pads | No via ring within 0.15 mm of an SMD pad (section 1); 9 vias in the ESP32-S3 exposed pad by design; tented, no plugging, filling or capping | The exposed-pad vias can wick paste: check the QFN joint on the first board (`docs/bringup.md` B1) |
| Sensor range, clipping, polarity | SC4702 (+-72.5 mT linear) under a Jade magnet through 1.2 mm FR4 | `docs/bringup.md` A5, then `lykboard-calib status` (B10) |
| LDO heat | +46 C open air at 0.65 W is a model | Thermometer after 10 minutes at full scan (B4) |
| Scan time 48 us | Arithmetic (8 x (1 us settle + 4 us ADC1 + 1 us overhead)); the 1 us settle is a computed need of about 150 ns | Measure TP11 (PE10) (B9) |

### 2.3 Board bookkeeping

- The silkscreen label is `lykboard rev 2 g<hash>` (now `g8587ec0`); it must name a real commit without `.dirty` (read it with pcbnew or on the silk). After committing any board change run `python3 pcb/tools/relabel.py`, `make check`, and commit the board.
- `pcb/kicad/drc-report.txt` is from the current board; it lists 5 raw notes (2 `pth_inside_courtyard` and 2 `npth_inside_courtyard` for the USB-C under the R1C7 switch, and 1 library-footprint mismatch), which `check_drc.py` allows by design, so it differs from the "0 violations" that `make check` prints. `pcb/kicad/erc-report.txt` and `plate-drc-report.txt` are from 2026-11-28; `make check` is the current ERC and plate DRC.
- `cad/fab/` is generated and git-ignored: run `make cad` then `make fabpack` after the final board commit and check its `MANIFEST.md` before any upload.

### 2.4 Prices, stock and vendor facts

None of these are verified live except the LCSC lines marked LIVE in `docs/shopping-list.md`: Mouser, DigiKey, SP Keyboards, kit and Pinecil prices are snapshots; there is no price at all for the PCB, plate, shipping, duty, print services or feet. The vendor limits in `docs/manufacturing.md` were read from vendor pages on 2026-11-28. Get live quotes before treating any total as a budget.

### 2.5 Firmware (host-tested only; the 13-item "Hardware gate" list in `firmware/README.md` is the full set)

| Item | State | How to verify |
|---|---|---|
| Scan is not tied to the USB start-of-frame | Default build: the scan runs on its own 125 us ticker, so the phase to the IN slot walks (0 to one period of added latency). **Built, off by default:** `--features sof_lock` stamps every SOF with the cycle counter in the OTG interrupt and `steno_common::sof` (alpha-beta tracker, +-1.25 us slew per period, never skips a scan, falls back to the free-running period on 16 silent frames or 8 rejected SOFs) places the scan so the report is ready about 8 us before the IN token. Host-simulated only (`common/tests/sof.rs`: both oscillators +-50 ppm, jitter, missed SOF bursts, suspend/resume, host retiming, acquisition under 6 ms; locked report age about 20 us against a free-running mean of about 62 us); never run on a board | `docs/bringup.md` B9b: baseline `lykboard-bench scan --seconds 300`, then the `sof_lock` build; the scan summary now carries `board_diag.sof_lock` (state, losses, phase error, ppm). Enable by default only if the gain is over 20 us and `losses_total` stays 0 |
| Profile save stalls USB and keys | Shortened (2026-12-05): A/B store in two 16 KB sectors, a save erases 16 KB (a few hundred ms, not measured) instead of 128 KB (about 2 s) | Time a `lykboard-calib profile save` on the board (`firmware/README.md` hardware gate 11) |
| Suspend current cannot meet 2.5 mA | **Cannot be fixed in firmware.** The 76 sensors draw about 53 mA and the CPU about 90 mA with no Stop mode in USB suspend. Done: policy `keep` (default, as before) or `gate` (`lykboard-calib diag suspend gate`, wireless board only: Q703 / `SENS_OFF` PB11 in the locked netlist; sensors off between 16 ms polls, saves about 50 mA, a wake key takes up to 16 ms); a remote wakeup only after 5 ms of suspend and at most every 200 ms; suspend, resume and wakeup counts in `diag`. Host-tested state machine (`common/src/suspend.rs`); never run | Suspend the PC with the keyboard plugged in: it must stay enumerated and wake the host on a key; measure the current for both policies (`docs/bringup.md` B13a, expected 100 to 150 mA keep, about 50 mA less with gate). Real compliance needs Stop mode with an OTG HS resume wake (EXTI line 20) on the F723, or a hardware cut of the sensor rail and the MCU in suspend: a design item, not a bug |
| Bring-up checks | **Built (protocol 7 `Diag`, 0x53; `lykboard-calib diag`, `status`, `lykboard-bench scan`):** timeouts per ADC, DMA restarts, late scans, longest scan, report drops, boot self-test word (clocks locked, flash map, ADC reference, 3V3A in mV, OTG core ID answers, USB PHY LDO and PLL), reset cause (power-on, pin, software, watchdog, brown-out; the bootloader hands it over because it clears RCC_CSR at every reset), stack high-water mark, the OTG core ID / PHY state / enumerated speed read once the host configures the device, SOF-lock state, suspend counts, profile-save stall (last and longest). Decoding is host-tested (`common/src/diag.rs`, `common/tests/diag.rs`); every register read is unrun, and the factory-data addresses (flash size 0x1FF0_7A22, reference calibration 0x1FF0_7A2A) are from memory of the F72x map | `docs/bringup.md` B9a: `lykboard-calib diag` all clean; scope PE10 (TP11) for a steady 125 us period and a pulse of about 48 us; note the OTG core ID the board reads |
| Everything in `firmware/README.md` "Hardware gate" | Unrun: clocks, ADC levels, flash sector map (taken from stm32-metapac, not RM0431), DFU path, bootloader entry, HID on real hosts, power, profiles, measurement mode. Also the `probe-rs` chip name `STM32F723VETx` | the item list there |

## 3. Owner decisions

| Decision | Recommendation |
|---|---|
| May the Gerber pack go to JLCPCB (quote and order)? | Yes, but only after the sample checks in `docs/bringup.md` A1 to A9 pass and the label is refreshed; upload exactly the files in `cad/fab/MANIFEST.md` and record the SHA-256 |
| PTC F1 and HSE crystal | PTC is the 0.75 A MF-NSMF075-2 (C89653), the crystal the Yajingxin C403946. `pcb/kicad/bom.csv`, `pcb/tools/generate.py` and `docs/order/lcsc.csv` agree; same footprints |
| USB-C board edge (0.575 mm more overhang than the GCT drawing) and plug pocket (`USB_POCKET_OPEN_BOTTOM`) | Keep the footprint edge (the plug mates by 0.125 mm only because of it) and test your own cables on the first print; turn on the open-bottom pocket if one stops short, and revisit the edge only if the real mouth measures deeper than 1.85 mm behind the face |
| Assembly at the fab? | **Decided: none, the owner hand-builds** (iron + hot air). The JLC files and prices are kept as an option (`docs/shopping-list.md` section 6) |
| Case process: home FDM two halves, MJF nylon, or CNC? | Home FDM fit print of one half first, then MJF PA12 for the final; MJF shrink (+-0.4 %) is the risk for the 0.3 mm PCB gap (`docs/manufacturing.md` 3b) |
| Plate material: FR4 from the PCB fab or metal? | FR4 as a fit test first (cheapest, same order as the PCB); go to laser-cut metal only if the 14.00 windows fail the fit |
| Keycaps: F5 flat caps now or a cheap blank set first? | Cheap blank set first; the F5 stem fit on the Jade is unverified until a sample cap is pressed on (`docs/keycaps.md`) |
| Flash-save stall: `SaveProfile` erased a 128 KB sector, USB and keys dead for up to about 2 s | Implemented: bootloader 48 -> 32 KB, store A/B in sectors 2-3 (calibration + profiles + keymaps), app 448 KB (`docs/ARCHITECTURE.md` 3.4) |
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
- **Firmware:** the mux select pins and the strobe now use MEDIUM instead of HIGH edge speed (`firmware/app/src/scan.rs`), which cuts coupling into the sense lines; the 1 us settle leaves margin (need about 150 ns, calculated). Builds and clippy pass; not run on hardware.
- **Left for a later rev, deliberately not changed:** D- has more vias than D+ on the USB pair (7 against 4; the length check counts via delay, so this only affects mode conversion), and an NTC on a spare mux channel for temperature drift. Each needs a re-route of a crowded area for a small gain.
- **Second research pass (2026-11-29, private untracked notes):** keep the SN74LV4051A (the TMUX1308 has about 20x lower leakage but is not footprint-compatible, gain under 2 LSB; fallback CD74HC4051M96, LCSC C132065); keep the SC4702 (every pin-compatible 3.3 V alternative read draws 6 to 8 mA against 0.7 mA, over the USB budget for 76 keys); ADC settings (27 MHz clock, 15 sampling cycles, three ADCs on different channels) are right; a separate low-noise 3V3A regulator is rev B only if the 8 kHz ripple measurement still shows more than about 1 mV peak. st.com PDFs, RM0431 and AN4073 could not be opened: claims resting on them are UNVERIFIED.
