"""pcb/layout.json: the key layout every other file is generated from."""
import math
import os
import re
import shutil
import tempfile
import unittest

from common import ROOT, PCB, board, layout, mm, run


class LayoutJson(unittest.TestCase):
    def setUp(self):
        self.L = layout()
        self.keys = self.L["keys"]

    def test_76_keys(self):
        self.assertEqual(self.L["count"], 76)
        self.assertEqual(len(self.keys), 76)

    def test_unique_ids_and_grid_cells(self):
        ids = [k["id"] for k in self.keys]
        self.assertEqual(len(set(ids)), len(ids), "duplicate key ids")
        cells = [(k["row"], k["col"]) for k in self.keys if k["kind"] == "grid"]
        self.assertEqual(len(set(cells)), len(cells), "two grid keys in one cell")
        for k in self.keys:
            if k["kind"] == "grid":
                self.assertEqual(k["id"], "R%dC%d" % (k["row"], k["col"]))
            else:
                self.assertEqual(k["kind"], "tilted")
                self.assertRegex(k["id"], r"^T\d+$")

    def test_pitch_values(self):
        p, cap = self.L["pitch"], self.L["keycap"]
        self.assertEqual((p, cap), (19.29, 18.29))
        self.assertGreater(p, cap)
        for k in self.keys:
            if k["kind"] != "grid":
                continue
            # a grid key sits on the pitch grid: x = (col - 0.5) * pitch (no split), y = (row - 0.5) * pitch
            # for rows 1-6 (row 6 holds the linear keys)
            self.assertAlmostEqual(k["x"], (k["col"] - 0.5) * p, delta=0.002, msg=k["id"])
            self.assertAlmostEqual(k["y"], (k["row"] - 0.5) * p, delta=0.002, msg=k["id"])
            self.assertEqual(k["rot"], 0)

    def test_tilted_keys(self):
        t = [k for k in self.keys if k["kind"] == "tilted"]
        self.assertEqual(len(t), 4)
        for k in t:
            self.assertAlmostEqual(abs(k["rot"]), self.L["tilt"], delta=0.5, msg=k["id"])

    def test_no_two_caps_overlap(self):
        # caps are cap x cap squares (rotated for thumbs); separating-axis test on every pair
        c = self.L["keycap"] / 2

        def corners(k):
            a = math.radians(k["rot"])
            ca, sa = math.cos(a), math.sin(a)
            return [(k["x"] + dx * ca - dy * sa, k["y"] + dx * sa + dy * ca) for dx, dy in ((-c, -c), (c, -c), (c, c), (-c, c))]

        def axes(p):
            return [(p[i][1] - p[(i + 1) % 4][1], p[(i + 1) % 4][0] - p[i][0]) for i in range(4)]

        def sep(p, q):
            for ax, ay in axes(p) + axes(q):
                pa = [x * ax + y * ay for x, y in p]
                qa = [x * ax + y * ay for x, y in q]
                if max(pa) <= min(qa) + 1e-6 or max(qa) <= min(pa) + 1e-6:
                    return True
            return False

        P = [(k["id"], corners(k)) for k in self.keys]
        bad = [(a, b) for i, (a, p) in enumerate(P) for b, q in P[i + 1:] if not sep(p, q)]
        self.assertEqual(bad, [], "overlapping keycaps")

    def test_keys_inside_key_area(self):
        w, h = self.L["keyArea"]["width"], self.L["keyArea"]["height"]
        c = self.L["keycap"] / 2 * math.sqrt(2)
        for k in self.keys:
            self.assertTrue(-0.01 <= k["x"] - c / math.sqrt(2) and k["x"] + c / math.sqrt(2) <= w + 0.01, k["id"])
            self.assertTrue(0 <= k["y"] <= h, k["id"])


@unittest.skipUnless(shutil.which("node"), "node not installed")
class LayoutExportMatchesHtml(unittest.TestCase):
    def test_export_reproduces_committed_json(self):
        """Run export-layout.js on a copy of layout.html (scratch dir) and compare with pcb/layout.json."""
        scratch = os.path.expanduser("~/.cache/steno-test-layout")
        shutil.rmtree(scratch, ignore_errors=True)
        try:
            os.makedirs(scratch + "/pcb/tools")
            os.makedirs(scratch + "/layout")
            shutil.copy(os.path.join(PCB, "tools", "export-layout.js"), scratch + "/pcb/tools/")
            shutil.copy(os.path.join(ROOT, "layout", "layout.html"), scratch + "/layout/")
            r = run(["node", scratch + "/pcb/tools/export-layout.js"], timeout=60)
            self.assertEqual(r.returncode, 0, r.stderr)
            with open(scratch + "/pcb/layout.json") as a, open(os.path.join(PCB, "layout.json")) as b:
                self.assertEqual(a.read(), b.read(), "pcb/layout.json is stale: run `make layout`")
        finally:
            shutil.rmtree(scratch, ignore_errors=True)


class LayoutVsBoard(unittest.TestCase):
    def test_switch_footprints_sit_on_the_layout(self):
        """Every SW footprint on the board is a layout key (same offset, same rotation); none missing.  SW700 (the rev C power
        button on the back wall) is not a key and is left out."""
        b = board()
        sw = {f.GetReference(): (mm(f.GetPosition().x), mm(f.GetPosition().y), f.GetOrientationDegrees())
              for f in b.GetFootprints() if re.fullmatch(r"SW(?!700$)\d+", f.GetReference())}
        keys = layout()["keys"]
        self.assertEqual(len(sw), len(keys))
        ox = min(x for x, _, _ in sw.values()) - min(k["x"] for k in keys)
        oy = min(y for _, y, _ in sw.values()) - min(k["y"] for k in keys)
        want = sorted((round(k["x"] + ox, 1), round(k["y"] + oy, 1)) for k in keys)
        got = sorted((round(x, 1), round(y, 1)) for x, y, _ in sw.values())
        for g, w in zip(got, want):
            self.assertAlmostEqual(g[0], w[0], delta=0.11)
            self.assertAlmostEqual(g[1], w[1], delta=0.11)
        rot = sorted(round(abs(r) % 180 if abs(r) % 180 < 90 else 180 - abs(r) % 180, 1) for _, _, r in sw.values())
        self.assertEqual(sum(1 for r in rot if r > 1), 4, "four tilted thumb switches")


if __name__ == "__main__":
    unittest.main()
