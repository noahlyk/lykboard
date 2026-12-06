"""Manufacturability beyond the copper spec (`pcb/tools/check_mfg.py`, limits in the "mfg" section of `pcb/fab_spec.json`):
drill sizes and count, annular ring of the plated component holes, solder-mask web, acid traps, via holes against pads,
thermal relief on hand-soldered through-hole pads, one closed outline, and a Gerber + drill export whose drill hits equal
the holes on the board.  Negative controls: synthetic boards with each fault must be reported, a good one must pass."""
import json
import os
import shutil
import sys
import tempfile
import unittest

from common import KICAD, PCB, TOOLS, board, pcbnew
from synth import Synth

sys.path.insert(0, TOOLS)


def mfg():
    pcbnew()
    import check_mfg
    return check_mfg


def spec():
    with open(os.path.join(PCB, "fab_spec.json")) as f:
        return json.load(f)["mfg"]


def need_kicad_cli():
    if not shutil.which("kicad-cli"):
        raise unittest.SkipTest("kicad-cli not found")


def tmp():
    d = os.path.expanduser("~/.cache/tmp")
    os.makedirs(d, exist_ok=True)
    return tempfile.mkdtemp(dir=d)


class Spec(unittest.TestCase):
    def test_the_limits_are_sourced_and_sane(self):
        s = spec()
        src = json.load(open(os.path.join(PCB, "fab_spec.json")))["mfg"]["source"]
        self.assertIn("jlcpcb.com/capabilities", src)
        self.assertEqual((s["min_plated_drill"], s["min_npth_drill"], s["max_drill"]), (0.15, 0.5, 6.3))
        self.assertEqual(s["min_mask_bridge"], 0.13)
        self.assertGreaterEqual(s["min_pth_ring"], 0.15)


class RealBoard(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.b = board()
        cls.m = mfg()
        cls.s = spec()

    def test_drills_are_within_the_fab_range_and_few(self):
        """every plated hole >= 0.15 mm, every unplated >= 0.5 mm, none >= 6.3 mm, at most 10 tools (8 today: 0.3 via, 0.65, two slots, 1.7, 2.2, 5.2)"""
        prob, n_holes, n_tools = self.m.check_drills(self.b, self.s)
        self.assertEqual(prob, [])
        self.assertEqual(n_holes, 1163)          # 1027 + 38 vias of the 19 trespass layer hops (tools/fix_trespass.py) + rev B brain: 89 vias (11 of them the decoupling caps' GND vias) + the 9 exposed-pad vias of U400
        self.assertLessEqual(n_tools, self.s["max_drill_sizes"])

    def test_plated_component_holes_keep_the_annular_ring(self):
        """18 plated through-hole pads (9 + the 9 exposed-pad vias of the rev B ESP32-S3), ring (pad - drill) / 2 >= 0.15 mm (the fab's absolute minimum; 0.20 recommended)"""
        prob, n = self.m.check_rings(self.b, self.s)
        self.assertEqual(prob, [])
        self.assertEqual(n, 18)

    def test_solder_mask_web_is_at_least_the_fabs_bridge(self):
        """0 aperture bridges between different nets at the 0.13 mm black-mask bridge (the MCU's 0.2 mm pad gap leaves 0.2 mm)"""
        need_kicad_cli()
        self.assertEqual(self.m.mask_bridges(os.path.join(KICAD, "steno.kicad_pcb"), self.s["min_mask_bridge"]), [])

    def test_the_mask_check_does_see_the_tight_pads(self):
        """negative control on the real board: at a 0.25 mm web the MCU and USB-C pads (0.2 mm gaps) must be reported"""
        need_kicad_cli()
        self.assertGreater(len(self.m.mask_bridges(os.path.join(KICAD, "steno.kicad_pcb"), 0.25)), 50)

    def test_outline_is_one_closed_loop(self):
        self.assertEqual(self.m.outline_loops(self.b), 1)

    def test_no_through_hole_pad_is_soldered_solid_to_a_plane_without_a_reason(self):
        """hand-soldered plated holes (J1 shield stakes excepted: documented, a relief starves there) keep thermal relief.
        J2 (the SWD header pads) was joined solid to GND / +3V3 on every layer; audit_fix.py j2-relief gave its 5 pads a relief"""
        bad = [(r, p) for r, p, n, l, tht in self.m.solid_pads(self.b) if tht and (r, p) not in self.m.SOLID_PTH_OK]
        self.assertEqual(bad, [])

    def test_the_documented_solid_through_hole_exception_is_documented(self):
        """J1's shield stakes stay solid: the reason is written in generate.py, not only in this test"""
        src = open(os.path.join(TOOLS, "generate.py")).read()
        self.assertIn('elif p_.GetNumber() == "SH":', src)
        self.assertIn("starved", src)

    @unittest.expectedFailure
    def test_smd_pads_have_thermal_relief_to_the_pours(self):
        """OPEN FINDING (house rule, hand soldering): the outer GND and +3V3 pours are joined to every SMD pad SOLID (the
        generator keeps them solid on purpose, pcb/README.md section 4: 'zone thermal spokes can starve between close parts').
        343 SMD pads. Switching the two outer pours to thermal relief gives 1 starved_thermal in DRC and 0 unconnected, but it
        also changes the LDO tab (U301 pin 2) and the thermal model of pcb/README.md 5.4 (phase 4f), so it is not a local fix."""
        self.assertEqual([x for x in self.m.solid_pads(self.b) if not x[4]], [])

    def test_the_known_acid_traps_are_pinned(self):
        """9 junctions of two same-net segments at 45 degrees today (3 SENSE_* forks at a 2.2 k pad, 6 +3V3 / +3V3A joints in the MCU
        cluster); a tenth fails this test"""
        at = self.m.acid_traps(self.b, self.s["min_junction_angle"])
        self.assertLessEqual(len(at), 9, at)
        self.assertEqual({round(a) for n, l, x, y, a, k in at}, {45})

    @unittest.expectedFailure
    def test_no_acid_trap_between_segments_of_one_net(self):
        """OPEN FINDING (house rule, not a fab rejection): 9 wedges of copper at 45 degrees. SENSE_R1C10 (228.34, 47.35), SENSE_R1C13
        (286.21, 47.35), SENSE_R6C3 (93.31, 143.80): two tracks leave the 2.2 k pad centre 45 degrees apart (to the mux and to the 22 nF),
        leaving a 0.14 mm slot at the pad edge. +3V3 at (146.98, 152.33), (147.15, 141.95), (168.25, 138.35), (169.75, 138.65)
        and +3V3A at (148.90, 141.73): MCU-cluster joints. Fix: leave the pad on one track and branch 1 mm out at 90 degrees"""
        self.assertEqual(self.m.acid_traps(self.b, self.s["min_junction_angle"]), [])

    def test_no_track_segment_lies_inside_another(self):
        """0 doubled segments (13 were stacked until the dedupe-stacked fix: 0.37 mm GND bars on the 1.64 mm mux-pin bars)"""
        self.assertEqual(self.m.stacked(self.b), [])

    KNOWN_OPEN_VIA_HOLES = {("J1", "SH"), ("U300", "26"), ("Y1", "2"), ("Y1", "4"), ("PP2", "2"), ("U203", "7"), ("U203", "11"), ("U202", "10")}

    def test_the_known_via_holes_in_pads_are_pinned(self):
        """9 vias whose hole breaks into a pad remain after the scripted nudge of 9 (audit_fix.py vias-off-pads); a new one fails"""
        got = {(r, p) for n, x, y, r, p, g in self.m.via_holes_near_pads(self.b, self.s["min_via_hole_to_pad"])}
        self.assertLessEqual(got, self.KNOWN_OPEN_VIA_HOLES)

    @unittest.expectedFailure
    def test_no_via_hole_breaks_into_a_pad(self):
        """OPEN FINDING (house rule, hand soldering): the drilled hole of 9 GND / signal vias is inside a pad's copper (solder from a
        hand-soldered joint wicks down it): J1 shield pad SH x2 (171.49, 46.81) and (171.93, 46.27), hole 0.15 inside; U300 pad 26
        (150.84, 138.56) 0.14; Y1 pads 2 and 4 (144.70, 148.02) and (147.25, 146.32) 0.125, PP2 pad 2 (138.08, 146.27) 0.145: all in the
        MCU / crystal fan-out, where the scripted 0.1 mm nudge shorts into the neighbouring fan-out; U203 pad 7 (252.81, 95.53) 0.075
        and pad 11 MUX_S0 via (252.25, 100.44) 0.1: beside the MUX_S0 column at x 252.25 (nudge breaks the 0.15 mm clearance).
        U202 pad 10 MUX_S1 via (215.55, 62.66) 0.07: the nudge turns a 45 degree jog into an odd angle. Fix: re-route those fan-outs with the via one pad pitch away"""
        self.assertEqual(self.m.via_holes_near_pads(self.b, self.s["min_via_hole_to_pad"]), [])

    def test_gerber_and_drill_export_is_complete_and_the_hit_count_matches(self):
        """kicad-cli writes 11 Gerber/drill-map files (4 copper, 2 mask, 2 silk, edge, ...) and the Excellon files have exactly
        804 vias + 261 pad holes = 1065 hits"""
        need_kicad_cli()
        prob, n_gerbers, hits = self.m.export_and_count(self.b, os.path.join(KICAD, "steno.kicad_pcb"))
        self.assertEqual(prob, [])
        self.assertEqual(hits, len(self.m.holes(self.b)))
        self.assertGreaterEqual(n_gerbers, 9)


class NegativeControls(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.m = mfg()
        cls.s = spec()

    def test_a_too_small_via_drill_and_npth_are_reported(self):
        s = Synth()
        s.via("A", (10, 10), 0.4, 0.1)
        s.part("H1", "", (20, 20), [("", (0, 0), (0.3, 0.3), "", 0.3)])
        f = s.b.FindFootprintByReference("H1")
        for p in f.Pads():
            p.SetAttribute(pcbnew().PAD_ATTRIB_NPTH)
        prob, n, _ = self.m.check_drills(s.b, self.s)
        self.assertEqual(len(prob), 2, prob)

    def test_an_oversize_hole_and_too_many_tools_are_reported(self):
        s = Synth(size=80)
        for i in range(12):
            s.part("H%d" % i, "", (5 + 6 * i, 40), [("", (0, 0), (8, 8), "", 0.5 + 0.1 * i)])
        s.part("H99", "", (10, 60), [("", (0, 0), (9, 9), "", 6.5)])
        prob, _, tools = self.m.check_drills(s.b, self.s)
        self.assertEqual(tools, 13)
        self.assertTrue(any("distinct drill tools" in p for p in prob))
        self.assertTrue(any("above 6.3" in p for p in prob))

    def test_a_thin_annular_ring_is_reported_and_a_good_one_is_not(self):
        s = Synth()
        s.part("J9", "", (10, 10), [("1", (0, 0), (0.6, 0.6), "A", 0.5), ("2", (3, 0), (1.5, 1.5), "B", 0.9)])
        prob, n = self.m.check_rings(s.b, self.s)
        self.assertEqual(n, 2)
        self.assertEqual(len(prob), 1)
        self.assertIn("pad 1", prob[0])                          # ring 0.05; pad 2: ring 0.3 is fine

    def test_pads_closer_than_the_mask_bridge_are_reported(self):
        need_kicad_cli()
        d = tmp()
        try:
            for gap, expect in ((0.08, 1), (0.40, 0)):
                s = Synth()
                s.part("R1", "x", (10, 10), [("1", (-(0.4 + gap / 2), 0), (0.8, 0.8), "A"), ("2", (0.4 + gap / 2, 0), (0.8, 0.8), "B")])
                path = s.save(os.path.join(d, "m.kicad_pcb"))
                got = self.m.mask_bridges(path, self.s["min_mask_bridge"], tmp=d)
                self.assertEqual(1 if got else 0, expect, (gap, got))
        finally:
            shutil.rmtree(d, ignore_errors=True)

    def test_a_45_degree_wedge_is_an_acid_trap_a_135_degree_bend_is_not(self):
        s = Synth()
        s.track("A", "B.Cu", (10, 10), (20, 10), 0.2)
        s.track("A", "B.Cu", (10, 10), (15, 15), 0.2)             # leaves the same point at 45 degrees from the first
        s.track("B", "B.Cu", (10, 30), (20, 30), 0.2)
        s.track("B", "B.Cu", (20, 30), (25, 35), 0.2)             # a 135 degree bend (a 45 degree turn)
        at = self.m.acid_traps(s.b, 90)
        self.assertEqual([(n, round(a)) for n, l, x, y, a, k in at], [("A", 45)])

    def test_a_branch_onto_the_side_of_a_track_at_45_degrees_is_an_acid_trap(self):
        s = Synth()
        s.track("A", "B.Cu", (10, 10), (30, 10), 0.2)
        s.track("A", "B.Cu", (20, 10), (25, 15), 0.2)
        at = self.m.acid_traps(s.b, 90)
        self.assertEqual([(round(a), k) for n, l, x, y, a, k in at], [(45, "side")])

    def test_stacked_overlapping_segments_are_counted_apart_from_acid_traps(self):
        s = Synth()
        s.track("A", "B.Cu", (10, 10), (20, 10), 0.2)
        s.track("A", "B.Cu", (10, 10), (12, 10), 0.2)
        self.assertEqual(self.m.acid_traps(s.b, 90), [])
        self.assertEqual(len(self.m.stacked(s.b)), 1)

    def test_an_open_outline_is_not_a_loop_and_a_closed_one_is(self):
        self.assertEqual(self.m.outline_loops(Synth().b), 1)
        s = Synth(outline=False)
        for a, c in (((0, 0), (40, 0)), ((40, 0), (40, 40)), ((40, 40), (0, 40)), ((0, 40), (0, 5))):
            s.edge(a, c)                                         # the last side stops 5 mm short
        self.assertEqual(self.m.outline_loops(s.b), 0)

    def test_a_via_hole_in_a_pad_is_reported_one_beside_it_is_not(self):
        s = Synth()
        s.part("R1", "x", (10, 10), [("1", (0, 0), (1.0, 1.0), "A")])
        s.via("A", (10.3, 10), 0.6, 0.3)                          # hole radius 0.15 reaches 10.15..10.45, the pad ends at 10.5 : inside
        s.via("A", (11.0, 10), 0.6, 0.3)                          # hole edge at 10.85: 0.35 from the pad
        out = self.m.via_holes_near_pads(s.b, 0.0)
        self.assertEqual([round(x[1], 1) for x in out], [10.3])

    def test_a_plated_pad_solid_to_a_pour_is_reported_a_relief_pad_is_not(self):
        s = Synth()
        s.part("J9", "x", (10, 10), [("1", (0, 0), (1.7, 1.7), "GND", 1.0)])
        s.zone("GND", "B.Cu", (2, 2, 18, 18), conn=pcbnew().ZONE_CONNECTION_FULL)
        self.assertEqual([(r, p, tht) for r, p, n, l, tht in self.m.solid_pads(s.b)], [("J9", "1", True)])
        s2 = Synth()
        s2.part("J9", "x", (10, 10), [("1", (0, 0), (1.7, 1.7), "GND", 1.0)])
        s2.zone("GND", "B.Cu", (2, 2, 18, 18), conn=pcbnew().ZONE_CONNECTION_THERMAL)
        self.assertEqual(self.m.solid_pads(s2.b), [])
        s3 = Synth()                                              # a per-pad override beats the zone setting
        f = s3.part("J9", "x", (10, 10), [("1", (0, 0), (1.7, 1.7), "GND", 1.0)])
        s3.zone("GND", "B.Cu", (2, 2, 18, 18), conn=pcbnew().ZONE_CONNECTION_FULL)
        for p in f.Pads():
            p.SetLocalZoneConnection(pcbnew().ZONE_CONNECTION_THT_THERMAL)
        self.assertEqual(self.m.solid_pads(s3.b), [])

    def test_the_drill_hit_count_check_catches_a_missing_hole(self):
        """export a synthetic board, then claim one more hole than the files hold"""
        need_kicad_cli()
        s = Synth()
        s.via("A", (10, 10))
        s.via("A", (20, 20))
        d = tmp()
        try:
            path = s.save(os.path.join(d, "x.kicad_pcb"))
            prob, ng, hits = self.m.export_and_count(s.b, path)
            self.assertEqual(hits, 2)
            s.via("A", (30, 30))                                  # the in-memory board now has 3 holes, the file 2
            prob, ng, hits = self.m.export_and_count(s.b, path)
            self.assertTrue(any("drill files have 2 hits, the board has 3" in p for p in prob), prob)
        finally:
            shutil.rmtree(d, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
