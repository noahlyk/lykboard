# Shopping list: sample and prototype kit

Checked 2026-11-27 (Black Friday weekend), web search snippets plus a few page fetches. USD. Nothing was bought or signed up for.

Reliability: most shop pages (SP Keyboards, NuPhy, Thock King, Ozo, DigiKey US, LCSC) blocked direct fetches (HTTP 429/403 or JavaScript), so many prices come from search-engine snapshots with unknown capture dates. Re-check each page before paying. "Seen" = I read the page; "snapshot" = search result only.

## A. Minimum validation kit (buy before ordering the PCB)

| # | Item | Buy | URL | Price | Stock | Why |
|---|------|-----|-----|-------|-------|-----|
| 1 | Gateron LP Magnetic Jade (plain), 20 pcs | Max Gaming "Jade HE Low Profile", min 10, sold loose by quantity, 20 x $0.89 | https://us.maxgaming.com/us/switches/jade-low-profile-switch | $17.80 (seen $0.89 each; a search snapshot showed a $0.65 sale price, not visible on my fetch) | "In stock, 20+ left" (seen). Ships from Sweden to US, shipping cost not shown, import duty may apply | Only loose per-switch source found. Cheapest. |
| 1b | Same, alt source | Ozo Keyboards 10-pack LP linear Magnetic Jade | https://www.ozokeyboards.com/products/gateron-low-profile-linear-magnetic-jade-switches | $12.00 per 10 (snapshot) | not verified (429) | US-based fallback, $1.20 each |
| 1c | Jade Pro LP variant | NuPhy LP Magnetic Jade Pro, 70 pack | https://nuphy.com/products/gateron-low-profile-magnetic-jade-pro-switches | $41.27 sale vs $58.95 regular (snapshot, maybe the Black Friday price); 90-pack $53.17 | NuPhy collection page marks LP Jade and LP Jade Pro "discontinued" in one snapshot: conflicting | Only buy if the plain Jade is not enough; 70 is far more than needed |
| 1d | NuPhy plain LP Magnetic Jade | 10-pack about $8.00 ($0.80 each) | https://pay.nuphy.com/products/gateron-low-profile-magnetic-jade-switches | $8.00 per 10 (snapshot, count selector not read) | unknown, may be discontinued | Possibly cheapest per switch if still sold |
| 2 | SC4702SO-N-TR (Semiment), 20 pcs | LCSC C52993621 | https://www.lcsc.com/product-detail/C52993621.html | about $0.17 each at 5+, about $0.10 at 500+ (snapshot; qty 10 is about $0.17, qty 100 is between, not read) | about 2,800 (snapshot) | Primary linear Hall sensor. 20 pcs is about $3.40 |
| 3 | AH49HSC (PJSEMI), 20 pcs | LCSC C510723 | https://www.lcsc.com/product-detail/C510723.html | $0.084 each at 5+, $0.053 at 3000+ (snapshot; other snapshots up to $0.117) | 3,000 to 10,000 (snapshot) | Fallback sensor, about $1.70 for 20. LCSC shipping not read (estimate $5 to $20 depending on method) |
| 4 | F5 flat blank keycaps, 5 pcs sample | SP Keyboards F5 Profile Flat Individual Keycaps | https://spkeyboards.com/products/f15-profile-flat-keycaps | $1.50 per key (search snapshot of page title/content), so 5 = $7.50 | not read | Checks height/fit on the real switch stem. Black blank NOT confirmed (page returned HTTP 429 twice, a minute apart); check the colour dropdown and the stem type (MX vs LP) |
| 5 | STM32F723E-DISCO | ST eStore | https://estore.st.com/en/products/evaluation-tools/product-evaluation-tools/mcu-mpu-eval-tools/stm32-mcu-mpu-eval-tools/stm32-discovery-kits/32f723ediscovery.html | $39.46 for qty 1-2 (snapshot) | listed in stock (snapshot) | Proves USB HS (ULPI PHY on board) under Rust. Includes on-board ST-LINK/V2-1, so the board can be flashed with no separate probe. |
| 5b | Same, alternatives | DigiKey https://www.digikey.com/en/products/detail/stmicroelectronics/STM32F723E-DISCO/6622020 ($40.26, no stock shown, some regional pages show 99-week lead); Avnet https://www.avnet.com/americas/product/stmicroelectronics/stm32f723e-disco/evolve-30370154 ($36.72, 14 in stock in one snapshot, 0 and 108 weeks in another); Future Electronics ($40.95, 7 in stock; another listing $59.20, 0) | see left | see left | see left | Mouser US listing not found (Mouser India had 45). Farnell UK shows GBP 29.59 (UK site, not US). |
| 6 | SWD probe | Raspberry Pi Debug Probe (CMSIS-DAP) at SparkFun | https://www.sparkfun.com/raspberry-pi-debug-probe.html | $13.20 (seen) | In stock, 2 left (seen) | Trusted source, works with probe-rs/OpenOCD. Needed later for the custom board; optional until then since the DISCO has its own ST-LINK |
| 6b | Alternative | STLINK-V3MINIE | https://www.digikey.com/en/products/detail/stmicroelectronics/STLINK-V3MINIE/16284301 | US price not found; about EUR 10 DigiKey EU, about $27 at TME (snapshot), listed as a 99-week lead time at DigiKey Spain | unknown | Not cheaper than the Pi probe in the US. Skip unless it is about $10 at checkout. |

Minimum kit subtotal (items only): 17.80 + 3.40 + 1.70 + 7.50 + 39.46 + 13.20 = **$83.06**.
With shipping/duty guess (Max Gaming from Sweden, LCSC, SP Keyboards, SparkFun, ST; about $35 to $50 in total): **about $120 to $135**. Drop the probe (-$13) if you only use the DISCO first.

## B. Full first build (after the samples pass)

| # | Item | URL | Price | Stock | Why |
|---|------|-----|-------|-------|-----|
| 7 | STM32F723VET6 x2 (LQFP100), one spare | Mouser 511-STM32F723VET6: https://www.mouser.com/c/?q=STM32F723VET6 | $15.47 to $16.68 each (two snapshots conflict), about $33 for 2 | 479 in stock (snapshot) | Best US stock. DigiKey (https://www.digikey.com/en/products/detail/stmicroelectronics/STM32F723VET6/18086212) shows 0 stock, restock Jan 2027, about $18.29. Avnet 0, 52-week lead. TME 0. LCSC 1 piece at $16.63. Do not buy from marketplaces (counterfeit risk). |
| 8 | Switches for the full board: 80 plain LP Magnetic Jade (76 + 4 spare, including the 20 samples) | https://us.maxgaming.com/us/switches/jade-low-profile-switch | 80 x $0.89 = $71.20, so 60 more = $53.40 | 20+ left in the snapshot: confirm 80 are available | Alt: Thock King 90-pack $72.00 (snapshot): https://www.thockking.com/products/gateron-magnetic-jade-he-low-profile-lp-switches |
| 9 | Sensors for the full board: 100 SC4702SO + 20 AH49HSC | the two LCSC links above | about $12 to $17 + $1.70 | in stock (snapshot) | One sensor per key plus spares |
| 10 | F5 flat keycaps: 76 pcs (the 5 samples count) | https://spkeyboards.com/products/f15-profile-flat-keycaps | 76 x $1.50 = $114 (minus the $7.50 sample) | not read | Largest single cost. Possible multi-key discount or Black Friday sale: not confirmed |
| 11 | Placeholder blank black MX keycap set | search found no confirmed cheap black blank set; cheapest blank 104 set seen is white at $16.33 (Newegg https://www.newegg.com/p/3C6-038N-012C6 is NOT verified as that listing); Filco blank black 104 PBT GBP 30 https://www.keyboardco.com/product/blank-filco-104-key-pbt-keyset-black.asp | estimate $15 to $25 | unknown | Placeholder for height/layout checks only. MX caps will not fit an LP stem if the switch is not MX-compatible, so verify with the switch samples first |
| 12 | M2 brass standoff kit (3 to 6 mm range) | search result, 330 pcs hex standoff/screw/nut kit | $10.99 (snapshot, Amazon-mirror listing; no URL I could confirm) | unknown | Search "M2 brass standoff screw nut kit 330" on Amazon; check that the standoff lengths include 3 to 6 mm and the counts per size |
| 13 | M2 button head screw kit | search result: Sutemribor 565 pcs 304 stainless M2 button head kit | $9.99 (snapshot; no URL confirmed) | unknown | Low-profile heads. Check lengths 4 to 8 mm are in it |
| 14 | JLCPCB 2-layer board, 5 pcs, 256.8 x 145.6 mm, 1.2 mm, black | https://jlcpcb.com/ (quote tool needs JavaScript, could not be read) | ESTIMATE: HASL about $30 to $50, ENIG about $50 to $80, plus shipping about $20 to $35 (DHL) | n/a | Basis: the $2 for 5 pcs deal applies only to 100 x 100 mm and smaller; price scales with area (each board 0.0374 m2, 0.187 m2 for 5); JLCPCB's black mask has no listed extra fee; the ENIG price is not in any readable page. The 1.2 mm thickness and the black + ENIG combination should be tested in the quote tool, not assumed. Minimum order: 5 pieces. |

Full build estimate (items; the samples are part of the quantities above, so not double counted):

| Group | Estimate |
|-------|----------|
| Switches (80) | $71 |
| Sensors | $15 |
| Keycaps (76 F5) | $114 |
| MCU x2 | $33 |
| DISCO + probe | $53 |
| M2 hardware | $21 |
| Placeholder caps | $20 |
| PCB (ENIG, black) | $50 to $80 + shipping $20 to $35 |
| Shipping/duty on parts | $40 to $60 |
| **Total** | **about $450 to $520** (HASL instead of ENIG saves about $20 to $30) |

## Notes

- Black Friday: I saw no confirmed live discount. Possible ones: Max Gaming $0.65 (snapshot only), NuPhy LP Jade Pro 70-pack $41.27 vs $58.95. Check at checkout.
- Drawing or STEP for the Gateron LP Magnetic Jade: none found, neither from Gateron nor NuPhy. A compatibility guide quotes a 14.00 mm plate cutout and about 1.20 mm plate thickness, and says the switch uses a dedicated Hall-effect PCB, not the MX footprint (https://green-keys.info/en/clarifying-plate-and-pcb-compatibility-for-mechanical-and-magnetic-switches-cherry-mx-vs-gateron-lp-series/). Spec snapshot: 3.5 mm total travel, 30 gf, 680 Gs bottom-out flux (NuPhy). So switch samples must be measured with calipers (pin positions, stem, magnet, height) before the PCB layout is final. Ask NuPhy support and Gateron for a STEP; the NuPhy Air60 HE / Air75 HE board files are another possible source (not found).
- Switch variants: the Max Gaming item is the plain Jade LP (no Pro option on that page). Jade Pro LP is on NuPhy and is mostly sold in 70/90 packs.
- SC4702SO is Semiment SC4702SO-N-TR; the LCSC page itself gave no stock/price when fetched (JavaScript), so numbers come from search snapshots with conflicting values (stock about 2,815 vs 2,910; $0.0858 vs $0.1685 at low qty).
- STM32F723VET6: stock and prices conflict between regions; the Mouser US figure is a snapshot. Confirm stock on Mouser before paying and check for tariff/shipping lines.
- SP Keyboards: the product slug says "f15" but the page title is "F5 Profile Flat Individual Keycaps". It returned 429 twice, so I could not read colours, stem type or stock. Confirm black blank is offered and that the F5 stem fits the Jade LP stem.
- Not verified at all: LCSC/Max Gaming/SP Keyboards shipping costs, tariffs, exact M2 product URLs, JLCPCB real quote, black blank MX placeholder price.
