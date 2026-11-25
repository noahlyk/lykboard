> **Historical record (phase 4 note):** written before the decisions to use a linear Hall sensor (SC4702SO, no TMR), to drop the LEDs, to use 2 copper layers and to move all electronics into a back strip. Findings about the TMR2617, the LEDs, 4 layers and old positions are superseded; see `BUILD-REPORT.md` and `HANDOFF.md`.

# PCB parts research (76-key ortho, low-profile magnetic, 8 kHz)

Research date 2026-11-25. Web only; nothing installed. "UNVERIFIED" = not confirmed by a primary source. Distributor stock/prices change daily: re-check before ordering.

## Summary: recommended BOM

1. Switch: Gateron Low Profile Magnetic Jade (LP Jade HE), 30 +/-10 gf, 3.5 mm travel. Footprint and magnet position UNVERIFIED: get samples and Gateron's drawing before layout.
2. Sensor: MDT TMR2617S-AAC (TMR, SOT23-3, analog, 1.71-5 V, +/-1000 Gs, Z axis). Not known to work with the Jade magnet. Not on LCSC/JLC (not found).
3. Sensor fallback: TI DRV5056 A3/A4 (linear Hall, SOT-23, analog, 20 kHz).
4. MCU: STM32F723ZET6 (LQFP144, on-chip USB HS PHY, 3 ADCs); JLC C1340305 (extended). Fallback AT32F405RCT7 (proven 8 kHz in open projects, JLC stock UNVERIFIED).
5. Mux: 5x CD74HC4067 (16:1, 80 channels, shared 4 select lines), JLC C1545936 (extended). Better-analog alternative: TMUX1108 (8:1).
6. ADC plan: 5 mux outputs on 3 ADCs, fixed scan order, 12-bit, VDDA = VREF+ = sensor VCC (ratiometric), full scan about 30-60 us, report at 8 kHz.
7. Analog supply: separate low-noise 3.3 V LDO for sensors + VDDA; RC filter per sensor, no extra capacitance on USB lines.
8. USB-C: HRO TYPE-C-31-M-12 (JLC C165948, extended), 5.1 k on each CC, USB 2.0 data only.
9. ESD: ST USBLC6-2SC6 (3.5 pF max, specified for USB 2.0 480 Mb/s) at the connector.
10. Board: 4-layer, black mask, 1.6 mm, 90 ohm differential USB pair; sensors on the switch side if possible so JLC "Economic" single-side assembly stays possible.

---

## 1. Switch

**Verified facts**
- Gateron LP Magnetic Jade HE: 3.5 +/-0.2 mm total travel, 30 +/-10 gf initial force, 18 mm spring, 100 M cycles ([Gateron product page via search](https://www.gateron.com/products/gateron-low-profile-magnetic-jade-switch?VariantsId=10872); direct fetch blocked, figures repeated by [Thock King](https://www.thockking.com/products/gateron-magnetic-jade-he-low-profile-lp-switches)). NuPhy lists 50 +/-10 gf end force, bottom-out flux 680 +/-70 Gs, RT sensitivity 0.01 mm ([NuPhy](https://nuphy.com/products/gateron-low-profile-magnetic-jade-switches), via search snippet).
- Plate opening 14.00 mm, plate thickness about 1.20 mm, same as Gateron LP 2.0/3.0; plate can be shared but it needs a dedicated Hall-effect PCB, not a contact PCB ([green-keys.info](https://green-keys.info/en/clarifying-plate-and-pcb-compatibility-for-mechanical-and-magnetic-switches-cherry-mx-vs-gateron-lp-series/)). Secondary source.
- The mechanical LP family: KS-27 is 11.75 mm tall, KS-33 is 12.2 mm ([Ergonaut](https://ergonautkb.com/docs/switches/gateron-low-profile/)). KS-33 takes MX-stem low-profile keycaps (DSA/DSS, Keychron LSA, nSA, etc.; GMK/CYL not recommended) ([Keeb.io keycap guide](https://blog.keeb.io/low-profile-keycap-options-what-works-with-what/), [Ergonaut](https://ergonautkb.com/docs/switches/gateron-low-profile/)).
- KiCad footprints exist for the mechanical Gateron LP (KS-27/KS-33, THT and hot-swap), CERN-OHL-P v2, but nothing magnetic ([siderakb/key-switches.pretty](https://www.github.com/siderakb/key-switches.pretty)).
- Gateron says magnetic switches use a magnet on the stem, N pole facing down in at least the Genty Silent, and need a Hall PCB; flux was measured on a 1.2 mm PCB; sensor position and PCB thickness must be confirmed ([Gateron blog via search](https://www.gateron.com/blog/detail/hall-effect-keyboard-switches), [Black Lotus guide](https://www.gateron.com/blog/detail/gateron-magnetic-black-lotus-he-switch)).
- Gateron has two sensor-position standards for full-height magnetic switches, KS-20 (Wooting-compatible) and KS-37 (Keychron) ([mkbguide Wooting guide](https://mkbguide.com/blog/wooting-lekker-switches-guide)). Secondary source; nothing found for the low-profile Jade.
- Gateron also sells "integrated" magnetic switches with the TMR sensor inside the switch body ([MechKeys](https://mechkeys.com/blogs/news/gateron-announces-national-event-tour-showcasing-five-new-magnetic-switches)). Not the Jade LP.

**UNVERIFIED (not found anywhere)**
- Pin count, pin positions, hole sizes, plate-mount vs PCB-mount, housing outer size, LP Jade stem shape, magnet size and exact position, where the sensor sits. No Gateron drawing, STEP or KiCad footprint found. Gateron's spec hub ([page](https://www.gateron.com/pages/product-specification)) returned 403 to my fetch and lists a "Low Profile Magnetic Jade" PDF; an Amazon listing cites KS-33C-003 / KS-33CF10B030NW-D272 as the sheet names ([Amazon](https://www.amazon.com/Profile-Magnetic-Jade-Switch-Gateron/dp/B0GWHXVGJ2)), unverified. The full-height sheet shows the naming pattern: [KS-20TF10B045NW-Y89.pdf](https://www.gateron.com/u_file/2406/28/file/GATERONMagneticJadeSwitch-KS-20TF10B045NW-Y89.pdf).
- TTC Mini Magneto and Magnetic Jade Attraction: not researched in depth; no data.

**18 mm pitch with ~17 mm caps**
- Mechanically plausible: 14 mm cutouts leave 4 mm plate web at 18 mm. Not confirmed: housing outer size of the magnetic LP (likely about 15 mm like KS-33, UNVERIFIED) and the width of any low-profile keycap set (most are designed for 19.05 mm pitch; ~17 mm wide caps are UNVERIFIED). Plan for custom/trimmed caps or confirm a set before committing.
- The 4 thumb keys rotated 20 degrees at 18 mm pitch need a check on cap-to-cap clearance in CAD.

**Action:** order 10 LP Jade switches, measure with calipers, ask Gateron (sales) for the KS-33 magnetic drawing/STEP, and probe the magnet field (see sensor section) before finalising footprint.

## 2. Sensor

**TMR candidates**

| Part | Package | Supply | Output | Range / sensitivity | Noise / BW | Notes |
|---|---|---|---|---|---|---|
| MDT TMR2617S-AAC | SOT23-3 | 1.71-5 V (3.3 typ) | analog, 5-95 % of VCC, 50 % at zero field, ratiometric | +/-1000 Gs, Z axis, sensitivity 0.1-2.0 mV/V/Gs programmable | 10 mVpp max at 3.3 V, 5 kHz BW; BW 50 kHz; power-on 100 us; Icc <300 uA; ESD HBM 4 kV; min load 10 kohm, max 10 nF | Lists "Magnetic keyboard" as application. [Datasheet v1.1.3](https://www.dowaytech.com/en/index.php?c=download&id=3228), [product page](https://www.dowaytech.com/en/TMR2617S-AAC-TMR-Linear-Sensors.html) |
| MDT TMR2615D/F-AAC | DFN3L 2x2 / 1.6x1.6 mm | 1.71-5 V | analog, 5-95 % VCC | +/-500 Gs, programmable | not stated | Used by open project Giris (TMR2615F). Axis not confirmed (a distributor lists X). [Product page](https://www.dowaytech.com/en/TMR2615x-AAC-TMR-Linear-Sensors.html), [Giris](https://github.com/dubnubdubnub/Giris) |
| Allegro CT8150/CT8152 | SOT23-3/-5, LGA | 1.7-5.5 V | analog with sample-and-hold at 100 Hz | n/a | n/a | Ultra-low power; 100 Hz sampling rules it out for rapid trigger. [Allegro](https://www.allegromicro.com/en/products/sense/linear-and-angular-position/linear-sensors-1d/ct815) |

- Order code TMR2617S-**A**xC-s.sss-ooo: "A" = factory-calibrated sensitivity/offset, you pick them (sensitivity 0.100-2.000 mV/V/Gs, offset 300-700 mV/V). Minimum order and lead time for custom codes UNVERIFIED.
- Indicative signal: 12-bit at 3.3 V is 0.8 mV/LSB, so 10 mVpp noise is about 12 LSB peak-to-peak before filtering/oversampling (my arithmetic from the datasheet). Giris also reports an inverted output for the F variant and about half the ADC range used for a unipolar field ([firmware notes](https://raw.githubusercontent.com/dubnubdubnub/Giris/main/hw/TMR2615F_osu_pad/firmware_architecture.md)).
- Availability: MDT says the lineup is orderable from Digi-Key and its own store, www.tmr-sensors.com ([MDT release](https://www.prnewswire.com/apac/news-releases/mdt-showcases-full-portfolio-of-tmr-and-amr-magnetic-sensors-at-electronica-shanghai-2026-302813597.html)); TMR2617 / TMR2615 launch ([MDT](https://www.dowaytech.com/en/2487.html)). I found no LCSC/JLCPCB/Mouser listing and no price for TMR2617 or TMR2615 (UNVERIFIED; the store returned 429). Other MDT parts on Digi-Key are marketplace items at about $1.2-1.5 at qty 5, shipping about 30 days ([TMR2651D-P3](https://www.digikey.com/en/products/detail/multidimension/TMR2651D-P3/18165887) via search). Assume sensors are not JLC-assembled (hand-solder or consign) until checked.

**Linear Hall fallback**
- TI DRV5056: unipolar ratiometric linear Hall, SOT-23, 3.3 or 5 V, 20 kHz bandwidth, 0.6 V quiescent offset; at 5 V: A1 200 mV/mT (20 mT range), A2 100 mV/mT (39 mT), A3 50 mV/mT (79 mT), A4 25 mV/mT (158 mT). Pick the most sensitive variant whose range exceeds the peak field ([TI datasheet](https://www.ti.com/lit/pdf/SBAS644), via search). Bottom-out flux 680 Gs is 68 mT, so A3 or A4 is the fit; ranges at 3.3 V and the real field at the sensor location need checking. JLC/LCSC stock and price not checked.

**What others use (public info only)**
- Keychron: says all its magnetic boards use TMR since the first Q1 HE; names no part ([Keychron](https://www.keychron.com/blogs/news/tmr-vs-hall-effect-what-s-the-difference-in-magnetic-keyboards)). A review of the Q1 HE ISO describes discrete SOT23 Hall sensors ([Gadgetoid](https://gadgetoid.com/2024/10/20/keychron-q1-he-iso-uk-reviewed/)); conflicting, no part number. K3 HE uses its own Lime low-profile switch, 12.1 mm ([Keychron](https://keychron.com/products/keychron-k3-he-wireless-magnetic-switch-custom-keyboard)).
- Wooting: says TMR is lower power (5-10x after boosting), needs signal boosting, slower to start, similar quote price, off-axis mounting adds noise; no part named ([Wooting](https://wooting.io/post/hall-effect-vs-tmr-pause-the-funeral)).
- Gateron: integrated TMR-in-switch products ([MechKeys](https://mechkeys.com/blogs/news/gateron-announces-national-event-tour-showcasing-five-new-magnetic-switches)); a retailer quotes that TMR boards use the same magnetic switches as Hall boards, only the sensor and its position change ([7items](https://7items.com/keyboard/gateron-tmr-keys-draw-40x-less-power-than-hall-effect/)). Secondary.

**TMR + Gateron LP Jade magnet: no source found that any TMR part is known to work.** Reasoning only: the TMR2617 is a drop-in SOT23 Z-axis sensor with +/-1000 Gs range versus a 680 Gs bottom-out flux, so it should work if the sensor sits on the stem axis and the magnet faces it. Prove it with a bench test (sample sensors on a breakout, one switch, ADC log of output vs travel) before the PCB spins.

## 3. MCU

| MCU | USB HS PHY | Packages | ADC | JLC/LCSC |
|---|---|---|---|---|
| STM32F723/F733 (216 MHz M7) | On-chip HS PHY on F723 only ([ST](https://www.st.com/en/microcontrollers-microprocessors/stm32f723ve.html) via search). Forum: PHY not usable on LQFP64/100, usable on larger packages (conflicting posts, [ST community](https://community.st.com/t5/stm32cubemx-mcus/does-stm32f723vc-has-a-built-in-usb-hs-phy/m-p/180578)). Verify the pin table in the datasheet. | LQFP100, LQFP144, LQFP176, UFBGA176, WLCSP100 | 3x 12-bit, 2.4 MSPS each, 7.2 MSPS interleaved | ZET6 (LQFP144) [C1340305](https://jlcpcb.com/partdetail/C1340305) extended, about $7.9 (stock 445-701 conflicting, via search); VET6 (LQFP100) [C5270022](https://jlcpcb.com/partdetail/STMICROELECTRONICS-STM32F723VET6/C5270022) extended, 1 in stock in one snapshot |
| STM32H723/H730 (550 MHz M7) | No: full-speed internal only; HS needs an external ULPI PHY (e.g. USB3300) ([ST datasheet](https://www.st.com/resource/en/datasheet/stm32h723zg.pdf), [community](https://community.st.com/t5/stm32-mcus-products/does-stm32h723zg-support-high-speed-usb-data-transfer-without/td-p/710406)) | LQFP100/144, UFBGA | 2x 16-bit | LCSC has H723 (e.g. C730141, C730144); extra PHY chip makes it worse here |
| STM32U5 | HS PHY integrated only on U595/U5A5/U599/U5A9 families; U535/545/575/585 are FS ([ST overview](https://lt.farnell.com/wcsstore/ExtendedSitesCatalogAssetStore/cms/asset/pdf/common/nucleo-development-boards/microcontrollers-stm32u5-series-product-overview.pdf), forum) | BGA/LQFP | 12/14-bit ADC (speed not checked) | not checked |
| Artery AT32F405 (216 MHz M4F) | On-chip HS OTG PHY plus separate FS OTG ([Artery](https://www.arterychip.com/en/product/AT32F405.jsp)) | QFN32/48, LQFP48/64 | 1x 12-bit 2 Msps, 10-16 ch | AT32F405 page not found on JLC/LCSC (only F403/407/413/415 seen, e.g. [C528443](https://www.lcsc.com/product-detail/Microcontroller-Units-MCUs-MPUs-SOCs_ARTERY-AT32F407RCT7_C528443.html)); UNVERIFIED |
| WCH CH32V307 (RISC-V) | On-chip USB HS 480 Mb/s PHY, 2x 12-bit 16-ch ADC ([ref](https://github.com/2thetop/ch32v307)) | LQFP64/100, QFN68 | ADC rate not found | C2988083 (RCT6, extended), C2943979 (VCT6) about $3-5 ([LCSC](https://lcsc.com/product-detail/Microcontroller-Units-MCUs-MPUs-SOCs_WCH-Jiangsu-Qin-Heng-CH32V307VCT6_C2943979.html)); TinyUSB/firmware support UNVERIFIED |

**What real 8 kHz keyboards use:** Keychron Q1 HE 8K: "1 MB MCU", vendor not named ([Keychron](https://www.keychron.com/products/keychron-q1-he-8k-magnetic-switch-keyboard)); Wooting: not named. Open designs: Giris (AT32F405, TMR2615F, TinyUSB, 8 kHz) and libhmk (AT32F405 listed for 8 kHz, GPL-3.0; fork adds a 16 kHz target) ([Giris](https://github.com/dubnubdubnub/Giris), [libhmk](https://github.com/peppapighs/libhmk), [fork](https://github.com/310u/libhmk)).

**Recommendation: STM32F723ZET6 (LQFP144).** HS PHY on chip (on the large package), 3 ADCs so 76 channels fit with big oversampling headroom, in stock on JLC (extended), mainstream tooling. Check the datasheet pin table for the HS PHY pins before schematic. Fallback AT32F405RCT7 if you want to reuse libhmk/Giris directly (single 2 Msps ADC gives only about 3 samples per channel per 125 us: 76 x 3 = 228 samples, about 118 us at 2 Msps, tight). Avoid H723 (external PHY) and the R/V-size F723 packages.

**Firmware for HS 8 kHz HID**
- TinyUSB: used by Giris on OTG_HS with `bInterval = 1`; measured about 7,900 reports/s host-observed on macOS and Windows. Windows only honours bInterval 1-5; declaring USB 2.10 without a BOS descriptor blocked Windows 11 enumeration, 2.00 fixed it ([Giris notes](https://raw.githubusercontent.com/dubnubdubnub/Giris/main/hw/TMR2615F_osu_pad/firmware_architecture.md)). STM32F7 HS device support in TinyUSB: UNVERIFIED (docs page not fetched).
- QMK/ChibiOS: HS microframes are 125 us and bInterval=1 is suggested in one write-up ([Stapelberg](https://michael.stapelberg.ch/posts/2021-05-08-keyboard-input-latency-qmk-kinesis/)); QMK default is 1 kHz; I found no upstream 8 kHz support (UNVERIFIED). Keychron ships 8K on its own QMK-based firmware, implementation not public in what I read.
- Analog logic: libhmk (rapid trigger, GPL-3.0) is the existing open stack; Embassy/Rust HS HID 8 kHz: UNVERIFIED, nothing found.
- STM32 HS PHY gotchas (forum): CoreReset timeouts from missing PHY clock/supply; one report of a Mac HS incompatibility fixed by changing `USB_HS_PHYC_TUNE_VALUE` ([ST community](https://community.st.com/stm32-mcus-embedded-software-32/usb-comms-failure-with-apple-silicon-arm-mac-125047)).

## 4. Scan architecture

**Mux options**
- CD74HC4067: 16:1, Ron 70 ohm at 4.5 V (no figure given for 3 V), 2-6 V supply, 24-pin ([TI](https://www.ti.com/product/CD74HC4067)); JLC [C1545936](https://jlcpcb.com/partdetail/TexasInstruments-CD74HC4067M/C1545936) extended; Nexperia variants also extended, some at 0 stock ([JLC](https://jlcpcb.com/partdetail/C547038)). Cheapest in count: 5 chips cover 80 channels.
- TMUX1108: 8:1, Ron 2.5 ohm, charge injection 1 pC, 1.08-5.5 V, leakage 3 pA, TSSOP-16/UQFN-16 ([TI](https://www.ti.com/product/TMUX1108)). Cleaner analog, 10 chips for 80 channels; JLC stock not checked.
- TMUX1574 (used by Giris): 3.5 pC charge injection, tTRAN 160 ns typ / 350 ns max, review recommends more than 1 us settle after each select change ([Giris review](https://raw.githubusercontent.com/dubnubdubnub/Giris/main/hw/TMR2615F_osu_pad/schematic_review.md)). A 4-channel switch, not a 16:1 mux.
- 74HC4051 (8:1) not researched; ADG parts not researched.

**Giris measurements to reuse** (its own notes, hobby project with open bugs): 12-bit conversion of 14 cycles is about 518 ns; a 32-key scan about 17 us; per-key RC filter 5.1 k + 3.3 nF caused charge-sharing crosstalk up to 12.9 LSB, respin planned to 2.2 k + 47 nF; keep the scan order fixed because charge-sharing error is only deterministic if the sequence never changes; hardware oversampling 2-256x available ([firmware notes](https://raw.githubusercontent.com/dubnubdubnub/Giris/main/hw/TMR2615F_osu_pad/firmware_architecture.md)). TMR2617 limits: max load 10 nF, min load 10 kohm.

**Block diagram (in words)**
1. 76 x TMR2617S-AAC, each powered from +3V3A with a 100 nF decoupling cap at the pins (datasheet application circuit). Output goes through about 1-2.2 kohm series R plus a small cap (<=10 nF, start with 4.7 nF and tune on the bench) into a mux input.
2. 5 x CD74HC4067 at 3.3 V (16 inputs each = 80 slots, 4 spare). S0-S3 tied together across all five, driven by 4 GPIOs (or a timer/DMA), EN grounded (keep EN from floating). Each common output goes to its own ADC pin.
3. STM32F723: ADC1/2/3 in regular mode, DMA to SRAM. For each of the 16 select steps: settle at least 1 us, then convert the 5 outputs (2 on two ADCs, 1 on the third) and DMA them. About 16 x (1 us + about 1 us) is roughly 32 us per full scan (my estimate from the Giris numbers); 8 kHz needs the whole board inside 125 us, so there is room for 2-4x oversampling and averaging.
4. Timer-triggered scan locked to USB SOF (microframe) so each HID report carries the freshest scan. Firmware does per-key calibration (sign, zero, range), rapid trigger and NKRO bitmap.
5. Reference/noise: ADC VDDA and VREF+ from the same +3V3A that feeds the sensors. The TMR2617 output follows VCC (datasheet), so a ratiometric read cancels supply ripple. Use a low-noise LDO for +3V3A (Giris uses a TPS7A4700 plus a separate XC6206 for digital; a cheaper low-noise LDO is probable but UNVERIFIED), ferrite/LC from the digital rail, AGND pour under sensors/mux with a single join at the ADC, keep sensor/mux traces away from USB and the crystal, route select lines as a short bus.
6. HS clock: HS PHY crystal (12 MHz on the AT32 design per Giris; check the STM32F723 clock table) with tight tolerance.

## 5. USB-C

- Connector: HRO TYPE-C-31-M-12, 16-pin SMD, right angle, 20 V / 5 A rated, JLC [C165948](https://jlcpcb.com/partdetail/C165948) (extended; stock/price not shown to me). Hand-solderable (16-pin shell tabs) and JLC-assemblable.
- CC: 5.1 kohm to ground on each CC pin (device/UFP). Giris shows this pattern; a DNP CC resistor means no attach over C-to-C ([schematic review](https://raw.githubusercontent.com/dubnubdubnub/Giris/main/hw/TMR2615F_osu_pad/schematic_review.md)). VBUS to a 5 V-tolerant LDO/switcher input with a small bulk cap; D+/D- on both connector pin pairs tied together if the connector is reversible.
- ESD: ST USBLC6-2SC6, 3.5 pF max line capacitance, matching 0.015 pF, SOT23-6, specified for USB 2.0 up to 480 Mb/s ([ST](https://www.st.com/en/product/USBLC6-2)). Put it within a few mm of the connector, before the MCU. Lower-capacitance alternatives (about 0.5 pF) exist but I did not verify any part number. Giris review flags: 30 pF shunts on HS D+/D- "will likely prevent High-Speed", so add no capacitors on the HS lines.
- Layout for 480 Mbit/s: 90 ohm differential, +/-15 % per USB 2.0 ([TI TUSB7340 guidance](https://www.ti.com/document-viewer/TUSB7340/datasheet/GUID-F69672B6-DF7A-4021-B190-B702970C1DA3)); length mismatch limit is 150 mil in that datasheet, 50 mil in TI's USB-hub layout guide ([TUSB4041I](https://www.ti.com/document-viewer/TUSB4041I/datasheet/layout)): aim for under 50 mil. Keep the pair on one layer over an unbroken ground plane, no stubs, few vias, 45-degree bends, ESD part inline. JLC does controlled impedance on 4-layer at +/-10 % (+/-5 % on request), 7628 prepreg Dk 4.4 ([JLC capabilities](https://jlcpcb.com/capabilities/pcb-capabilities)); use JLC's impedance tool for the exact stackup trace width (not verified).
- Descriptor: declare USB 2.00 (not 2.10) unless you ship a BOS descriptor (Windows 11 issue found by Giris). Honour USB suspend.

## 6. Manufacturing (JLCPCB)

- Size: 4-layer FR-4 max up to 1016 x 596 mm on the capabilities page; 240 x 125 mm is well within ([JLC capabilities](https://jlcpcb.com/capabilities/pcb-capabilities), [JLC dimensions](https://jlcpcb.com/help/article/pcb-dimensions)). The instant-quote tool limits thin boards (0.6 mm max 100 x 100 mm; 0.8-1.0 mm up to 300 x 300); use 1.6 mm. 4-layer boards are not offered at 0.6 mm.
- Black solder mask: offered for all constructions; black min pad spacing 0.13 mm (1 oz) / 0.20 mm (2 oz); 4-layer min trace/space 0.09 mm at 1 oz ([JLC capabilities](https://jlcpcb.com/capabilities/pcb-capabilities)). JLC says no colour surcharge on most orders ([JLC blog](https://jlcpcb.com/blog/pcb-solder-mask-colors-performance)); 4-layer large-board surcharge not confirmed.
- Price for 4-layer, 240 x 125, black, qty 5: not found. Everything over 100 x 100 mm is outside the cheap prototype tier, so use JLC's quote page; I have no verified number, treat any figure as a guess until quoted.
- Assembly: Standard PCBA single board 70 x 70 to 460 x 500 mm; Economic PCBA 10 x 10 to 470 x 500 mm, single-sided only, 0.8-1.6 mm, standard stackup only, min IC pitch 0.4 mm (LQFP144 at 0.5 mm is fine). Panels are limited to 250 x 250 mm, JLC recommends staying within it, so a 240 x 125 board is a single board, not a panel. Edge rails and fiducials needed for Standard ([JLC assembly capabilities](https://jlcpcb.com/capabilities/pcb-assembly-capabilities)). Another JLC page quotes a 570 x 470 mm assembly maximum, conflicting ([JLC Q&A](https://jlcpcb.com/help/answers/detail/455-Maximum-dimensions)).
- Parts status on JLC: STM32F723ZET6 C1340305 extended; STM32F723VET6 C5270022 extended; CD74HC4067M C1545936 extended; HRO USB-C C165948 extended; USBLC6-2SC6, TMUX1108, DRV5056, TMR2617: not checked or not found (UNVERIFIED). Every extended part costs a per-part loading fee (fee amount not verified here), so keep the extended-part count low. Purchased JLC parts go into your JLC library and cannot be shipped separately ([JLC part page](https://jlcpcb.com/partdetail/C1340305)).
- Practical: if sensors have to be on the opposite face from the switches, assembly is double-sided, which needs Standard PCBA (more expensive, rails). Hand-soldering 76 SOT23 sensors (if not on JLC) is feasible but slow; decide sensor side from the switch's real sensor position (section 1).

## Open items before layout

1. Get LP Jade samples and Gateron's drawing/STEP: footprint, magnet size/position, sensor side. Highest risk.
2. Bench test TMR2617 (and DRV5056) with the LP Jade magnet: output vs travel, noise at your filter.
3. Confirm STM32F723ZET6 HS PHY pins in the datasheet, and TinyUSB HS support on F7.
4. Check JLC/LCSC stock of USBLC6-2SC6, TMUX1108, TMR2617, DRV5056 and get a real JLC quote.
5. Confirm 17 mm low-profile cap options for 18 mm pitch, including the rotated thumb cluster.
