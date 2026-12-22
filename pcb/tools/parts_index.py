"""Part lookup for the hand build: one row per reference designator, from data the repo already has.

Writes   pcb/kicad/parts.csv      ref, group, value, package, LCSC, MPN, Mouser PN, description, link, populate, note, pins (nets)
         docs/parts-index.md      the same by part line (LCSC number), with every reference and its sorting group
and adds hidden fields LCSC, MPN, Description (and a Datasheet link to the LCSC or Mouser page) to the symbols of
pcb/kicad/steno.kicad_sch and to the footprints of pcb/kicad/steno.kicad_pcb (text properties only: no copper, hole or Gerber
change), so KiCad's Find, "Edit Symbol Fields", footprint properties and BOM export can see them.

Reads    pcb/kicad/bom.csv, pcb/kicad/netlist.md, pcb/jlc_parts.json, docs/order/mouser-map.csv, docs/solder-groups.md

Run: python3 pcb/tools/parts_index.py            rewrite the three files
     python3 pcb/tools/parts_index.py --check    fail when they are out of date (used by make test)
generate.py calls annotate_schematic() right after it writes the schematic, so a regenerated schematic keeps the fields.
(STENO_PARTS_OUT=<dir> writes parts.csv and parts-index.md into <dir> instead; the schematic is then left alone.)"""
import csv
import json
import os
import re
import sys

R = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))) + "/"
KICAD = R + "pcb/kicad/"
FONT = "(effects (font (size 1.27 1.27)))"
COLUMNS = ["ref", "group", "value", "package", "lcsc", "mpn", "mouser_pn", "description", "link", "populate", "note", "pins"]


def expand(s):
    out = []
    for tok in s.split():
        if tok == "/" or tok.endswith(":"):
            continue
        m = re.match(r"^([A-Z]+)(\d+)-([A-Z]+)?(\d+)$", tok)
        if m:
            out += [f"{m.group(1)}{i}" for i in range(int(m.group(2)), int(m.group(4)) + 1)]
        else:
            out.append(tok)
    return out


def _sheet():
    """ref -> {group, source, mpn, mouser_pn} from the sorting sheet (shared passives list 'A: refs / C: refs')."""
    info = {}
    letter = None
    for line in open(R + "docs/solder-groups.md", encoding="utf-8"):
        m = re.match(r"^## ([A-K])\. ", line)
        if m:
            letter = m.group(1)
            continue
        if line.startswith("## Totals"):
            break
        if letter and line.startswith("| ☐"):
            cols = [c.strip() for c in line.split("|")]
            mpn = cols[8] if cols[8] not in ("-", "") else ""
            mpn_pn = cols[9] if re.match(r"^\d+-\S+$", cols[9]) else ""
            base = {"source": cols[7], "mpn": mpn, "mouser_pn": mpn_pn}
            if letter == "K":
                for seg in cols[4].split(" / "):
                    sm = re.match(r"\s*([A-J]):\s*(.*)", seg)
                    if sm:
                        for ref in expand(sm.group(2)):
                            info.setdefault(ref, dict(base, group=sm.group(1)))
            else:
                for ref in expand(cols[4]):
                    info.setdefault(ref, dict(base, group=letter))
    return info


def _pins():
    """ref -> 'pin net, pin net' from netlist.md (the '## Nets' table, `| NET | REF.PIN, ... |`)."""
    pins = {}
    on = False
    for line in open(KICAD + "netlist.md", encoding="utf-8"):
        if line.startswith("## Nets"):
            on = True
            continue
        if on and line.startswith("| ") and not line.startswith("| net") and not line.startswith("|---"):
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if len(cells) == 2:
                for item in cells[1].split(", "):
                    ref, _, pin = item.rpartition(".")
                    if ref:
                        pins.setdefault(ref, []).append((pin, cells[0]))
    out = {}
    for ref, lst in pins.items():
        lst.sort(key=lambda t: (not t[0].isdigit(), int(t[0]) if t[0].isdigit() else 0, t[0]))
        out[ref] = ", ".join(f"{p} {n}" for p, n in lst)
    return out


def _board():
    """ref -> (value, footprint name) for every footprint on the board (steno.kicad_pcb)."""
    out = {}
    src = open(KICAD + "steno.kicad_pcb", encoding="utf-8").read().split("\n")
    i = 0
    while i < len(src):
        m = re.match(r'^\t\(footprint "([^"]+)"', src[i])
        if not m:
            i += 1
            continue
        fp = m.group(1).split(":", 1)[-1]
        ref = val = None
        while src[i] != "\t)":
            pm = re.match(r'^\t\t\(property "(Reference|Value)" "([^"]*)"', src[i])
            if pm:
                if pm.group(1) == "Reference":
                    ref = pm.group(2)
                else:
                    val = pm.group(2)
            i += 1
        if ref:
            out[ref] = (val or "", fp)
        i += 1
    return out


def load():
    """Rows (list of dicts) in reference order, plus the date of the LCSC stock snapshot."""
    jlc = json.load(open(R + "pcb/jlc_parts.json", encoding="utf-8"))
    stock = jlc["parts"]
    mouser = {d["lcsc"]: d for d in csv.DictReader(open(R + "docs/order/mouser-map.csv", newline="", encoding="utf-8"))}
    sheet = _sheet()
    pins = _pins()
    rows = []
    for d in csv.DictReader(open(KICAD + "bom.csv", newline="", encoding="utf-8")):
        spn = d["supplier_pn"].strip()
        m = re.match(r"^(C\d+)\b", spn)
        bom_lcsc = m.group(1) if m else ""
        for ref in expand(d["refs"]):
            sh = sheet.get(ref, {})
            src = sh.get("source", "")
            sm = re.match(r"^LCSC (C\d+)", src)
            lcsc = sm.group(1) if sm else ("" if src.startswith("Mouser") else bom_lcsc)
            j = stock.get(lcsc or bom_lcsc, {})
            mm = mouser.get(lcsc, {})
            mpn = sh.get("mpn") or j.get("model") or mm.get("mpn", "")
            mouser_pn = sh.get("mouser_pn") or mm.get("mouser_pn", "")
            if lcsc:
                link = "https://www.lcsc.com/product-detail/%s.html" % lcsc
            elif mouser_pn or src.startswith("Mouser"):
                link = "https://www.mouser.com/ProductDetail/%s" % (mouser_pn or mpn)
            else:
                link = ""
            desc = j.get("describe", "") or ("bought at Mouser (not on LCSC)" if src.startswith("Mouser") else "")
            note = d["note"]
            if bom_lcsc and not lcsc and src.startswith("Mouser"):
                note = ("bought at Mouser; the LCSC line %s was not bought. " % bom_lcsc + note).strip()
            rows.append({"ref": ref, "group": sh.get("group", ""), "value": d["value"], "package": d["footprint"], "lcsc": lcsc, "mpn": mpn,
                         "mouser_pn": mouser_pn, "description": desc, "link": link, "populate": d["populate"], "note": note,
                         "pins": pins.get(ref, "")})

    # footprints that bom.csv does not list: the hand-fitted power button, test points, pad pairs, mounting holes, key switches
    lcsc_comment = {d["LCSC Part Number"]: d["Comment"]
                    for d in csv.DictReader(open(R + "docs/order/lcsc.csv", newline="", encoding="utf-8"))}
    have = {r["ref"] for r in rows}
    for ref, (val, fp) in _board().items():
        if ref in have:
            continue
        sh = sheet.get(ref, {})
        row = {"ref": ref, "group": sh.get("group", ""), "value": val, "package": fp, "lcsc": "", "mpn": "", "mouser_pn": "",
               "description": "", "link": "", "populate": "n/a", "note": "", "pins": pins.get(ref, "")}
        sm = re.match(r"^LCSC (C\d+)", sh.get("source", ""))
        if sm:
            c = sm.group(1)
            row.update(lcsc=c, mpn=sh.get("mpn", "") or val, description=lcsc_comment.get(c, ""),
                       link="https://www.lcsc.com/product-detail/%s.html" % c, populate="yes",
                       note="not on bom.csv: fitted by hand (JLCPCB does not assemble it)")
        elif re.match(r"^TP\d+$", ref):
            row.update(value="test point", description="test point pad, 1.0 mm", note=val)
        elif re.match(r"^PP\d+$", ref):
            row.update(value="pad pair", description="two pads you bridge with a solder blob when a bring-up step says so", note=val)
        elif re.match(r"^H\d+$", ref):
            row.update(value="standoff M2", description="M2 standoff post hole (22 on the board)")
        elif re.match(r"^SW\d+$", ref) and "PLACEHOLDER" in val:
            row.update(value="key switch", description="key position %s: Gateron low-profile magnetic switch (not an LCSC part)" % val.replace("PLACEHOLDER_", ""),
                       populate="switch")
        rows.append(row)

    def key(r):
        m = re.match(r"^([A-Z]+)(\d+)$", r["ref"])
        return (m.group(1), int(m.group(2))) if m else (r["ref"], 0)
    rows.sort(key=key)
    return rows, jlc.get("date", "")


def write_csv(path, rows):
    with open(path, "w", newline="", encoding="utf-8") as f:
        w = csv.DictWriter(f, fieldnames=COLUMNS, lineterminator="\n")
        w.writeheader()
        w.writerows(rows)


def _ranges(refs):
    """['C1','C2','C3','R7'] -> 'C1-C3 R7' (consecutive numbers per prefix)."""
    by = {}
    for r in refs:
        m = re.match(r"^([A-Z]+)(\d+)$", r)
        by.setdefault(m.group(1) if m else r, []).append(int(m.group(2)) if m else 0)
    out = []
    for p, nums in by.items():
        nums.sort()
        i = 0
        while i < len(nums):
            j = i
            while j + 1 < len(nums) and nums[j + 1] == nums[j] + 1:
                j += 1
            out.append(f"{p}{nums[i]}" if i == j else f"{p}{nums[i]}-{p}{nums[j]}" if j > i + 1 else f"{p}{nums[i]} {p}{nums[j]}")
            i = j + 1
    return " ".join(out)


def write_index(path, rows, date):
    orderable = [r for r in rows if r["lcsc"] or r["mouser_pn"]]
    others = [r for r in rows if not (r["lcsc"] or r["mouser_pn"])]
    lines = {}
    for r in orderable:
        lines.setdefault((r["lcsc"] or "M:" + r["mouser_pn"], r["value"], r["package"]), []).append(r)
    out = ["# Parts index", "",
           "Look up any part: by LCSC number (`C151296`), MPN or value (`SMF5.0A`), or reference (`D300`) in this page, in "
           "`pcb/kicad/parts.csv`, or with `python3 pcb/tools/part.py C151296` (prints the pins and their nets too). "
           "Every footprint on the board has a row. Generated by `pcb/tools/parts_index.py` from `pcb/kicad/bom.csv`, the board, "
           "`docs/solder-groups.md`, `pcb/jlc_parts.json` and `docs/order/mouser-map.csv`; do not edit by hand.", "",
           "In KiCad (schematic and board): every part carries the hidden fields `LCSC`, `MPN` and `Description`, and its `Datasheet` "
           "field is the LCSC (or Mouser) product page. Open *Tools > Edit Symbol Fields* to see them as columns and filter, "
           "or select a symbol or footprint and press `E`. See `docs/kicad-lookup.md`.", "",
           "Links are built from the part numbers (LCSC product page, Mouser product page) and were not opened. Stock figures "
           "are LCSC's, as of %s." % (date or "the snapshot date"), "",
           "## Parts you order", "",
           "| LCSC | MPN | Value | Package | Refs | Group | Mouser PN | Description |", "|---|---|---|---|---|---|---|---|"]
    ordered = sorted(lines.items(), key=lambda kv: (int(kv[0][0][1:]) if re.match(r"^C\d+$", kv[0][0]) else 10 ** 12, kv[0]))
    for (lcsc, value, package), rs in ordered:
        first = rs[0]
        label = lcsc if re.match(r"^C\d+$", lcsc) else "Mouser"
        link = "[%s](%s)" % (label, first["link"]) if first["link"] else label
        groups = ",".join(sorted({r["group"] for r in rs if r["group"]})) or "-"
        refs = _ranges([r["ref"] for r in rs])
        desc = first["description"].replace("|", "/")
        out.append("| %s | %s | %s | %s | %s | %s | %s | %s |" % (link, first["mpn"] or "-", value.replace("|", "/"), package, refs, groups,
                                                                  first["mouser_pn"] or "-", desc or "-"))
    kinds = {}
    for r in others:
        kinds.setdefault((r["value"], r["package"], r["description"]), []).append(r)
    out += ["", "## Not ordered from a shop (test points, pads, holes, key positions)", "",
            "| Refs | What | Footprint | Notes |", "|---|---|---|---|"]
    for (value, package, desc), rs in sorted(kinds.items(), key=lambda kv: kv[1][0]["ref"]):
        note = "; ".join("%s %s" % (r["ref"], r["note"]) for r in rs if r["note"]) if len(rs) <= 30 else ""
        out.append("| %s | %s | %s | %s |" % (_ranges([r["ref"] for r in rs]), (desc or value).replace("|", "/"), package, note.replace("|", "/") or "-"))
    out += ["", "Groups are the bags in `docs/solder-groups.md` (A to K). A reference with no group is not on that sheet.", ""]
    open(path, "w", encoding="utf-8").write("\n".join(out))


def q(s):
    return '"%s"' % s.replace("\\", "\\\\").replace('"', '\\"')


def annotate_schematic(path=None, rows=None):
    """Add LCSC / MPN / Description and a Datasheet link to every symbol of the schematic (idempotent). Returns the count."""
    path = path or KICAD + "steno.kicad_sch"
    rows = rows if rows is not None else load()[0]
    by = {r["ref"]: r for r in rows}
    src = open(path, encoding="utf-8").read().split("\n")
    out = []
    i = 0
    done = 0
    while i < len(src):
        line = src[i]
        m = re.match(r'^\(property "Reference" "([A-Za-z]+\d+)"', line)
        if m and m.group(1) in by and out and out[-1].startswith("(symbol (lib_id"):
            r = by[m.group(1)]
            out.append(line)
            i += 1
            while i < len(src) and not src[i].startswith("(pin") and not src[i].startswith("(instances"):
                cur = src[i]
                if re.match(r'^\(property "(LCSC|MPN|Description)" ', cur):
                    i += 1
                    continue
                dm = re.match(r'^\(property "Datasheet" "[^"]*" (\(at [^)]*\)) \(hide yes\)', cur)
                if dm:
                    at = dm.group(1)
                    link = r["link"] or ""
                    out.append('(property "Datasheet" %s %s (hide yes) %s)' % (q(link), at, FONT))
                    for name, val in (("LCSC", r["lcsc"] or ("Mouser " + r["mouser_pn"] if r["mouser_pn"] else "")), ("MPN", r["mpn"]),
                                      ("Description", r["description"])):
                        out.append('(property %s %s %s (hide yes) %s)' % (q(name), q(val), at, FONT))
                    i += 1
                    done += 1
                    continue
                out.append(cur)
                i += 1
            continue
        out.append(line)
        i += 1
    open(path, "w", encoding="utf-8").write("\n".join(out))
    return done


def annotate_pcb(path=None, rows=None):
    """Same fields on the footprints of the board: Datasheet link, Description, and new LCSC / MPN properties (idempotent).
    Text edit only: nothing but property blocks is added or changed, so copper, holes and the Gerbers stay as they are.
    Returns the number of footprints."""
    import uuid
    path = path or KICAD + "steno.kicad_pcb"
    rows = rows if rows is not None else load()[0]
    by = {r["ref"]: r for r in rows}
    src = open(path, encoding="utf-8").read().split("\n")
    out = []
    i = 0
    done = 0
    while i < len(src):
        if not src[i].startswith('\t(footprint "'):
            out.append(src[i])
            i += 1
            continue
        j = i
        while src[j] != "\t)":
            j += 1
        block = src[i:j + 1]
        i = j + 1
        ref = next((re.match(r'^\t\t\(property "Reference" "([^"]*)"', l).group(1) for l in block
                    if l.startswith('\t\t(property "Reference" ')), None)
        r = by.get(ref)
        if r is None:
            out += block
            continue
        # drop earlier LCSC / MPN property blocks, then rewrite Datasheet and Description and add LCSC / MPN after Description
        kept = []
        k = 0
        while k < len(block):
            if re.match(r'^\t\t\(property "(LCSC|MPN)" ', block[k]):
                while block[k] != "\t\t)":
                    k += 1
                k += 1
                continue
            kept.append(block[k])
            k += 1
        res = []
        k = 0
        while k < len(kept):
            line = kept[k]
            dm = re.match(r'^\t\t\(property "(Datasheet|Description)" "[^"]*"$', line)
            if dm:
                val = r["link"] if dm.group(1) == "Datasheet" else r["description"]
                m_end = k
                while kept[m_end] != "\t\t)":
                    m_end += 1
                prop = kept[k:m_end + 1]
                prop[0] = '\t\t(property "%s" %s' % (dm.group(1), q(val))
                res += prop
                if dm.group(1) == "Description":
                    for name, v in (("LCSC", r["lcsc"] or ("Mouser " + r["mouser_pn"] if r["mouser_pn"] else "")), ("MPN", r["mpn"])):
                        clone = list(prop)
                        clone[0] = '\t\t(property "%s" %s' % (name, q(v))
                        clone = [re.sub(r'\(uuid "[^"]*"\)', '(uuid "%s")' % uuid.uuid5(uuid.NAMESPACE_URL, "lykboard:%s:%s" % (ref, name)), c)
                                 for c in clone]
                        res += clone
                k = m_end + 1
                continue
            res.append(line)
            k += 1
        out += res
        done += 1
    open(path, "w", encoding="utf-8").write("\n".join(out))
    return done


def main(argv):
    rows, date = load()
    outdir = os.environ.get("STENO_PARTS_OUT")
    csv_path = (outdir or KICAD.rstrip("/")) + "/parts.csv"
    md_path = (outdir or R + "docs").rstrip("/") + "/parts-index.md"
    if "--check" in argv:
        import shutil
        import tempfile
        with tempfile.TemporaryDirectory() as t:
            write_csv(t + "/parts.csv", rows)
            write_index(t + "/parts-index.md", rows, date)
            bad = [p for p, n in ((csv_path, "parts.csv"), (md_path, "parts-index.md"))
                   if not os.path.exists(p) or open(p, encoding="utf-8").read() != open(t + "/" + n, encoding="utf-8").read()]
            if not outdir:
                for name, fn in (("steno.kicad_sch", annotate_schematic), ("steno.kicad_pcb", annotate_pcb)):
                    shutil.copy(KICAD + name, t + "/" + name)
                    fn(t + "/" + name, rows)
                    if open(t + "/" + name, encoding="utf-8").read() != open(KICAD + name, encoding="utf-8").read():
                        bad.append(KICAD + name)
        if bad:
            print("stale: %s (run python3 pcb/tools/parts_index.py)" % ", ".join(bad))
            return 1
        print("parts index current: %d references" % len(rows))
        return 0
    write_csv(csv_path, rows)
    write_index(md_path, rows, date)
    msg = "wrote %s and %s (%d references)" % (csv_path, md_path, len(rows))
    if not outdir:
        msg += "; fields on %d schematic symbols and %d footprints" % (annotate_schematic(rows=rows), annotate_pcb(rows=rows))
    print(msg)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
