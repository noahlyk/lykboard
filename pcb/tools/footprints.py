"""Local changes to library footprints, used by generate.py (unplaced footprint) and audit_fix.py (the same part on the routed board)."""
import pcbnew

WSON_FP = ("Package_SON", "WSON-8-1EP_8x6mm_P1.27mm_EP3.4x4.3mm")
WSON_FP_NAME = WSON_FP[1] + "_HandSolder"
WSON_BODY_X = 4.0           # half the package body across the two pad rows
WSON_TOE = 0.5              # copper showing beyond the body, for the iron (the library pad shows 0.075)


def mm(x):
    return pcbnew.FromMM(x)


def wson_hand_solder(fp):
    """Lengthen the 8 pin pads outward (inner ends and the exposed pad unchanged) and widen the courtyard to pads + 0.25 mm.
    For a footprint at 0 or 180 degrees (rows left and right), placed or not."""
    c = fp.GetPosition()
    cx, cy = c.x, c.y
    for p in fp.Pads():
        if p.GetNumber() not in [str(n) for n in range(1, 9)]:
            continue
        pos, size = p.GetPosition(), p.GetSize()
        dx, sx, sy, y = pos.x - cx, size.x, size.y, pos.y
        extra = mm(WSON_BODY_X + WSON_TOE) - (abs(dx) + sx // 2)
        if extra <= 0:
            continue
        p.SetSize(pcbnew.VECTOR2I(sx + extra, sy))
        p.SetPosition(pcbnew.VECTOR2I(pos.x + (extra // 2 if dx > 0 else -(extra // 2)), y))
    silk = pcbnew.B_SilkS if fp.IsFlipped() else pcbnew.F_SilkS
    pin1 = fp.FindPadByNumber("1")
    reach = abs(pin1.GetPosition().x - cx) + pin1.GetSize().x // 2 + mm(0.2)
    for g in fp.GraphicalItems():          # the pin-1 triangle sits beside pad 1: out past the longer pad
        if g.GetLayer() == silk and g.GetShape() == pcbnew.SHAPE_T_POLY:
            bb = g.GetBoundingBox()
            left, right = bb.GetLeft() - cx, bb.GetRight() - cx
            near = min(abs(left), abs(right))
            if near < reach:
                g.Move(pcbnew.VECTOR2I((reach - near) * (1 if left + right > 0 else -1), 0))
    layer = pcbnew.B_CrtYd if fp.IsFlipped() else pcbnew.F_CrtYd
    old = [g for g in fp.GraphicalItems() if g.GetLayer() == layer]
    ry = max(abs(g.GetBoundingBox().GetTop() - cy) for g in old) - mm(0.025)
    ry = mm(round(pcbnew.ToMM(ry), 2))
    rx = mm(WSON_BODY_X + WSON_TOE + 0.25)
    cyd = pcbnew.PCB_SHAPE(fp)
    cyd.SetShape(pcbnew.SHAPE_T_RECT)
    cyd.SetStart(pcbnew.VECTOR2I(cx - rx, cy - ry))
    cyd.SetEnd(pcbnew.VECTOR2I(cx + rx, cy + ry))
    cyd.SetLayer(layer)
    cyd.SetWidth(mm(0.05))
    fp.SetFPID(pcbnew.LIB_ID("steno_fp", WSON_FP_NAME))
    fp.Add(cyd)
    for g in old:
        fp.Remove(g)


def drop_pin1_triangle(fp):
    """Remove the library's small pin-1 triangle and the two corner strokes next to it, where tools/silk.py puts the big pin-1
    dot (U400: there is no other room for it)."""
    silk = [g for g in fp.GraphicalItems() if g.GetLayer() in (pcbnew.F_SilkS, pcbnew.B_SilkS) and g.GetClass() == "PCB_SHAPE"]
    tri = [g for g in silk if g.GetShape() == pcbnew.SHAPE_T_POLY]
    gone = list(tri)
    for t in tri:
        box = t.GetBoundingBox()
        box.Inflate(mm(0.3))
        gone += [g for g in silk if g.GetShape() != pcbnew.SHAPE_T_POLY and box.Intersects(g.GetBoundingBox())]
    for g in gone:
        fp.Remove(g)
