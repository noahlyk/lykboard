#!/usr/bin/env python3
"""A STEP assembly with some keys pressed: caps and stems moved down along Z by a fraction of the switch travel.

    ~/.cache/steno-cad-venv/bin/python cad/src/press.py [--keys R2C3,T1,...|all] [--fraction 1.0] [--out FILE.step]
    (or: make press KEYS=R2C3,T1 FRACTION=0.5)

KEYS are layout ids (R1C1 ... R6C13, T1 ... T4); default all.  FRACTION 0 = key up, 1 = bottom-out (SW_TRAVEL, 3.5 mm).
Output default cad/out/press.step (git-ignored); build.py also writes the committed cad/step/steno-board-assembly-pressed.step
(every key at bottom-out).  The normal assembly already keeps every cap and stem as its own movable component, so any CAD
program can drag one along Z by hand; this tool just does it for you at exact depths."""
import argparse, os, sys, types
SRC = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, SRC)
import model as M


def pressed(m, keys=None, fraction=1.0):
    """a copy of the model's part list with the caps and stems of `keys` (None = all) moved down by fraction * travel"""
    from build123d import Location
    ids = [k["id"] for k in m.keys]
    want = set(ids) if keys is None else set(keys)
    unknown = want - set(ids)
    assert not unknown, "unknown key ids: %s" % ", ".join(sorted(unknown))
    dz = -M.SW_TRAVEL * fraction
    parts = []
    for p in m.parts:
        if p["group"] in ("cap", "stem") and p["locs"] is not None:
            p = dict(p, locs=[Location((0, 0, dz)) * loc if ids[i] in want else loc for i, loc in enumerate(p["locs"])])
        parts.append(p)
    return types.SimpleNamespace(parts=parts)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--keys", default="all")
    ap.add_argument("--fraction", type=float, default=1.0)
    ap.add_argument("--out", default=os.path.join(os.path.dirname(SRC), "out", "press.step"))
    a = ap.parse_args()
    assert 0.0 <= a.fraction <= 1.0, "--fraction is 0 (up) to 1 (bottom-out)"
    import stepasm
    from build import extract
    extract()
    m = M.Model().build()
    keys = None if a.keys == "all" else [k.strip() for k in a.keys.split(",") if k.strip()]
    os.makedirs(os.path.dirname(a.out), exist_ok=True)
    stepasm.write_assembly(pressed(m, keys, a.fraction), a.out, name="steno-board (keys pressed %.0f%%)" % (a.fraction * 100))
    stepasm.fix_timestamp(a.out)
    print("wrote %s: %s at %.2f mm of %.1f mm travel" % (a.out, "all keys" if keys is None else ", ".join(keys), a.fraction * M.SW_TRAVEL, M.SW_TRAVEL))


if __name__ == "__main__":
    main()
