#!/usr/bin/env python3
"""Regenerate the whole CAD from the KiCad files:

    ~/.cache/steno-cad-venv/bin/python cad/build.py [--no-renders]      (or: make cad)

1. extract.py (system python3 with KiCad's pcbnew) -> cad/out/board.json
   kicad-cli pcb export step --board-only (PCB and plate) -> cad/out/kicad-*.step
2. model.py builds every part (parameters at its top)
3. writes cad/step/*.step, cad/stl/*.stl, cad/renders/*.png, cad/out/summary.json
Run cad/check.py afterwards (make cad does both).
"""
import json, os, shutil, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
OUT = os.path.join(HERE, "out")
KICAD = os.path.join(ROOT, "pcb", "kicad")
SYS_PY = os.environ.get("KICAD_PYTHON", "/usr/bin/python3")      # needs `import pcbnew`


def run(cmd):
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit("FAILED: %s\n%s%s" % (" ".join(cmd), r.stdout[-2000:], r.stderr[-2000:]))
    return r.stdout


def extract():
    os.makedirs(OUT, exist_ok=True)
    print(run([SYS_PY, os.path.join(HERE, "extract.py"), os.path.join(OUT, "board.json")]).strip())
    for key, f in (("pcb", "steno.kicad_pcb"), ("plate", "plate.kicad_pcb")):
        run(["kicad-cli", "pcb", "export", "step", "--board-only", "-f", "-o",
             os.path.join(OUT, "kicad-%s.step" % key), os.path.join(KICAD, f)])
    for lck in os.listdir(KICAD):                    # pcbnew leaves lock files behind
        if lck.endswith(".lck"):
            os.remove(os.path.join(KICAD, lck))


def main():
    t0 = time.time()
    extract()
    import model as M
    import render, stepasm
    from build123d import export_step, export_stl
    m = M.Model().build()
    print("model built (%.1f s)" % (time.time() - t0))
    for d in ("step", "stl", "renders"):
        os.makedirs(os.path.join(HERE, d), exist_ok=True)
    step = lambda n: os.path.join(HERE, "step", n)       # noqa: E731
    stl = lambda n: os.path.join(HERE, "stl", n)         # noqa: E731
    stepasm.write_assembly(m, step("steno-board-assembly.step"))
    for name, shp in (("pcb", m.pcb), ("plate", m.plate), ("case", m.case), ("case-left", m.case_left),
                      ("case-right", m.case_right)):
        shp.label = name
        export_step(shp, step(name + ".step"))
    for name, shp in (("case", m.case), ("case-left", m.case_left), ("case-right", m.case_right)):
        export_stl(shp, stl(name + ".stl"), tolerance=0.02, angular_tolerance=0.2)
    print("STEP / STL written (%.1f s)" % (time.time() - t0))

    if "--no-renders" not in sys.argv:
        R = os.path.join(HERE, "renders")
        everything = [g for g in {p["group"] for p in m.parts}]
        top = render.scene(m, [g for g in everything if g not in ("foot",)])
        n = render.draw(top, os.path.join(R, "top.png"), 90, -90,
                        "Top view: F5 caps on 19.29 mm pitch, plate, case (colours for legibility; the board is black)")
        render.draw(render.scene(m), os.path.join(R, "front-three-quarter.png"), 28, -62,
                    "Front three-quarter view")
        u = m.usb
        render.draw(render.scene(m), os.path.join(R, "back-usb.png"), 12, 90,
                    "Back, USB-C opening (centred on the connector at X %.2f)" % u["X"])
        # close-up of the opening: camera behind (+Y), so screen x runs towards -X
        render.draw(render.scene(m, [g for g in everything if g not in ("cap", "switch", "stem")]),
                    os.path.join(R, "back-usb-closeup.png"), 8, 90,
                    "USB-C opening close-up (%.1f x %.1f mm, R %.1f)" % (M.USB_CUTOUT_W, M.USB_CUTOUT_H, M.USB_CUTOUT_R),
                    focus=((u["X"], u["Y_mouth"], u["Zc"]), 26, 13), size=(12, 6.5))
        offs = {"foot": -30, "screw_bottom": -18, "case": 0, "part": 16, "usb": 16, "pcb": 16, "standoff": 30,
                "plate": 42, "switch": 56, "stem": 56, "screw_top": 52, "cap": 80}
        layers = []                       # bottom to top: the painter draws whole layers in this order
        for li, g in enumerate(("foot", "screw_bottom", "case", "part", "usb", "pcb", "standoff", "plate", "screw_top",
                                "switch", "stem", "cap")):
            if g == "case":
                its = render.scene(m, ["none"], extra=[(m.case_left, render.RENDER_COLORS["case_left"], 0),
                                                       (m.case_right, render.RENDER_COLORS["case_right"], 0)])
            else:
                its = render.scene(m, [g], offs)
            layers += [(v, f, c, li) for v, f, c in its]
        render.draw(layers, os.path.join(R, "exploded.png"), 24, -58,
                    "Exploded: feet, bottom screws, case (2 halves, lap joint), PCB + bottom parts, standoffs, plate, "
                    "switches, top screws, caps", layered=True)
        key, hole = render.section(m, os.path.join(R, "section.png"))
        print("renders written (%d triangles in the top view; section key %s / %s) (%.1f s)" % (n, key, hole, time.time() - t0))

    s = m.summary()
    json.dump(s, open(os.path.join(OUT, "summary.json"), "w"), indent=1, default=str)
    sizes = []
    for d in ("step", "stl", "renders"):
        for f in sorted(os.listdir(os.path.join(HERE, d))):
            sizes.append((d + "/" + f, os.path.getsize(os.path.join(HERE, d, f))))
    for f, b in sizes:
        print("  cad/%-38s %7.2f MB" % (f, b / 1e6))
    print("  total %.1f MB; case %.2f x %.2f x %.2f mm; overall height %.2f mm (%.2f without feet)  (%.1f s)" % (
        sum(b for _, b in sizes) / 1e6, *s["case_size"], s["overall_height"], s["height_no_feet"], time.time() - t0))
    shutil.rmtree(os.path.join(HERE, "__pycache__"), ignore_errors=True)


if __name__ == "__main__":
    main()
