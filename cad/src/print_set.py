"""fab/print-6mm: the printable parts of the default (6 mm) case, turned into print orientation.  Run after `make cad`:
    ~/.cache/steno-cad-venv/bin/python cad/src/print_set.py
Rewrites only what model.py drives here: the case (one piece and halves, floor down as modelled), the three button caps (key block down,
face up) and the upper spacer plate (30 rings, 22 needed).  The latch parts and the dongle shell in fab/print-6mm are copied by hand from cad/stl and
cad/receiver/slim when they change (they have not since 2026-12-28).  Every STL is checked: closed mesh."""
import os, shutil, sys

from build123d import Axis, Location, export_stl, import_step

SRC = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, SRC)
import model as M                     # noqa: E402
from build import stl_closed          # noqa: E402

CAD = os.path.dirname(SRC)
OUT = os.path.join(os.path.dirname(CAD), "fab", "print-6mm")


def main():
    assert not M.DONGLE8, "the print set is the default case"
    for sub in ("one-piece", "two-half", "parts"):
        os.makedirs(os.path.join(OUT, sub), exist_ok=True)
    done = []
    for name, sub in (("case", "one-piece"), ("case-left", "two-half"), ("case-right", "two-half")):
        for ext in ("stl", "step"):
            shutil.copyfile(os.path.join(CAD, ext, name + "." + ext), os.path.join(OUT, sub, name + "." + ext))
        done.append(os.path.join(OUT, sub, name + ".stl"))
    for src, dst in (("button-cap", "button-cap"), ("button-cap-socket-plus0.1", "button-cap-plus0.1"), ("button-cap-socket-plus0.2", "button-cap-plus0.2")):
        cap = import_step(os.path.join(CAD, "step", src + ".step")).rotate(Axis.X, 90)       # the button axis (+Y = the face) -> +Z: key block on the bed
        bb = cap.bounding_box()
        cap = cap.moved(Location((-(bb.min.X + bb.max.X) / 2, -(bb.min.Y + bb.max.Y) / 2, -bb.min.Z)))
        p = os.path.join(OUT, "parts", dst + ".stl")
        export_stl(cap, p, tolerance=0.01, angular_tolerance=0.1)
        done.append(p)
        print("%s: %.2f x %.2f x %.2f" % (dst, cap.bounding_box().size.X, cap.bounding_box().size.Y, cap.bounding_box().size.Z))
    sp = "spacer-%.2f-plate.stl" % M.STANDOFF_HEIGHT
    for old in os.listdir(os.path.join(OUT, "parts")):
        if old.startswith("spacer-") and old != sp:
            os.remove(os.path.join(OUT, "parts", old))
    shutil.copyfile(os.path.join(CAD, "stl", sp), os.path.join(OUT, "parts", sp))
    done.append(os.path.join(OUT, "parts", sp))
    bad = [p for p in done if not stl_closed(p)]
    print("%d files written to fab/print-6mm, %d not closed %s" % (len(done), len(bad), bad))
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
