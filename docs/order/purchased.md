# What has been bought (running log)

Kept by hand; dates are when the owner reported it. No order numbers, addresses or payment details here.
A `?` in the cost column means the amount was not given to me yet.

| Date       | Item                                               | Qty      | From    | Cost (USD) | Status         |
|------------|----------------------------------------------------|----------|---------|-----------:|----------------|
| 2026-12-09 | STM32F723VET6 (U300)                               | 1        | Mouser  |      18.66 | Received 12-11 |
| 2026-12-09 | USB4105-GF-A-060 USB-C (J1)                        | 3        | Mouser  |       2.40 | Received 12-11 |
| 2026-12-09 | W25Q01JVZEIQ 1 Gbit flash (U401)                   | 1        | Mouser  |      37.50 | Received 12-11 |
| 2026-12-09 | FSUSB42MUX USB switch (U304)                       | 3        | Mouser  |       2.58 | Received 12-11 |
| 2026-12-13 | PCB, 4 layers, 1.2 mm, 254.77 x 132.76 mm (note 1) | 5        | JLCPCB  |          ? | Ordered        |
| 2026-12-13 | LCSC parts, 47 lines (note 2)                      | 47 lines | LCSC    |      55.81 | Ordered        |
| 2026-12-13 | Switch plate, FR4 (note 3)                         | 1        | PCB fab |          ? | Ordered        |

## Totals so far (USD)

- Mouser: 61.14 parts + 8.49 shipping + 6.48 tax + 0.72 tariff = **76.83** (estimated figures from the order confirmation).
- LCSC: 55.81 parts only; shipping and tax are added at checkout and are not known to me.
- PCB and plate: not known yet.

## Notes

1. **PCB:** built from commit `0c3fa01` (silk label `g2640680`), stackup JLC04121H-7628, paid with PayPal. First entered as green mask, HASL
   finish and plugged vias; a change request to black, ENIG and tented vias was sent the same day, outcome not known. When the boards
   arrive, check the colour and finish against the request.
2. **LCSC:** the list is `docs/order/lcsc.csv`. The quote matched it exactly: 47 lines, all Available, about 6 business days,
   price valid until 2026-12-27.
3. **Plate:** the PCB-made plate from `plate-fr4-gerbers.zip`; vendor not stated.

## Still to buy

- E73-2G4M08S1C radio x3 (Ebyte direct; LCSC does not list it)
- LiPo cell, about 1000 mAh, JST PH, protected (not chosen)
- Jade switches (a sample of 10 to 20 first, then the rest to 76) and F5 keycaps (a sample of 5 to 10 first, then the rest to 76)
- M2 hardware (`docs/order/hardware.csv`), printed case and 15 button caps (quote not requested)
- Round black power button, optional (the XKB5858 is in the LCSC list as the fallback)
- Dongle board and its parts (not in any list yet)

Before any board is assembled: measure the plate windows, the USB-C stake length and the peg-hole fit
(`docs/bringup.md` A, `docs/manufacturing.md`).
