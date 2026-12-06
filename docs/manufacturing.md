# Manufacturing: what to request, from whom, in what order

Scope: the parts the owner cannot buy off the shelf: **PCB** (optionally assembly), **top plate**, **case** (2 halves, lap joint), **upper spacers**, **feet**. Electronics are bought by the owner (docs/shopping-list.md).

**Rule 0: nothing is uploaded, quoted by form, or ordered until the owner has said yes to that exact file and vendor.** No vendor gets the whole repo. `make fabpack` writes `cad/fab/` (git-ignored, about 11 MB); its `MANIFEST.md` lists every file with a SHA-256. Send only the files named per part below, and write the SHA-256 of what was sent into the order notes.

Vendor facts below were looked up on **2026-11-28** (URLs per line). "not found" means the page or search did not give it; nothing is guessed. **No price or lead time for these exact parts was found anywhere**; all prices need a live quote (the vendors quote instantly after upload, so the owner does that step).

## 1. Files to send (all in `cad/fab/` after `make fabpack`)

| Part | Send | Format | Notes |
|---|---|---|---|
| PCB | `pcb-gerbers.zip` | Gerber + Excellon (kicad-cli) | Same as `make fab`. The routed 4-layer board is final in the design (0 DRC / 0 unconnected), but `cad/fab/` is generated: **regenerate it on a clean tree at the commit you order from** (the silk label must name a real commit; `docs/STATUS.md` 2.3). |
| PCB assembly (optional) | `pcb-gerbers.zip` + BOM + CPL | CSV | Not ready: see `BOM-CPL-NOTE.md` (`make fabpack` writes no BOM/CPL; the BOM is `pcb/kicad/bom.csv`, 407 bottom parts on rev B incl. U400 / U401 / U402 / Y400, J400 and J2 not fitted). All parts are on the bottom side; U400 (QFN-56, 0.4 mm) and U401 (WSON-8) need hot air or a stencil, so an assembly service is more attractive for rev B than it was. Owner decision (`docs/STATUS.md` 3): a hand-built first board is recommended. |
| Plate as FR4 | `plate-fr4-gerbers.zip` | Gerber + Excellon | 2 layers, no copper (pcb/tools/plate.py). |
| Plate as metal (laser, waterjet) | `plate.dxf` | DXF, mm, 1:1, closed polylines | Layers `OUTLINE`, `WINDOWS` (76), `HOLES` (21 x dia 2.2). 259.370 x 137.364 mm. |
| Plate as metal (CNC / STEP-only vendors) | `plate.step` (+ `plate.dxf` as the 2D drawing) | STEP, single solid, 1.2 mm | |
| Case, CNC | `case-left.step`, `case-right.step` (one file per part, one solid each) | STEP | |
| Case, 3D print | `case-left.stl`, `case-right.stl` | STL, mm | One-piece `cad/stl/case.stl` (259.4 x 137.4 x 6.95) also exists, see 3b. |
| Spacers, feet | no file: off-the-shelf or a drawing (below) | | |

Format acceptance (looked up):

| Vendor | STEP | DXF | STL | Source |
|---|---|---|---|---|
| JLCPCB / JLCCNC (CNC, sheet) | yes, required for CNC; 2D DXF/DWG/PDF optional | yes (2D drawing, sheet metal) | no for CNC | https://jlccnc.com/help/article/how-to-place-cnc-orders |
| JLC3DP (printing) | yes | not found | yes (also OBJ, 3MF) | https://jlc3dp.com/3d-printing-quote |
| PCBWay (CNC, sheet) | yes (one solid per file) | yes (flat parts, DXF/DWG) | no for CNC / sheet | https://www.pcbway.com/blog/Sheet_Metal/Sheet_Cutting_Design_Guidelines_b0e8981b.html |
| Xometry (US) | yes | yes, sheet cutting only; no title block/border | yes, printing only | https://community.xometry.com/kb/articles/643-what-file-types-does-xometry-accept |
| Protolabs Network (ex-Hubs) | yes | not found | yes, printing only; not for CNC | https://hubs.com/help-center/ordering-custom-parts/1-uploading-parts/uploading-cad-files |
| SendCutSend | yes (one solid, uniform thickness) | yes (DXF/DWG/EPS/AI, pre-nested, no ZIP) | no | https://sendcutsend.com/cnc-guidelines |
| Craftcloud | yes (STL, OBJ, STEP, ZIP listed) | not found | yes | https://all3dp.com/1/craftcloud-by-all3dp-simply-explained/ |
| Local laser/waterjet shop | not looked up | usually DXF; ask | | not found |

## 2. PCB

- Spec to enter: 4 layers, 1.2 mm, size about 254.8 x 132.8 mm (`cad/params.json`), black mask (the design and the plate assume it), ENIG for the fine-pitch parts (rev B adds the ESP32-S3 QFN-56 at 0.4 mm and a WSON-8 flash on the underside; a hand-built board needs stencil plus hot air or hot plate for those two, an iron alone is not enough). Quantity 5 (usual minimum). Check controlled impedance for the USB pair against the vendor's stackup before ordering: not looked up.
- Ask the vendor to confirm: board thickness tolerance (JLCPCB: +-10 % at 1.0 mm and above, so 1.08 to 1.32 mm; https://jlcpcb.com/capabilities/Capabilities), NPTH peg holes: the board has 1.70 mm for 1.70 +-0.05 pegs (line to line, `cad/ASSEMBLY.md` open question 3). Test-fit a sample first (`docs/bringup.md` A3); if it is tight, change the footprint to 1.75 mm in `pcb/tools/generate.py` and regenerate, rather than asking the fab to override the Gerbers.
- JLCPCB: black mask OK, board thickness 1.2 OK, routing +-0.2 mm (+-0.1 high precision), min NPTH 0.50. PCBWay: black / matte black OK, outline +-0.2 mm, NPTH +-0.05 mm (https://www.pcbway.com/capabilities.html).
- Price: JLCPCB advertises 2 USD for 5 pcs, but only for 2-layer boards up to 100 x 100 mm. This board is about 255 x 133 mm and 4 layers: **price not found**. Lead time: JLCPCB lists 24 h for 2-layer 5 pcs (100 x 100 max) and 2 to 5 days for 4-layer, **for 1.6 mm boards** (https://jlcpcb.com/help/article/PCB-Fabrication-Services-and-Production-Time); 1.2 mm / this size: not found. Shipping extra, not found.
- Do not order until the sample checks in `docs/bringup.md` section A pass, `make check` is clean and the USB4105-GF-A-060 sample is measured. Ask the fab whether open vias inside SMD pads need filling (`docs/STATUS.md` 2.2).

### 2a. Copper spec the board is routed and tested to (`pcb/fab_spec.json`)

JLCPCB states for 4-layer boards (https://jlcpcb.com/capabilities/pcb-capabilities, read 2026-11-30, 1 oz outer): track width / spacing 0.09 / 0.09 mm, pad to track 0.10 mm, SMD pad to pad 0.15 mm, via hole to track 0.20 mm, via to via 0.20 mm, pad hole to hole 0.45 mm, copper to edge 0.20 mm, via diameter at least 0.10 mm over its hole (0.15 preferred), a 0.2 mm hole with a via under 0.45 mm and the 0.15 mm hole cost extra. The board is held to a regular margin above those minimums, not to the edge of the process:

| Rule | Fab minimum | This board (house spec) |
|---|---|---|
| Copper to copper (track, pad, via, other net) | 0.09 mm | **0.15 mm** |
| Track width | 0.09 mm | **0.15 mm** |
| Via pad (0.3 mm drill) / annular ring | hole + 0.1 mm / about 0.05 mm | **0.5 mm / 0.10 mm** |
| Copper to via or pad hole edge | 0.20 mm | **0.25 mm** |
| Hole to hole | 0.20 mm (vias), 0.45 mm (pads) | **0.25 mm** |
| Copper to board edge | 0.20 mm | **0.30 mm** |

One documented exception: inside the courtyard of the MCU (U300, LQFP-100 at 0.5 mm pitch, pads 0.2 mm apart) the escape routing may use the fab's regular 0.127 mm (5 mil) for clearance and track width. Everything outside keeps the house values.

`python3 pcb/tools/check_spec.py` runs KiCad's DRC with exactly these rules (independent of the project's own settings) and is part of `pcb/tools/check_all.sh` and `make test` (`tests/test_fab_spec.py`: synthetic boards with copper far too close MUST be reported, the boundary sits at the spec value, the MCU exception is limited to the courtyard, and the real board must pass). `pcb/tools/route_quality.py` prints routing numbers for comparing two routings (vias, length, angles, short segments, acute bends, copper tighter than 0.2 mm).

## 3. Plate (1.2 mm, 14.00 +0.05 / -0.02 windows, 76 windows, 22 M2 holes, 4 rotated windows)

Check first: **the PCB-vendor routing tolerance (+-0.2 mm, +-0.1 mm high precision) is looser than the window spec**, and the switch body is 14.00 -0.05. A 14.00 window cut +-0.1 can be too tight or sloppy. See the plate options.

**Plate edge look (not verified on a sample):** black solder mask covers only the two faces. The routed outer edge, which is flush with the case wall and the only board edge you see, cuts through the FR4 core and shows bare pale tan or cream. After the plate arrives: sand the edge lightly (400 to 800 grit), then two coats of matte black paint (paint pen or acrylic), optionally a matte clear coat. The 14 mm window edges are raw too but mostly hidden by the switch housings. Fallbacks if that is not enough: a case lip that hides the plate edge (CAD change), or a black-anodised metal plate.

| Option | Material, thickness | Tolerance (looked up) | Finish | Format | Price / lead time | Trade-off |
|---|---|---|---|---|---|---|
| A. FR4 as a PCB order (JLCPCB, PCBWay) | FR4 1.2 mm, thickness +-10 % (JLCPCB) | outline/windows +-0.2 mm (+-0.1 high precision); NPTH +-0.05 (PCBWay); inner corner radius not found | black mask both sides, no copper | `plate-fr4-gerbers.zip` | not found | Cheapest and the designed route; cannot hold 14.00 +0.05/-0.02 without a test; mill radius may exceed R0.5 (not found) |
| B. Laser cut aluminium or steel (SendCutSend, Xometry, local) | 5052 / 6061 / steel, 1.2 mm | SendCutSend laser +-0.005 in (+-0.127 mm) (https://sendcutsend.com/materials/6061-aluminum); Xometry US +-0.010 in (+-0.254 mm), EU 0.1 to 0.2 mm (https://www.xometry.com/capabilities/sheet-cutting/laser-cutting/) | deburr; black anodise only on thicker stock (below) | `plate.dxf` | SendCutSend 2 to 4 days production (same page); price not found | Windows are within +-0.13 at best, not 0.05; kerf taper |
| C. Waterjet (SendCutSend, local) | as B | PCBWay says stream gap 0.006 to 0.012 in (kerf, not tolerance); tolerance not found | | `plate.dxf` | not found | no heat, slower; tolerance to be asked |
| D. CNC aluminium (JLCCNC, PCBWay, Protolabs Network) | 6061, 1.2 mm is a thin part to hold flat | JLCCNC default ISO 2768 class M (https://jlccnc.com/help/article/cnc-machining-ordering-guidelines); a 14.00 +0.05/-0.02 callout needs a drawing | anodise | `plate.step` + drawing | not found | the only route that can state +0.05/-0.02; costly, thin plate warps in clamping, one-piece quote only (JLCCNC auto-quote refuses multi-body files and over 20 pieces) |
| E. FR4 CNC (local) | FR4 1.2 mm | not found | | `plate.dxf` | not found | tighter than PCB routing, local only |

Findings that change the choice:
- **SendCutSend 6061 stock: 1.02 mm and 1.60 mm, no 1.2 mm; anodising offered from 1.60 mm** (black Type II, 5052 and 6061, 0.063 in and up: https://sendcutsend.com/?p=76051). Both are outside the switch's plate spec (1.20 +0.01 / -0.05), so the latches may not hold. A 1.60 mm plate also needs 0.90 mm upper spacers instead of 1.30 (the plate top stays 2.50 above the PCB; `STANDOFF_HEIGHT`), a CAD/model change. Other vendors' sheet stock at 1.2 mm: not found.
- **Anodise growth (not a vendor figure): about 1/3 to 1/2 of the film thickness grows outward** (https://www.anodizing.org/anodized-aluminum-faq/), so a window loses 2 x that on each axis. A 10 to 25 um Type II film can shrink a 14.00 window by roughly 7 to 25 um, which eats the -0.02 side of the tolerance. Ask for the window size **after** finishing, or cut at 14.02 and say so. Black anodise on a 1.2 mm plate also needs a hanging hole (SendCutSend: at least 0.063 in) and may not be offered at all.
- Recommended order of trial: A (FR4 plate, cheapest, and the PCB is being ordered anyway) as a fit test with real switches; B or D only if A fails the window fit.

Quote text for B/D (adapt, owner confirms before sending):
> Switch plate, 1 piece, [5052/6061] aluminium 1.2 mm, 259.37 x 137.36 mm, 76 square windows 14.00 mm (+0.05 / -0.02), corner radius 0.5 mm, 21 holes dia 2.2 mm. DXF 1:1 mm attached, closed polylines. Please confirm: achievable tolerance on the window size, whether it holds after anodising (black, thickness?) and the film's effect on the 14.00 window; burr-free edges (no burr into the window); flatness of a 1.2 mm plate this size; kerf compensation applied or not.

## 3b. Case (2 halves, lap joint, wall 2.0, floor 1.6, 259.37 x 137.36 x 6.95)

Halves: left 150.9 x 137.4 x 6.95, right 116.3 x 130.6 x 6.95 (from the STEP/STL; one solid each; STL has a few micro-slivers (open edges about 2 um; `export_fab.py` accepts up to 16), which slicers weld). The split exists for 180 mm home printer beds; **the vendors below print or cut the whole case**, so ask for the one-piece `cad/stl/case.stl` / `cad/step/case.step` if a vendor's bed allows (MJF/SLS yes; checked below).

| Option | Max build (looked up) | Tolerance (looked up) | Price / lead | Trade-off |
|---|---|---|---|---|
| MJF PA12 (JLC3DP, Xometry, Protolabs Network, Craftcloud) | JLC3DP 370 x 276 x 360; Protolabs 284 x 380 x 380 (https://www.protolabs.com/resources/design-tips/how-to-use-multi-jet-fusion-for-functional-3d-printed-parts/) | JLC3DP +-0.3 mm to 100 mm, +-0.4 % above (https://jlc3dp.com/help/article/3d-printing-design-guideline); Xometry XY +-0.75 %, Z +-2.25 % | not found | Strong, little warp, dyed black needs a vendor that offers it (JLC3DP black: not found). **+-0.4 % of 259 mm is +-1.0 mm against a 0.3 mm PCB gap and a flush plate edge.** |
| SLS nylon (JLC3DP) | 350 x 350 x 400 (3201PA-F) | same as MJF | not found | as MJF |
| SLA resin (JLC3DP) | 780 x 780 x 530 | +-0.2 mm to 100 mm, +-0.3 % above | not found | most accurate; brittle; 2.0 mm walls and the 0.8/1.0 mm lap halves are at risk |
| FDM (JLC3DP, home) | JLC3DP 580 x 480 x 480; home beds 180 mm | +-0.3 mm / +-0.4 % | not found | cheapest, warp on a 260 mm floor; the 2-half design is for this |
| CNC aluminium | JLCCNC max 1100 x 600 x 500 | ISO 2768-m default | not found | expensive (5.35 mm deep cavity, 2.0 mm walls); black anodise growth matters at the 0.3 mm PCB gap |
| Sheet metal | not designed for it | | | would be a redesign |

Minimum walls (JLC3DP, MJF/SLS): 1.0 mm for 5 x 5 mm up to 2.0 mm for 100 x 100 and 200 x 200 mm areas. **The 2.0 mm walls just pass; the 0.8 mm floor half and 1.0 mm wall half of the lap are below it for large areas.** Ask the vendor to confirm the lap prints.

Quote text (3D print):
> Enclosure, 2 parts (left, right), PA12 MJF/SLS, black (dyed), STL in mm attached. Walls 2.0 mm, floor 1.6 mm, lap joint with 0.15 mm fit gap, thinnest feature 0.8 mm. Please confirm: dimensional tolerance (+-?) over 150 mm, warp/flatness of the floor, whether the 0.8 mm lap floor is printable, dyed or painted finish (colour, thickness), post-processing (media-blasted), and that the 9.95 x 4.31 mm USB-C opening and the 12.6 x 5.75 x 1.4 mm plug pocket around it (0.6 mm skin behind, above and below) are open and sharp enough for a plug to seat; the first print is also the test of your own cables (`cad/ASSEMBLY.md` "USB-C plug fit").

## 3c. Spacers and feet

- **Lower standoffs**: M2 female-female hex, 3.0 mm, AF 3.5: stock part (docs/shopping-list.md). Buy.
- **Upper spacers (21, 1.30 mm, hex AF 3.5, bore 2.2)**: non-standard length. Options: trim a 1.5 mm stock spacer or stack M2 washers (0.3 mm) after measuring a real switch (ASSEMBLY.md question 2); a custom turned part only if the measurement says so. Stock availability at 1.30 mm: not found.
- **Feet**: 6 stock self-adhesive pads, 1.0 mm high (the floor screw heads are flush). Confirm the count after the case is built.

## 4. Order checklist (in order)

1. Owner confirms the PCB is final (`make check` clean, J1 sample measured, label refreshed, `make cad` rerun, `make fabpack` rerun). Record the commit hash and the MANIFEST SHA-256.
2. Order **PCB** (5 pcs). Owner confirms vendor, options, price and the upload. In parallel, the owner buys the electronics and one real switch sample (measure shoulder-to-case and the 14.00 body, ASSEMBLY.md 2, 4, 6).
3. Order the **plate**, option A (second PCB-type order with `plate-fr4-gerbers.zip`), ideally in the same order as the PCB so shipping is shared. Do not order a metal plate until the FR4 fit test is done.
4. Test-fit: PCB with sample switches in the plate and the dummy stack. Then order the **case**: first one cheap fit print of one half (home FDM) to check the 0.3 mm gap, USB-C opening and lap; then the final printed case.
5. Upper spacers (after measuring), feet and screws: off the shelf.
6. After any change in the model, rerun `make cad` and `make fabpack`; never send a file from an older MANIFEST.

## 5. On arrival: inspection

- **PCB**: count 5, thickness (calipers, 1.2 +-10 %), outline size 254.8 x 132.8, peg holes 1.70 to 1.80 (a drill gauge or a spare switch peg), standoff hole fit (M2 screw through), USB-C footprint, no mouse bites on the outline. Continuity of the main nets before any soldering.
- **Plate**: measure **each of the 76 windows** with calipers (jaws on the flats; 14.00 +0.05/-0.02; note min and max); a switch body must drop in with light press, not rock. Measure thickness at 4 points (1.2; PCB-made plate +-10 %). Check flatness on a flat surface (rocking), burrs into windows, hole fit with M2 screws and the 3.5 mm washer, outline vs the case (flush edge).
- **Case**: both halves measure the 6.95 height and outer size, lap joint closes (dry fit, no glue), PCB fits with about 0.3 mm gap all round, floor flat (no rocking on a table), USB-C opening clears the plug, standoffs seat on the floor and align with the 22 floor holes.
- **Stack**: standoff + PCB + spacer + plate dry-assembled; plate top at +2.50 above the PCB top.
- Keep calipers readings in a table next to the order; send back or reorder within the vendor's claim window (not found: ask when ordering).

## 6. Risks

- **Printed case warp and shrink**: a 260 mm floor warps (FDM) and MJF/SLS shrinks about +-0.4 % (+-1 mm on 259 mm); the plate edge is meant to be flush with the case wall and the PCB gap is 0.3 mm. Mitigation: fit print, use MJF/SLS for the final, and be ready to change `CASE_GAP` in `cad/src/model.py`.
- **Anodise tolerance**: film grows into the windows (about 7 to 25 um per window, from the cited rule, not a vendor figure); the window tolerance is only -0.02. Ask for post-finish size or cut oversize; black anodise is not offered on 1.2 mm stock at SendCutSend.
- **FR4 plate routing +-0.2 mm** against a 14.00 +0.05/-0.02 window; PCB thickness +-10 % changes the plate height (spacer 1.30 assumes 1.2).
- **Plate thickness vs stack**: 1.6 mm metal needs 0.9 mm upper spacers and is outside the switch's 1.20 +0.01 / -0.05 plate spec.
- **Data oddities**: the STL has a few micro-slivers; the DXF is 76 windows (4 rotated thumb keys); the hole count is 21 everywhere now (`plate.kicad_pcb`, the DXF, the case, the PCB); count the holes on the DXF before cutting metal.
- **Unverified in this repo**: USB-C height 3.31, bottom-part heights, switch dimensions beyond the spec sheet (cad/README.md "Not verified"); the CAD gap and heights stand on those.
- Vendors change prices and capacity pages; re-check the page date above before relying on it.

## 7. Sources (all fetched 2026-11-28)

- https://jlcpcb.com/capabilities/Capabilities (thickness, routing +-0.2/+-0.1, NPTH min 0.5, black mask)
- https://jlcpcb.com/help/article/PCB-Fabrication-Services-and-Production-Time (1.6 mm 2-layer 5 pcs 24 h)
- https://www.pcbway.com/capabilities.html (outline +-0.2, NPTH +-0.05, colours)
- https://jlccnc.com/help/article/cnc-machining-ordering-guidelines (ISO 2768-m, 1100 x 600 x 500, 6061/7075/5052)
- https://3D.jlcpcb.com/help/article/373-how-to-place-cnc-orders (STEP required)
- https://jlc3dp.com/3d-printing-quote, https://jlc3dp.com/help/article/3d-printing-design-guideline (formats, builds, tolerances, walls)
- https://sendcutsend.com/materials/6061-aluminum (thicknesses, +-0.005 in, 2 to 4 days), https://sendcutsend.com/?p=76051 (anodising guidelines), https://sendcutsend.com/lead-times-new/ and https://sendcutsend.com/services/anodizing (black anodise adds 7 to 10 days on one page, 1 to 3 on the other: conflict, not resolved)
- https://www.pcbway.com/blog/Sheet_Metal/Sheet_Cutting_Design_Guidelines_b0e8981b.html (DXF/STEP yes, STL no)
- https://community.xometry.com/kb/articles/643-what-file-types-does-xometry-accept, https://www.xometry.com/capabilities/sheet-cutting/laser-cutting/ (formats, +-0.010 in)
- https://hubs.com/help-center/ordering-custom-parts/1-uploading-parts/uploading-cad-files (STEP yes, STL printing only)
- https://www.protolabs.com/resources/design-tips/how-to-use-multi-jet-fusion-for-functional-3d-printed-parts/ (MJF build 284 x 380 x 380)
- https://www.anodizing.org/anodized-aluminum-faq/ (growth rule)
- Not found at all: any price for these parts, Protolabs/Xometry/Craftcloud prices, local shop capabilities, black dye availability, JLC3DP lead time, 1.2 mm aluminium stock at any vendor, PCB lead time for 1.2 mm 255 x 133 mm.

## Plate: case-wall guide on the underside

The plate's underside has a thin white line (B.Silkscreen) at the inner face of the 2.0 mm case wall and the text "CASE WALL OUTSIDE LINE - GLUE INSIDE". The plate is the PCB outline grown by 2.3 mm (0.3 mm gap + 2.0 mm wall), so the wall lands in the 2.0 mm band between this line and the plate edge. Aim a glue bead just inside the line, next to the wall's inner face and not on the seam. It is only on the bottom face, so the top stays plain black. If the fab prints silkscreen poorly on black mask, it does not affect fit. Generated by `pcb/tools/plate.py`.

### 2b. Silkscreen (`pcb/fab_spec.json` "silkscreen", `pcb/tools/silk.py`)

JLCPCB's Legend table (read 2026-12-01): line width >= 0.15 mm, text height >= 1.0 mm ("unidentifiable" below), silk to pad >= 0.15 mm. House: 1.0 mm text, 0.16 mm stroke, 0.2 mm from pads and holes, 0.5 mm from the board edge. Only the bottom is printed (the top is under the plate): reference designators next to their parts, the key name of every switch, test pad net names, SWD pin names, board name and revision. `silk.py` lays it out and `silk.py --check` (in `check_all.sh`, tested in `tests/test_silk.py`) gates it. Parts whose label has no legible free spot are left unlabelled and listed by the layout step (8 MCU-cluster passives today).
