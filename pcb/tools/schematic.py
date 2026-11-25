"""Write a flat KiCad schematic (kicad/steno.kicad_sch) from the part/pin/net data that
tools/generate.py builds for the board, so the schematic and the PCB come from one source.

Each distinct part (same pins, names and electrical types) gets a plain box symbol embedded
in the file (no library needed).  Every connected pin carries a local label with its net
name; unconnected pins get a no-connect flag; PWR_FLAGs mark the nets that are driven from
outside (VBUS from the connector, GND, +3V3A behind the ferrite).  The layout is a simple
grid: it is meant for ERC and for reading connectivity, not as a hand-drawn schematic.

Called by generate.py; `kicad-cli sch erc kicad/steno.kicad_sch` checks it.
"""
import re
import uuid

GRID = 2.54
NS = uuid.UUID("6f1d3c2a-6b7e-4a8e-9a43-3c1b2f0d5e77")   # fixed namespace: stable UUIDs
FONT = "(effects (font (size 1.27 1.27)))"


def natural(s):
    return [int(t) if t.isdigit() else t for t in re.split(r"(\d+)", s)]


def uid(*parts):
    return str(uuid.uuid5(NS, "/".join(str(p) for p in parts)))


def q(s):
    return '"%s"' % str(s).replace("\\", "\\\\").replace('"', '\\"')


def snap(v):
    return round(v / GRID) * GRID


def fmt(v):
    return ("%.4f" % v).rstrip("0").rstrip(".")


class Symbol:
    """Box symbol: first half of the pins on the left, the rest on the right."""

    def __init__(self, name, pins):
        self.name = name
        self.pins = pins                                # [(pad, pin name, type)]
        n = len(pins)
        self.left = pins[: (n + 1) // 2]
        self.right = pins[(n + 1) // 2:]
        longest = max(len(p[1]) for p in pins)
        self.show_names = any(p[1] != p[0] for p in pins)
        self.w = max(2 * GRID, snap((longest * 1.27 * 0.8 + 2) * 2 + GRID)) if self.show_names else 2 * GRID
        rows = max(len(self.left), len(self.right))
        self.h = (rows + 1) * GRID
        self.top = snap((rows - 1) * GRID / 2)
        self.pos = {}                                   # pad -> (x, y, side) symbol coords, y up
        for i, (pad, _, _) in enumerate(self.left):
            self.pos[pad] = (-self.w / 2 - GRID, self.top - i * GRID, "L")
        for i, (pad, _, _) in enumerate(self.right):
            self.pos[pad] = (self.w / 2 + GRID, self.top - i * GRID, "R")

    def lib(self, prefix="steno:"):
        out = ["(symbol %s" % q(prefix + self.name),
               "(pin_names (offset 0.508)%s)" % ("" if self.show_names else " (hide yes)"),
               "(exclude_from_sim no) (in_bom yes) (on_board yes)",
               "(property \"Reference\" \"U\" (at 0 %s 0) %s)" % (fmt(self.top + 2 * GRID), FONT),
               "(property \"Value\" %s (at 0 %s 0) %s)" % (q(self.name), fmt(self.top - self.h + GRID), FONT),
               "(property \"Footprint\" \"\" (at 0 0 0) (hide yes) %s)" % FONT,
               "(property \"Datasheet\" \"\" (at 0 0 0) (hide yes) %s)" % FONT,
               "(symbol %s (rectangle (start %s %s) (end %s %s) (stroke (width 0.254) (type default)) "
               "(fill (type background))))" % (q(self.name + "_0_1"), fmt(-self.w / 2), fmt(self.top + GRID),
                                               fmt(self.w / 2), fmt(self.top + GRID - self.h)),
               "(symbol %s" % q(self.name + "_1_1")]
        for pad, name, etype in self.pins:
            x, y, side = self.pos[pad]
            ang = 0 if side == "L" else 180
            out.append("(pin %s line (at %s %s %d) (length %s) (name %s %s) (number %s %s))"
                       % (etype, fmt(x), fmt(y), ang, fmt(GRID), q(name), FONT, q(pad), FONT))
        out.append(")")
        out.append(")")
        return "\n".join(out)


PWR_FLAG = """(symbol "%sPWR_FLAG" (power) (pin_numbers (hide yes)) (pin_names (offset 0) (hide yes))
(exclude_from_sim no) (in_bom yes) (on_board yes)
(property "Reference" "#FLG" (at 0 1.905 0) (hide yes) %s)
(property "Value" "PWR_FLAG" (at 0 3.81 0) %s)
(property "Footprint" "" (at 0 0 0) (hide yes) %s)
(property "Datasheet" "" (at 0 0 0) (hide yes) %s)
(symbol "PWR_FLAG_0_0" (pin power_out line (at 0 0 90) (length 0) (name "" %s) (number "1" %s)))
(symbol "PWR_FLAG_0_1" (polyline (pts (xy 0 0) (xy 0 1.27) (xy -1.016 1.905) (xy 0 2.54) (xy 1.016 1.905) (xy 0 1.27))
 (stroke (width 0) (type default)) (fill (type none)))))""" % (("%s",) + (FONT,) * 6)


def write(path, parts, title="", power_flags=(), project="steno", page_w=1180.0):
    root = uid("root", project)
    symbols = {}                       # signature -> Symbol
    inst = []                          # (ref, Symbol, part)
    for ref in sorted(parts, key=natural):
        part = parts[ref]
        pins = [(pad, p[0], p[1]) for pad, p in sorted(part["pins"].items(), key=lambda kv: natural(kv[0]))]
        sig = tuple(pins)
        if sig not in symbols:
            base = re.sub(r"[^A-Za-z0-9_.+-]", "_", part["value"].split(" ")[0])[:24] or "PART"
            name = "%s_%dp" % (base, len(pins))
            while name in {s.name for s in symbols.values()}:
                name += "_"
            symbols[sig] = Symbol(name, pins)
        inst.append((ref, symbols[sig], part))

    body, labels = [], []
    x, y, row_h = 40.0, 40.0, 0.0
    margin = 22 * GRID                                   # room for labels on both sides
    for ref, sym, part in inst:
        cell_w = sym.w + 2 * GRID + 2 * margin
        if x + cell_w > page_w - 20:
            x, y, row_h = 40.0, y + row_h, 0.0
        cx, cy = snap(x + cell_w / 2), snap(y + sym.top + 3 * GRID)
        row_h = max(row_h, sym.h + 6 * GRID)
        x += cell_w
        body.append("(symbol (lib_id %s) (at %s %s 0) (unit 1) (exclude_from_sim no) (in_bom yes) "
                    "(on_board yes) (dnp no) (uuid %s)" % (q("steno:" + sym.name), fmt(cx), fmt(cy), q(uid(ref))))
        body.append("(property \"Reference\" %s (at %s %s 0) %s)" % (q(ref), fmt(cx), fmt(cy - sym.top - 2 * GRID), FONT))
        body.append("(property \"Value\" %s (at %s %s 0) %s)" % (q(part["value"]), fmt(cx),
                                                                fmt(cy - sym.top + sym.h), FONT))
        body.append("(property \"Footprint\" %s (at %s %s 0) (hide yes) %s)" % (q(part["footprint"]), fmt(cx), fmt(cy), FONT))
        body.append("(property \"Datasheet\" \"\" (at %s %s 0) (hide yes) %s)" % (fmt(cx), fmt(cy), FONT))
        for pad, _, _ in sym.pins:
            body.append("(pin %s (uuid %s))" % (q(pad), q(uid(ref, "pin", pad))))
        body.append("(instances (project %s (path %s (reference %s) (unit 1)))))"
                    % (q(project), q("/" + root), q(ref)))
        for pad, _, etype in sym.pins:
            px, py, side = sym.pos[pad]
            ax, ay = cx + px, cy - py
            netname = part["pins"][pad][2]
            if netname:
                ang, just = (180, "right") if side == "L" else (0, "left")
                labels.append("(label %s (at %s %s %d) (effects (font (size 1.27 1.27)) (justify %s)) (uuid %s))"
                              % (q(netname), fmt(ax), fmt(ay), ang, just, q(uid(ref, "label", pad))))
            else:
                labels.append("(no_connect (at %s %s) (uuid %s))" % (fmt(ax), fmt(ay), q(uid(ref, "nc", pad))))

    # power flags in a row under everything
    y += row_h + 10 * GRID
    for k, netname in enumerate(power_flags):
        fx, fy = snap(40 + k * 30 * GRID / 2.54 * 2.54), snap(y)
        ref = "#FLG%02d" % (k + 1)
        body.append("(symbol (lib_id \"steno:PWR_FLAG\") (at %s %s 0) (unit 1) (exclude_from_sim no) (in_bom yes) "
                    "(on_board yes) (dnp no) (uuid %s)" % (fmt(fx), fmt(fy), q(uid(ref))))
        body.append("(property \"Reference\" %s (at %s %s 0) (hide yes) %s)" % (q(ref), fmt(fx), fmt(fy - 2), FONT))
        body.append("(property \"Value\" \"PWR_FLAG\" (at %s %s 0) %s)" % (fmt(fx), fmt(fy - 4), FONT))
        body.append("(property \"Footprint\" \"\" (at %s %s 0) (hide yes) %s)" % (fmt(fx), fmt(fy), FONT))
        body.append("(property \"Datasheet\" \"\" (at %s %s 0) (hide yes) %s)" % (fmt(fx), fmt(fy), FONT))
        body.append("(pin \"1\" (uuid %s))" % q(uid(ref, "pin")))
        body.append("(instances (project %s (path %s (reference %s) (unit 1)))))" % (q(project), q("/" + root), q(ref)))
        labels.append("(label %s (at %s %s 0) (effects (font (size 1.27 1.27)) (justify left)) (uuid %s))"
                      % (q(netname), fmt(fx), fmt(fy), q(uid(ref, "label"))))
    page_h = snap(y + 40)

    with open(path, "w") as f:
        f.write("(kicad_sch (version 20260306) (generator \"steno_generate\") (generator_version \"10.0\")\n")
        f.write("(uuid %s)\n(paper \"User\" %s %s)\n" % (q(root), fmt(page_w), fmt(page_h)))
        f.write("(title_block (title %s) (comment 1 \"Generated by tools/generate.py; edit the generator, not this file\"))\n"
                % q(title))
        f.write("(lib_symbols\n%s\n%s\n)\n" % ("\n".join(s.lib() for s in symbols.values()), PWR_FLAG % "steno:"))
        f.write("\n".join(body) + "\n")
        f.write("\n".join(labels) + "\n")
        f.write("(sheet_instances (path \"/\" (page \"1\")))\n(embedded_fonts no)\n)\n")
    # the same symbols as a project library (sym-lib-table "steno"), so ERC finds the library
    lib_path = path.rsplit("/", 1)[0] + "/steno.kicad_sym"
    with open(lib_path, "w") as f:
        f.write("(kicad_symbol_lib (version 20251024) (generator \"steno_generate\") (generator_version \"10.0\")\n")
        f.write("\n".join(s.lib("") for s in symbols.values()) + "\n" + PWR_FLAG % "" + "\n)\n")
    return len(inst), len(symbols)
