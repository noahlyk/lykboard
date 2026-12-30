#!/usr/bin/env python3
"""Regenerate the whole CAD from the KiCad files:

    ~/.cache/steno-cad-venv/bin/python cad/src/build.py [--no-renders]      (or: make cad)

1. extract.py (system python3 with KiCad's pcbnew) -> cad/out/board.json
   kicad-cli pcb export step --board-only (PCB and plate) -> cad/out/kicad-*.step
2. model.py builds every part (parameters at its top)
3. writes cad/step/*.step, cad/stl/*.stl, cad/renders/*.png, cad/out/summary.json
Run cad/src/check.py afterwards (make cad does both).
"""
import hashlib, json, os, shutil, subprocess, sys, time

SRC = os.path.dirname(os.path.abspath(__file__))
HERE = os.path.dirname(SRC)                      # cad/ (params.json, step/, stl/, renders/, out/)
ROOT = os.path.dirname(HERE)
sys.path.insert(0, SRC)
import model as M                                  # noqa: E402

OUT = M.OUT
OUTPUT = M.OUTPUT                                  # cad/ (slim, the default) or cad/out/dongle8/
PCB_KICAD = os.path.join(ROOT, "pcb", "kicad")
KICAD = os.path.join(OUT, "pcb-snapshot")          # private copy: pcb/kicad is regenerated now and then, and pcbnew writes lock files
SYS_PY = os.environ.get("KICAD_PYTHON", "/usr/bin/python3")      # needs `import pcbnew`


def run(cmd):
    r = subprocess.run(cmd, capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit("FAILED: %s\n%s%s" % (" ".join(cmd), r.stdout[-2000:], r.stderr[-2000:]))
    return r.stdout


SNAPSHOT_FILES = ("steno.kicad_pcb", "plate.kicad_pcb", "plate-outline.json", "fp-lib-table", "sym-lib-table")


def snapshot():
    """copy what the CAD reads out of pcb/ (read-only there) so one run sees one consistent state"""
    shutil.rmtree(KICAD, ignore_errors=True)
    os.makedirs(KICAD)
    for f in SNAPSHOT_FILES:
        shutil.copy2(os.path.join(PCB_KICAD, f), KICAD)
    shutil.copytree(os.path.join(PCB_KICAD, "steno_fp.pretty"), os.path.join(KICAD, "steno_fp.pretty"))
    shutil.copytree(os.path.join(PCB_KICAD, "3d"), os.path.join(KICAD, "3d"))                  # the switch / standoff models (${KIPRJMOD}/3d)
    shutil.copy2(os.path.join(ROOT, "pcb", "layout.json"), os.path.join(KICAD, "layout.json"))
    os.environ["STENO_KICAD_DIR"] = KICAD
    os.environ["STENO_LAYOUT_JSON"] = os.path.join(KICAD, "layout.json")


def extract():
    os.makedirs(OUT, exist_ok=True)
    snapshot()
    print(run([SYS_PY, os.path.join(SRC, "extract.py"), os.path.join(OUT, "board.json")]).strip())
    for key, f in (("pcb", "steno.kicad_pcb"), ("plate", "plate.kicad_pcb")):
        run(["kicad-cli", "pcb", "export", "step", "--board-only", "-f", "-o",
             os.path.join(OUT, "kicad-%s.step" % key), os.path.join(KICAD, f)])
    # the whole board with KiCad's real 3D models (the CAD swaps them in for the box stand-ins of the underside parts)
    lib = os.environ.get("KICAD10_3DMODEL_DIR") or os.path.expanduser("~/.local/share/steno-3dmodels")
    if not os.path.isdir("/usr/share/kicad/3dmodels"):
        run([os.path.join(ROOT, "pcb", "tools", "fetch_3d_models.sh"), lib])                  # no-op when already there
        os.environ["KICAD10_3DMODEL_DIR"] = lib
    run(["kicad-cli", "pcb", "export", "step", "--subst-models", "--no-dnp", "-f", "-o", os.path.join(OUT, "kicad-full.step"),
         os.path.join(KICAD, "steno.kicad_pcb")])
    shutil.rmtree(KICAD, ignore_errors=True)         # snapshot served its purpose; board.json holds everything


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def pcb_source(m):
    """proof that the CAD of the keyboard board comes from the CURRENT pcb/kicad files: SHA-256 of the KiCad board / plate / outline as they were
    when this build read them (the snapshot hashes extract.py stored in board.json), the footprint counts, the parts the model made of them, and the
    SHA-256 of the STEP files written now.  check.py recomputes the hashes of the files on disk and FAILs on any difference (stale model)."""
    src = m.data["source"]
    parts = [p for p in m.parts if p["group"] in ("part", "usb")]
    n_b = sum(len(p["locs"]) if p.get("locs") else 1 for p in parts if p["group"] == "part")
    return {"files": src["files"], "footprints": src["footprints"], "bottom_footprints_modelled": n_b + 1,   # + J1
            "rev_c_refs": list(__import__("wireless").REV_C_REFS), "holes": len(m.holes), "switches": len(m.keys),
            "dongle_pcb_sha256": sha256(os.path.join(ROOT, "pcb", "receiver", "receiver.kicad_pcb")) if M.DONGLE8 else None,
            "step_sha256": {n: sha256(os.path.join(OUTPUT, "step", n)) for n in ("pcb.step", "plate.step", "lykboard-assembly.step")}}


def params(m):
    """the numbers a native CAD rebuild (SolidCraft) needs, in the CAD frame (Z 0 = PCB top, mm)"""
    r = lambda v: round(v, 3)       # noqa: E731
    L = m.L
    cx0, cy0, cx1, cy1 = m.case_box
    heights = sorted(((h, n) for n, h in m.bottom_heights.items()), reverse=True)
    return {
        "note": "generated by cad/src/build.py from cad/src/model.py and pcb/kicad; do not edit by hand; mm; Z 0 = PCB top face",
        "variant": M.CASE_VARIANT,
        "floor_pockets": {"SW700": M.SW_POCKET, "J700": M.CONN_POCKET, "cell": M.BATT_POCKET},
        "case": {"wall": M.CASE_WALL, "gap_pcb_to_wall": M.CASE_GAP, "outer_grow_from_pcb": M.CASE_GAP + M.CASE_WALL,
                 "floor": M.CASE_FLOOR_T, "outline": "pcb/kicad/plate-outline.json (key-area mm, true arcs); plate has the same outline",
                 "bottom_edge_radius": M.CASE_BOTTOM_EDGE_R, "size": [r(cx1 - cx0), r(cy1 - cy0), r(L["wall_top"] - L["floor_bot"])],
                 "wall_top_z": r(L["wall_top"]), "floor_top_z": r(L["floor_top"]), "floor_bottom_z": r(L["floor_bot"])},
        "plate": {"thickness": M.PLATE_T, "underside_z": r(L["plate_bot"]), "top_z": r(L["plate_top"]),
                  "fixing": "22 M2 screws into the lower standoffs" + (" + double-sided tape on the wall tops" if M.TAPE_T > 0 else "; nothing bonded, %.2f air over the wall tops" % M.PLATE_WALL_GAP)},
        "pcb": {"thickness": M.PCB_T, "top_z": 0.0, "bottom_z": -M.PCB_T, "size": [r(m.BW), r(m.BH)]},
        "standoff": {"lower_height": M.STANDOFF_LOW_H, "upper_height": M.STANDOFF_HEIGHT, "across_flats": M.STANDOFF_AF, "round": dict(M.STANDOFF_ROUND),
                     "upper_stack": {"spacer_h": M.SPACER_H, "spacer_od": M.SPACER_OD, "washer_t": M.WASHER_T, "washer_od": M.WASHER_OD, "washer": "ISO 7092 M2"},
                     "thread": "M2", "upper_bore": M.SPACER_BORE, "count": len(m.holes),
                     "floor_to_plate_underside": r(L["plate_bot"] - L["floor_top"]),
                     "plate_gap_measured": M.PLATE_GAP, "switch_seat_lift": M.SW_SEAT_LIFT, "upper_spacer": "optional, printed (stl/spacer-%.2f-plate.stl)" % M.STANDOFF_HEIGHT,
                     "note": "upper height = PLATE_GAP measured on the build (the drawing gives 2.50 shoulder-to-case - 1.20 plate = 1.30); lower height = stock M2 F-F hex standoff"},
        "tallest_bottom_part": {"name": m.tallest[0], "height": m.tallest[1], "floor_to_pcb": m.floor_gap,
                                "clearance": r(m.least_air()[0]),
                                "clearance_note": "to the tallest part outside the USB-C pocket (%s); the USB-C stands in a floor pocket" % m.tallest_open[0]
                                if m.pocket_z is not None else "least air under any part, floor pockets counted (%s)" % m.least_air()[1],
                                "heights_desc": [[n, h] for h, n in heights[:6]]},
"screws": {"thread": "M2", "top": {"mode": M.TOP_SCREW_MODE, "head": "ISO 7380 button" if M.TOP_SCREW_MODE == "button" else
                                           "M2 flat head dk %.1f k %.1f, 90 deg countersink dia %.1f" % (M.CSK_HEAD_D, M.CSK_HEAD_K, M.CSK_SINK_D)
                                           if M.TOP_SCREW_MODE == "countersunk" else "none (screw from below into the tapped spacer)",
                                           "head_d": M.SCREW_HEAD_D, "head_k": M.SCREW_HEAD_K,
                                           "length": m.top_screw_l, "from": "plate top", "into": "lower standoff"},
                   "bottom": {"mode": M.BOTTOM_SCREW_MODE, "head": {"button": "ISO 7380 button", "counterbore": "ISO 7380 button in a counterbore",
                                                                    "countersunk": "M2 flat head dk %.1f k %.1f, 90 deg countersink dia %.1f" % (
                                                                        M.CSK_HEAD_D, M.CSK_HEAD_K, M.CSK_SINK_D)}[M.BOTTOM_SCREW_MODE],
                              "length": m.bot_screw_l, "from": "under the case floor",
                              "into": "lower standoff", "floor_hole_d": M.BOSS_HOLE, "crown_proud_of_floor": round(m.bot_head_proud, 3)}},
        "thin": {"overall_height": r(L["cap_top"] - L["foot_bot"]), "overall_height_before": r(m.summary()["overall_height_before"]),
                 "plate_top_to_feet": r(L["plate_top"] - L["foot_bot"]), "foot_h": M.FOOT_H, "foot_recess": M.FOOT_RECESS,
                 "usb_floor_pocket_z": None if m.pocket_z is None else r(m.pocket_z)},
        "tape": {"thickness": M.TAPE_T, "inset_from_wall_faces": M.TAPE_INSET},
        "usb_c": {"x": r(m.usb["X"]), "z_centre": r(m.usb["Zc"]), "receptacle": [r(m.usb["W"]), m.usb["H"]],
                  "cutout": [r(m.usb_cut["W"]), r(m.usb_cut["H"])], "cutout_radius": M.USB_CUTOUT_R, "chamfer": M.USB_CHAMFER,
                  "mouth_beyond_outer_face": r(m.usb["Y_mouth"] - m.usb_cut["y_outer"]),
                  "receptacle_choice": M.USB_RECEPTACLE, "pcb_footprint": m.usb_tails["fp"],
                  "cutout_fixed": m.usb_cut["fixed"], "cutout_auto": [r(m.usb_cut["W_auto"]), r(m.usb_cut["H_auto"])],
                  "top_tails_signal_shell": [m.usb_tails["signal"], m.usb_tails["shell"]]},
        "switch": {"model": "Gateron LP Magnetic Jade KS-33CF10B030NW-D272", "above_shoulder": M.SW_ABOVE_PLATE,
                   "shoulder_to_case_bottom": M.SW_SHOULDER_TO_CASE, "peg_d": M.SW_PEG_D, "peg_x": M.SW_PEG_X,
                   "pcb_centre_hole": M.SW_PCB_POST_HOLE, "pcb_peg_hole": M.SW_PCB_PEG_HOLE, "sensor_offset": M.SW_SENSOR_OFFSET,
                   "mounted_turned_180_except": sorted(k["id"] for k in m.keys if not k["turn"]),
                   "plate_window": M.PLATE_WINDOW},
        "split": {"x": m.split_x, "lap": M.SPLIT_LAP, "fit_gap": M.SPLIT_FIT_GAP},
        "z_levels": {k: r(v) for k, v in L.items()},
        "pcb_source": pcb_source(m),
        "travel": M.SW_TRAVEL,
        "wireless": {"power_switch_at_key_area": list(M.PWR_SW_AT), "button_dish": [M.PWR_DISH[0], M.PWR_DISH[1], __import__("wireless").switch_geom(M, m)["dish_d"]], "button_diameter": M.PWR_CAP_D,
                     "cell": [M.BATT_L, M.BATT_W, M.BATT_T], "cell_at_key_area": list(M.BATT_AT),
                     "latch": M.RX_LATCH, "dongle_pieces": [n for n, _, _ in getattr(m, "dongle_local", [])],
                     "dongle_eject": {"axis_cad": [0, 1, 0], "max": round(M.RX_L + 7.5, 2), "note": "0 = seated, tail flush; + = pulled out of the back wall"} if M.DONGLE8 else None,
                     "pushpush": {"proud": M.PP_PROUD, "push": M.PP_PUSH} if M.DONGLE8 else None,
                     "receiver_slot": [M.RX_SLOT_W, M.RX_SLOT_H, M.RX_SLOT_DEPTH], "button_full_push": M.PWR_SW_FULL,
                     "receiver_slot_x": M.RX_SLOT_X, "receiver_wall": "back"},
        "colors": {k: list(v) for k, v in M.COLORS.items()},
        "keys": [{"id": k["id"], "ref": k["ref"], "X": round(k["X"], 3), "Y": round(k["Y"], 3)} for k in m.keys],
    }


def stl_closed(path):
    """binary STL: every edge used by exactly two triangles (same test as check.py)"""
    import numpy as np
    raw = open(path, "rb").read()
    n = int.from_bytes(raw[80:84], "little")
    tri = np.frombuffer(raw[84:84 + n * 50], dtype=np.dtype([("n", "<f4", 3), ("v", "<f4", (3, 3)), ("a", "<u2")]))["v"]
    _, idx = np.unique(np.round(tri.reshape(-1, 3) / 1e-4).astype(np.int64), axis=0, return_inverse=True)
    f = idx.reshape(-1, 3)
    f = f[(f[:, 0] != f[:, 1]) & (f[:, 1] != f[:, 2]) & (f[:, 0] != f[:, 2])]
    e = np.sort(np.concatenate([f[:, [0, 1]], f[:, [1, 2]], f[:, [2, 0]]]), axis=1)
    _, cnt = np.unique(e, axis=0, return_counts=True)
    return bool((cnt == 2).all())


def main():
    t0 = time.time()
    extract()
    import render, stepasm
    from build123d import Align, Compound, Cylinder, Pos, export_step, export_stl
    m = M.Model().build()
    print("real 3D models: %d placed, %d rejected %s" % (m.real_used, len(m.real_rejected), m.real_rejected[:6]))
    print("model built (%.1f s)" % (time.time() - t0))
    for d in ("step", "stl", "renders"):
        os.makedirs(os.path.join(OUTPUT, d), exist_ok=True)
    step = lambda n: os.path.join(OUTPUT, "step", n)       # noqa: E731
    stl = lambda n: os.path.join(OUTPUT, "stl", n)         # noqa: E731
    stepasm.write_assembly(m, step("lykboard-assembly.step"))
    stepasm.fix_timestamp(step("lykboard-assembly.step"))
    cap = next(p["shape"] for p in m.parts if p["name"] == "button cap")
    for name, shp in (("pcb", m.pcb), ("plate", m.plate), ("case", m.case), ("case-left", m.case_left),
                      ("case-right", m.case_right), ("button-cap", cap)):
        shp.label = name
        export_step(shp, step(name + ".step"))
        stepasm.fix_timestamp(step(name + ".step"))
    # one STEP per part (each distinct shape of the assembly once: switch, stem, cap, standoff ... and every bottom-side
    # component footprint), so each can be opened, measured or printed on its own
    import re
    pdir = os.path.join(OUTPUT, "step", "parts")
    shutil.rmtree(pdir, ignore_errors=True)
    os.makedirs(pdir)
    seen = set()
    for p in m.parts:
        fn = re.sub(r"[^A-Za-z0-9._-]+", "_", p["name"].replace("@", "_rot").replace("part ", "")).strip("_") + ".step"
        if fn in seen:
            continue
        seen.add(fn)
        p["shape"].label = p["name"]
        export_step(p["shape"], os.path.join(pdir, fn))
        stepasm.fix_timestamp(os.path.join(pdir, fn))
    print("%d part STEP files in cad/step/parts/" % len(seen))
    for name, shp in (("case", m.case), ("case-left", m.case_left), ("case-right", m.case_right), ("button-cap", cap)):
        for tol in (0.02, 0.018, 0.022, 0.015, 0.025, 0.03):         # a tessellation that leaves a micro-sliver open edge (sub-micron arc pieces) is retried with the next
            export_stl(shp, stl(name + ".stl"), tolerance=tol, angular_tolerance=0.2)
            if stl_closed(stl(name + ".stl")):
                break
    # socket-size variants for the printer-tolerance spread (+-0.2 mm): socket clearance +0.1 / +0.2 mm per side over nominal
    import wireless
    for tag, extra in (("socket-plus0.1", 0.1), ("socket-plus0.2", 0.2)):
        v = wireless.button_cap(M, m, fit=M.PWR_CAP_SOCKET_FIT + extra)
        v.label = "button-cap-" + tag
        export_step(v, step("button-cap-%s.step" % tag))
        stepasm.fix_timestamp(step("button-cap-%s.step" % tag))
        export_stl(v, stl("button-cap-%s.stl" % tag), tolerance=0.02, angular_tolerance=0.2)
    if M.DONGLE8 and M.RX_LATCH == "pushpush":     # the variant's printed parts: carrier, and a short piece of the slot to test the fit and the pin channel
        import pp
        car = next(p["shape"] for p in m.parts if p["name"] == "pp carrier")
        q = pp.geom(M, m)
        gg = q["g"]
        piece = m.case & wireless.lbox(M, m, q["x_w"] - 2.0, q["x_p"] + 4.0, -(M.PP_WIDE_NEG + M.RX_SLOT_WALL) - 1.0, gg["outer"] + M.PP_WALL_EXTRA + 1.0, m.L["floor_bot"] - 1, gg["top"] + 1.0)
        for name, shp in (("pushpush-carrier", car), ("pushpush-slot-piece", piece)):
            shp.label = name
            export_step(shp, step(name + ".step"))
            stepasm.fix_timestamp(step(name + ".step"))
            export_stl(shp, stl(name + ".stl"), tolerance=0.02, angular_tolerance=0.2)
    # OPTIONAL one-piece printed upper spacer (owner 2026-12-29: none fitted; it only takes the top screw's clamp load): STANDOFF_HEIGHT thick, OD 4.0, bore 2.3, 22 + 8 spares on one plate
    plate = Compound(children=[Pos(6.0 * (i % 6), 6.0 * (i // 6), 0) * (Cylinder(M.SPACER_OD / 2, M.STANDOFF_HEIGHT, align=(Align.CENTER, Align.CENTER, Align.MIN))
                                                                       - Cylinder(1.15, 3 * M.STANDOFF_HEIGHT)) for i in range(30)])
    for old in os.listdir(os.path.join(OUTPUT, "stl")):
        if old.startswith("spacer-") and old.endswith("-plate.stl"):
            os.remove(os.path.join(OUTPUT, "stl", old))            # the height is in the name: no stale 1.30 ring beside the current one
    export_stl(plate, stl("spacer-%.2f-plate.stl" % M.STANDOFF_HEIGHT), tolerance=0.01, angular_tolerance=0.1)
    # printed stand-ins for the lower standoffs: 24 tubes OD 4.0 + 3 of OD 3.0 (H22), bore 2.4, one plate
    tubes = Compound(children=[Pos(7.5 * (i % 6), 7.5 * (i // 6), 0) * (Cylinder((4.0 if i < 24 else 3.0) / 2, M.STANDOFF_LOW_H, align=(Align.CENTER, Align.CENTER, Align.MIN))
                                                                       - Cylinder(1.2, 3 * M.STANDOFF_LOW_H)) for i in range(27)])
    export_stl(tubes, stl("standoff-tubes-%gmm-plate.stl" % M.STANDOFF_LOW_H), tolerance=0.01, angular_tolerance=0.1)
    if not M.DONGLE8:                            # the latch: loose printed parts and the small test piece that tries it before the whole case
        import latch
        for name, shp in (("latch-button", latch.button(M, m)), ("latch-pusher", latch.pusher(M, m)),
                          ("latch-test-piece", latch.test_piece(M, m)), ("latch-test-dongle", latch.test_dongle(M, m))):
            shp.label = name
            export_step(shp, step(name + ".step"))
            stepasm.fix_timestamp(step(name + ".step"))
            export_stl(shp, stl(name + ".stl"), tolerance=0.02, angular_tolerance=0.2)
    print("STEP / STL written (%.1f s)" % (time.time() - t0))

    if "--no-renders" not in sys.argv:
        R = os.path.join(OUTPUT, "renders")
        everything = [g for g in {p["group"] for p in m.parts}]
        top = render.scene(m, [g for g in everything if g not in ("foot",)])
        n = render.draw(top, os.path.join(R, "top.png"), 90, -90,
                        "Top view: F5 caps on 19.29 mm pitch, plate and case share one outline (colours for legibility; the board is black)")
        render.draw(render.scene(m), os.path.join(R, "front-three-quarter.png"), 28, -62,
                    "Front three-quarter view: the plate is the top surface, flush with the case wall")
        u = m.usb
        render.draw(render.scene(m), os.path.join(R, "back-usb.png"), 12, 90,
                    "Back, USB-C opening (centred on the connector at X %.2f)" % u["X"])
        # close-up of the opening: camera behind (+Y), so screen x runs towards -X
        c = m.usb_cut
        render.draw(render.scene(m, [g for g in everything if g not in ("cap", "switch", "stem")]),
                    os.path.join(R, "back-usb-closeup.png"), 8, 90,
                    "USB-C opening close-up (%.2f x %.2f mm, R %.1f, %.1f mm lead-in chamfer)" % (c["W"], c["H"], c["R"], c["chamfer"]),
                    focus=((u["X"], u["Y_mouth"], u["Zc"]), 16, 8), size=(12, 6.5))
        render.wireless_views(m, R)
        if M.DONGLE8 and M.RX_LATCH == "pushpush":
            render.pushpush_views(m, R)
        offs = {"cell": 12, "receiver": 4, "button_cap": 4, "power_sw": 16, "batt_conn": 16, "radio": 16, "foot": -30, "screw_bottom": -18, "case": 0, "standoff": 8, "part": 16, "usb": 16, "usb_tail": 16, "pcb": 16, "spacer": 28, "washer": 31,
                "tape": 33, "plate": 42, "switch": 56, "stem": 56, "screw_top": 52, "cap": 80}
        layers = []                       # bottom to top: the painter draws whole layers in this order
        for li, g in enumerate(("foot", "screw_bottom", "case", "button_cap", "receiver", "cell", "standoff", "part", "power_sw",
                                "batt_conn", "radio", "usb", "pcb", "usb_tail", "spacer", "washer", "tape", "plate",
                                "screw_top", "switch", "stem", "cap")):
            if g == "case":
                its = render.scene(m, ["none"], extra=[(m.case_left, render.RENDER_COLORS["case_left"], 0),
                                                       (m.case_right, render.RENDER_COLORS["case_right"], 0)])
            else:
                its = render.scene(m, [g], offs)
            layers += [(v, f, c, li) for v, f, c in its]
        render.draw(layers, os.path.join(R, "exploded.png"), 24, -58,
                    "Exploded: feet, bottom screws, tray (2 halves, lap joint), lower standoffs, PCB + bottom parts, spacers, tape, "
                    "plate, switches, top screws, caps", layered=True)
        key, hole = render.section(m, os.path.join(R, "section.png"))
        render.section_wall(m, os.path.join(R, "section-wall.png"))
        print("renders written (%d triangles in the top view; section key %s / %s) (%.1f s)" % (n, key, hole, time.time() - t0))

    s = m.summary()
    json.dump(s, open(os.path.join(OUT, "summary.json"), "w"), indent=1, default=str)
    json.dump(params(m), open(os.path.join(OUTPUT, "params.json"), "w"), indent=1)
    print("params.json written")
    sizes = []
    for d in ("step", "stl", "renders"):
        for f in sorted(os.listdir(os.path.join(OUTPUT, d))):
            if os.path.isfile(os.path.join(OUTPUT, d, f)):
                sizes.append((d + "/" + f, os.path.getsize(os.path.join(OUTPUT, d, f))))
    for f, b in sizes:
        print("  cad/%-38s %7.2f MB" % (f, b / 1e6))
    print("  total %.1f MB; case %.2f x %.2f x %.2f mm; overall height %.2f mm (%.2f without feet)  (%.1f s)" % (
        sum(b for _, b in sizes) / 1e6, *s["case_size"], s["overall_height"], s["height_no_feet"], time.time() - t0))
    shutil.rmtree(os.path.join(HERE, "__pycache__"), ignore_errors=True)


if __name__ == "__main__":
    main()
