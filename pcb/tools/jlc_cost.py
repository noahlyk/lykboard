#!/usr/bin/env python3
"""Cost estimate of JLCPCB assembly for this board: fees, parts, hybrid options.  Offline: reads pcb/jlc_parts.json
(refresh with pcb/tools/jlc_parts_lookup.py) and counts the solder joints from the board.  Prints Markdown tables.

    python3 pcb/tools/jlc_cost.py [--boards 2 3 5]

PUBLISHED fees (jlcpcb.com/help/article/pcb-assembly-price, read 2026-12-06; they move with the exchange rate):
  Economic: setup 8.18, stencil 1.53, extended part feeder fee 3.07 each (Preferred exempt), SMT 0.0016 / joint
  Standard: setup 25.56, stencil 8.21, fixtures 16.42 (1-29 pcs), feeder loading 1.53 for EVERY unique part,
            SMT 0.0016 / joint, packing 0.50 + 0.00003 * area cm2
  Order volume (capabilities page): Economic 2-50, Standard 2-80000: ONE assembled board is not possible at either tier.
ESTIMATES (not published): the quantity JLC buys per part = max(need + loss, least) with `least` / `loss` as the parts endpoint
  reports them (leastPatchNumber / lossNumber); parts priced at the endpoint's tier for the quantity bought; the owner's own
  parts at the same list prices with the spares of make_order_lists.py (STM32 at the shopping-list Mouser price); shipping,
  tax, X-ray and the PCB itself are not in the numbers.
"""
import argparse, json, math, os, sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import make_jlc_assembly as m

ROOT = m.ROOT
SNAP = json.load(open(os.path.join(ROOT, "pcb", "jlc_parts.json")))
P = SNAP["parts"]
ECON = dict(setup=8.18, stencil=1.53, ext=3.07, joint=0.0016)
STD = dict(setup=25.56, stencil=8.21, fixtures=16.42, load=1.53, joint=0.0016, pack=0.50 + 0.00003 * 338.4)
AREA_CM2 = 25.48 * 13.29
MOUSER = {"C5270022": 16.68}                    # docs/shopping-list.md
# same-function Basic swaps (value, dielectric and voltage as good or better; check the datasheet before ordering)
SWAPS = {"C107147": "C1729", "C91186": "C28323", "C1705": "C19666", "C1642": "C38523"}
UNSOURCEABLE = {"C5270022": "0 in stock", "C516567": "3 in stock, min 5"}


def price(pn, qty):
    x = P[pn]
    pr = [p for s, p in x["prices"] if s <= max(qty, 1)]
    return pr[-1] if pr else x["prices"][0][1]


def jlc_buy(pn, need):
    x = P[pn]
    buy = need + (x["loss"] if x["least"] else 0)
    return max(buy, x["least"], need)


def spares(qty, value, fp):                       # copied rules from make_order_lists.py (owner's own orders)
    import importlib.util
    return qty + (4 if value.startswith("SC47") else 0 if value.startswith(("STM32", "SN74", "ESP32", "W25Q")) else
                  2 if fp.startswith(("SOIC", "SOT", "LQFP", "USB", "Crystal")) else max(5, math.ceil(qty * 0.25)))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--boards", nargs="*", type=int, default=[2, 3, 5])
    a = ap.parse_args()
    rows, _ = m.collect(os.path.join(ROOT, "pcb", "kicad", "steno.kicad_pcb"), os.path.join(ROOT, "pcb", "kicad", "bom.csv"))
    info = {}                                    # pn -> dict(qty, joints, value, fp, refs)
    for r in rows:
        d = info.setdefault(r["pn"], dict(qty=0, joints=0, value=r["value"], fp=r["fp"], refs=[]))
        d["qty"] += 1
        d["joints"] += r["joints"]
        d["refs"].append(r["ref"])
    ext = sorted(pn for pn in info if P[pn]["type"] != "base")
    print("## Unique parts (JLC library status %s)\n" % SNAP["date"])
    print("| LCSC | Part | Qty/board | Library | JLC stock | min/loss | unit @1 | Basic swap |")
    print("|---|---|---|---|---|---|---|---|")
    for pn, d in sorted(info.items(), key=lambda kv: (P[kv[0]]["type"] != "base", kv[0])):
        x = P[pn]
        print("| %s | %s %s | %d | %s | %d | %d/%d | $%.4f | %s |" % (
            pn, d["value"], d["fp"].split("_")[0][:14], d["qty"], "Basic" if x["type"] == "base" else "Extended",
            x["stock"], x["least"], x["loss"], x["prices"][0][1], SWAPS.get(pn, "") or ("not in stock" if pn in UNSOURCEABLE else "")))
    print("\n%d unique LCSC numbers, %d Extended, 0 Preferred Extended; Economic extended-part fee %.2f x %d = $%.2f; "
          "Standard loading fee %.2f x %d = $%.2f." % (len(info), len(ext), ECON["ext"], len(ext), ECON["ext"] * len(ext),
                                                       STD["load"], len(info), STD["load"] * len(info)))

    # ---- variants: (name, hand-soldered PNs, swaps?)
    all_pns = set(info)
    nosrc = set(UNSOURCEABLE)
    basic_after = lambda swaps: {pn for pn in all_pns if (SWAPS.get(pn) if swaps else None) or P[pn]["type"] == "base"}   # noqa: E731
    variants = [
        ("A  JLC places all it can source", nosrc, False),
        ("A2 = A + 4 Basic passive swaps", nosrc, True),
        ("B  = A2 without USB-C", nosrc | {"C3025063"}, True),
        ("E  JLC: passives + 76 sensors + 10 muxes", all_pns - basic_after(True) - {"C52993621", "C128414"} | nosrc, True),
        ("C  JLC: Basic parts only (+4 swaps)", all_pns - basic_after(True) | nosrc, True),
        ("D  hand-solder all", all_pns, False),
    ]
    # owner's own purchase of hand-soldered parts, one board, with spares
    def owner_cost(pns, swaps):
        t = 0.0
        for pn in pns:
            d = info[pn]
            q = spares(d["qty"], d["value"], d["fp"])
            t += MOUSER[pn] * q if pn in MOUSER else price(pn, q) * q
        return t

    def fees_econ(placed, n, swaps):
        pns = {SWAPS.get(pn, pn) if swaps else pn for pn in placed}
        joints = sum(info[pn]["joints"] for pn in placed) * n
        nex = sum(1 for pn in pns if P[pn]["type"] != "base")
        return dict(setup=ECON["setup"], stencil=ECON["stencil"], ext=ECON["ext"] * nex, joints=ECON["joint"] * joints, nex=nex, njoints=joints)

    def parts_jlc(placed, n, swaps):
        tot, over = 0.0, 0.0
        for pn in placed:
            q = info[pn]["qty"] * n
            use = SWAPS.get(pn, pn) if swaps else pn
            buy = jlc_buy(use, q)
            tot += price(use, buy) * buy
            over += price(use, buy) * (buy - q)
        return tot, over

    d_total = owner_cost(all_pns, False)
    print("\n## Cost, Economic assembly (USD, no shipping, no PCB; 1 board is not offered: minimum 2)\n")
    print("Hand-solder everything (D), 1 board, electronics only: **$%.2f** (same price list, owner's spares).\n" % d_total)
    print("| Variant | Boards | Ext. parts | Setup+stencil | Ext. fee | Joints (n, $) | JLC parts (of which overage) | Owner buys (1 board) | Total | Premium vs D |")
    print("|---|---|---|---|---|---|---|---|---|---|")
    for name, hand, sw in variants:
        placed = all_pns - hand
        for n in a.boards:
            if not placed:
                continue
            f = fees_econ(placed, n, sw)
            pj, ov = parts_jlc(placed, n, sw)
            oc = owner_cost(hand, sw)
            tot = f["setup"] + f["stencil"] + f["ext"] + f["joints"] + pj + oc
            print("| %s | %d | %d | %.2f | %.2f | %d, %.2f | %.2f (%.2f) | %.2f | **%.2f** | %+.2f |" % (
                name, n, f["nex"], f["setup"] + f["stencil"], f["ext"], f["njoints"], f["joints"], pj, ov, oc, tot, tot - d_total))
    # fixed-fee premium only
    print("\n### Fixed-fee premium (what assembly costs over the parts), Economic, 2 boards\n")
    print("| Variant | Setup | Stencil | Ext. fee | Joints | Overage | Fees total |")
    print("|---|---|---|---|---|---|---|")
    for name, hand, sw in variants[:-1]:
        placed = all_pns - hand
        f = fees_econ(placed, 2, sw)
        pj, ov = parts_jlc(placed, 2, sw)
        print("| %s | %.2f | %.2f | %.2f (%d) | %.2f | %.2f | **%.2f** |" % (name, f["setup"], f["stencil"], f["ext"], f["nex"], f["joints"], ov,
                                                                       f["setup"] + f["stencil"] + f["ext"] + f["joints"] + ov))
    print("\n## Cost, Standard assembly, variant A, for comparison\n")
    print("| Boards | Setup | Stencil | Fixtures | Loading (%d unique) | Joints | Packing | JLC parts | Total (A) |" % (len(all_pns - nosrc)))
    print("|---|---|---|---|---|---|---|---|---|")
    placed = all_pns - nosrc
    for n in a.boards:
        j = sum(info[pn]["joints"] for pn in placed) * n * STD["joint"]
        pj, _ = parts_jlc(placed, n, False)
        fees = STD["setup"] + STD["stencil"] + STD["fixtures"] + STD["load"] * len(placed) + j + STD["pack"]
        print("| %d | %.2f | %.2f | %.2f | %.2f | %.2f | %.2f | %.2f | **%.2f** |" % (
            n, STD["setup"], STD["stencil"], STD["fixtures"], STD["load"] * len(placed), j, STD["pack"], pj, fees + pj + owner_cost(nosrc, False)))
    print("\n## Extended parts: what each costs and what a Basic swap saves (Economic, per order)\n")
    print("| LCSC | Part | Fee | Swap to Basic | Saves |")
    print("|---|---|---|---|---|")
    for pn in ext:
        print("| %s | %s | $%.2f | %s | %s |" % (pn, info[pn]["value"], ECON["ext"], SWAPS.get(pn, "C9006 (Basic, CL 12 pF, ESR 50 ohm: not a drop-in, redo the crystal analysis)" if pn == "C516567" else "none found"),
                                                  "$%.2f" % ECON["ext"] if pn in SWAPS else "-"))


if __name__ == "__main__":
    main()
