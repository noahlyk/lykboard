"""Part lookup: pcb/kicad/parts.csv, docs/parts-index.md and the LCSC / MPN / Description fields on the schematic symbols
(pcb/tools/parts_index.py), and the command line lookup (pcb/tools/part.py)."""
import csv
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

from common import KICAD, ROOT, TOOLS

sys.path.insert(0, TOOLS)
import parts_index  # noqa: E402


def run(script, *args):
    return subprocess.run([sys.executable, os.path.join(TOOLS, script), *args], capture_output=True, text=True)


class PartsIndex(unittest.TestCase):
    def test_generated_files_are_current(self):
        out = run("parts_index.py", "--check")
        self.assertEqual(out.returncode, 0, out.stdout + out.stderr)

    def test_every_bom_reference_has_a_row(self):
        bom = []
        for d in csv.DictReader(open(os.path.join(KICAD, "bom.csv"), newline="", encoding="utf-8")):
            bom += parts_index.expand(d["refs"])
        rows = list(csv.DictReader(open(os.path.join(KICAD, "parts.csv"), newline="", encoding="utf-8")))
        self.assertTrue(set(bom) <= {r["ref"] for r in rows})
        self.assertEqual(len({r["ref"] for r in rows}), len(rows), "a reference twice")

    def test_every_footprint_on_the_board_has_a_row(self):
        text = open(os.path.join(KICAD, "steno.kicad_pcb"), encoding="utf-8").read()
        board = set(re.findall(r'^\t\t\(property "Reference" "([^"]+)"', text, re.M))
        rows = {r["ref"]: r for r in csv.DictReader(open(os.path.join(KICAD, "parts.csv"), newline="", encoding="utf-8"))}
        self.assertEqual(board - set(rows), set())
        self.assertEqual(rows["SW700"]["lcsc"], "C780036")
        self.assertEqual(rows["TP2"]["note"], "+3V3")

    def test_c151296_is_the_tvs_diode_in_bag_a(self):
        rows = {r["ref"]: r for r in csv.DictReader(open(os.path.join(KICAD, "parts.csv"), newline="", encoding="utf-8"))}
        d = rows["D300"]
        self.assertEqual((d["lcsc"], d["mpn"], d["group"]), ("C151296", "SMF5.0A", "A"))
        self.assertTrue(d["pins"].startswith("1 VBUS"), d["pins"])
        self.assertIn("C151296", d["link"])

    def test_mouser_parts_are_not_given_an_lcsc_number(self):
        rows = {r["ref"]: r for r in csv.DictReader(open(os.path.join(KICAD, "parts.csv"), newline="", encoding="utf-8"))}
        for ref, pn in (("U300", "511-STM32F723VET6"), ("J1", "640-USB4105-GF-A-060"), ("U304", "512-FSUSB42MUX")):
            self.assertEqual(rows[ref]["lcsc"], "", ref)
            self.assertEqual(rows[ref]["mouser_pn"], pn, ref)

    def test_schematic_symbols_carry_the_fields(self):
        text = open(os.path.join(KICAD, "steno.kicad_sch"), encoding="utf-8").read()
        i = text.index('(property "Reference" "D300"')
        block = text[i:text.index("(instances", i)]
        self.assertIn('(property "LCSC" "C151296"', block)
        self.assertIn('(property "MPN" "SMF5.0A"', block)
        self.assertIn('(property "Datasheet" "https://www.lcsc.com/product-detail/C151296.html"', block)
        refs = re.findall(r'^\(property "Reference" "([A-Za-z]+\d+)"', text, re.M)
        self.assertEqual(len(re.findall(r'^\(property "LCSC" ', text, re.M)), len(refs))

    def test_footprints_carry_the_fields(self):
        text = open(os.path.join(KICAD, "steno.kicad_pcb"), encoding="utf-8").read()
        i = text.index('(property "Reference" "D300"')
        block = text[i:text.index("\n\t)\n", i)]
        self.assertIn('(property "LCSC" "C151296"', block)
        self.assertIn('(property "MPN" "SMF5.0A"', block)
        self.assertIn('(property "Datasheet" "https://www.lcsc.com/product-detail/C151296.html"', block)
        refs = re.findall(r'^\t\t\(property "Reference" "[^"]+"', text, re.M)
        self.assertEqual(len(re.findall(r'^\t\t\(property "LCSC" ', text, re.M)), len(refs))

    def test_annotating_the_board_twice_changes_nothing(self):
        with tempfile.TemporaryDirectory() as t:
            copy = os.path.join(t, "steno.kicad_pcb")
            shutil.copy(os.path.join(KICAD, "steno.kicad_pcb"), copy)
            before = open(copy, encoding="utf-8").read()
            parts_index.annotate_pcb(copy)
            parts_index.annotate_pcb(copy)
            self.assertEqual(open(copy, encoding="utf-8").read(), before)

    def test_annotating_twice_changes_nothing(self):
        with tempfile.TemporaryDirectory() as t:
            copy = os.path.join(t, "steno.kicad_sch")
            shutil.copy(os.path.join(KICAD, "steno.kicad_sch"), copy)
            before = open(copy, encoding="utf-8").read()
            parts_index.annotate_schematic(copy)
            parts_index.annotate_schematic(copy)
            self.assertEqual(open(copy, encoding="utf-8").read(), before)

    def test_command_line_lookup(self):
        for query in ("C151296", "d300", "SMF5.0A"):
            out = run("part.py", query)
            self.assertEqual(out.returncode, 0, out.stdout + out.stderr)
            self.assertIn("D300", out.stdout, query)
            self.assertIn("1 VBUS, 2 GND", out.stdout, query)
        self.assertNotEqual(run("part.py", "C99999999").returncode, 0)
        typo = run("part.py", "BLM21A6601SN1D")
        self.assertIn("did you mean BLM21AG601SN1D", typo.stdout)


if __name__ == "__main__":
    unittest.main()
