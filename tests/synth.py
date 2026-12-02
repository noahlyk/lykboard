"""Tiny synthetic boards for the negative controls of the audit tests (pcbnew in memory; a fault is built in on purpose)."""
from common import pcbnew

M = 1e6


class Synth:
    """A square board with an Edge.Cuts outline.  Everything in mm."""

    def __init__(self, layers=4, size=40.0, outline=True):
        p = self.p = pcbnew()
        self.b = p.BOARD()
        self.b.SetCopperLayerCount(layers)
        self.nets = {}
        self.size = size
        if outline:
            s = size
            for a, c in (((0, 0), (s, 0)), ((s, 0), (s, s)), ((s, s), (0, s)), ((0, s), (0, 0))):
                self.edge(a, c)

    def pt(self, x, y):
        return self.p.VECTOR2I(int(round(x * M)), int(round(y * M)))

    def edge(self, a, c):
        sh = self.p.PCB_SHAPE(self.b)
        sh.SetShape(self.p.SHAPE_T_SEGMENT)
        sh.SetLayer(self.p.Edge_Cuts)
        sh.SetStart(self.pt(*a))
        sh.SetEnd(self.pt(*c))
        sh.SetWidth(int(0.1 * M))
        self.b.Add(sh)

    def net(self, name):
        if name not in self.nets:
            ni = self.p.NETINFO_ITEM(self.b, name)
            self.b.Add(ni)
            self.nets[name] = ni
        return self.nets[name]

    def track(self, net, layer, a, c, w):
        t = self.p.PCB_TRACK(self.b)
        t.SetLayer(self.b.GetLayerID(layer))
        t.SetStart(self.pt(*a))
        t.SetEnd(self.pt(*c))
        t.SetWidth(int(w * M))
        t.SetNet(self.net(net))
        self.b.Add(t)
        return t

    def via(self, net, xy, dia=0.6, drill=0.3):
        v = self.p.PCB_VIA(self.b)
        v.SetPosition(self.pt(*xy))
        v.SetViaType(self.p.VIATYPE_THROUGH)
        v.SetWidth(int(dia * M))
        v.SetDrill(int(drill * M))
        v.SetNet(self.net(net))
        self.b.Add(v)
        return v

    def part(self, ref, value, xy, pads, layer="B.Cu", fpid=None):
        """pads: [(number, (dx, dy), (w, h), net)] SMD; (number, (dx, dy), (w, h), net, drill) makes it a plated hole"""
        p = self.p
        f = p.FOOTPRINT(self.b)
        f.SetReference(ref)
        f.SetValue(value)
        if fpid:
            f.SetFPID(p.LIB_ID("", fpid))
        f.SetPosition(self.pt(*xy))
        for spec in pads:
            num, (dx, dy), (w, h), net = spec[:4]
            pad = p.PAD(f)
            pad.SetNumber(num)
            pad.SetShape(p.PAD_SHAPE_RECT)
            pad.SetSize(p.VECTOR2I(int(w * M), int(h * M)))
            if len(spec) > 4:
                pad.SetAttribute(p.PAD_ATTRIB_PTH)
                pad.SetDrillSize(p.VECTOR2I(int(spec[4] * M), int(spec[4] * M)))
                pad.SetLayerSet(pad.PTHMask())
            else:
                pad.SetAttribute(p.PAD_ATTRIB_SMD)
                pad.SetLayerSet(pad.SMDMask())
            pad.SetPosition(self.pt(xy[0] + dx, xy[1] + dy))
            pad.SetNet(self.net(net)) if net else None
            f.Add(pad)
        self.b.Add(f)
        if layer == "B.Cu":
            f.Flip(f.GetPosition(), True)
        return f

    def zone(self, net, layer, rect, conn=None):
        p = self.p
        z = p.ZONE(self.b)
        z.SetLayer(self.b.GetLayerID(layer))
        z.SetNet(self.net(net))
        z.SetMinThickness(int(0.2 * M))
        z.SetLocalClearance(int(0.2 * M))
        if conn is not None:
            z.SetPadConnection(conn)
        z.SetIslandRemovalMode(p.ISLAND_REMOVAL_MODE_NEVER)
        x0, y0, x1, y1 = rect
        ol = z.Outline()
        ol.NewOutline()
        for xy in ((x0, y0), (x1, y0), (x1, y1), (x0, y1)):
            ol.Append(int(xy[0] * M), int(xy[1] * M))
        self.b.Add(z)
        return z

    def fill(self):
        p = self.p
        p.ZONE_FILLER(self.b).Fill(self.b.Zones())
        return self.b

    def save(self, path):
        self.b.Save(path)
        return path
