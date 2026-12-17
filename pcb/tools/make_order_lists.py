#!/usr/bin/env python3
"""One order CSV per shop, from pcb/kicad/bom.csv (the source of truth) and docs/shopping-list.md, with spares, in docs/order/.

    python3 pcb/tools/make_order_lists.py

  lcsc.csv         "LCSC Part Number,Quantity,Comment": upload to LCSC's BOM tool; everything from the board BOM that LCSC stocks
  mouser.csv       "Manufacturer Part Number,Quantity,Customer Part Number,...": the parts LCSC cannot supply in ones (MCU, USB-C, flash); header on row 1
  maxgaming.csv    switches (loose) and the cheap placeholder keycap set
  spkeyboards.csv  keycaps
  st.csv           the STM32F723E-DISCO test board
  hardware.csv     fasteners, spacers, feet, tape: no shop chosen (no verified source), quantities only

No backups (no second source, no spare MCU / mux / USB-C / switch / keycap). Extras only on cheap parts (passives, sensors, regulator, ESD chip, crystal, hardware) where the minimum order makes it sensible.  Prices and stock are NOT
in these files (they change daily): the shops show them.  Nothing here orders anything.
"""
import csv
import math
import os

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
BOM = os.path.join(ROOT, "pcb", "kicad", "bom.csv")
OUT = os.environ.get("STENO_ORDER_OUT") or os.path.join(ROOT, "docs", "order")        # the env override is for tests/test_order_lists.py
# LCSC sells in packs: minimum order = pack step (checked on LCSC 2026-12-07); a quantity is rounded up to it
PACK = {
    "C1525": 100, "C15525": 100, "C52923": 100, "C1555": 100, "C14663": 100, "C1642": 100,
    "C15849": 50, "C23630": 50, "C1705": 20, "C49678": 20, "C15850": 20, "C91186": 20,
    "C107147": 100, "C1779": 20, "C403946": 10, "C5444549": 5, "C151296": 5, "C89653": 20,
    "C85837": 10, "C25803": 100, "C98220": 100, "C136963": 20, "C23179": 100, "C23186": 100,
    "C25040": 100, "C150716": 5, "C52993621": 5, "C17520": 100, "C7519": 5,
    # per-key LEDs (LCSC product pages 2026-12-09): the LED, shifter and bulk cap are sold in fives, the 75 k / 330 R in hundreds, the load switch singly
    "C5149201": 5, "C7484": 5, "C96123": 5, "C23242": 100, "C105881": 100, "C55266": 1,
    # rev C wireless parts (pack sizes as reported by tools/check_lcsc_order.py against LCSC, 2026-12-11)
    "C1621": 50, "C99010": 5, "C47647": 12, "C22935": 100, "C4190": 100, "C23231": 100, "C8545": 50, "C15127": 5, "C100024": 5,
}
# LCSC numbers that were out of stock / empty (or sold only in tens) when last checked (docs/shopping-list.md); these go to the other-vendors list
NOT_AT_LCSC = {
    "C356849": ("E73-2G4M08S1C", "Ebyte direct: eBay cdebyte, ebyteiot.com or RobotShop (docs/wireless.md 9.5; LCSC no longer lists it; 1 for the board, 1 for the dongle, 1 spare)", 3),
    "C5270022": ("STM32F723VET6", "Mouser 511-STM32F723VET6", 1),
    "C3025063": ("USB4105-GF-A-060", "Mouser 640-USB4105-GF-A-060 (0 stock at LCSC on 2026-11-28)", 3),
}


def spares(qty, value, fp):
    if value.startswith(("STM32",)):
        return qty                                        # no spare: $17 part
    if value.startswith("SN74"):
        return qty                                        # no spare on the muxes
    if value.startswith(("ESP32", "W25Q")):
        return qty                                        # no spare on the brain chips ($3 / $9; no backups)
    if value.startswith("SK6812"):
        return qty + 5                                    # hand-flipped LEDs, hot air: a few spares
    if value.startswith("SC47"):
        return qty + 4                                    # 80 sensors for 76 keys (cheap: 4 spares)
    if fp.startswith(("SOIC", "SOT", "LQFP", "USB", "Crystal")) or "USB4105" in value or "AP2114" in value:
        return qty + 2
    extra = max(5, math.ceil(qty * 0.25))
    return qty + (math.ceil(extra / 5) * 5 if qty < 20 else extra)


rows = [r for r in csv.DictReader(open(BOM)) if r["populate"] == "yes"]
os.makedirs(OUT, exist_ok=True)
lcsc, other = [], []
COMMENT_FIX = {"C47647": "JST PH-2P 2 mm right-angle SMD battery socket (cell NOT included) JST_PH_S2B-PH-SM4-TB_1x02-1MP_P2.00mm_Horizontal (J700)"}
for r in rows:
    pn, qty = (r["supplier_pn"].split() or [""])[0], int(r["qty"])      # "C5270022 (see note)" -> C5270022
    n = spares(qty, r["value"], r["footprint"])
    comment = "%s %s (%s)" % (r["value"], r["footprint"], r["refs"])
    if pn in NOT_AT_LCSC:
        name, where, buy = NOT_AT_LCSC[pn]
        other.append([name, qty, buy, where, r["refs"]])
    elif pn.startswith("C"):                              # an LCSC number; anything else is bought elsewhere (MPN_ROWS)
        step = PACK.get(pn, 1)
        lcsc.append([pn, math.ceil(n / step) * step, COMMENT_FIX.get(pn) or comment[:120]])
    elif "Mouser" in r["supplier_pn"]:
        pass                                              # in mouser.csv (MPN_ROWS)
    elif r["supplier_pn"].startswith("("):
        pass                                              # pads only, not fitted
    else:
        other.append([r["value"], qty, n, "no supplier number in bom.csv: choose a part", r["refs"]])
def write(name, header, rows_):
    with open(os.path.join(OUT, name), "w", newline="") as f:
        w = csv.writer(f, lineterminator="\n"); w.writerow(header); w.writerows(rows_)


# parts the BOM has no line for (SW700 is not in bom.csv): added here so the order list is complete.
# If the board generator ever puts SW700 into bom.csv, its own line is used and this hand-added one is skipped
# (tests/test_order_lists.py fails so the hand-added row and this block get removed).
if any("SW700" in r["refs"].replace(",", " ").split() for r in rows):
    print("WARNING: bom.csv now has SW700; the order line comes from the BOM, delete the hand-added SW700 block in make_order_lists.py")
elif not any(l[0] == "C780036" for l in lcsc):
    lcsc.append(["C780036", 5, "XKB5858-Z-F latching power button SW_XKB5858-Z-F (SW700; LCSC min 5)"])
# other vendors: E73 (not at LCSC), the cell, and the Mouser parts (also in mouser.csv)
other.append(["LiPo cell 3.7 V about 1000 mAh 4 mm thick, JST PH 2.0, protected", 1, 1, "no matching cell at LCSC (2026-12-12); check pigtail polarity against J700 pin 1 (VBAT_CELL)", "J700 cell"])
for old in ("maxgaming.csv", "lcsc-bom.csv", "mouser-paste.txt", "digikey-paste.txt", "digikey.csv"):      # earlier file names
    try:
        os.remove(os.path.join(OUT, old))
    except FileNotFoundError:
        pass
write("lcsc.csv", ["LCSC Part Number", "Quantity", "Comment"], lcsc)
HDR = ["Part Number", "Quantity", "Description", "Link"]
# Mouser's BOM tool: header on row 1, pick "Manufacturer Part Number" and "Quantity"; customer part numbers are cut at 21 characters
MPN_HDR = ["Manufacturer Part Number", "Quantity", "Customer Part Number", "Description", "Link"]
MPN_ROWS = [
    ["STM32F723VET6", 1, "U300 MCU", "Mouser 511-STM32F723VET6; MCU, LQFP-100", "%s"],
    ["USB4105-GF-A-060", 3, "J1 USB-C", "Mouser 640-USB4105-GF-A-060; GCT USB-C receptacle (2 spares); 0 stock at LCSC on 2026-11-28", "%s"],
    ["W25Q01JVZEIQ", 1, "U401 flash (brain only)", "Mouser 454-W25Q01JVZEIQ; 128 MB QSPI flash", "%s"],
    ["FSUSB42MUX", 3, "U304 USB switch", "Mouser 512-FSUSB42MUX; onsemi USB 2.0 HS switch, MSOP-10 (2 spares)", "%s"],
]
write("mouser.csv", MPN_HDR[:3], [r[:3] for r in MPN_ROWS])       # the mux is NOT here: Mouser shows no stock and a 26-week lead time (2026-11-29)             # 3 columns only: nothing extra to map in the importer
write("thockking.csv", HDR, [
    ["Gateron Magnetic Jade HE Low Profile Switches (Thock King: pack sizes 10, 40, 60, 70, 90, 110, 150; $8.00 for 10)", 70, "10 samples were bought 2026-12-09, so 70 more makes 80 for 76 keys (4 spares); 60 would be 6 short. Prices of the larger packs not read (about $0.80 each if linear); US shipping 4.95, free over 99", "https://www.thockking.com/products/gateron-magnetic-jade-he-low-profile-lp-switches"],
])
write("spkeyboards.csv", HDR, [
    ["F5 profile flat keycaps, blank, 1u (the shop's URL says f15)", 76, "76 keys, no spares; buy 5 to 10 first to check the fit", "https://spkeyboards.com/products/f15-profile-flat-keycaps"],
])
write("st.csv", HDR, [
    ["STM32F723E-DISCO", 1, "USB High-Speed test board: run before ordering the PCB (docs/bringup.md)", "https://estore.st.com"],
])
write("hardware.csv", ["Item", "Quantity", "Notes"], [
    ["M2 female-female hex standoff, BLACK (black-anodised aluminium or black-oxide / black-zinc steel), 3.0 mm", 25, "22 needed + 3 spare; stealth black build"],
    ["Spacer 1.30 mm, black, bore 2.2 mm (or black M2 washers 0.3 mm to stack)", 22, "derived value, trim after measuring a sample (docs/bringup.md)"],
    ["M2 x 5 button head screw (ISO 7380), black oxide", 25, "22 needed + 3 spare (top)"],
    ["M2 x 3 countersunk screw (90 deg, flat head), black oxide", 25, "22 needed + 3 spare (bottom)"],
    ["Adhesive pad feet, 1.0 mm high, about 10 mm diameter", 6, ""],
    ["Double-sided film tape 0.15 mm, 1.4 mm wide, black if you can find it", "about 0.7 m", "plate edge, cad/ASSEMBLY.md; modelled black in the CAD"],
    ["Matte black paint pen or acrylic paint (plate edge)", 1, "the routed FR4 edge of the black plate is raw tan: sand lightly, paint, docs/manufacturing.md section 3"],
    ["Compression spring, music wire, 3.56 mm (0.140 in) OD x 0.36 mm (0.014 in) wire x 16 mm free length, about 12 active coils, closed and ground ends (solid about 5.0, rate about 0.42 N/mm); family Lee Spring LC 014 (inch) or a metric equivalent, PART NUMBER NOT VERIFIED", 3, "ONLY for the push-push dongle eject (RX_LATCH=pushpush, docs/wireless.md): 1 needed + 2 spare"],
    ["Steel wire 0.5 mm, music wire or a straight paperclip piece (spring steel, not soft), 40 mm", 1, "ONLY for the push-push eject: the follower, cut to about 24 mm, tip bent 90 degrees for 1.0 mm; make 3"],
])
write("other-vendors.csv", ["Part", "Quantity to buy", "Quantity per board", "Where / why", "Refs"], [[o[0], o[2], o[1], o[3], o[4]] for o in other])
print("docs/order/: lcsc.csv (%d lines) + mouser, thockking, spkeyboards, st, hardware" % len(lcsc))
