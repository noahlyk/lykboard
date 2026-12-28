"""STEP assembly writer with real instancing (one prototype per repeated part, placed by location),
so 76 switches and 76 caps cost one shape each in the file.  Uses OCP's XCAF directly."""
from OCP.IFSelect import IFSelect_RetDone
from OCP.Interface import Interface_Static
from OCP.Quantity import Quantity_Color, Quantity_ColorRGBA, Quantity_TOC_RGB
from OCP.STEPCAFControl import STEPCAFControl_Writer
from OCP.STEPControl import STEPControl_AsIs
from OCP.TCollection import TCollection_ExtendedString
from OCP.TDataStd import TDataStd_Name
from OCP.TDocStd import TDocStd_Document
from OCP.TopLoc import TopLoc_Location
from OCP.XCAFDoc import XCAFDoc_ColorType, XCAFDoc_DocumentTool


def _name(label, text):
    TDataStd_Name.Set_s(label, TCollection_ExtendedString(text))


# part group (model.py) -> path of nested sub-assemblies in the STEP tree
TREE = {
    "case": ("Case",), "tape": ("Case",), "foot": ("Case", "Feet"),
    "plate": ("Top plate",), "guide": ("Top plate",),
    "pcb": ("PCB assembly",), "usb": ("PCB assembly",), "usb_tail": ("PCB assembly",),
    "part": ("PCB assembly", "Components (underside)"),
    "switch": ("Switches",),
    "stem": ("Keycaps", "Stems"), "cap": ("Keycaps", "Caps"),
    "power_sw": ("PCB assembly", "Rev C parts"), "batt_conn": ("PCB assembly", "Rev C parts"),
    "radio": ("PCB assembly", "Rev C parts"), "button_cap": ("Case",), "cell": ("Battery",), "receiver": ("Dongle (stowed in the back wall)",), "pp_carrier": ("Dongle (stowed in the back wall)",), "pp_spring": ("Dongle (stowed in the back wall)",), "pp_pin": ("Dongle (stowed in the back wall)",), "latch_pusher": ("Dongle latch",), "latch_button": ("Dongle latch",), "latch_spring": ("Dongle latch",),
    "standoff": ("Mounting", "Standoffs"), "spacer": ("Mounting", "Spacers"), "washer": ("Mounting", "Washers"),
    "screw_top": ("Mounting", "Screws (top)"), "screw_bottom": ("Mounting", "Screws (bottom)"),
}


def write_assembly(model, path, name="lykboard"):
    doc = TDocStd_Document(TCollection_ExtendedString("XmlOcaf"))
    st = XCAFDoc_DocumentTool.ShapeTool_s(doc.Main())
    ct = XCAFDoc_DocumentTool.ColorTool_s(doc.Main())
    root = st.NewShape()
    _name(root, name)
    subs = {}

    def parent(path):
        """the (nested) sub-assembly label for a path of names, created on first use"""
        if not path:
            return root
        if path not in subs:
            par = parent(path[:-1])
            sub = st.NewShape()
            _name(sub, path[-1])
            st.AddComponent(par, sub, TopLoc_Location())
            subs[path] = sub
        return subs[path]
    def colour(label, rgb):
        """surface colour; a fourth number is the opacity (clear plastic), written as STEP surface transparency"""
        if len(rgb) == 4:
            ct.SetColor(label, Quantity_ColorRGBA(Quantity_Color(*rgb[:3], Quantity_TOC_RGB), rgb[3]), XCAFDoc_ColorType.XCAFDoc_ColorSurf)
        else:
            ct.SetColor(label, Quantity_Color(*rgb, Quantity_TOC_RGB), XCAFDoc_ColorType.XCAFDoc_ColorSurf)
    for p in model.parts:
        # a part with `split` is written as its pieces, each with its own colour (the switch: clear top, teal base)
        pieces = [(p.get("step_name", p["name"]) + " " + nm, shp, col) for nm, shp, col in zip(p["split_names"], p["split"], p["split_colors"])] \
            if p.get("split") else [(p["name"], p.get("real", p["shape"]), p["color"])]
        for pname, pshape, pcolor in pieces:
            proto = st.AddShape(pshape.wrapped, False)
            _name(proto, pname)
            colour(proto, pcolor)
            locs = p["locs"] if p["locs"] is not None else [None]
            refs = p.get("refs") or [p.get("ref", p["name"])] * len(locs)
            for loc, ref in zip(locs, refs):
                comp = st.AddComponent(parent(TREE.get(p["group"], ())), proto, loc.wrapped if loc is not None else TopLoc_Location())
                _name(comp, "%s %s" % (pname, ref) if p["locs"] is not None else pname)
    st.UpdateAssemblies()
    w = STEPCAFControl_Writer()
    w.SetNameMode(True)
    w.SetColorMode(True)
    Interface_Static.SetCVal_s("write.step.schema", "AP214IS")
    Interface_Static.SetCVal_s("write.step.product.name", name)
    assert w.Transfer(doc, STEPControl_AsIs)
    assert w.Write(path) == IFSelect_RetDone, path


STEP_FIXED_TIME = "1970-01-01T00:00:00"      # SOURCE_DATE_EPOCH-style: OCCT stamps the wall clock into FILE_NAME
_STYLE_TYPES = {"MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION", "STYLED_ITEM", "PRESENTATION_STYLE_ASSIGNMENT",
                "SURFACE_STYLE_USAGE", "SURFACE_SIDE_STYLE", "SURFACE_STYLE_FILL_AREA", "FILL_AREA_STYLE",
                "FILL_AREA_STYLE_COLOUR", "COLOUR_RGB", "SURFACE_STYLE_RENDERING", "SURFACE_STYLE_RENDERING_WITH_PROPERTIES",
                "SURFACE_STYLE_TRANSPARENT"}


def _canonical_styles(txt):
    """OCCT writes the colour/style entities at the end of the file in hash order (it changes from run to run
    although the model is identical).  Re-emit that trailing block in a canonical order (sorted by what each
    style group points at) and renumber it, so the same model gives the same bytes."""
    import re
    m = re.search(r"^#(\d+) = MECHANICAL_DESIGN_GEOMETRIC_PRESENTATION_REPRESENTATION", txt, re.M)
    end = txt.index("\nENDSEC;", m.start()) if m else -1
    if not m or "ENDSEC;" in txt[m.start():end]:
        return txt
    ents = {}
    for e in re.split(r"(?<=;)\n(?=#\d+ = )", txt[m.start():end].strip("\n")):
        em = re.match(r"#(\d+) = ([A-Z_]+)\(", e)
        assert em and em.group(2) in _STYLE_TYPES, "unexpected entity in the style block: %r" % e[:60]
        ents[int(em.group(1))] = (em.group(2), e[em.end() - 1:])           # (type, "(args);")
    first = int(m.group(1))
    refs = lambda body: [int(x) for x in re.findall(r"#(\d+)", body)]      # noqa: E731

    def canon(i):                       # the entity with its tail references expanded inline: independent of the numbering
        t, body = ents[i]
        return t + re.sub(r"\s+", "", re.sub(r"#(\d+)", lambda r: "{%s}" % canon(int(r.group(1))) if int(r.group(1)) in ents
                                              else r.group(0), body))
    roots = sorted((i for i, (t, _) in ents.items() if t.startswith("MECHANICAL")), key=canon)
    new, order = {}, []

    def visit(i):                       # pre-order, like OCCT's own numbering
        if i in new:
            return
        new[i] = first + len(order)
        order.append(i)
        for r in refs(ents[i][1]):
            if r in ents:
                visit(r)
    for r in roots:
        visit(r)
    assert len(order) == len(ents), "style block has entities no style group reaches"
    out = ["#%d = %s%s" % (new[i], ents[i][0], re.sub(r"#(\d+)", lambda r: "#%d" % new.get(int(r.group(1)), int(r.group(1))), ents[i][1]))
           for i in order]
    return txt[:m.start()] + "\n".join(out) + txt[end:]


def fix_timestamp(path, stamp=STEP_FIXED_TIME):
    """Make a STEP file reproducible: fixed FILE_NAME time stamp (OCCT writes the wall clock) and canonical style block."""
    import re
    with open(path, newline="") as f:
        txt = f.read()
    txt, n = re.subn(r"(FILE_NAME\('[^']*',\s*')[^']*(')", lambda m: m.group(1) + stamp + m.group(2), txt, count=1)
    assert n == 1, "no FILE_NAME in %s" % path
    txt = _canonical_styles(txt)
    with open(path, "w", newline="") as f:
        f.write(txt)
