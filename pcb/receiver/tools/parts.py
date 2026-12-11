#!/usr/bin/env python3
"""Write parts.csv: the receiver's parts with stock and price read now from LCSC's product API (the module is not on
lcsc.com, so its row comes from JLCPCB's parts library, the same warehouse's assembly side). Read-only, no login.

    python3 pcb/receiver/tools/parts.py"""
import csv
import datetime
import json
import os
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import generate as g  # noqa: E402

BUILD = 5          # a PCB order is 5 boards
JLC = "https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList"
LCSC = "https://wmsc.lcsc.com/ftps/wm/product/detail?productCode="


def curl(*args):
    return json.loads(subprocess.run(["curl", "-s", "-m", "30", "-H", "User-Agent: Mozilla/5.0", *args],
                                     capture_output=True, text=True, check=True).stdout)


def lcsc(pn):
    r = curl(LCSC + pn)["result"]
    if r:
        return "LCSC", r["productModel"], r["stockNumber"], r["minBuyNumber"], \
            [(p["ladder"], p["usdPrice"]) for p in r["productPriceList"]]
    body = json.dumps({"currentPage": 1, "pageSize": 10, "keyword": pn, "searchSource": "search"})
    found = curl("-X", "POST", JLC, "-H", "Content-Type: application/json", "-d", body)["data"]["componentPageInfo"]["list"]
    x = next(x for x in found if x["componentCode"] == pn)
    return "JLCPCB parts", x["componentModelEn"], x["stockCount"], 1, \
        [(p["startNumber"], p["productPrice"]) for p in x["componentPrices"]]


refs = {}
for ref, row in g.PARTS.items():
    refs.setdefault((row[7], row[2]), []).append(ref)
rows, one, order = [], 0.0, 0.0
for (pn, value), who in sorted(refs.items(), key=lambda kv: kv[1][0]):
    source, model, stock, least, prices = lcsc(pn)
    need = len(who) * BUILD
    buy = max(need, least)
    price = [p for n, p in prices if n <= buy] or [prices[0][1]]
    price = price[-1]
    one += price * len(who)
    order += price * buy
    rows.append([" ".join(who), value, model, pn, len(who), source, stock, buy, f"{price:.4f}", f"{price * buy:.2f}"])
with open(os.path.join(g.ROOT, "parts.csv"), "w", newline="") as f:
    w = csv.writer(f, lineterminator="\n")
    w.writerow(["refs", "value", "model", "lcsc", "per board", "source", f"stock {datetime.date.today()}",
                f"buy for {BUILD}", "unit USD", "line USD"])
    w.writerows(rows)
print(f"parts per board USD {one:.2f}; {BUILD} boards with minimum quantities USD {order:.2f} (PCB, shell, shipping, tax not in)")
