# What has been bought (running log)

Kept by hand; dates are when the owner reported it. No order numbers, addresses or payment details here.

| Date | Item | Qty | From | Status |
|---|---|---|---|---|
| 2026-12-09 | STM32F723VET6 (U300) | 1 | Mouser | received 2026-12-11 |
| 2026-12-09 | USB4105-GF-A-060 USB-C (J1) | 3 | Mouser | received 2026-12-11 |
| 2026-12-09 | W25Q01JVZEIQ 1 Gbit flash (U401) | 1 | Mouser | received 2026-12-11 |
| 2026-12-09 | FSUSB42MUX USB switch (U304) | 3 | Mouser | received 2026-12-11 |
| 2026-12-13 | Switch plate, FR4 (plate-fr4-gerbers.zip) | 1 | PCB fab (not stated) | ordered, not arrived |
| 2026-12-13 | PCB, 4 layers 1.2 mm, 254.77 x 132.76 mm, stackup JLC04121H-7628, from commit `0c3fa01` (silk label `g2640680`) | 5 | JLCPCB (PayPal) | ordered; first entered as green / HASL / plugged vias, a change request to black / ENIG / tented vias was sent the same day (outcome not known) |
| 2026-12-13 | LCSC parts, 47 lines (docs/order/lcsc.csv, about $55.83 before shipping and tax) | 47 lines | LCSC | ORDERED 2026-12-13 (quote $55.81 parts only, 47 lines, all Available, valid to 2026-12-27; about 6 business days) |

Board: ordered from commit `0c3fa01` (silk label `g2640680`). When the board arrives, check the colour and finish JLCPCB actually built against the change request (black, ENIG, tented vias).

## Still to buy

- E73-2G4M08S1C radio x3 (Ebyte direct; LCSC does not list it)
- LiPo cell about 1000 mAh, JST PH, protected (not chosen)
- Jade switches (a sample of 10 to 20 first, then the rest to 76) and F5 keycaps (a sample of 5 to 10 first, then the rest to 76)
- M2 hardware (docs/order/hardware.csv), printed case and 15 button caps (quote not requested)
- Round black power button, optional (the XKB5858 is in the LCSC list as the fallback)
- Dongle board and its parts (not in any list yet)

Before any board is assembled: measure the plate windows, the USB-C stake length and the peg-hole fit (docs/bringup.md A, docs/manufacturing.md).
