#!/usr/bin/env python3
"""Refresh pcb/jlc_parts.json: JLCPCB assembly-library status of every LCSC part number in pcb/kicad/bom.csv.

Read-only: one unauthenticated POST per part number to the public parts-search endpoint the jlcpcb.com
assembly parts page itself uses (no login, no cookies, nothing uploaded; the keyword is only the LCSC number).
Keeps for each part: library type (base = Basic, expand = Extended), preferred flag, JLC stock, price tiers,
min qty ("least") and loss (attrition) quantity as the endpoint reports them.

    python3 pcb/tools/jlc_parts_lookup.py            # rewrite pcb/jlc_parts.json
    python3 pcb/tools/jlc_parts_lookup.py --show     # print the committed snapshot as a table

The endpoint is undocumented and may change or be rate limited; the committed snapshot is dated.  Prices and
stock move daily: refresh before using the numbers.
"""
import csv, datetime, json, os, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BOM = os.path.join(ROOT, "pcb", "kicad", "bom.csv")
OUT = os.path.join(ROOT, "pcb", "jlc_parts.json")
URL = "https://jlcpcb.com/api/overseas-pcb-order/v1/shoppingCart/smtGood/selectSmtComponentList"


def lookup(pn):
    body = json.dumps({"currentPage": 1, "pageSize": 25, "keyword": pn, "searchSource": "search"})
    out = subprocess.run(["curl", "-s", "-m", "25", "-X", "POST", URL, "-H", "Content-Type: application/json",
                          "-H", "User-Agent: Mozilla/5.0", "-d", body], capture_output=True, text=True).stdout
    lst = (json.loads(out)["data"]["componentPageInfo"]["list"]) or []
    for x in lst:
        if x["componentCode"] == pn:
            return {"model": x["componentModelEn"], "type": x["componentLibraryType"],
                    "preferred": bool(x["preferredComponentFlag"]), "stock": x["stockCount"],
                    "least": x["leastPatchNumber"], "loss": x["lossNumber"],
                    "prices": [[p["startNumber"], p["productPrice"]] for p in x["componentPrices"]],
                    "package": x.get("componentSpecificationEn", ""), "describe": x.get("describe", "")}
    return None


# Basic-library alternates looked at for swapping Extended passives (same value, dielectric, voltage or better) and the
# 25 MHz Basic crystal (CL 12 pF, ESR 50 ohm: NOT a drop-in, needs the crystal analysis redone): docs/shopping-list.md section 6
ALTERNATES = ["C1729", "C28323", "C19666", "C38523", "C9006"]


def bom_pns():
    return sorted({(r["supplier_pn"].split() or [""])[0] for r in csv.DictReader(open(BOM)) if r["populate"] == "yes" and r["supplier_pn"].startswith("C")}
                  | set(ALTERNATES))


def load():
    return json.load(open(OUT))


def main():
    if "--show" in sys.argv:
        d = load()
        print("snapshot", d["date"])
        for pn, x in sorted(d["parts"].items()):
            print(pn, x and (x["type"], x["stock"], x["least"], x["loss"], x["prices"][0][1], x["model"]))
        return
    parts = {pn: lookup(pn) for pn in bom_pns()}
    json.dump({"date": datetime.date.today().isoformat(), "source": URL, "parts": parts}, open(OUT, "w"), indent=1, sort_keys=True)
    print("wrote", OUT, len(parts), "parts;", sum(1 for v in parts.values() if v is None), "not in the library")


if __name__ == "__main__":
    main()
