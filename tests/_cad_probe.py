"""Run with the CAD venv python (build123d): proves cad/src/check.py's overlap logic catches a deliberate
interference and does not flag mere contact.  Prints one JSON object; exit 0 always (the test judges it)."""
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "cad", "src"))
import check as C                                         # noqa: E402  (main() is guarded; importing runs nothing)
from build123d import Box, Cylinder, Location             # noqa: E402

plate = Box(20, 20, 2)                                    # a 2 mm plate, Z -1..1
res = {}
overlap = Box(10, 10, 4).moved(Location((0, 0, 2)))       # sinks 1 mm into the plate: deliberate interference
res["overlap_bb"] = C.bb_overlap(plate.bounding_box(), overlap.bounding_box())
res["overlap_vol"] = C.inter_vol(plate, overlap)          # 10 x 10 x 1 = 100
touch = Box(10, 10, 4).moved(Location((0, 0, 3)))         # sits exactly on top: contact only
res["touch_vol"] = C.inter_vol(plate, touch)
far = Box(10, 10, 4).moved(Location((0, 0, 10)))
res["far_bb"] = C.bb_overlap(plate.bounding_box(), far.bounding_box())
# a pin through a plate: collides without a hole, clean with a clearance hole
pin = Cylinder(1.0, 6)
res["pin_no_hole_vol"] = C.inter_vol(plate, pin)
drilled = plate - Cylinder(1.1, 10)
res["pin_in_hole_vol"] = C.inter_vol(drilled, pin)
res["vol_eps"] = C.VOL_EPS
res["allowed_pairs"] = len(C.ALLOWED)
print(json.dumps(res))
