# SHOPPING: the living tracker

Last updated: **2026-12-17** (branch `wireless-shop`). Nothing here is bought by this file: it is a list. No carts were filled, no logins used.

## How to use this

- One table per phase below. `status`: BOUGHT, ARRIVED, IN CART (cart link prepared, held), TO BUY, HOLD (do not buy yet, reason in notes), OPTIONAL, CONFIRM OWNED (check your drawer), NEEDS UPDATE (depends on the CAD height job), SKIP.
- When you buy something: change `status`, fill `have`, add the line to `docs/order/purchased.md`, and edit the same row in `docs/order/tracker.csv` (same table, for a spreadsheet).
- Vendor-ready files are in `docs/order/` (list at the end). The order sequence and the checklists are in section BUY ORDER.
- `checked` column: "page read" = I read the shop page on 2026-12-17; "search summary" = a web-search snippet, less reliable; "not verified" = no shop page was readable (Mouser pages other than the BC840M one and all DigiKey pages were blocked from here).

## Money

| | USD |
|---|---:|
| **Spent so far** (`purchased.md`, as of 12-16, incl. 206.08 UPS import fees) | **596.78** |
| NOW (wired bring-up and first assembly): required | **0.00** |
| NOW: only if you own none of the tools (bench supply 65, spare ESP32 4) | up to 69.00 |
| NEXT (finish the keyboard), subtotal, no shipping for most lines | 343.44 |
| LATER (dongle), subtotal, no shipping, tax | 65.67 |
| Estimated remaining, realistic (NOW required + NEXT + LATER) | about 409 |
| Estimated remaining, worst case (NOW all + NEXT + LATER + Mouser tax/shipping 12 + UPS brokerage if LCSC is used for the dongle, about 51) | about 541 |

Placeholders inside NEXT/LATER that are not quotes: case + caps + dongle shells 90.00, M2 hardware about 47, dongle PCB 30.00. The two big real costs are the keycaps (114.00 for 76) and the switches (56.00 + 4.95).

## Choices I made (you were asleep; change any of them)

1. **Phases:** NOW = only what wired bring-up and first assembly still need. Every electronic part for that is bought, so NOW is measuring tools to confirm, not purchases. The E73 radio and the cell are NEXT (wireless parts, not needed to bring up the wired board).
2. **E73: buy 2, not 3.** One for the keyboard U800, one spare. The dongle v3 uses the BC840M, so the third (dongle fallback) in `purchased.md` is dropped.
3. **BC840M: buy 2** (a hot-air accident on the only module would stall the dongle; 13.77 each).
4. **Dongle parts: Mouser for six lines, and the five LCSC lines NOT by UPS parcel.** The 12-16 UPS bill was 206.08: 140.00 of it per-line after five, but also 17.50 disbursement, 26.00 FDA and 7.50 PGA fees that are not per line. A small LCSC parcel may repeat about 51 of those. Preferred: add the five LCSC part numbers to the **JLCPCB dongle PCB order as parts** (JLCPCB shipments were DDP, no fees). **Not verified** that JLCPCB's parts order accepts these numbers and ships with the board: check at checkout. Fallback: the 5-line LCSC order, knowing the fee risk.
5. **Hardware is now fixed to standard sizes by the CAD height job (2026-12-18).** The standard M2 hex is 4.0 mm across flats (the CAD now models it; H22 gets a round standoff).
6. **Switches and keycaps: priced, HOLD.** Buy the switches after the 10 samples pass and the board is assembled; keycap sample 5 first, then 71.
7. **STM32F723E-DISCO: SKIP.** It was the gate before the PCB order; the PCB is bought.
8. **Print order: HOLD until the manufacturability pass (docs/manufacturing-package/) is landed**; the case changes with the standoff length. Request text is below.
9. **SWD probe: Pico H 5.50 (SparkFun), now OPTIONAL (fallback).** The keyboard's own F723 can do the first flash of its E73 (`firmware/docs/swd-flash.md`, never run on a chip); buy the probe only if you want the dongle flashed without wiring it to J800, or as insurance until the F723 path has worked once.
10. **Assumed owned** (confirm): iron, hot air, flux, solder, paste, wick, tweezers, magnifier, isopropyl, Kapton, 30 AWG wire. Soldering tools are not on any list.

## NOW: wired bring-up and first assembly

| item | used for / board ref | qty | have | still need | vendor | unit | line | checked | status | link / MPN | notes |
|---|---|---|---|---|---|---:|---:|---|---|---|---|
| USB-C data cable (testing, plus a spare) | bring-up: every USB step | 2 | confirm | confirm | any | 8.00 |  | not priced | CONFIRM OWNED | - | Needs data lines (not charge-only). The first printed parts also test your own USB-C cables (cad/ASSEMBLY.md). |
| Old USB cable to cut | recovery on TP13/TP14 (FS+/FS-), brain USB TP17/TP18 | 1 | confirm | confirm | own drawer | 0.00 | 0.00 | - | CONFIRM OWNED | - | docs/bringup.md step 12; any USB-A or USB-C cable you can sacrifice. |
| Bench supply, 5 V, current limit 100 mA | first power: VBUS TP1, limit 100 mA (docs/bringup.md B2) | 1 | confirm | confirm | Elektor / Amazon | 65.00 | 65.00 | 2026-12-17 (search summary) | CONFIRM OWNED | https://www.elektor.com/products/fnirsi-dps150-dc-power-supply-150-w | If you do not own one: FNIRSI DPS-150 (0-30 V, 0-5 A, EUR 59 at Elektor; about 65 USD, converted by me). Its input from a USB-C PD adapter was not verified. Never power the first board from the PC port. |
| Calipers (0.01 mm) | measure plate windows (14.00 +0.05/-0.02), board thickness, switch samples | 1 | confirm | confirm | any | 0.00 |  | - | CONFIRM OWNED | - | Needed the day the JLCPCB boards and plate arrive (docs/manufacturing.md section 5). |
| Multimeter and scope with 10x probe | rail checks, VDD vs VDDA at plug-in, 25 MHz crystal | 1 | confirm | confirm | own bench | 0.00 |  | - | CONFIRM OWNED | - | docs/bringup.md B3, B6. |
| Small magnet | sensor test (Jade sample switch magnet works) | 1 | yes (10 sample switches) | 0 | - | 0.00 | 0.00 | - | HAVE | - | The Jade samples delivered 12-16 carry the magnet. |
| Assumed owned: iron, hot air, flux, solder, paste, wick, tweezers, magnifier, isopropyl, Kapton tape, 30 AWG wire | all soldering | 1 set | assumed | confirm | - | 0.00 |  | - | CONFIRM OWNED | - | One line by request: confirm. Wire is for PP1 blob / R504 flying wire (docs/minimal-bringup.md). |
| Spare ESP32-S3R8 (U400), optional | first assembly: LCSC order has exactly 1, QFN-56 0.4 mm by hot air | 1 | 0 spare | 1 | Mouser/DigiKey (NOT LCSC) | 4.00 | 4.00 | not checked | OPTIONAL | search "ESP32-S3R8" at Mouser / DigiKey | Price is my estimate (LCSC was 3.08). Skip if you accept the risk. Do not put it on an LCSC order (customs line). |

Subtotal required: 0.00. All electronics for the wired board are bought (coverage table below). On the day the boards arrive: `docs/manufacturing.md` section 5, then `docs/bringup.md`.

## NEXT: finish the keyboard

| item | used for / board ref | qty | have | still need | vendor | unit | line | checked | status | link / MPN | notes |
|---|---|---|---|---|---|---:|---:|---|---|---|---|
| E73-2G4M08S1C radio module | U800 on the keyboard: 1 + 1 spare (the dongle v3 uses BC840M, so no third) | 2 | 0 | 2 | Ebyte direct (ebyteiot.com) or RobotShop | 6.54 | 13.08 | cart 2026-12-15; RobotShop 6.50 incl. tariffs (search summary 2026-12-17) | IN CART | https://ebyteiot.com/cart/48424537620685:1 (adds 1) | Code ebyteiot = 10% off (site banner read 2026-12-17). Free shipping only over 89.99 and China Post only; shipping for 13 USD not seen. Ebyte product URL guess returned 404: use the cart link. LCSC lists C356849 again (99 in stock in a search summary) but do not use LCSC (customs). |
| LiPo cell YDL 403450, 650 mAh, 4 x 34 x 52 mm, protected, JST PH2.0 | J700 (cad/src/wireless.py bay) | 1 | 0 | 1 | YDL Battery | 3.73 | 3.73 | cart 2026-12-15 | IN CART | https://ydlbattery.com/cart/48361899360409:1 | Shipping not seen. Red wire = +; meter against J700 pin 1 before plugging. Charge only at 0-45 C. Seller figures, thickness unverified. |
| Raspberry Pi Pico H (SWD probe running probe firmware) | first flash of E73 (J800) and BC840M (dongle SWD pads) | 1 | confirm | 1 | SparkFun | 5.50 | 5.50 | 2026-12-17 page read, in stock | OPTIONAL | https://www.sparkfun.com/raspberry-pi-pico-h.html | OPTIONAL since 2026-12-20: the keyboard flashes its own E73 from the F723 (`lykboard-calib radio swd-flash`, `firmware/docs/swd-flash.md`; written and model-tested, never run on a chip). A probe is the fallback: the dongle first flash if you do not want to wire it to J800, a dead or unflashed F723, a chip the F723 path cannot unlock. SKIP if you already own any SWD probe (CMSIS-DAP, ST-Link). Alternative: ST-Link V2 clone about 16 USD (eBay search summary). Shipping not seen. |
| Jade switch 70-pack (80 with the 10 samples) | 76 keys + 4 spare | 70 | 10 | 70 | Thock King | 56.00 | 56.00 | cart 2026-12-15; page read 2026-12-17: $8.00 per 10, ship 4.95, free over 99 | HOLD | https://www.thockking.com/cart/52285178544344:1 | Buy after the board is assembled AND the 10 samples pass the measurements (docs/bringup.md A). Code THOCK-HOLIDAY-2026 (10% off) may expire: check. Total about 60.95 with shipping (56.00 + 4.95). Alternative: NuPhy 70-count 55.95 (search summary). |
| F5 flat 1u keycaps, sample | cap fit and bottom-out check | 5 | 0 | 5 | SP Keyboards | 1.50 | 7.50 | page read 2026-12-17: 1.50 each; colour options not read | HOLD | https://spkeyboards.com/cart/49974881878294:5 | Black availability unverified. Buy when the board is assembled (needs a switch in a plate to test). |
| F5 flat 1u keycaps, rest to 76 | 76 keys | 71 | 0 | 71 | SP Keyboards | 1.50 | 106.50 | as above | HOLD | https://spkeyboards.com/products/f15-profile-flat-keycaps | Only after the sample fits. Shipping calculated at checkout. Largest single cost. |
| Case + 15 button caps + 5 dongle shell sets, MJF PA12 black smooth | case, SW700 button caps, dongle shell (v3) | 27 parts | 0 | 27 | JLC3DP / Xometry / Protolabs Network | 90.00 | 90.00 | not quoted | HOLD | see PRINT QUOTE section | 90 is a PLANNING PLACEHOLDER, not a quote (docs/manufacturing.md found no price). HOLD until the CAD height job ends and `make cad && make fabpack` is rerun: the case changes with standoff length. |
| M2 F-F hex standoff, lower, 4.0 mm across flats x 8.0 mm (standard stocked size) | 21 posts + spares (cad/ASSEMBLY.md) | 25 | 0 | 25 | DigiKey / RS / Mouser | 0.45 | 11.25 | 2026-12-18 (CAD-derived; part numbers per docs/order/hardware.csv) | TO BUY | Wurth WA-SBRII 970080244 (brass, nickel); alt Essentra 301108040050, Accu HHTPS-M2-8 | CAD now models the real 4.0 AF (height job, 2026-12-18); stocked 4.0 AF lengths seen: 5, 8, 10, 12. 8.0 mm is the smallest that passes the dongle slot and cell checks. Standoffs sit inside the case: silver is fine. Unit price is an estimate. |
| M2 F-F ROUND standoff, OD 3.0 x 8.0 mm (hole H22 only) | H22 (the hex would touch the U303 pad) | 2 | 0 | 2 | RS / McMaster / DigiKey | 0.60 | 1.20 | 2026-12-18 (CAD-derived; part numbers per docs/order/hardware.csv) | TO BUY | Mac 8 round M2 family; 8 mm length and stock NOT verified | Check the stock before ordering; fallback is in docs/order/hardware.csv. Price is an estimate. |
| Upper spacer: plain round M2 spacer 1.0 mm, bore 2.2, OD 4.0 | 22 posts, between PCB and plate (1.0 + 0.3 washer = 1.30) | 25 | 0 | 25 | RS / McMaster | 0.10 | 2.50 | 2026-12-18 (CAD-derived; part numbers per docs/order/hardware.csv) | TO BUY | candidate RS Mac 8 TH-1.6-1.0-M2-B; part number NOT verified | Stack tolerance +-0.08; add or remove a washer to trim after measuring a switch sample. |
| Upper washer: ISO 7092 M2, 2.2 x 4.5 x 0.3 mm, A2 stainless | 22 posts (one per spacer) + trims | 50 | 0 | 50 | Wurth eshop / McMaster | 0.04 | 2.00 | 2026-12-18 (CAD-derived; part numbers per docs/order/hardware.csv) | TO BUY | Wurth SKU 515005202 (WSH-ISO7092-A2-200HV-2) | ISO 7089 (OD 5.0) would touch the switch housing at H22: use ISO 7092 (OD 4.5). |
| Top screw M2 x 6, button head ISO 7380-1, black | 22 posts + 3 spare | 25 | 0 | 25 | Zoro 10-pack (3 packs 16.65) or eBay 100-pack | 0.14 | 13.88 | 2026-12-18 (CAD-derived; part numbers per docs/order/hardware.csv) | TO BUY | ISO 7380-1 M2x6 black oxide | 2.30 mm thread engagement in the 8 mm standoff (CAD check). |
| Bottom screw M2 x 3, countersunk 90 deg ISO 7046-1 / DIN 965, black | 22 posts + 3 spare | 25 | 0 | 25 | eBay / McMaster / Amazon | 0.15 | 4.00 | 2026-12-18 (CAD-derived; part numbers per docs/order/hardware.csv) | TO BUY | M2x3 flat head, head dk 3.8 / k 1.2 | 1.44 mm thread engagement; head sits flush in the printed countersink. Price is an estimate. |
| Double-sided film tape 0.15 mm, about 1.4 mm wide | plate edge on the wall tops, about 0.7 m | 1 roll | 0 | 1 | Amazon / 3M distributor | 10.00 | 10.00 | not verified | TO BUY | 3M 93015LE (0.15 mm, transparent) or 3M 9448A (0.15 mm tissue, 1 in wide, cut to width) | No black 0.15 mm film in a 2 mm width found. Edge is covered by the plate; colour does not show. Price is an estimate. |
| Adhesive feet, black, 0.6 mm high (FOOT_H; 1.0 mm adds 0.4 mm to the 25.05 mm height), about 10 mm dia. | 6 under the floor (FOOT_H in model.py) | 6 | 0 | 6 | Amazon | 6.00 | 6.00 | not verified | TO BUY | 3M Bumpon SJ5302 is 2.2 mm high (too tall); look for flat 10 x 1 mm | Height = FOOT_H (currently 1.0); confirm after the height job. |
| Black matte paint pen or acrylic paint | plate edge (raw tan FR4 edge), docs/manufacturing.md section 3 | 1 | 0 | 1 | Amazon / art store | 6.00 | 6.00 | not verified | TO BUY | any matte black acrylic paint pen | Sand lightly first. |
| Spring + pin for push-push eject (OPTIONAL) | dongle eject, calculated only (cad/src/pushpush.py) | 1 + 1 | 0 | 2 | McMaster / Amazon / DigiKey | 7.00 | 7.00 | not verified | OPTIONAL | music-wire compression spring OD 5.0 x wire 0.50 x free 22 mm, closed and ground ends, 18 active coils; steel pin 0.6-0.8 mm | Spec read from pushpush.py; no catalogue number checked. Buy a few springs (rate 0.38 N/mm). Wait until the push-push design is printed and the dongle works. |
| STM32F723E-DISCO (old gate board) | USB HS test before PCB order | 1 | 0 | 0 | ST estore | 39.46 | 0.00 | - | SKIP | https://estore.st.com | The PCB is already bought, so this gate is moot. Skip unless the real board fails HS USB. |

Subtotal NEXT: 343.44 (of which 90.00 print placeholder, about 47 hardware estimates, 5.50 the now optional Pico). Buy order inside NEXT: radio + cell (+ the optional probe) first (small, no dependency), switches + keycap sample after the board is assembled, print and hardware after the height job.

## LATER: dongle (wireless, optional)

| item | used for / board ref | qty | have | still need | vendor | unit | line | checked | status | link / MPN | notes |
|---|---|---|---|---|---|---:|---:|---|---|---|---|
| Fanstel BC840M module | dongle U1 (2 so a hot-air accident is not fatal) | 2 | 0 | 2 | Mouser | 13.77 | 27.54 | 2026-12-17 page read: 2,203 in stock; 10 at 12.01 | TO BUY | 308-BC840M  https://www.mouser.com/en/ProductDetail/Fanstel/BC840M?qs=u16ybLDytRZa5UIIAE9k%2Fw%3D%3D | Use this URL (BC840M-p is a reel of 1000). Mouser says a 15% tariff may apply. |
| AP2112K-3.3TRG1 LDO | dongle U2 | 2 | 0 | 2 | Mouser (or DigiKey) | 0.26 | 0.52 | 2026-12-17 search summary: 36,148 in stock; page not readable (blocked) | TO BUY | 621-AP2112K-3.3TRG1 | LCSC has only 5. A 38% tariff note was in the summary. |
| CL05A475MP5NRNC 4.7 uF 0402 10 V | dongle C3, C5 | 4 | 0 | 4 | Mouser (or DigiKey) | 0.12 | 0.48 | 2026-12-17 search summary: 218,318 | TO BUY | 187-CL05A475MP5NRNC (prefix by convention) | LCSC has 0. |
| ESD5Z5.0T1G TVS SOD-523 | dongle D2 (cathode to VBUS) | 2 | 0 | 2 | Mouser | 0.21 | 0.42 | 2026-12-17 search summary: ONLY 8 in stock, 52-week lead; DigiKey out of stock | TO BUY | 863-ESD5Z5.0T1G | STOCK RISK: buy these two first. If gone, LCSC C82044 has 163k but is a customs line, so use the JLCPCB parts route or choose another 5 V SOD-523 TVS (needs a footprint check). |
| BLM15PX221SN1D ferrite 220 ohm 0402 | dongle FB1 | 2 | 0 | 2 | Mouser (or DigiKey) | 0.10 | 0.20 | DigiKey about 367k in stock (search summary); Mouser page not found | TO BUY | 81-BLM15PX221SN1D (prefix by convention); DigiKey 490-11021-1-ND | Price is my estimate. |
| RC0402FR-071KL 1k 0402 | dongle R4 | 4 | 0 | 4 | Mouser | 0.10 | 0.40 | 2026-12-17 search summary: 6.5M in stock | TO BUY | 603-RC0402FR-071KL | Any 1k 0402 works. |
| TYPE-C-31-G-03 USB-C plug (HRO) | dongle J1 | 5 (LCSC min) | 0 | 5 | LCSC (5-line order) or JLCPCB parts order | 0.93 | 4.65 | parts.csv 2026-12-16: 1,271 in stock; search summary 1,396-2,973 | TO BUY | C840338 | Not found at DigiKey/Mouser. See BUY ORDER 5 for the customs question. |
| TS-1088-AR02016 button | dongle SW1 | 10 (LCSC min) | 0 | 10 | LCSC / JLCPCB parts order | 0.051 | 0.51 | parts.csv 2026-12-16: 855,830; DigiKey does not carry it (forum) | TO BUY | C720477 |  |
| KT-0603R red LED 0603 | dongle D1 | 100 (min) | 0 | 100 | LCSC / JLCPCB parts order | 0.0077 | 0.77 | parts.csv 2026-12-16: 7.3M | TO BUY | C2286 | An LED may trigger the FDA lines UPS billed on the 12-16 parcel (my guess, not confirmed). |
| 5.1k 0402 (0402WGF5101TCE) | dongle R1 | 100 (min) | 0 | 100 | LCSC / JLCPCB parts order | 0.0008 | 0.08 | parts.csv 2026-12-16 | TO BUY | C25905 |  |
| 22R 0402 (0402WGF220JTCE) | dongle R2, R3 | 100 (min) | 0 | 100 | LCSC / JLCPCB parts order | 0.001 | 0.10 | parts.csv 2026-12-16 | TO BUY | C25092 |  |
| Dongle PCB v3, 2 layers, 11.4 x 17.37 mm, 0.8 mm, ENIG, 5 pcs | dongle | 5 | 0 | 5 | JLCPCB (DDP) | 30.00 | 30.00 | not quoted | HOLD | pcb/receiver/fab/receiver-gerbers.zip; settings pcb/receiver/fab/order.txt | 30 is a PLANNING PLACEHOLDER (small 2-layer plus ENIG plus DDP shipping). Wait for the owner yes and for the BC840M footprint check (not done on a physical module). |
| Already owned for the dongle | C1 1 uF C52923, C4 100 nF C1525, U3 USBLC6-2SC6 C7519 | - | yes (keyboard LCSC order) | 0 | - | 0.00 | 0.00 | - | HAVE | - | Left off every dongle list on purpose (purchased.md). |

Subtotal LATER: 65.67 (Mouser lines 29.56; LCSC-numbered lines 6.11; PCB placeholder 30.00). Add Mouser tax/shipping, about 12 (last Mouser order: 8.49 shipping + 6.48 tax + 0.72 tariff on 61.14).

## Electronics coverage: keyboard board vs what is bought

Method: every populated line of `pcb/kicad/bom.csv` (580 parts), summed per supplier number, against `docs/order/lcsc.csv` (47 lines, quote matched 2026-12-13, parcel due 12-17) and the 4 Mouser parts (arrived 12-11). Status of the LCSC lines: IN TRANSIT until you count them.

| LCSC no. | part | refs | need | bought | verdict |
|---|---|---|---:|---:|---|
| C1525 | 100n | C401 C402 C404 ... | 6 | 100 | covered |
| C15525 | 10u | C400 | 1 | 100 | covered |
| C52923 | 1u | C403 C406 | 2 | 100 | covered |
| C1555 | 22p | C430 C431 | 2 | 100 | covered |
| C14663 | 100n | C310 C311 C313 ... | 90 | 200 | covered |
| C1642 | 12p | C327 C328 C802 ... | 4 | 100 | covered |
| C15849 | 1u | C312 C317 C318 | 3 | 50 | covered |
| C23630 | 2.2u | C314 C315 C316 | 3 | 50 | covered |
| C1621 | 4.7n | C704 | 1 | 50 | covered |
| C1705 | 4.7u | C319 | 1 | 20 | covered |
| C49678 | 100n | C1 C2 C3 ... | 87 | 120 | covered |
| C15850 | 10u | C303 C304 C421 ... | 6 | 20 | covered |
| C91186 | 1u | C330 C420 C700 | 3 | 20 | covered |
| C107147 | 22n | C101 C102 C103 ... | 76 | 100 | covered |
| C1779 | 4.7u | C301 C323 | 2 | 20 | covered |
| C96123 | 47u | C501 | 1 | 10 | covered |
| C99010 | 32.768 kHz | Y800 | 1 | 5 | covered |
| C403946 | 25 MHz | Y1 | 1 | 10 | covered |
| C5444549 | 40 MHz | Y400 | 1 | 5 | covered |
| C151296 | SMF5.0A | D300 | 1 | 10 | covered |
| C89653 | MF-NSMF075-2 | F1 | 1 | 20 | covered |
| C47647 | LiPo 3.7 V protected (JST PH) | J700 | 1 | 12 | covered |
| C5149201 | SK6812MINI-E | LED1 LED2 LED3 ... | 76 | 85 | covered |
| C85837 | 600R@100MHz | FB1 | 1 | 10 | covered |
| C2913194 | ESP32-S3R8 | U400 | 1 | 1 | covered (spare: 0) |
| C25803 | 100k | R340 R341 R342 ... | 9 | 100 | covered |
| C98220 | 10k | R402 R403 R702 ... | 4 | 100 | covered |
| C22935 | 1M | R706 R709 R710 ... | 4 | 100 | covered |
| C4190 | 2.2k | R700 R701 | 2 | 100 | covered |
| C105881 | 330R | R504 | 1 | 100 | covered |
| C136963 | 3k 0.1% | R330 | 1 | 20 | covered |
| C23179 | 470R | R332 | 1 | 100 | covered |
| C23186 | 5.1k | R301 R302 R331 | 3 | 100 | covered |
| C23231 | 68k | R707 | 1 | 100 | covered |
| C23242 | 75k | R500 | 1 | 100 | covered |
| C25040 | 0.47R | R333 | 1 | 100 | covered |
| C17520 | 2.2k | R1 R2 R3 ... | 76 | 100 | covered |
| C150716 | AP2114H-3.3TRG1 | U301 U402 | 2 | 5 | covered |
| C8545 | 2N7002 | Q701 Q702 | 2 | 50 | covered |
| C15127 | AO3401A | Q700 Q703 | 2 | 5 | covered |
| C52993621 | SC4702SO-N-TR | U1 U2 U3 ... | 76 | 80 | covered |
| C100024 | SN74LV1T34DBVR | U501 | 1 | 5 | covered |
| C55266 | TPS2553DBVR | U500 | 1 | 3 | covered |
| C7519 | USBLC6-2SC6 | U303 | 1 | 5 | covered |
| C7793 | SN74LV4051APWR | U201 U202 U203 ... | 10 | 10 | covered (spare: 0) |
| C15464 | BQ24075RGTR | U700 | 1 | 6 | covered |
| C780036 | XKB5858-Z-F power button | SW700 (not in bom.csv) | 0 | 5 | covered |
| STM32F723VET6 | Mouser 511-STM32F723VET6 | U300 | 1 | 1 | covered (Mouser, arrived 12-11) |
| USB4105-GF-A-060 | Mouser 640-USB4105-GF-A-060 | J1 | 1 | 3 | covered (Mouser, arrived 12-11) |
| W25Q01JVZEIQ | Mouser | U401 | 1 | 1 | covered (Mouser, arrived 12-11) |
| FSUSB42MUX | Mouser 512-FSUSB42MUX | U304 | 1 | 3 | covered (Mouser, arrived 12-11) |

**Gaps found:**
- **U800 E73-2G4M08S1C (C356849): not bought.** Not on LCSC list by design. In the NEXT table (2 pcs).
- **SW700 XKB5858-Z-F is missing from `pcb/kicad/bom.csv`** (the board has it; `lcsc.csv` C780036 qty 5 covers it). Not fixed here: the board and its generator are locked; fix the generator when the board is next touched.
- **Zero or one spare on risky parts** (all 1 board only): ESP32-S3R8 U400 (1, QFN-56 by hand), SN74LV4051 U201-U210 (10, exact), TPS2553 (3), SC4702 sensors (80 for 76), LEDs (85 for 76). **The LCSC order covers ONE board.** A second board needs a new order for 76 sensors, 76 LEDs, 10 muxes, ESP32 and more: use Mouser/DigiKey for the ICs, and do not repeat the 47-line LCSC parcel.
- J2, J400, J800 are pad rows (not fitted); J2 (1.27 mm 1x5) needs a header only if you want a plug for the probe.
- Old `purchased.md`/`other-vendors.csv` asked for 3 E73: now 2.

## PRINT QUOTE: case, button caps, dongle shells (one order)

**HOLD**: regenerate first (`make cad && make fabpack`; the `cad/fab/` folder is stale after the 12-17 case change and the height job). Send only these files, note the SHA-256 from `cad/fab/MANIFEST.md`. Nothing is quoted or uploaded by this document.

| Part | File | Qty |
|---|---|---:|
| Case left | `case-left.stl` | 1 |
| Case right | `case-right.stl` | 1 |
| Button cap, socket nominal | `button-cap-socket-nominal.stl` | 5 |
| Button cap, socket +0.1 | `button-cap-socket-plus0.1.stl` | 5 |
| Button cap, socket +0.2 | `button-cap-socket-plus0.2.stl` | 5 |
| Dongle shell bottom | `dongle-shell-bottom.stl` | 5 |
| Dongle shell top | `dongle-shell-top.stl` | 5 |

27 parts, 7 STL files. Where: Xometry (MJF Nylon 12, "dyed and vapor smoothed" listed), Protolabs Network (PA12 black), JLC3DP (black not confirmed). Process MJF PA12, black dyed, smooth, standard tolerance.

Paste as the note:

> One order of 27 PA12 parts, same material and finish on all so they match: MJF (or SLS) PA12, dyed black, smooth finish (say which you offer and its dimensional change). STL in mm attached. Case left (1) and right (1): walls 2.0, floor 1.6, lap joint with 0.15 gap, thinnest feature 0.8. Button caps: three socket sizes on purpose, 5 of each, keep labelled; 5.4 mm round face, 0.6 mm face plate, 0.5 mm flange, 0.75 mm side wall. Dongle shell halves, 5 sets: 13.6 x 30.7, walls 0.9 to 1.0, 8.4 x 2.65 plug opening, 1.0 mm tongues, 1.2 mm pins. The plug opening (0.08 mm per side) and tongues (0.05 per side) are drawn tighter than MJF holds: I want 0.1 mm per side, please tell me what you hold. Please confirm: tolerance over 150 mm and on the small parts, floor flatness, whether the 0.8 mm lap and the 0.5/0.6 mm cap features survive smoothing, colour match between large and small parts, and that the 13.8 x 5.15 mm receiver slot and the USB-C opening stay open and sharp. Ship together; price per line please.

Full background and the Xometry field table: `docs/manufacturing.md` section 3b.

## BUY ORDER

| # | Order | When | Why | Est. USD |
|---|---|---|---|---:|
| 0 | Nothing | now | Wired bring-up needs no purchase. Confirm the NOW tools. | 0 |
| 1 | Ebyte (2 E73) + YDL cell (+ SparkFun Pico H, optional) | when you start the wireless side | 2 small shops (3 with the probe), no dependency; the E73 is flashed by the keyboard itself (F723, `swd-flash`), the Pico is the fallback. Different shops, so separate shipments. | about 22 + shipping |
| 2 | Thock King 70-pack, then SP Keyboards 5 caps | after the board is assembled and the samples pass | Cash: the two biggest parts spend only when the board is proven. Thock King is free shipping over 99, so it ships at 4.95. | 60.95 + 7.50 |
| 3 | SP Keyboards 71 caps | after the sample caps fit | | 106.50 + ship |
| 4 | Hardware (standoffs, spacers, washers, screws, tape, feet, paint) | now (sizes are final) | Lengths are final: 8.0 hex standoffs, 1.0 spacer + washer. If DigiKey/Mouser stock the standoffs, add them to order 5 and save a shipment. | about 47 |
| 5 | **Mouser dongle order** (BC840M x2, AP2112K x2, 4.7 uF x4, ESD5Z x2, BLM15 x2, 1k x4: 6 lines) | when the dongle goes ahead | Mouser carries 6 of the dongle lines: the most lines of any vendor in this plan, no customs line (US stock). | 29.56 + about 12 |
| 6 | JLCPCB dongle PCB (+ the 5 LCSC numbers as parts, if allowed) | after your yes and BC840M footprint check | DDP, no UPS brokerage. | about 30 + 6 |
| 7 | Print order (27 parts) | after the height job and `make fabpack` | One vendor, one finish. | quote |

Combine: orders 4 and 5 if one distributor carries the standoffs. **Shipping/fees avoided:** about 51 of UPS fixed fees by not sending the dongle's LCSC lines as a UPS parcel (from the 12-16 bill: 17.50 + 26.00 + 7.50; may not repeat); zero second LCSC parcels. **Free-shipping thresholds verified:** Thock King free over 99 (page read), Ebyte free over 89.99 China Post only (banner read). Mouser: the 61.14 order paid 8.49 shipping, so the free threshold is above that; exact figure not verified. SparkFun, SP Keyboards, YDL: not read.

### Before you click buy (every order)

1. Quantities equal the table (not the vendor's minimum): E73 2; BC840M 2; ESD5Z 2 (stock 8).
2. Polarity and orientation notes read: cell red wire to J700 pin 1 (+), meter first; ESD5Z cathode to VBUS.
3. **Customs line count:** LCSC = never more than 5 distinct numbers and preferably none; JLCPCB DDP; Mouser/US shops none. Ebyte and YDL ship from China (customs): check the checkout for duties and a line count.
4. Tariff: Mouser warns 15% (BC840M), 38% (AP2112K summary), 8% (resistor). Check the cart total.
5. Cart total against the line in the table; update `purchased.md` and `status` the same day.
6. For order 1: Ebyte code `ebyteiot`; confirm shipping before paying (not seen).
7. For HOLD items: the hold reason is gone (board assembled, samples passed, height job done).

## Files in `docs/order/`

| File | Vendor / use | Format |
|---|---|---|
| `tracker.csv` | this whole table (plus the bought lines) | spreadsheet |
| `mouser-dongle-v3.csv` | Mouser dongle order (BOM tool: Mouser Part Number, Quantity, Customer Part Number) | Mouser; prefixes 187- and 81- are by convention, check |
| `digikey-dongle-v3.csv` | DigiKey fallback for the same lines | DigiKey BOM (MPN, qty, reference) |
| `lcsc-dongle-v3-missing.csv` | the 5 dongle LCSC lines (checked: correct, matches `parts.csv`) | LCSC BOM; see choice 4 |
| `ebyte-e73.csv` | E73 x2 | plain list with link |
| `hardware.csv` | M2 hardware, tape, feet, paint (parametric) | plain list |
| `print-quote.csv` | print files and quantities | plain list |
| `thockking.csv`, `spkeyboards.csv`, `other-vendors.csv` | updated switches, caps, misc | plain |
| `lcsc.csv`, `mouser.csv` | already bought (keyboard) | kept as history |
| `purchased.md` | running purchase log | |
