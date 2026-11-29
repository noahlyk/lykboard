#!/usr/bin/env python3
"""Order lists from pcb/kicad/bom.csv (the source of truth), with spares, written to docs/order/.

    python3 pcb/tools/make_order_lists.py

  docs/order/lcsc-bom.csv      "LCSC Part Number,Quantity,Comment": upload to LCSC's BOM tool (order.lcsc.com bom, "Import BOM")
  docs/order/other-vendors.csv parts that are out of stock at LCSC, have no usable LCSC number, or are sold elsewhere
                               (Mouser / DigiKey) with the part number to search for
Spares: passives and small parts +25 % (at least +5, units of 5), ICs +2, the MCU +1.  Prices and stock are NOT in these
files (they change daily): the LCSC tool shows them.  Nothing here orders anything.
"""
import csv
import math
import os

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
BOM = os.path.join(ROOT, "pcb", "kicad", "bom.csv")
OUT = os.path.join(ROOT, "docs", "order")
# LCSC numbers that were out of stock / empty when last checked (docs/shopping-list.md); these go to the other-vendors list
NOT_AT_LCSC = {
    "C5270022": ("STM32F723VET6", "Mouser 511-STM32F723VET6 (from the shopping list; search STM32F723VET6 at DigiKey too, part number there not verified)", 1),
    "C128414": ("SN74LV4051ADR", "search SN74LV4051ADR at DigiKey or Mouser (0 stock at LCSC on 2026-11-28)", 2),
    "C3025063": ("USB4105-GF-A-060", "Mouser 640-USB4105-GF-A-060 (from the shopping list; 0 stock at LCSC on 2026-11-28)", 2),
    "C1017": ("ferrite 600R@100MHz 0805", "pick any 0805 ferrite bead about 600 ohm at 100 MHz, 500 mA or more: this LCSC number returned no product", 5),
}


def spares(qty, value, fp):
    if value.startswith(("STM32",)):
        return qty + 1
    if value.startswith("SC47"):
        return qty + 14                                   # 90 sensors for 76 keys (docs/shopping-list.md)
    if fp.startswith(("SOIC", "SOT", "LQFP", "USB", "Crystal")) or "USB4105" in value or "AP2114" in value:
        return qty + 2
    extra = max(5, math.ceil(qty * 0.25))
    return qty + (math.ceil(extra / 5) * 5 if qty < 20 else extra)


rows = [r for r in csv.DictReader(open(BOM)) if r["populate"] == "yes"]
os.makedirs(OUT, exist_ok=True)
lcsc, other = [], []
for r in rows:
    pn, qty = (r["supplier_pn"].split() or [""])[0], int(r["qty"])      # "C5270022 (see note)" -> C5270022
    n = spares(qty, r["value"], r["footprint"])
    comment = "%s %s (%s)" % (r["value"], r["footprint"], r["refs"])
    if pn in NOT_AT_LCSC:
        name, where, buy = NOT_AT_LCSC[pn]
        other.append([name, qty, max(buy, n), where, r["refs"]])
    elif pn:
        lcsc.append([pn, n, comment[:120]])
    else:
        other.append([r["value"], qty, n, "no supplier number in bom.csv: choose a part", r["refs"]])
with open(os.path.join(OUT, "lcsc-bom.csv"), "w", newline="") as f:
    w = csv.writer(f); w.writerow(["LCSC Part Number", "Quantity", "Comment"]); w.writerows(lcsc)
with open(os.path.join(OUT, "other-vendors.csv"), "w", newline="") as f:
    w = csv.writer(f); w.writerow(["Part", "Needed", "Buy (with spares)", "Where / what to search", "Refs"]); w.writerows(other)
# paste lists for the distributors' quick-order boxes ("part number, quantity" per line)
MOUSER = [("511-STM32F723VET6", 2), ("595-SN74LV4051ADR", 12), ("640-USB4105-GF-A-060", 3)]
DIGIKEY = [("STM32F723VET6", 2), ("SN74LV4051ADR", 12), ("USB4105-GF-A-060", 3)]       # manufacturer part numbers
with open(os.path.join(OUT, "mouser-paste.txt"), "w") as f:
    f.write("".join("%s,%d\n" % x for x in MOUSER))
with open(os.path.join(OUT, "digikey-paste.txt"), "w") as f:
    f.write("".join("%s,%d\n" % x for x in DIGIKEY))
print("lcsc-bom.csv: %d lines; other-vendors.csv: %d lines (%s)" % (len(lcsc), len(other), OUT))
