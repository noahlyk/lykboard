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
| 2026-12-09 | Gateron Magnetic Jade HE LP sample switches (pack of 10)    | 10       | Thock King |        8.00 |             4.95 | Shipped 12-09         |
| 2026-12-13 | PCB, 4 layers, 1.2 mm, 254.77 x 132.76 mm (note 1)          | 5        | JLCPCB     |       45.90 |                  | In production prep    |
| 2026-12-13 | LCSC parts, 47 lines (note 2)                               | 47 lines | LCSC       |       55.81 |            38.28 | Ordered, ships ~12-22 |
| 2026-12-13 | Switch plate, FR4, 2 layers, black (note 3)                 | 5        | JLCPCB     |       21.20 |                  | Data finished 12-13   |
| 2026-12-13 | JLCPCB plate supplement (extra for the milled windows)      |          | JLCPCB     |       32.54 |                  | Paid 12-13            |
| 2026-12-13 | JLCPCB board supplement: black mask + ENIG 1U"              |          | JLCPCB     |       38.35 |                  | Paid 12-13            |
| 2026-12-13 | PayPal fees on the two supplements (1.80 + 2.04)            |          | JLCPCB     |             |             3.84 | Paid 12-13            |
| 2026-12-13 | JLCPCB order: UPS shipping 39.16, duties and tax 30.37, ... |          | JLCPCB     |             |            65.00 | Paid 12-13            |
|            | TOTAL                                                       |          |            |      262.94 |           127.76 | Total 390.70          |

## Totals so far (USD)

| Order | Parts | Ship + tax | Total paid |
|---|---:|---:|---:|
| Mouser (4 parts; shipping, tax and tariff are estimates from the confirmation) | 61.14 | 15.69 | 76.83 |
| Thock King (10 sample switches) | 8.00 | 4.95 | 12.95 |
| LCSC (47 lines; the PayPal receipt shows 94.09) | 55.81 | 38.28 | 94.09 |
| JLCPCB (board 45.90 + plate 21.20; one order, paid by PayPal) | 67.10 | 65.00 | 132.10 |
| JLCPCB plate supplement (milled windows) and board supplement (black mask + ENIG 1U") | 70.89 | | 70.89 |
| PayPal fees on the two supplements | | 3.84 | 3.84 |
| **Total so far** | **262.94** | **127.76** | **390.70** |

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
