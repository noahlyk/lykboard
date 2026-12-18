"""docs/solder-groups.md is what pcb/tools/make_solder_groups.py writes, and docs/order/mouser-map.csv has a row for every
LCSC C number in docs/order/lcsc.csv (so a new order line cannot show up in the sorting list without MPN and Mouser info)."""
import csv
import os
import subprocess
import sys
import tempfile
import unittest

from common import ROOT, TOOLS

ORDER = os.path.join(ROOT, "docs", "order")
MATCHES = {"exact", "equivalent", "not-found"}


class SolderGroups(unittest.TestCase):
    def test_solder_groups_is_reproducible(self):
        with tempfile.TemporaryDirectory() as tmp:
            out_path = os.path.join(tmp, "solder-groups.md")
            out = subprocess.run([sys.executable, os.path.join(TOOLS, "make_solder_groups.py")], capture_output=True, text=True,
                                 env=dict(os.environ, STENO_GROUPS_OUT=out_path))
            self.assertEqual(out.returncode, 0, out.stderr)
            self.assertIn("BOM mismatches: []", out.stdout, out.stdout)
            self.assertEqual(open(out_path).read(), open(os.path.join(ROOT, "docs", "solder-groups.md")).read(),
                             "docs/solder-groups.md is stale: run python3 pcb/tools/make_solder_groups.py")

    def test_every_lcsc_line_has_a_mouser_map_row(self):
        lcsc = [r["LCSC Part Number"] for r in csv.DictReader(open(os.path.join(ORDER, "lcsc.csv"), newline=""))]
        rows = list(csv.DictReader(open(os.path.join(ORDER, "mouser-map.csv"), newline="")))
        mapped = [r["lcsc"] for r in rows]
        self.assertEqual(sorted(set(lcsc) - set(mapped)), [], "lcsc.csv lines missing from mouser-map.csv")
        self.assertEqual(sorted(set(mapped) - set(lcsc)), [], "mouser-map.csv rows that are not in lcsc.csv")
        self.assertEqual(len(mapped), len(set(mapped)), "duplicate rows in mouser-map.csv")
        for r in rows:
            self.assertIn(r["match"], MATCHES, r["lcsc"])
            self.assertTrue(r["mpn"], f"{r['lcsc']} has no MPN")
            if r["match"] == "not-found":
                self.assertEqual(r["mouser_pn"], "", f"{r['lcsc']}: not-found must not carry a Mouser number")


if __name__ == "__main__":
    unittest.main()
