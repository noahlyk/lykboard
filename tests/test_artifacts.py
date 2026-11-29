"""Consistency of the committed design artefacts (no routers, no kicad-cli): plate vs board, BOM vs board,
firmware key table inputs vs the schematic pin map, CAD params vs the model."""
import csv
import json
import math
import os
import re
import subprocess
import unittest
from collections import Counter

from common import (CAD, CAD_PY, KICAD, ROOT, TOOLS, analog, board, jload, layout, mm, need_cad_venv, pcbnew,
                    py_assign, text)

GEN = os.path.join(TOOLS, "generate.py")
SW_RE = re.compile(r"SW\d+")


def holes(b, prefix):
    return sorted((round(mm(f.GetPosition().x), 3), round(mm(f.GetPosition().y), 3))
                  for f in b.GetFootprints() if re.fullmatch(prefix + r"\d+", f.GetReference()))


class Plate(unittest.TestCase):
    def test_76_windows_and_each_sits_on_a_switch(self):
        p = pcbnew()
        plate, steno = board("plate"), board()
        edge = lambda b: [d for d in b.GetDrawings() if d.GetLayer() == p.Edge_Cuts]       # noqa: E731
        extra = len(edge(plate)) - len(edge(steno))            # the plate outline = the board outline
        self.assertEqual(extra, 76 * 8, "each window = 4 lines + 4 corner arcs")
        sws = [(mm(f.GetPosition().x), mm(f.GetPosition().y)) for f in steno.GetFootprints()
               if SW_RE.fullmatch(f.GetReference())]
        self.assertEqual(len(sws), 76)
        mids = [((mm(d.GetStart().x) + mm(d.GetEnd().x)) / 2, (mm(d.GetStart().y) + mm(d.GetEnd().y)) / 2)
                for d in edge(plate) if d.GetShape() == p.SHAPE_T_SEGMENT]
        for x, y in sws:
            on = sum(1 for mx, my in mids if abs(math.hypot(mx - x, my - y) - 7.0) < 0.02)
            self.assertGreaterEqual(on, 4, "no 14 mm window around the switch at (%.2f, %.2f)" % (x, y))

    def test_window_size_matches_generator(self):
        g = py_assign(os.path.join(TOOLS, "plate.py"), ["CUTOUT"])
        self.assertEqual(g["CUTOUT"], 14.0)          # the 7.0 mm half-width above, and the CAD's PLATE_WINDOW

    def test_standoff_holes_match_the_board(self):
        b, pl = board(), board("plate")
        self.assertEqual(holes(pl, "H"), holes(b, "H"))
        self.assertEqual(len(holes(b, "H")), 21)

    def test_standoffs_match_generate_py(self):
        n = len(py_assign(GEN, ["STANDOFFS"])["STANDOFFS"])
        self.assertEqual(n, len(holes(board(), "H")))

    def test_plate_outline_is_the_board_grown_by_the_case_margin(self):
        """plate = case outline = PCB outline grown by plate-outline.json `grow` (checked on the extreme vertices)."""
        p = pcbnew()
        grow = jload(os.path.join(KICAD, "plate-outline.json"))["grow"]

        def ext(b):
            v = [(mm(c.x), mm(c.y)) for d in b.GetDrawings() if d.GetLayer() == p.Edge_Cuts for c in (d.GetStart(), d.GetEnd())]
            return min(x for x, _ in v), min(y for _, y in v), max(x for x, _ in v), max(y for _, y in v)
        a, pl = ext(board()), ext(board("plate"))
        for got, want, sign in zip(pl, a, (-1, -1, 1, 1)):
            self.assertAlmostEqual(got, want + sign * grow, delta=0.1)


class Bom(unittest.TestCase):
    MECH = ("SW", "H", "PP", "TP")

    def setUp(self):
        self.rows = list(csv.DictReader(open(os.path.join(KICAD, "bom.csv"))))
        self.on_board = {f.GetReference() for f in board().GetFootprints()}

    def test_populated_rows_have_supplier_pn(self):
        bad = [r["value"] for r in self.rows if r["populate"].strip().lower() == "yes" and not r["supplier_pn"].strip()]
        self.assertEqual(bad, [])
        self.assertTrue(all(r["populate"].strip().lower() in ("yes", "dnp") for r in self.rows))

    def test_qty_and_unique_refs(self):
        refs = []
        for r in self.rows:
            rr = r["refs"].split()
            self.assertEqual(int(r["qty"]), len(rr), r["value"])
            refs += rr
        self.assertEqual([k for k, v in Counter(refs).items() if v > 1], [])

    def test_refs_match_the_board(self):
        refs = {x for r in self.rows for x in r["refs"].split()}
        self.assertEqual(sorted(refs - self.on_board), [], "in the BOM, not on the board")
        missing = [x for x in self.on_board - refs if x.rstrip("0123456789") not in self.MECH]
        self.assertEqual(sorted(missing), [], "on the board, not in the BOM")

    def test_footprint_names_match(self):
        fp = {f.GetReference(): str(f.GetFPID().GetLibItemName()) for f in board().GetFootprints()}
        for r in self.rows:
            for ref in r["refs"].split():
                self.assertEqual(fp[ref], r["footprint"], ref)


class KeyTable(unittest.TestCase):
    """libhmk-analog.json (read by the firmware's build.rs / keygen) vs the schematic pin map and layout."""

    def setUp(self):
        self.A = analog()
        self.m = self.A["mux"]

    def test_inputs_match_generate_py(self):
        g = py_assign(GEN, ["MUX_INPUT_PINS", "MUX_INPUT_ADC", "MUX_SELECT_PINS"])
        self.assertEqual(self.m["input"], [n.split("-")[0][1:] for _, n in g["MUX_INPUT_PINS"]])
        self.assertEqual(self.m["adc"], g["MUX_INPUT_ADC"])
        self.assertEqual(self.m["select"], [n[1:] for _, n in g["MUX_SELECT_PINS"]])
        self.assertEqual(self.A["bootloader_key"]["input"], g["MUX_INPUT_PINS"][0][1])

    def test_mcu_pad_nets_match_the_table(self):
        g = py_assign(GEN, ["MUX_INPUT_PINS", "MUX_SELECT_PINS"])
        mcu = [f for f in board().GetFootprints() if "LQFP-100" in str(f.GetFPID().GetLibItemName())]
        self.assertEqual(len(mcu), 1)
        nets = {p.GetNumber(): p.GetNetname() for p in mcu[0].Pads()}
        for i, (pad, _) in enumerate(g["MUX_INPUT_PINS"]):
            self.assertEqual(nets[pad], "MUX%d_OUT" % i)
        for i, (pad, _) in enumerate(g["MUX_SELECT_PINS"]):
            self.assertEqual(nets[pad], "MUX_S%d" % i)

    def test_matrix_covers_every_key_once(self):
        flat = [v for row in self.m["matrix"] for v in row if v]
        self.assertEqual(sorted(flat), list(range(1, len(layout()["keys"]) + 1)))
        self.assertEqual(len(self.m["matrix"]), len(self.m["input"]))
        self.assertTrue(all(len(r) == 8 for r in self.m["matrix"]))
        self.assertEqual(len(self.m["adc"]), len(self.m["input"]))

    def test_inputs_and_adc_are_unique(self):
        self.assertEqual(len(set(self.m["input"])), len(self.m["input"]))
        self.assertEqual(len(set(self.m["adc"])), len(self.m["adc"]))
        self.assertEqual(len(self.m["select"]), 3)

    def test_adc_load_is_balanced_4_3_3(self):
        n = Counter(a.split("_")[0] for a in self.m["adc"])
        self.assertEqual(sorted(n.values()), [3, 3, 4])

    def test_bootloader_key_is_mux0_channel0(self):
        bk = self.A["bootloader_key"]
        keys = layout()["keys"]
        self.assertEqual((bk["mux"], bk["channel"]), (0, 0))
        self.assertEqual(self.m["matrix"][0][0], 1 + [k["id"] for k in keys].index(bk["id"]))
        self.assertEqual(bk["id"], "R1C1")

    # SN74LV4051A: channel Y0..Y7 on package pins 13 14 15 12 1 5 2 4, common pin 3 (datasheet SCLS428K Table 4-1)
    Y_PINS = ["13", "14", "15", "12", "1", "5", "2", "4"]

    def _board_mux_pads(self):
        pads = {}
        for f in board().GetFootprints():
            if "SOIC-16" not in str(f.GetFPID().GetLibItemName()):
                continue
            nets = {p.GetNumber(): p.GetNetname() for p in f.Pads()}
            if re.fullmatch(r"MUX\d+_OUT", nets.get("3", "")):
                pads[int(nets["3"][3:].split("_")[0])] = nets
        self.assertEqual(sorted(pads), list(range(len(self.m["matrix"]))))
        return pads

    def _matrix_mismatches(self, order):
        pads = self._board_mux_pads()
        return [(mi, c, order[n - 1]["id"], pads[mi][self.Y_PINS[c]])
                for mi, row in enumerate(self.m["matrix"]) for c, n in enumerate(row)
                if pads[mi][self.Y_PINS[c]] != ("SENSE_" + order[n - 1]["id"] if n else "GND")]

    def test_matrix_matches_the_board_nets(self):
        """matrix[m][c] = key n: with n = index + 1 in generate.py's key order (sorted by row, x, y; the netlist.md key
        table), mux m channel c carries SENSE_<that key> on the board (0 = GND)."""
        order = sorted(layout()["keys"], key=lambda k: (k["row"], k["x"], k["y"]))
        self.assertEqual(self._matrix_mismatches(order), [])

    @unittest.expectedFailure
    def test_matrix_numbers_are_layout_json_order(self):
        """KNOWN BUG (reported, not fixed): firmware/common/keygen.rs reads key number n as layout.json file order,
        but generate.py writes n in its sorted order (row, x, y); the two differ for 10 keys (thumb row), so those
        sensors would be attributed to the wrong key.  Remove expectedFailure when the two agree."""
        self.assertEqual(self._matrix_mismatches(layout()["keys"]), [])


class CadParams(unittest.TestCase):
    """cad/params.json (written by cad/build.py) equals the defaults of cad/src/model.py."""

    def test_params_json_equals_model(self):
        need_cad_venv()
        code = ("import sys, json; sys.path.insert(0, %r); import model as M; "
                "print(json.dumps({k: getattr(M, k) for k in ('CASE_WALL','CASE_GAP','CASE_FLOOR_T','PLATE_T','PCB_T',"
                "'STANDOFF_HEIGHT','STANDOFF_LOW_H','STANDOFF_AF','SPACER_BORE','TAPE_T','TOP_SCREW_MODE','BOTTOM_SCREW_MODE',"
                "'PLATE_WINDOW')}))" % os.path.join(CAD, "src"))
        r = subprocess.run([CAD_PY, "-c", code], capture_output=True, text=True, timeout=120)
        self.assertEqual(r.returncode, 0, r.stderr)
        M = json.loads(r.stdout)
        P = jload(os.path.join(CAD, "params.json"))
        eq = self.assertAlmostEqual
        eq(P["case"]["wall"], M["CASE_WALL"]); eq(P["case"]["gap_pcb_to_wall"], M["CASE_GAP"])
        eq(P["case"]["floor"], M["CASE_FLOOR_T"]); eq(P["plate"]["thickness"], M["PLATE_T"])
        eq(P["pcb"]["thickness"], M["PCB_T"]); eq(P["standoff"]["lower_height"], M["STANDOFF_LOW_H"])
        eq(P["standoff"]["upper_height"], M["STANDOFF_HEIGHT"]); eq(P["standoff"]["across_flats"], M["STANDOFF_AF"])
        eq(P["standoff"]["upper_bore"], M["SPACER_BORE"]); eq(P["tape"]["thickness"], M["TAPE_T"])
        self.assertEqual(P["screws"]["top"]["mode"], M["TOP_SCREW_MODE"])
        self.assertEqual(P["screws"]["bottom"]["mode"], M["BOTTOM_SCREW_MODE"])
        self.assertEqual(M["PLATE_WINDOW"], py_assign(os.path.join(TOOLS, "plate.py"), ["CUTOUT"])["CUTOUT"])

    def test_params_json_standoff_count_and_height_stack(self):
        P = jload(os.path.join(CAD, "params.json"))
        n = len(py_assign(GEN, ["STANDOFFS"])["STANDOFFS"])
        self.assertEqual(P["standoff"]["count"], n)
        s = P["standoff"]
        self.assertAlmostEqual(s["floor_to_plate_underside"], s["lower_height"] + P["pcb"]["thickness"] + s["upper_height"], places=2)
        self.assertAlmostEqual(P["plate"]["underside_z"], s["upper_height"], places=2)
        self.assertAlmostEqual(P["plate"]["top_z"], P["plate"]["underside_z"] + P["plate"]["thickness"], places=2)
        self.assertGreaterEqual(P["tallest_bottom_part"]["clearance"], 0.0)

    def test_pcb_size_matches_outline(self):
        P = jload(os.path.join(CAD, "params.json"))
        p = pcbnew()
        xs, ys = [], []
        for d in board().GetDrawings():
            if d.GetLayer() == p.Edge_Cuts:
                bb, w = d.GetBoundingBox(), mm(d.GetWidth()) / 2
                xs += [mm(bb.GetLeft()) + w, mm(bb.GetRight()) - w]; ys += [mm(bb.GetTop()) + w, mm(bb.GetBottom()) - w]
        self.assertAlmostEqual(max(xs) - min(xs), P["pcb"]["size"][0], delta=0.02)
        self.assertAlmostEqual(max(ys) - min(ys), P["pcb"]["size"][1], delta=0.02)


if __name__ == "__main__":
    unittest.main()
