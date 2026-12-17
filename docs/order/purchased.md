# What has been bought (running log)

Kept by hand; dates are when the owner reported it. No order numbers, addresses or payment details here.
A `?` means the amount was not found yet. Amounts come from the order confirmations and the PayPal receipt.

| Date       | Item                                                        | Qty      | From       | Parts (USD) | Ship + tax (USD) | Status                |
|------------|-------------------------------------------------------------|----------|------------|------------:|-----------------:|-----------------------|
| 2026-12-09 | STM32F723VET6 (U300)                                        | 1        | Mouser     |       18.66 |                  | Received 12-11        |
| 2026-12-09 | USB4105-GF-A-060 USB-C (J1)                                 | 3        | Mouser     |        2.40 |                  | Received 12-11        |
| 2026-12-09 | W25Q01JVZEIQ 1 Gbit flash (U401)                            | 1        | Mouser     |       37.50 |                  | Received 12-11        |
| 2026-12-09 | FSUSB42MUX USB switch (U304)                                | 3        | Mouser     |        2.58 |                  | Received 12-11        |
| 2026-12-09 | Mouser order: shipping 8.49, tax 6.48, tariff 0.72          |          | Mouser     |             |            15.69 | Received 12-11        |
| 2026-12-09 | Gateron Magnetic Jade HE LP sample switches (pack of 10)    | 10       | Thock King |        8.00 |             4.95 | Delivered 12-16       |
| 2026-12-13 | PCB, 4 layers, 1.2 mm, 254.77 x 132.76 mm (note 1)          | 5        | JLCPCB     |       45.90 |                  | Shipped 12-16 (UPS, DDP)  |
| 2026-12-13 | LCSC parts, 47 lines (note 2)                               | 47 lines | LCSC       |       55.81 |            38.28 | Delivery 12-17 (UPS) |
| 2026-12-13 | Switch plate, FR4, 2 layers, black (note 3)                 | 5        | JLCPCB     |       21.20 |                  | Shipped 12-16 (UPS, DDP)  |
| 2026-12-13 | JLCPCB plate supplement (extra for the milled windows)      |          | JLCPCB     |       32.54 |                  | Paid 12-13            |
| 2026-12-13 | JLCPCB board supplement: black mask + ENIG 1U"              |          | JLCPCB     |       38.35 |                  | Paid 12-13            |
| 2026-12-13 | PayPal fees on the two supplements (1.80 + 2.04)            |          | JLCPCB     |             |             3.84 | Paid 12-13            |
| 2026-12-13 | JLCPCB order: UPS shipping 39.16, duties and tax 30.37, ... |          | JLCPCB     |             |            65.00 | Paid 12-13            |
| 2026-12-16 | UPS import fees on the LCSC parcel (UPS prepay page, see below; confirm with the receipt) |  | UPS        |             |           206.08 | Paid 12-16 (receipt: 206.08) |
|            | TOTAL                                                       |          |            |      262.94 |           333.84 | Total 596.78          |

## Totals so far (USD)

| Order | Parts | Ship + tax | Total paid |
|---|---:|---:|---:|
| Mouser (4 parts; shipping, tax and tariff are estimates from the confirmation) | 61.14 | 15.69 | 76.83 |
| Thock King (10 sample switches) | 8.00 | 4.95 | 12.95 |
| LCSC (47 lines; the PayPal receipt shows 94.09) | 55.81 | 38.28 | 94.09 |
| JLCPCB (board 45.90 + plate 21.20; one order, paid by PayPal) | 67.10 | 65.00 | 132.10 |
| JLCPCB plate supplement (milled windows) and board supplement (black mask + ENIG 1U") | 70.89 | | 70.89 |
| PayPal fees on the two supplements | | 3.84 | 3.84 |
| UPS import fees on the LCSC parcel (prepaid online 2026-12-16; amount is the UPS payment page, check the receipt) | | 206.08 | 206.08 |
| **Total so far** | **262.94** | **333.84** | **596.78** |

JLCPCB order page total now reads 206.83 (132.10 + the two supplements + their PayPal fees).
JLCPCB shipping and tax detail: UPS Express Saver (DDP) 39.16, customs duties and taxes 21.39, duty and tax fee 4.44,
sales tax 5.38, PayPal fee 0.63, discount -6.00 = 65.00 on top of the 67.10 of boards.

## Notes

1. **PCB (JLCPCB Y11):** built from commit `0c3fa01` (silk label `g2640680`), stackup JLC04121H-7628, 5 pcs, 3-4 days build.
   Entered as green / HASL / plugged vias; the change request was accepted: **black solder mask and ENIG 1U" gold**, vias stay
   **plugged** (tented is not offered on 4-layer). The change cost 38.35 more (paid 2026-12-13, 40.39 with the PayPal fee).
   JLCPCB paused the order until the answer and the payment; on 2026-12-13 night the page said all orders reviewed and the
   manufacturing data being prepared. Production should now go ahead; check the colour and finish when the boards arrive.
2. **LCSC:** the list is `docs/order/lcsc.csv`. The quote matched it exactly: 47 lines, all Available. Estimated ship date 2026-12-22.
3. **Plate (JLCPCB Y12):** `plate-fr4-gerbers.zip`, 5 pcs, 259.37 x 137.36 mm, 2 layers, 1.2 mm, black mask, OSP, 3 days build.
   JLCPCB asked for an **additional 32.54** (the 76 milled windows and slots make it costly to produce); the batch is not
   put into production until it is paid. **Paid by the owner on 2026-12-13 (32.54).**
   Check on arrival: the 76 windows (14.00 +0.05/-0.02), thickness, flatness, edge.

## Still to buy

- E73-2G4M08S1C radio x3 (Ebyte direct; LCSC does not list it)
- LiPo cell, protected, JST PH (not chosen): a real 4 mm cell (403450, 4 x 34 x 52) is about 650 mAh (YDL); 1000 mAh means 5 mm (503450) against 5.5 mm clear under the posts. Owner decides
- Jade switches: 10 samples are bought; after they pass the measurements, buy the pack of 70 (Thock King, `docs/order/thockking.csv`) for 80 in all. F5 keycaps (a sample of 5 to 10 first, then the rest to 76)
- M2 hardware (`docs/order/hardware.csv`), printed case and 15 button caps (quote not requested)
- Round black power button, optional (the XKB5858 is in the LCSC list as the fallback)
- Dongle board and its parts (not in any list yet)

Before any board is assembled: measure the plate windows, the USB-C stake length and the peg-hole fit
(`docs/bringup.md` A, `docs/manufacturing.md`).

## Carts prepared, NOT bought (2026-12-15)

Nothing below is paid. Prices are from the shop pages on 2026-12-15 (not quotes; Mouser warns of a possible 15% US tariff). Cart links add the item to the shop's cart in the owner's own browser.

| Shop | Item | Qty | Price each | Link / how | State |
|---|---|---|---|---|---|
| Ebyte (ebyteiot.com) | E73-2G4M08S1C radio: keyboard, dongle fallback, spare | 3 | 6.54 (10% code `ebyteiot`) | `https://ebyteiot.com/cart/48424537620685:1` adds 1 (cart held 2 at the time); shipping not seen, free over 89.99 | in cart, held |
| Mouser (or DigiKey) | Fanstel BC840M (`308-BC840M`) x2, plus the dongle's other lines moved off LCSC: AP2112K-3.3TRG1, CL05A475MP5NRNC 4.7 uF 0402, ESD5Z5.0T1G, BLM15PX221SN1D, RC0402FR-071KL 1k (MPNs and stock not yet read at Mouser/DigiKey: check in the cart) | 2 + parts | 13.77 (BC840M, qty 1) | `https://www.mouser.com/en/ProductDetail/Fanstel/BC840M?qs=u16ybLDytRZa5UIIAE9k%2Fw%3D%3D` (not `BC840M-p`: reel of 1000) | not carted, held |
| LCSC (5 lines only: UPS charges 10 per customs line past five) | dongle v3 lines: J1 C840338 x5, SW1 C720477 x10, D1 C2286 x100, R1 C25905 x100, R2/R3 C25092 x100 | see file | about 7 + shipping | `docs/order/lcsc-dongle-v3-missing.csv` (upload at `lcsc.com/bom`; scripted cart add did not take); old 10-line list in the LCSC account is stale | not in cart |
| YDL battery | 403450, 650 mAh, 4 x 34 x 52 mm, protected, JST PH2.0 fitted | 1 | 3.73 | `https://ydlbattery.com/cart/48361899360409:1` | cart link opened, held |
| SparkFun | Raspberry Pi Pico H (SWD flash probe), optional if any probe is owned | 1 | 5.50 | `https://www.sparkfun.com/raspberry-pi-pico-h.html` | page only |
| Thock King | Gateron Magnetic Jade HE LP, pack of 70 (80 with the 10 samples) | 1 | 56.00 (code `THOCK-HOLIDAY-2026`, 10% off) | `https://www.thockking.com/cart/52285178544344:1` | **hold until the PCB is assembled and the samples are measured** |
| SP Keyboards | F5 flat 1u keycaps, sample | 5 | 1.50 | `https://spkeyboards.com/cart/49974881878294:5` | **hold until the PCB is assembled** |

Notes:
- **Already owned, left out of the LCSC dongle list:** 1 uF 0402 (C52923), 100 nF 0402 (C1525), USBLC6-2SC6 (C7519, 4 spare after the keyboard).
- **Battery:** check the red/black wires against J700 pin 1 (+) before plugging in. 1000 mAh would be 5 mm thick (503450), 5.5 mm is clear under the posts.
- **BC840M:** before any dongle fab, confirm the footprint pad orientation against Fanstel's Gerber; the FCC grant was not opened. Dongle design: branch `wireless-receiver-v3`, placement only, not routed.
- **Not carted:** M2 hardware (`hardware.csv`), printed case and button caps (no quote), dongle PCB (no gerbers until routed), round power button.
- **Wireless parts are on hold:** the owner will bundle them into one order later for the cheapest shipping.

## UPS import fees on the LCSC parcel (2026-12-16, PAID online by the owner)

The 47-line LCSC parcel (shipped early, delivery 2026-12-17, DDU: duties not prepaid) came with a UPS bill. UPS payment page 206.08 (prepay online); tracking and email 218.08 = the same plus UPS's 12.00 surcharge for paying at delivery (UPS import-fees FAQ); charges are estimates:

| Line | USD |
|---|---:|
| Duty | 15.08 |
| Entry-line charge after the first five lines (14 extra customs lines x 10) | 140.00 |
| Disbursement fee | 17.50 |
| FDA processing (PGA clearance) | 26.00 |
| PGA disclaimer fee | 7.50 |
| **Total (UPS page)** | **206.08** |

Lesson: UPS brokerage charges per customs line after five. Do **not** add the dongle's 10 lines to an LCSC order (about +100 USD). Buy small parts from Mouser or DigiKey (US stock, no customs) or one-line orders; JLCPCB shipments were DDP (duties included).

## Updates 2026-12-17 (from the owner's inbox)

- UPS "We Got Your Payment": **206.08 paid** (matches the prepay amount above). The LCSC parcel was rescheduled to deliver 12-17, 12:30 to 16:30.
- JLCPCB: board (Y11, 5 pcs) and FR4 plate (Y12, 5 pcs) **shipped 12-16**, UPS Worldwide Express Saver **DDP** (duties and taxes were prepaid at checkout, so no UPS import bill is expected; check the tracking page anyway). JLCPCB's tracking shows after 1 to 2 days.
- Thock King: the 10 sample switches (order 26136) **delivered 12-16**: measure them (`docs/bringup.md` A) before buying the 70-pack.
- When the boards arrive: plate windows, board thickness, finish (`docs/manufacturing.md`), then `docs/bringup.md`.
