"""The router import (`pcb/router/import_tracks.py`) keeps a found path connected to the stub it joins.

Regression: the MCU fan-out stubs end in a via the path does not use (it stays on one layer).  KiCad calls such a via
dangling, the clean-up deleted it and then the whole route that ended on it.  The import now drops the single-layer via and
moves the route end onto the stub end, so nothing is left dangling."""
import importlib.util
import os
import unittest

from common import ROOT, pcbnew

M = 1e6


def load_module():
    spec = importlib.util.spec_from_file_location("import_tracks", os.path.join(ROOT, "pcb", "router", "import_tracks.py"))
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


class SnapOpenEnds(unittest.TestCase):
    def board(self):
        p = pcbnew()
        b = p.BOARD()
        b.SetCopperLayerCount(2)
        net = p.NETINFO_ITEM(b, "N")
        b.Add(net)
        pt = lambda x, y: p.VECTOR2I(int(x * M), int(y * M))  # noqa: E731

        def track(a, c):
            t = p.PCB_TRACK(b)
            t.SetLayer(p.B_Cu)
            t.SetStart(pt(*a))
            t.SetEnd(pt(*c))
            t.SetWidth(int(0.2 * M))
            t.SetNet(net)
            b.Add(t)
            return t
        stub = track((10, 10), (10, 14))                     # scripted stub ending in a via
        v = p.PCB_VIA(b)
        v.SetPosition(pt(10, 14))
        v.SetViaType(p.VIATYPE_THROUGH)
        v.SetDrill(int(0.3 * M))
        v.SetWidth(int(0.6 * M))
        v.SetNet(net)
        b.Add(v)
        new = track((10.15, 14.1), (20, 14.1))               # the router's path ends inside the via copper, off its centre
        return b, stub, v, new

    def test_a_route_ending_on_a_single_layer_via_is_joined_onto_the_stub_end(self):
        mod = load_module()
        b, stub, via, new = self.board()
        drop = mod.snap_open_ends(b, [new])
        self.assertEqual(drop, {via.m_Uuid.AsString()}, "the via only one layer uses is dropped")
        end = new.GetStart()
        self.assertAlmostEqual(end.x / M, 10.0, places=3)
        self.assertAlmostEqual(end.y / M, 14.0, places=3)
        self.assertEqual(stub.GetEnd(), new.GetStart(), "route and stub meet exactly")

    def test_a_route_ending_beside_the_middle_of_a_track_is_joined_onto_it(self):
        """the router can end a path on a grid cell next to the body of an existing track, not on the track: KiCad sees a gap"""
        p = pcbnew()
        b, stub, via, new = self.board()
        b.Remove(new)
        # a same-net bar along y=20 and a new track ending 0.30 mm above its middle (the copper edges are 0.10 mm apart)
        bar = p.PCB_TRACK(b)
        bar.SetLayer(p.B_Cu); bar.SetStart(p.VECTOR2I(int(30 * M), int(20 * M))); bar.SetEnd(p.VECTOR2I(int(40 * M), int(20 * M)))
        bar.SetWidth(int(0.2 * M)); bar.SetNet(b.FindNet("N")); b.Add(bar)
        t = p.PCB_TRACK(b)
        t.SetLayer(p.B_Cu); t.SetStart(p.VECTOR2I(int(35 * M), int(25 * M))); t.SetEnd(p.VECTOR2I(int(35 * M), int(20.3 * M)))
        t.SetWidth(int(0.2 * M)); t.SetNet(b.FindNet("N")); b.Add(t)
        load_module().snap_open_ends(b, [t])
        self.assertAlmostEqual(t.GetEnd().y / M, 20.0, places=3, msg="the end moved onto the bar's centre line")
        self.assertAlmostEqual(t.GetEnd().x / M, 35.0, places=3)

    def test_a_route_already_overlapping_a_track_is_left_alone(self):
        p = pcbnew()
        b, stub, via, new = self.board()
        b.Remove(new)
        bar = p.PCB_TRACK(b)
        bar.SetLayer(p.B_Cu); bar.SetStart(p.VECTOR2I(int(30 * M), int(20 * M))); bar.SetEnd(p.VECTOR2I(int(40 * M), int(20 * M)))
        bar.SetWidth(int(0.2 * M)); bar.SetNet(b.FindNet("N")); b.Add(bar)
        t = p.PCB_TRACK(b)
        t.SetLayer(p.B_Cu); t.SetStart(p.VECTOR2I(int(35 * M), int(25 * M))); t.SetEnd(p.VECTOR2I(int(35 * M), int(20.15 * M)))
        t.SetWidth(int(0.2 * M)); t.SetNet(b.FindNet("N")); b.Add(t)
        load_module().snap_open_ends(b, [t])
        self.assertAlmostEqual(t.GetEnd().y / M, 20.15, places=3, msg="already touching: not moved")

    def test_plane_nets_keep_their_vias(self):
        """a GND or +3V3A via works through the plane, however few tracks touch it"""
        p = pcbnew()
        b, stub, via, new = self.board()
        b.FindNet(new.GetNetCode()).SetNetname("GND")
        drop = load_module().snap_open_ends(b, [new])
        self.assertEqual(drop, set())


if __name__ == "__main__":
    unittest.main()
