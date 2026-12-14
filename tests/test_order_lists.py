"""docs/order/*.csv are what pcb/tools/make_order_lists.py writes from pcb/kicad/bom.csv, and the XKB5858 latching button
(SW700, LCSC C780036) is counted exactly once: it is added by hand there because the board's bom.csv has no SW700 line."""
import csv
import os
import subprocess
import sys
import tempfile
import unittest

from common import KICAD, ROOT, TOOLS

ORDER = os.path.join(ROOT, "docs", "order")
SW700_PN = "C780036"


class OrderLists(unittest.TestCase):
    def test_bom_has_no_sw700_line(self):
        """If this fails, the board generator started to emit SW700 into bom.csv: remove the hand-added SW700 block in
        make_order_lists.py (else the quantity is doubled or the part number drifts), then regenerate docs/order."""
        with open(os.path.join(KICAD, "bom.csv"), newline="") as f:
            lines = [r for r in csv.DictReader(f) if "SW700" in r["refs"].replace(",", " ").split()]
        self.assertEqual(lines, [], "bom.csv has an SW700 line now: drop the hand-added SW700 row from make_order_lists.py")

    def test_lcsc_csv_is_reproducible_and_has_sw700_once(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = subprocess.run([sys.executable, os.path.join(TOOLS, "make_order_lists.py")], capture_output=True, text=True,
                                 env=dict(os.environ, STENO_ORDER_OUT=tmp))
            self.assertEqual(out.returncode, 0, out.stderr)
            self.assertNotIn("WARNING", out.stdout, out.stdout)
            for name in os.listdir(tmp):
                self.assertEqual(open(os.path.join(tmp, name)).read(), open(os.path.join(ORDER, name)).read(),
                                 f"docs/order/{name} is stale: run python3 pcb/tools/make_order_lists.py")
            rows = list(csv.reader(open(os.path.join(tmp, "lcsc.csv"))))[1:]
        sw = [r for r in rows if r[0] == SW700_PN]
        self.assertEqual(len(sw), 1)
        self.assertEqual(int(sw[0][1]), 5, "LCSC sells the XKB5858 in packs of 5 (one needed)")


if __name__ == "__main__":
    unittest.main()
