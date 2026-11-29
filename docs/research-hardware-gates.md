# Research: Gateron LP Magnetic Jade footprint, and USB-C receptacle options

Researched 2026-11-28. Nothing was bought or ordered. Facts are tagged **[V]** verified (manufacturer drawing or datasheet I downloaded and read, or the KiCad library I read), **[D]** derived by me (measured off a drawing or arithmetic from drawing numbers), **[R]** retailer/search snapshot/forum claim, **[?]** not found or unclear.

> **Outcome (2026-11-28):** the board now uses the GCT USB4105-GF-A-060 (16 SMT contacts on B.Cu, 4 shield stakes, 2 NPTH pegs) and the Gateron drawing footprint; the "what changes on the PCB" lists below are done. The 0.6 mm stake length and 3.31 mm height are still unverified (`docs/STATUS.md` 2.1).

## Summary

| # | Question | Answer | Confidence | Key URL |
|---|----------|--------|-----------|---------|
| 1 | Published drawing / footprint for Gateron LP Magnetic Jade? | **Yes.** Gateron's own spec sheet (KS-33CF10B030NW-D272, v2, 2024-08-08) has a dimensioned drawing: 2 x ø1.70 holes 10.15 apart, ø5.20 centre hole, plate window 14.00, Hall sensor centred 4.30 mm from the switch centre, heights. No STEP found anywhere. | High for the dimensions printed; medium for sensor orientation and the plate-versus-PCB reading (see 1.5) | https://www.gateron.com/u_file/2603/10/file/GATERONLowProfileMagneticJadeSwitch-KS-33CF10B030NW-D272.pdf |
| 2 | Magnetic facts | Magnet N pole faces down. Flux (N pole) 75 +/-10 Gs free, 680 +/-70 Gs at total travel (at 500 gf). Travel 3.5 +/-0.2 mm. | High (manufacturer) | same PDF |
| 3 | Better USB-C part | Best: GCT **USB4105-GF-A-060** (SMT contacts, 0.60 mm shell stakes, sits inside a 1.2 mm board, no protrusion). 2nd: GCT **USB4216-03-A** (fully SMT, no through-hole at all). 3rd: XKB **U262-161N-4BVC11** (LCSC, same footprint as USB4105, stake length not stated). | High on GCT drawings; low on stock (sources conflict) | https://gct.co/files/drawings/usb4105.pdf |
| 4 | Hall sensor pitfalls | Under-board features (post 2.5 mm, pegs 1.8 mm) collide with a 3.3 mm connector body in plan; SOT-23 is 1.25 mm max; SC4702 clips at the top of Gateron's flux tolerance; polarity wording in the datasheet. | Medium | https://datasheet.lcsc.com/datasheet/pdf/29b37cdf0ca303244ccab417dd7cd02a.pdf |

Two things already believed in the repo are now confirmed by the manufacturer: plate opening 14.00 mm / plate thickness 1.20 mm, and 680 Gs bottom-out flux.

---

## 1. Gateron LP Magnetic Jade: mechanical data

### 1.1 Sources found

- Gateron product-specification index lists two PDFs (read 2026-11-28): https://gateron.com/pages/product-specification
  - Jade: https://www.gateron.com/u_file/2603/10/file/GATERONLowProfileMagneticJadeSwitch-KS-33CF10B030NW-D272.pdf (7 pages, spec no. SPEC-KS-33C-003, version 2, issued 2024-08-08, Chinese name 矮磁玉轴; the URL path "2603" suggests a March 2026 upload, my inference). **[V]**
  - Jade Pro: https://www.gateron.com/u_file/2603/10/file/GATERONLowProfileMagneticJadeProSwitch-KS-33DD10B060NW-D276.pdf. Same flux figures, 40 +/-10 gf initial force (the Pro text I extracted shows no other difference; I did not compare its drawing). **[V]**
- The PDF's page 4 (section 6 "Mounting Options") and page 7 (drawing DS-02-001-A0, sheet 1 of 1, drawn 2024-08-08) carry the dimensions below. Page 7 is an image, I read it by eye at 220-400 dpi.
- STEP / 3D model: **not found** from Gateron, retailers, GitHub or the KiCad libraries. A Flux.ai community upload "ks33.step" exists for the mechanical KS-33 (https://www.flux.ai/vasy_skral/gateron-ks33~5x2/files), not confirmed to match the magnetic KS-33C. **[?]**
- KiCad: no magnetic-Jade footprint. siderakb/key-switches.pretty has only `SW_Gateron_LowProfile_THT / _HotSwap_THT / _HotSwap_PTH` (mechanical LP 1.0/2.0): https://github.com/siderakb/key-switches.pretty (list read 2026-11-28). marbastlib has `SW_KS33` solder footprints and a generic `SW_MX_HE` symbol (https://github.com/ebastler/marbastlib), mechanical only, not read in detail. **[V that they are mechanical, not checked for fit]**
- A third-party Gateron LP guide gives only heights (KS-27 11.75 mm, KS-33 12.2 mm) and no magnetic variant **[V]**
- green-keys.info: plate opening 14.00 mm, plate about 1.20 mm, "dedicated Hall-effect PCB": https://green-keys.info/en/clarifying-plate-and-pcb-compatibility-for-mechanical-and-magnetic-switches-cherry-mx-vs-gateron-lp-series/ **[R, now matched by the Gateron drawing]**

### 1.2 PCB footprint (from the drawing "Layout of PCB" and "Mounting Options")

Origin = switch centre (centre of the ø5.20 hole). All mm, tolerance as printed.

| Feature | Value | Notes |
|---------|-------|-------|
| Locating holes | 2 x ø1.70 +/-0.05, at x = +/-5.075, y = 0 (10.15 apart) | Plastic pegs, not electrical. The drawing shows no electrical pins; the circuit-diagram box is the generic switch symbol. Retailer tables say "5 pins" (Max Gaming, https://us.maxgaming.com/us/switches/jade-low-profile-switch) which the drawing does not show. **[V drawing / R retailer]** |
| Centre hole | ø5.20 at (0, 0) | Switch post is ø5.00 |
| Hall sensor centre | 4.30 +/-0.05 from the switch centre line, on the centre axis (x = 0) | The dimension runs from the centre line through the pegs to the middle of the sensor rectangle. The "Layout of PCB" grid sketch puts it at about 4.0 (1.27 mm grid, measured by me), so the 4.30 dimension is the one to use. **[V 4.30; D grid]** |
| Sensor outline in the drawing | about 3.7 x 2.1 mm rectangle (wide side along x) | Measured by scaling the drawing, +/-0.2. Treat as a keep-out zone, not a pad. **[D]** |
| Which side of the centre | Drawn "below" the centre (negative y in the figure). The figure does not say which switch edge (logo side or opposite) that is. | Check on a sample. **[?]** |

### 1.3 Switch body

| Dimension | Value | Source |
|-----------|-------|--------|
| Top housing footprint | 14.60 x 14.60 | top view **[V]** |
| Lower body (goes into a plate window) | 14.00 +/-0.05 square | front/side view **[V]** |
| Stem collar | ø5.70; cross 4.00 (+0.05/-0.10) x 1.10 +/-0.04 and 1.28 +/-0.04 | top view, MX-style cross **[V]** |
| Housing top to the lower shoulder | 3.35 | side view **[V]** |
| Shoulder to bottom of lower case | 2.50 +/-0.05 | front view **[V]** |
| Housing top to case bottom | 5.85 (= 3.35 + 2.50) | side view **[V]** |
| Latch hooks below the shoulder | 1.20 +/-0.05 (matches a 1.20 plate) | front view **[V]** |
| Pegs below case bottom | 3.00 | front view **[V]** |
| Post end below shoulder | 6.20 +/-0.05, so post below case bottom 3.70 | front view **[V 6.20 / D 3.70]** |
| Stem top above housing top (free position) | about 3.6 | measured off the side view **[D]** |
| Plate window | 14.00 (+0.05/-0.02) square | "Mounting Options" **[V]** |
| Plate thickness | 1.20 (+0.01/-0.05) | "Mounting Options" **[V]** |
| Operating temperature | -40 to +80 C | spec p.2 **[V]** |

### 1.4 Vertical stack for our board (if the case bottom rests on a 1.20 mm PCB top)

Derived from 1.3, **[D]**:

- Top of PCB to shoulder: 2.50. Plate (if used) 1.20 thick sits at the top of that, so plate underside to PCB top is 1.30.
- Below the PCB underside: post 3.70 - 1.20 = **2.5 mm**, pegs 3.00 - 1.20 = **1.8 mm**.
- Gateron's section drawing shows exactly this: the switch sits on a board labelled "PCB板" 1.20 thick, the tube passes through a hole, and the **Hall sensor is on the underside** directly below the magnet's travel. This matches our "all parts on the bottom, 1.2 mm" design.

### 1.5 Ambiguity to settle with a sample

The same sheet shows (a) 1.20 as the thickness of the board in the section ("@PCB板") and (b) 1.20 as the latch-to-shoulder distance and the recommended thickness of the "中板" (middle plate) in section 6. Both can be true only if a 1.20 plate sits above a PCB whose top touches the case bottom (the reading used in 1.4). The drawing does not give the PCB thickness as a requirement. Measure a sample: shoulder-to-case-bottom, latch position, and whether the case bottom contacts the PCB.

### 1.6 Magnet and sensor position

- Magnet (BOM item 4) sits in the actuator, offset to the sensor side of the stem. In the section view it is about 4 mm off the centre line, over the sensor. **[D]**
- N pole faces down ("Magnet N-pole is facing dowm" on the drawing). **[V]**
- Free position the magnet is high in the housing; at bottom-out it stops about 0.6 mm above the PCB top (scaled from the section) so about 1.8 mm above the sensor package face through a 1.2 mm board. **[D, rough]**
- PCB-to-magnet gap used by others: **not found** (no teardown, no open-source board for this switch). Gateron's blog says only that results depend on PCB thickness, sensor location, magnet strength and polarity: https://www.gateron.com/blog/detail/hall-sensor-magnetic-keyboard-switches **[R]**
- Open-source Hall boards found (HE60, LE75HE, Lucca-58HE, ember, kbhe) use other switches, not this one; none gives LP Jade sensor placement. https://github.com/leenknegt-eu/LE75HE and others from the search. **[?]**

---

## 2. Magnetic and travel figures (Gateron spec, KS-33CF10B030NW-D272)

| Item | Value | Source |
|------|-------|--------|
| Total travel | 3.5 +/-0.2 mm (revised 2024-08-05, "M002") | drawing **[V]** |
| Initial force at 0.3 mm | 30 +/-10 gf | **[V]** |
| Total-travel force | < 110 gf | spec p.2 **[V]** |
| Flux, N pole, free position (0 mm) | 75 +/-10 Gs (7.5 mT) | **[V]** |
| Flux, N pole, total travel (at 500 gf) | 680 +/-70 Gs (68 mT; up to 75 mT at the tolerance edge) | **[V]**; a retailer lists the same 680 +/-70 Gs **[R]** |
| Pole facing the PCB | N | **[V]** |
| Where the flux was measured | **not stated** (distance, through-PCB or not) | **[?]** |
| Pre-travel | "freely adjustable", 0.1 to 3.3/3.5 mm | retailers **[R]** |
| Life | 100 million cycles | **[V]** |

Not published: field curve versus travel, any value between 0 and 3.5 mm, the gap to the sensor.

---

## 3. USB-C receptacle alternatives

### 3.1 What the current part really does on a 1.2 mm board

GCT USB4085 drawing (https://gct.co/files/drawings/usb4085.pdf, read 2026-11-28 **[V]**): contact tails 1.60 mm and shell legs 2.10 mm below the seating plane. On a 1.2 mm board that is about **0.4 mm (signal tails) and 0.9 mm (shell legs) protruding** on the far side **[D]**. Profile 3.46 mm. LCSC C7095263, 322 in stock, $1.41 at 1 (LCSC API, 2026-11-28).

A switch whose case bottom sits on the PCB top will touch anything standing up 0.4 to 0.9 mm, so the concern is real.

### 3.2 Ranking (all 16-pin USB 2.0, 0.50 mm contact pitch, none excluded as mid-mount)

| Rank | Part | Mount | Height | Contact pitch / pads | Shell | Stock and price seen | KiCad footprint | Datasheet |
|------|------|-------|--------|---------------------|-------|----------------------|-----------------|-----------|
| 1 | **GCT USB4105-GF-A-060** (also the standard USB4105-GF-A) | SMT contacts, 4 through-hole shell stakes, 2 x ø0.65 pegs | 3.31 | 0.50 pitch (0.30 wide signal, 0.60 power), pad length 1.15 beyond housing | Stake length is an ordering option: blank 0.95, **-060 = 0.60**, -120 = 1.20. Even 0.95 fits inside 1.2 mm. | LCSC **C3025063** (-060) and **C3020560** (std): live API 2026-11-28 shows **0 stock**, $1.01 at 1 / $0.62 at 100; search snapshots earlier said 515 and 952 (conflict). Mouser 640-USB4105-GF-A-060: about 39,310 in stock at $0.80 on the US campaign page (undated search snapshot, https://www.mouser.com/fal-usb-typec-campaign **[R]**). DigiKey shows out of stock / 9-week lead on some pages **[R]**. | `Connector_USB:USB_C_Receptacle_GCT_USB4105-xx-A_16P_TopMnt_Horizontal` (22 pads: 16 SMD, 4 THT slots, 2 NPTH) **[V]** | https://gct.co/files/drawings/usb4105.pdf |
| 2 | **GCT USB4216-03-A** | **Fully SMT**: 16 contacts plus 4 SMT shell pads, 2 x ø0.65 pegs; no through-hole | 3.16 (body 6.50 deep, 8.94 wide) | 0.50 pitch, same contact set (0.30/0.60) | SMT only, so zero protrusion. Retention relies on 4 solder pads plus 2 pegs; plug force 5 to 20 N. | DigiKey US about 4,105 in stock, about $0.62 at 1 (search snapshots, https://www.digikey.ca/en/products/detail/gct/USB4216-03-A/26598207 **[R]**). Mouser has a feature page (https://www.mouser.ie/new/gct/gct-usb4216-type-c-receptacles) but I could not read stock **[?]**. Not found at LCSC **[?]**. | **None in the official KiCad library** (Connector_USB list read) **[?]**; draw from the drawing | https://gct.co/files/drawings/usb4216.pdf |
| 3 | **XKB U262-161N-4BVC11** (LCSC C319148); cheaper clones HRO TYPE-C-31-M-12 (C165948) | SMT contacts, 4 through-hole shell stakes | 3.15 to 3.3 | 0.50 pitch, same layout as USB4105 | Stake length **not dimensioned** on the drawing I read; unknown whether it clears 1.2 mm | C319148: 29,525 in stock, $0.41 at 5, $0.33 at 50 (LCSC API 2026-11-28). C165948: 371,965 in stock, $0.19 at 5. | `USB_C_Receptacle_XKB_U262-16XN-4BVC11`, `USB_C_Receptacle_HRO_TYPE-C-31-M-12` **[V]** | https://datasheet.lcsc.com/datasheet/pdf/6ab4574fae21ebac789092d44ed82bb5.pdf?productCode=C319148 and https://datasheet.lcsc.com/datasheet/pdf/9e56b777c022540fcce7c7f67825f55e.pdf?productCode=C165948 |

Notes on the ranking:

- **Nothing I found has both SMT shell tabs and an LCSC listing.** Every cheap LCSC "SMD" 16-pin part I checked (C393939, C2765186, C5178539, C2927038, C2894897 and others) is the same hybrid: SMT contacts with through-hole shell legs. The only fully SMT part found is the USB4216 (not at LCSC).
- Mid-mount / sink-in-board parts were excluded as asked (e.g. Molex 2169900001, Same Sky MSMT) and not examined further.
- Elevated GCT USB4800 and Same Sky UJ20-C-H-G-SMT-2 still have through-hole shell tabs, so they fail the requirement.
- Hand-soldering: all three have 0.50 mm contact pitch with narrow pads (0.30 mm wide). That is harder than the USB4085's through-hole tails. It is doable with a fine chisel tip, flux and a steady hand, or drag-solder with flux; the shell stakes/pads are easy. The repo already notes the A/B-row pad gap and breakout problem for the old SMT placement (HANDOFF.md section on USB pair notes). I did not find anyone's hand-soldering report for these specific parts.
- LCSC and Mouser stock figures conflict between sources and change daily; check the live page.

### 3.3 What changes on the PCB for each

- **USB4105-GF-A(-060):** replace the 20 through-hole pads with 16 SMD pads on the connector's side (B.Cu, since the connector is on the underside), 4 plated slots for the shell stakes (per drawing), 2 NPTH ø0.65 pegs. USB pair routing changes to a 0.5 mm-pitch breakout (the existing check_usb and route.py assume the through-hole breakout). Nothing protrudes through to the top side, so the switch above is unaffected.
- **USB4216-03-A:** same 16 SMD pads, plus 4 SMD shell pads instead of slots; connector depth 6.50, so the board-edge overhang and silk change. Add a custom footprint. Consider extra shell-pad copper area for strength.
- **XKB/HRO:** same footprint as USB4105; before buying, measure stake length on a sample or ask the vendor.

---

## 4. Pitfalls for the Hall sensor under this switch

1. **Under-board collision zone.** From 1.4, the post extends about 2.5 mm and the pegs about 1.8 mm below a 1.2 mm PCB, while a USB-C body is 3.16 to 3.3 mm tall. Any component, standoff or enclosure floor whose footprint overlaps the post, pegs or sensor in plan collides. The shell/body of the USB-C on the back edge must not sit under a switch's post (ø5.0 around the centre), pegs (x = +/-5.075) or sensor area. **[D]**
2. **Sensor height.** Semiment SC4702SO SOT23-3L is 1.25 mm max (datasheet p.11, "13. 封装信息"), which is less than the 1.8 mm pegs but is the tallest part allowed in the sensor zone. https://datasheet.lcsc.com/datasheet/pdf/29b37cdf0ca303244ccab417dd7cd02a.pdf **[V]**
3. **Keep-out against the post.** Sensor rectangle centred 4.30 mm out, about 2.1 mm tall, so its near edge is about 3.25 mm from the centre; the ø5.20 hole edge is at 2.60. Margin about 0.65 mm. **[D]**
4. **Clipping.** Gateron's bottom-out flux tolerance runs to 75 mT; the SC4702 table in sensor-alternatives.md lists a linear range of about +/-72.5 mT. The repo already flags this. The new fact is that Gateron does not say where 680 Gs is measured, so the real field through 1.2 mm of PCB at the sensor is still unknown.
5. **Polarity wording.** SC4702 datasheet (p.4 and p.8): the "positive" field is **south pole facing the marked (top) face**; ordering suffix "-N" means "N-pole field sensing", blank means S-pole. The magnet's N pole faces down toward the PCB; a SOT-23 soldered to the underside has its marked face pointing away from the magnet. I did not find a statement of what -N does to the output, so keep the polarity test on a bench sample (already in HANDOFF section 6).
6. **Retail "5 pins" vs drawing.** Drawing shows 2 pegs + 1 post; a footprint built from the retail table would be wrong. **[V/R]**
7. **Sample variance.** Gateron's spec says a sheet is void after one year without an order and has "slight oil overflow" noted on lubed switches. The drawing is from 2024-08-08; confirm against samples. **[V]**
8. **Not found:** stray field from neighbouring magnets at 19.29 mm pitch, effect of steel standoffs or screws near sensors, any teardown or forum report on this switch's sensor placement. Treat as untested.

---

## What this changes for our design

- Replace the placeholder switch footprint: holes 2 x ø1.70 at (+/-5.075, 0), ø5.20 at (0, 0), as in 1.2.
- Set `SENSOR_OFFSET` to 4.30 mm on the switch centre axis (side to be confirmed on a sample).
- Keep the 1.2 mm PCB: it matches Gateron's section drawing and the sensor-on-underside arrangement.
- Plate window 14.00 (+0.05/-0.02), plate 1.20 (+0.01/-0.05): compare with the repo's plate generator, and re-check the 15 mm courtyard against the 14.60 housing.
- Add a bottom-side keep-out for each switch: ø5.0 post (2.5 mm tall), two ø1.7 pegs (1.8 mm tall), sensor rectangle (about 3.7 x 2.1, 1.25 tall). Re-run `check_bottom`.
- Enclosure/feet: bottom clearance at least 2.5 mm plus margin under every switch.
- USB-C: switch footprint to GCT USB4105-GF-A or -A-060 (KiCad footprint exists) so nothing protrudes through to the switch side; the USB4085's 0.4/0.9 mm tails would sit under the switch case.
- Re-route the USB breakout for 0.5 mm-pitch SMD pads on B.Cu; re-run `check_usb`.
- Keep the USB-C body (3.3 mm tall) out from under any switch post, peg or sensor position.
- Stock plan for USB-C: LCSC shows 0 now, so buy USB4105 from Mouser (check live stock) or use XKB C319148 after measuring its shell stakes.
- Order a few USB4216-03-A only if the hybrid part's stakes turn out to protrude; it needs a hand-drawn footprint.
- Bench items stay open: field at the sensor through 1.2 mm, clipping above 72.5 mT, "-N" polarity; add: measure plate/PCB stack and sensor side on the samples before layout is final.
