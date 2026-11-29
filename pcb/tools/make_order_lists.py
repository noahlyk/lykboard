#!/usr/bin/env python3
"""One order CSV per shop, from pcb/kicad/bom.csv (the source of truth) and docs/shopping-list.md, with spares, in docs/order/.

    python3 pcb/tools/make_order_lists.py

  lcsc.csv         "LCSC Part Number,Quantity,Comment": upload to LCSC's BOM tool; everything from the board BOM that LCSC stocks
  mouser.csv       "Manufacturer Part Number,Quantity,Customer Part Number,...": the parts LCSC cannot supply (MCU, muxes, USB-C); header on row 1
  digikey.csv      the same parts with manufacturer part numbers (DigiKey's quick order / BOM manager takes those)
  maxgaming.csv    switches (loose) and the cheap placeholder keycap set
  spkeyboards.csv  keycaps
  st.csv           the STM32F723E-DISCO test board
  hardware.csv     fasteners, spacers, feet, tape: no shop chosen (no verified source), quantities only

Spares: passives and small parts +25 % (at least +5, units of 5), ICs +2, the MCU +1, sensors +14.  Prices and stock are NOT
in these files (they change daily): the shops show them.  Nothing here orders anything.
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
def write(name, header, rows_):
    with open(os.path.join(OUT, name), "w", newline="") as f:
        w = csv.writer(f, lineterminator="\n"); w.writerow(header); w.writerows(rows_)


for old in ("lcsc-bom.csv", "other-vendors.csv", "mouser-paste.txt", "digikey-paste.txt"):      # earlier file names
    try:
        os.remove(os.path.join(OUT, old))
    except FileNotFoundError:
        pass
write("lcsc.csv", ["LCSC Part Number", "Quantity", "Comment"], lcsc)
HDR = ["Part Number", "Quantity", "Description", "Link"]
# Mouser's BOM tool: header on row 1, pick "Manufacturer Part Number" and "Quantity"; customer part numbers are cut at 21 characters
MPN_HDR = ["Manufacturer Part Number", "Quantity", "Customer Part Number", "Description", "Link"]
MPN_ROWS = [
    ["STM32F723VET6", 2, "U300 MCU", "STM32F723VET6 MCU, LQFP-100", "%s"],
    ["SN74LV4051ADR", 12, "U201-U210 mux", "8:1 analog mux, SOIC-16; 0 stock at LCSC on 2026-11-28", "%s"],
    ["USB4105-GF-A-060", 3, "J1 USB-C", "GCT USB-C receptacle; 0 stock at LCSC on 2026-11-28", "%s"],
]
write("mouser.csv", MPN_HDR, [r[:4] + ["https://www.mouser.com/c/?q=" + r[0]] for r in MPN_ROWS])
write("digikey.csv", MPN_HDR, [r[:4] + ["https://www.digikey.com/en/products/result?keywords=" + r[0]] for r in MPN_ROWS])
write("maxgaming.csv", HDR, [
    ["Gateron Low Profile Magnetic Jade (30 gf)", 80, "76 keys + 4 spare; buy 10 to 20 first to measure (minimum 10)", "https://us.maxgaming.com/us/switches/jade-low-profile-switch"],
    ["Blank keycap set, black, MX stem (cheap placeholder)", 1, "optional: placeholder caps while waiting for the F15 flat caps", "https://us.maxgaming.com/us/-83/blank-keycap-set-black"],
])
write("spkeyboards.csv", HDR, [
    ["F15 profile flat keycaps, blank, 1u", 80, "76 keys + 4 spare; buy 5 to 10 first to check the fit", "https://spkeyboards.com/products/f15-profile-flat-keycaps"],
])
write("st.csv", HDR, [
    ["STM32F723E-DISCO", 1, "USB High-Speed test board: run before ordering the PCB (docs/bringup.md)", "https://estore.st.com"],
])
write("hardware.csv", ["Item", "Quantity", "Notes"], [
    ["M2 female-female hex standoff, brass, 3.0 mm", 25, "21 needed + 4 spare"],
    ["Spacer 1.30 mm, bore 2.2 mm (or M2 washers 0.3 mm to stack)", 21, "derived value, trim after measuring a sample (docs/bringup.md)"],
    ["M2 x 5 button head screw (ISO 7380)", 25, "21 needed + 4 spare (top)"],
    ["M2 x 3 countersunk screw (90 deg, flat head)", 25, "21 needed + 4 spare (bottom)"],
    ["Adhesive pad feet, 1.0 mm high, about 10 mm diameter", 6, ""],
    ["Double-sided film tape 0.15 mm, 1.4 mm wide", "about 0.7 m", "plate edge, cad/ASSEMBLY.md"],
    ["Ferrite bead 600 ohm at 100 MHz, 0805, 500 mA or more (FB1)", 6, "no part number: the LCSC number in bom.csv is invalid; pick any suitable one at LCSC, Mouser or DigiKey"],
])
print("docs/order/: lcsc.csv (%d lines) + mouser, digikey, maxgaming, spkeyboards, st, hardware" % len(lcsc))
