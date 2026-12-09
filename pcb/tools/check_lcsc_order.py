#!/usr/bin/env python3
"""Check docs/order/lcsc.csv against LCSC's live minimum order, multiple and stock (needs network; run before ordering).

LCSC changes pack sizes and stock without notice: a quantity must be >= the minimum and (quantity - minimum) a multiple of the
step.  Exit 1 on any wrong line.  Not part of `make test` (no network there)."""
import csv, json, sys, time, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
bad = 0
for r in csv.DictReader(open(ROOT / "docs/order/lcsc.csv")):
    pn, q = r["LCSC Part Number"], int(r["Quantity"])
    req = urllib.request.Request(f"https://wmsc.lcsc.com/ftps/wm/product/detail?productCode={pn}", headers={"User-Agent": "Mozilla/5.0"})
    try:
        d = json.load(urllib.request.urlopen(req, timeout=20)).get("result") or {}
    except Exception as e:
        print(f"{pn:10} ERROR {e}"); bad += 1; continue
    mn, step, stock = d.get("minBuyNumber"), d.get("split"), d.get("stockNumber") or 0
    if not mn:
        print(f"{pn:10} not listed"); bad += 1; continue
    problems = []
    if q < mn: problems.append(f"below minimum {mn}")
    if (q - mn) % step: problems.append(f"not minimum {mn} + a multiple of {step}")
    if stock < q: problems.append(f"stock {stock}")
    if problems:
        bad += 1; print(f"{pn:10} qty {q}: " + "; ".join(problems))
    time.sleep(0.2)
print("LCSC order check:", "all lines ok" if not bad else f"{bad} wrong line(s)")
sys.exit(1 if bad else 0)
