"""Look up any part on the board: python3 pcb/tools/part.py C151296 | SMF5.0A | D300 | "usb-c" | group:A

Matches an LCSC number, a reference designator, an MPN / value / description fragment, or `group:X` (a bag on the sorting sheet).
Prints what the part is, where it goes (every reference, its group), the pins with their nets, and the product links.
Data: pcb/kicad/parts.csv (written by parts_index.py from bom.csv, the sorting sheet, the LCSC snapshot and the netlist)."""
import csv
import os
import re
import sys

R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/"


def rows():
    return list(csv.DictReader(open(R + "pcb/kicad/parts.csv", newline="", encoding="utf-8")))


def match(r, q):
    ql = q.casefold()
    if ql.startswith("group:"):
        return r["group"].casefold() == ql[6:]
    if q.upper() == r["ref"] or q.upper() == r["lcsc"]:
        return True
    if re.match(r"^C\d+$", q.upper()) or re.match(r"^[A-Z]{1,3}\d+$", q.upper()):
        return False
    def norm(x):
        return re.sub(r"[^a-z0-9]", "", x.casefold())
    hay = norm(" ".join((r["mpn"], r["value"], r["description"], r["mouser_pn"], r["package"])))
    return norm(q) in hay


def show(q, all_rows):
    hits = [r for r in all_rows if match(r, q)]
    if not hits:
        import difflib
        names = sorted({n for r in all_rows for n in (r["mpn"], r["value"], r["lcsc"], r["mouser_pn"]) if n})
        close = difflib.get_close_matches(q, names, n=3, cutoff=0.6) or difflib.get_close_matches(q.upper(), names, n=3, cutoff=0.6)
        print("%s: no match%s" % (q, "; did you mean %s?" % ", ".join(close) if close else
                                  " (try the LCSC number, a reference like D300, an MPN, or part of the description)"))
        return 1
    lines = {}
    for r in hits:
        lines.setdefault((r["lcsc"] or ("Mouser " + r["mouser_pn"] if r["mouser_pn"] else "(not ordered)"), r["value"], r["package"]), []).append(r)
    for (src, value, package), rs in lines.items():
        f = rs[0]
        print("%s  %s  (%s)" % (src, f["mpn"] or value, package))
        if f["description"]:
            print("  %s" % f["description"])
        if f["link"]:
            print("  %s" % f["link"])
        if f["mouser_pn"] and not f["mouser_pn"] in src:
            print("  Mouser PN %s" % f["mouser_pn"])
        if f["note"]:
            print("  note: %s" % f["note"])
        shown = rs if len(rs) <= 12 else rs[:12]
        for r in shown:
            print("  %-6s bag %-2s %s%s" % (r["ref"], r["group"] or "-", r["pins"] or "(no nets)", "" if r["populate"] == "yes" else "   [%s]" % r["populate"]))
        if len(rs) > len(shown):
            print("  ... and %d more references (%s ... %s); all of them are in pcb/kicad/parts.csv" % (len(rs) - len(shown), rs[0]["ref"], rs[-1]["ref"]))
    return 0


def main(argv):
    if not argv:
        print(__doc__)
        return 2
    all_rows = rows()
    rc = 0
    for q in argv:
        rc |= show(q, all_rows)
    return rc


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
