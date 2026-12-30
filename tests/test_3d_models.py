"""3D models of the board for KiCad's viewer: every model a footprint points at exists, the files carry colours, the heights are the CAD's, the
showcase copy (keyboard as built) has its three extra footprints and leaves the real board alone."""
import os
import re
import subprocess
import sys
import tempfile
import unittest

from common import KICAD, ROOT, TOOLS, pcbnew
from test_fab_spec import need_kicad_cli

MODELS = os.path.join(KICAD, "3d")
BOARD = os.path.join(KICAD, "steno.kicad_pcb")


def models_in(board):
    return set(re.findall(r'\(model "\$\{KIPRJMOD\}/3d/([^"]+)"', open(board).read()))


class Models(unittest.TestCase):
    def test_every_project_model_the_board_points_at_exists(self):
        used = models_in(BOARD)
        self.assertEqual(used, {"gateron-lp-jade.step", "stem.step", "cap.step", "standoff-m2.step",
                                "wson-8-8x6.step", "e73-2g4m08s1c.step", "ph-s2b-sm.step",
                                "xkb5858-z-f.step"})          # rev C: radio module, cell connector, power switch (project models); U401, the W25Q01JV: KiCad ships no WSON-8 8 x 6 model (tools/part_models.py)
        for f in used:
            self.assertGreater(os.path.getsize(os.path.join(MODELS, f)), 10000, f)

    def test_every_switch_has_its_housing_stem_and_cap_and_every_standoff_its_model(self):
        b = open(BOARD).read()
        sw = len(re.findall(r'\(footprint "steno_fp:SW_PLACEHOLDER_GateronLP_Magnetic"', b))
        self.assertEqual(sw, 76)
        for m in ("gateron-lp-jade.step", "stem.step", "cap.step"):
            self.assertEqual(b.count("3d/" + m), sw, m)
        self.assertEqual(b.count("3d/standoff-m2.step"), 22)

    def test_the_files_carry_colours(self):
        for f in sorted(os.listdir(MODELS)):
            if f.endswith(".step"):
                self.assertIn("COLOUR_RGB", open(os.path.join(MODELS, f)).read(), f + " has no colour: KiCad would draw it plain grey")

    def test_stem_and_cap_heights_are_the_cads(self):
        def zs(name):
            pts = re.findall(r"CARTESIAN_POINT\('[^']*',\(([-0-9.eE+]+),([-0-9.eE+]+),([-0-9.eE+]+)\)\)", open(os.path.join(MODELS, name)).read())
            return [float(z) for _, _, z in pts]

        def has(name, v):
            return any(abs(z - v) < 0.02 for z in zs(name))
        # a STEP keeps the placement (where the part sits) apart from its geometry (how tall it is): the cap sits at cap_bot and is 3.8 tall,
        # the stem sits at sw_top and is 6.1 tall.  The levels are the CAD's (cad/params.json): 11.75 and 8.15 with the plate 3.60 above the PCB
        # as built (9.45 and 5.85 with the drawing's 1.30)
        import json
        lv = json.load(open(os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "cad", "params.json")))["z_levels"]
        self.assertTrue(has("cap.step", lv["cap_bot"]) and has("cap.step", 3.8))
        self.assertTrue(has("stem.step", lv["sw_top"]) and has("stem.step", 6.1))


class Showcase(unittest.TestCase):
    def test_the_showcase_copy_has_plate_case_and_hardware_and_the_real_board_is_untouched(self):
        need_kicad_cli()
        before = open(BOARD, "rb").read()
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as t:
            out = os.path.join(t, "show.kicad_pcb")
            r = subprocess.run([sys.executable, "-I", os.path.join(TOOLS, "showcase.py"), "--out", out], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stderr[-400:])
            txt = open(out).read()
            for ref in ("PLATE", "CASE", "HARDWARE"):
                self.assertIn('"steno_fp:SHOWCASE_%s"' % ref, txt)
            self.assertEqual(models_in(out) & {"standoff-m2.step"}, set(), "the standoffs' own models are replaced by the hardware model")
            self.assertGreaterEqual(txt.count("exclude_from_bom"), 3)       # the three added footprints are left out of the BOM
        subprocess.run(["git", "checkout", "--", os.path.join(KICAD, "steno.kicad_pro")], cwd=ROOT, capture_output=True)
        self.assertEqual(open(BOARD, "rb").read(), before)


if __name__ == "__main__":
    unittest.main()
