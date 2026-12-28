"""PNG renders of the model with matplotlib only (no OpenGL): orthographic projection, back-face
culling, painter's sort, Lambert shading.  Colours are for legibility (the real board is all black)."""
import math

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt                       # noqa: E402
import numpy as np                                    # noqa: E402
from matplotlib.collections import PolyCollection     # noqa: E402
from matplotlib.patches import PathPatch              # noqa: E402
from matplotlib.path import Path                      # noqa: E402

from build123d import Box, Face, Location, Plane, Vector   # noqa: E402

import model as M                                     # noqa: E402

RENDER_COLORS = {"case_left": (0.12, 0.12, 0.13), "case_right": (0.16, 0.16, 0.17),     # split-case and inside views
                 "case_grey": (0.20, 0.20, 0.21), "button": (0.10, 0.10, 0.11)}                 # everything we design is black (owner 2026-12-17): near-black, the shading shows the shape
MAX_EDGE = 6.0           # mm: big triangles are split so the painter's sort works on large flat faces


def _subdivide(v, f, max_edge):
    for _ in range(8):
        e = np.max(np.stack([np.linalg.norm(v[f[:, i]] - v[f[:, (i + 1) % 3]], axis=1) for i in range(3)]), axis=0)
        big = e > max_edge
        if not big.any():
            break
        fb = f[big]
        a, b, c = fb[:, 0], fb[:, 1], fb[:, 2]
        n0 = len(v)
        m = len(fb)
        mab, mbc, mca = (v[a] + v[b]) / 2, (v[b] + v[c]) / 2, (v[c] + v[a]) / 2
        v = np.vstack([v, mab, mbc, mca])
        iab, ibc, ica = n0 + np.arange(m), n0 + m + np.arange(m), n0 + 2 * m + np.arange(m)
        new = np.vstack([np.stack([a, iab, ica], 1), np.stack([iab, b, ibc], 1), np.stack([ica, ibc, c], 1),
                         np.stack([iab, ibc, ica], 1)])
        f = np.vstack([f[~big], new])
    return v, f


def mesh(shape, tol=0.15, ang=0.4):
    vs, ts = shape.tessellate(tol, ang)
    v = np.array([[p.X, p.Y, p.Z] for p in vs], float)
    f = np.array(ts, int).reshape(-1, 3)
    return _subdivide(v, f, MAX_EDGE)


def _trsf(loc):
    t = loc.wrapped.Transformation()
    return np.array([[t.Value(i, j) for j in range(1, 5)] for i in range(1, 4)])


def scene(model, groups=None, offsets=None, extra=None):
    """list of (vertices, faces, rgb) for every instance; prototypes are tessellated once."""
    out = []
    offsets = offsets or {}
    for p in model.parts:
        if groups and p["group"] not in groups:
            continue
        dz = offsets.get(p["group"], 0.0)
        real = p.get("real") if p["group"] in ("power_sw", "batt_conn", "radio") else None
        if real is not None:                                   # the modelled rev C parts, in their own colours
            for ch in (list(real.children) or [real]):
                try:
                    c = tuple(ch.color.to_tuple()[:3])
                except Exception:
                    c = p["color"]
                v, f = mesh(ch)
                out.append((v + [0, 0, dz], f, c))
            continue
        if p.get("split") and p["group"] == "receiver":        # the real dongle: shell halves and every part of the PCB, in their own colours
            for shp, col in zip(p["split"], p["split_colors"]):
                v, f = mesh(shp)
                out.append((v + [0, 0, dz], f, tuple(col[:3])))
            continue
        v, f = mesh(p["shape"])
        col = p["color"]
        for loc in (p["locs"] or [None]):
            vv = v if loc is None else v @ _trsf(loc)[:, :3].T + _trsf(loc)[:, 3]
            out.append((vv + [0, 0, dz], f, col))
    for shape, col, dz in (extra or []):
        v, f = mesh(shape)
        out.append((v + [0, 0, dz], f, col))
    return out


def draw(items, path, elev, azim, title, focus=None, size=(16, 9), dpi=110, light=(-0.4, -0.6, 1.0), layered=False):
    """focus = ((X, Y, Z), half_width, half_height) crops the view round a point.
    layered = items carry a 4th value, a layer number; layers are painted in that order (exploded views)."""
    el, az = math.radians(elev), math.radians(azim)
    view = np.array([math.cos(el) * math.cos(az), math.cos(el) * math.sin(az), math.sin(el)])   # towards camera
    right = np.array([-math.sin(az), math.cos(az), 0.0])
    up = np.cross(view, right)
    L = np.array(light, float)
    L /= np.linalg.norm(L)
    polys, cols, depth = [], [], []
    for it in items:
        v, f, col = it[:3]
        li = it[3] if len(it) > 3 else 0
        tri = v[f]
        n = np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0])
        nl = np.linalg.norm(n, axis=1)
        ok = nl > 1e-12
        n[ok] /= nl[ok, None]
        vis = ok & (n @ view > 1e-6)
        tri, n = tri[vis], n[vis]
        if not len(tri):
            continue
        shade = 0.38 + 0.62 * np.clip(n @ L, 0, 1) + 0.12 * np.clip(n @ view, 0, 1)
        c = np.clip(np.array(col)[None, :] * shade[:, None] * 1.25, 0, 1)
        uv = np.stack([tri @ right, tri @ up], axis=-1)
        polys.append(uv)
        cols.append(c)
        dd = (tri @ view).mean(axis=1)
        depth.append(dd + li * 1e6 if layered else dd)
    polys = np.concatenate(polys)
    cols = np.concatenate(cols)
    order = np.argsort(np.concatenate(depth))
    fig = plt.figure(figsize=size, dpi=dpi)
    ax = fig.add_axes([0, 0, 1, 0.95])
    pc = PolyCollection(polys[order], facecolors=cols[order], edgecolors=cols[order], linewidths=0.25)
    ax.add_collection(pc)
    ax.set_aspect("equal")
    allp = polys.reshape(-1, 2)
    if focus:
        c, hw, hh = np.array(focus[0], float), focus[1], focus[2]
        ax.set_xlim(c @ right - hw, c @ right + hw)
        ax.set_ylim(c @ up - hh, c @ up + hh)
    else:
        ax.set_xlim(allp[:, 0].min() - 5, allp[:, 0].max() + 5)
        ax.set_ylim(allp[:, 1].min() - 5, allp[:, 1].max() + 5)
    ax.axis("off")
    fig.suptitle(title, fontsize=12)
    fig.savefig(path, facecolor="white")
    plt.close(fig)
    return len(polys)


def section(model, path, hole_ref=None):
    """vertical cut through one key centre and the nearest standoff axis."""
    holes = {h["ref"]: h for h in model.holes}
    if hole_ref is None:      # a grid hole between two straight keys
        hole_ref = min(holes, key=lambda r: min(math.hypot(k["X"] - holes[r]["X"], k["Y"] - holes[r]["Y"])
                                                 for k in model.keys if k["rot"] == 0))
    h = holes[hole_ref]
    k = min((k for k in model.keys if k["rot"] == 0), key=lambda k: math.hypot(k["X"] - h["X"], k["Y"] - h["Y"]))
    d = Vector(k["X"] - h["X"], k["Y"] - h["Y"], 0).normalized()
    o = Vector(h["X"], h["Y"], 0)
    section_cut(model, path, o, d, -16.0, 26.0, k,
                "mm along the cut (0 = post %s axis, key %s centre at %.2f)" % (hole_ref, k["ref"],
                                                                             (Vector(k["X"], k["Y"], 0) - o).dot(d)),
                "Section through key %s and post %s (switch: Gateron spec sheet; cap and part heights: see README)" % (k["ref"], hole_ref))
    return k["ref"], hole_ref


def section_wall(model, path):
    """vertical cut along +X through the centre of the right-most straight key, out through the side wall: shows
    PCB edge, 0.3 mm gap, 2.0 mm wall, tape and the plate whose edge is flush with the wall's outer face."""
    k = max((k for k in model.keys if k["rot"] == 0), key=lambda k: (k["X"], -abs(k["Y"] - model.BH / 2)))
    o = Vector(k["X"], k["Y"], 0)
    d = Vector(1, 0, 0)
    # outer face of the wall on this line
    far = model.case.intersect(Face.make_rect(300, 0.01, Plane(origin=o, x_dir=d, z_dir=Vector(0, 1, 0)).shift_origin(o + d * 150)))
    xo = max(f.bounding_box().max.X for f in far.faces()) if far is not None else model.BW + 2.3
    section_cut(model, path, o, d, -3.0, xo - k["X"] + 4.0, k,
                "mm along the cut (0 = key %s centre)" % k["ref"],
                "Section through the side wall at key %s: plate edge flush with the wall's outer face" % k["ref"],
                label_x=xo - k["X"] + 4.4, size=(13, 8.5))
    return k["ref"]


def wireless_views(model, folder):
    """the wireless features, with the case lightened so they show: back wall, inside, receiver pocket, three sections"""
    import wireless as W
    m, L = model, model.L
    out = lambda n: __import__("os").path.join(folder, n)          # noqa: E731
    grey, orange = RENDER_COLORS["case_grey"], RENDER_COLORS["button"]
    case = [(m.case, grey, 0)]
    cap = next(p["shape"] for p in m.parts if p["name"] == "button cap")
    sw, rx = W.switch_geom(M, m), W.rx_geom(M, m)
    dongle = M.DONGLE8
    mid = (m.usb["X"] + sw["X"]) / 2
    draw(scene(m, ["plate", "pcb", "usb", "tape"], extra=case + [(cap, orange, 0)]), out("back-wall.png"), 4, 90,
         "Back wall from behind: round power button, recessed in its finger dish; solid wall; USB-C with its lead-in funnel",
         focus=((mid, sw["yf"], (L["floor_bot"] + L["plate_top"]) / 2), 24, 10), size=(13, 5.8))
    draw(scene(m, ["plate", "pcb", "usb", "tape"], extra=case + [(cap, orange, 0)]), out("back-button.png"), 22, 62,
         "Power button and dish, three-quarter view (released)",
         focus=((sw["X"], sw["yf"], sw["zc"]), 13, 8), size=(11, 7))
    inside = ["standoff", "cell", "receiver", "power_sw", "batt_conn", "radio", "usb"]
    wire = [(W.wire_shape(M, m), (0.8, 0.15, 0.1), 0), (cap, orange, 0)]
    draw(scene(m, inside, extra=case + wire), out("inside.png"), 90, -90,
         "Inside, from above (PCB off): cell bay and lead, %s, rev C parts that hang under the PCB" % ("receiver stowed in the back wall" if dongle else "dongle pocket with hook latch, floor pockets"))
    draw(scene(m, inside, extra=case + wire), out("inside-iso.png"), 38, -68, "Inside, three-quarter view")
    if dongle:
        off = 14.0
        halves = W.real_shell(M, m)
        if halves:
            parts = [(h, (0.06, 0.06, 0.065), 0) for h in W.shell_in_pocket(M, m, halves, off)]
        else:
            parts = [(next(p["shape"] for p in m.parts if p["name"] == "receiver").moved(__import__("build123d").Location((off, 0, 0))),
                      (0.06, 0.06, 0.065), 0)]
        draw(scene(m, ["none"], extra=case + parts), out("pocket.png"), 26, 62,
             "Receiver pocket in the back wall (receiver pulled out %.0f mm): finger scoop over the mouth, latch arm beside it" % off,
             focus=((rx["X"], rx["Y"], rx["floor"] + 3), 32, 18), size=(13, 7.5))
        if halves:
            draw(scene(m, ["none"], extra=[(halves[0], (0.07, 0.07, 0.075), 0), (halves[1], (0.12, 0.12, 0.13), 9.0)]), out("dongle-shell.png"), 30, -35,
                 "Dongle shell (board v3): bottom half with the board's groove and ledges, top half lifted 9 mm (collar, saddle, button and LED holes)",
                 size=(13, 7.5))
        arm = m.case & W.lbox(M, m, rx["face"] - 20, rx["face"] + 2, -14, 14, L["floor_bot"] - 1, rx["dimple_z"])
        rxs = next(p["shape"] for p in m.parts if p["name"] == "receiver")
        low = rxs & W.lbox(M, m, rx["face"] - 60, rx["face"] + 1, -20, 20, rx["z0"] - 1, rx["dimple_z"])
        fx, fy = W.rx_xy(M, m, rx["face"] - 8, rx["yc"] + 4)
        draw(scene(m, ["none"], extra=[(arm, grey, 0), (low, (0.06, 0.06, 0.065), 0)]), out("pocket-latch.png"), 90, -90,
             "Latch, cut at the bump height: the arm is free on both sides, the bump sits in the receiver's dimple",
             focus=((fx, fy, rx["dimple_z"]), 14, 9), size=(12, 8))
    from build123d import Box, Location, Sphere
    moving = [p for p in m.parts if p["name"] in ("button cap", "SW700")]
    was = [p["shape"] for p in moving]
    body, plunger = W.switch_shapes(M, m)
    tol = (0.15, 0.45, 0.85)
    rch = {r: W.probe_reach(M, m, r) for r in (M.PWR_BALL_D / 2, M.PWR_FINGER_R)}
    for fname, d, label in (("section-switch.png", 0.0, "off (released)"), ("section-switch-on.png", M.PWR_SW_LATCH, "on (latched, +%.1f)" % M.PWR_SW_LATCH),
                            ("section-switch-full.png", M.PWR_SW_FULL, "full push (+%.1f)" % M.PWR_SW_FULL)):
        step = Location((0, -d, 0))
        for p in moving:
            p["shape"] = p["shape"].moved(step) if p["name"] == "button cap" else body + plunger.moved(step)
        face = sw["recess"] + d                                                # cap face depth behind the wall plane
        probes = [(Box(60, 1.5, 60).moved(Location((sw["X"], sw["yf"] + 0.75, sw["zc"]))), (0.4, 0.4, 0.45), "flat plate on the wall")]
        for r, col, lab in ((M.PWR_BALL_D / 2, (0.85, 0.1, 0.1), "6 mm ball"), (M.PWR_FINGER_R, (0.1, 0.35, 0.85), "fingertip pad (r %.0f)" % M.PWR_FINGER_R)):
            tip = min(rch[r], face)
            probes.append((Sphere(r).moved(Location((sw["X"] + (0 if r < 4 else 0), sw["yf"] + r - tip, sw["zc"] + (0 if r > 4 else -0.0)))), col, lab))
        plane_cut(m, out(fname), (sw["X"], 0, 0), (0, 1, 0), sw["front"] - 6, sw["yf"] + 6,
                  "Power button section, %s: cap face %.2f behind the wall plane, dish %.2f deep (plate, ball, pad at their reach)"
                  % (label, face, sw["dish_d"]), "Y mm", extra=probes, zlim=(sw["zc"] - 9, sw["zc"] + 8))
        for p, s_ in zip(moving, was):
            p["shape"] = s_
    for p, s_ in zip(moving, was):
        p["shape"] = s_
    if dongle:
        plane_cut(m, out("section-pocket.png"), (0, rx["Y"] - 1.0, 0), (1, 0, 0), rx["X"] - 16, rx["X"] + 16,
                  "Section across the receiver pocket 1 mm inside the back wall, at the latch bump (looking towards the front)", "X mm")
        plane_cut(m, out("section-pocket-roof.png"), (0, rx["Y"] - 16.0, 0), (1, 0, 0), rx["X"] - 16, rx["X"] + 16,
                  "Section across the receiver pocket 16 mm inside the back wall: floor 1.2 under the slot, %.2f roof over the whole slot, dongle 0.15 per side / above" % W.rx_roof_t(M, m), "X mm")
    else:
        import latch
        q = latch.geom(M, m)
        parts_ = [(W.rx_place(M, m, latch.pusher(M, m)), (0.55, 0.3, 0.1), 0), (W.rx_place(M, m, latch.button(M, m)), (0.8, 0.45, 0.1), 0),
                  (W.rx_place(M, m, latch.spring(M, m)), (0.7, 0.72, 0.75), 0), (next(p["shape"] for p in m.parts if p["name"] == "receiver"), (0.15, 0.35, 0.6), 0)]
        fx, fy = W.rx_xy(M, m, -24.0, 2.0)
        draw(scene(m, ["none"], extra=[(m.case & W.lbox(M, m, q["end"] - 5, 2, -16, 20, m.L["floor_bot"] - 1, q["top"] + 0.01), grey, 0)] + parts_),
             out("latch.png"), 90, -90, "Dongle latch from above: dongle (blue), side arm with hook, button, pusher and spring (latched)",
             focus=((fx, fy, q["zm"]), 30, 30), size=(10, 12))
        underside = scene(m, ["foot", "screw_bottom"], extra=[(m.case, RENDER_COLORS["case_grey"], 0)])
        draw(underside, out("underside.png"), -90, -90, "Underside of the case (seen from below): countersunk screws and feet")
        jx, jy = W.part_at(M, m, "J700")
        plane_cut(m, out("section-j700.png"), (jx, 0, 0), (0, 1, 0), jy - 14, jy + 10,
                  "Section through the cell connector J700 along its axis: floor pocket %.1f, floor %.1f left" % (M.CONN_POCKET, M.CASE_FLOOR_T - M.CONN_POCKET), "Y mm")
    b = W.batt_geom(M, m)
    ylip = W.key_xy(m, (0, b["yc"] - M.BATT_L / 3))[1]
    xa, xb = sorted((W.key_xy(m, (b["ox0"], 0))[0], W.key_xy(m, (b["ox1"], 0))[0]))
    plane_cut(m, out("section-cell.png"), (0, ylip, 0), (1, 0, 0), xa - 6, xb + 6,
              "Section across the cell bay (cell %.1f thick, shown seated; swells to %.1f)" % (M.BATT_T, M.BATT_T * (1 + M.BATT_SWELL)), "X mm")


def plane_cut(model, path, o, d, s0, s1, title, xlabel, extra=(), zlim=None):
    """vertical section along d through o, s measured in CAD coordinates"""
    o, d = Vector(*o), Vector(*d)
    s_lo, s_hi = s0 - (o.dot(d)), s1 - (o.dot(d))
    cut = Face.make_rect(s_hi - s_lo, 60, Plane(origin=o, x_dir=d, z_dir=d.cross(Vector(0, 0, 1))).shift_origin(o + d * ((s_lo + s_hi) / 2)))
    fig, ax = plt.subplots(figsize=(11, 6.5), dpi=120)
    seen = set()
    box = cut.bounding_box()
    for name, group, shp, col, ref, p in model.instances():
        bb = shp.bounding_box()
        if bb.max.X < box.min.X or bb.min.X > box.max.X or bb.max.Y < box.min.Y or bb.min.Y > box.max.Y:
            continue
        sec = shp.intersect(cut)
        if sec is None:
            continue
        for f in sec.faces():
            verts, codes = [], []
            for w in [f.outer_wire()] + list(f.inner_wires()):
                pts = []
                for e in w.order_edges() if hasattr(w, "order_edges") else w.edges():
                    n = 2 if e.geom_type.name == "LINE" else 16
                    pts += [e.position_at(t / n) for t in range(n)]
                pts = [(q.dot(d), q.Z) for q in pts]
                verts += pts + [pts[0]]
                codes += [Path.MOVETO] + [Path.LINETO] * (len(pts) - 1) + [Path.CLOSEPOLY]
            c = {"case": RENDER_COLORS["case_grey"], "button_cap": RENDER_COLORS["button"]}.get(group, col)
            ax.add_patch(PathPatch(Path(verts, codes), facecolor=c, edgecolor="black", lw=0.5, label=None if group in seen else group))
            seen.add(group)
    for shp, col, lab in extra:                              # probes (plate, balls, fingertip): outlines over the section
        sec = shp.intersect(cut)
        for f in (sec.faces() if sec is not None else []):
            pts = [e.position_at(t / 24) for e in f.outer_wire().edges() for t in range(24)]
            ax.add_patch(PathPatch(Path([(q.dot(d), q.Z) for q in pts] + [(pts[0].dot(d), pts[0].Z)],
                                        [Path.MOVETO] + [Path.LINETO] * (len(pts) - 1) + [Path.CLOSEPOLY]), facecolor=col, alpha=0.35,
                                   edgecolor=col, lw=1.2, label=lab if lab not in seen else None))
            seen.add(lab)
    ax.set_xlim(s0, s1)
    ax.set_ylim(zlim[0] if zlim else model.L["foot_bot"] - 1, zlim[1] if zlim else model.L["plate_top"] + 5)
    ax.set_aspect("equal")
    ax.set_xlabel(xlabel)
    ax.set_ylabel("Z mm")
    ax.legend(loc="upper center", bbox_to_anchor=(0.5, -0.14), fontsize=7.5, ncol=6, frameon=False)
    ax.set_title(title, fontsize=10)
    fig.tight_layout()
    fig.savefig(path)
    plt.close(fig)


def section_cut(model, path, o, d, s0, s1, k, xlabel, title, label_x=None, size=(13, 7.5)):
    L = model.L
    cut = Face.make_rect(s1 - s0, 60, Plane(origin=o, x_dir=d, z_dir=d.cross(Vector(0, 0, 1))).shift_origin(o + d * ((s0 + s1) / 2)))
    labels = {"pcb": "PCB 1.2", "plate": "plate 1.2", "case": "case", "switch": "switch (Gateron spec)",
              "stem": "stem", "tape": "tape",
              "cap": "F5 cap", "standoff": "lower standoff", "spacer": "upper spacer", "washer": "washer", "screw_top": "M2 screw",
              "screw_bottom": "M2 screw", "part": "bottom parts", "usb": "USB-C", "foot": "foot"}
    fig, ax = plt.subplots(figsize=size, dpi=120)
    seen = set()
    for name, group, shp, col, ref, p in model.instances():
        bb = shp.bounding_box()
        if bb.max.X < min(o.X, o.X + d.X * s1) - 30 or bb.min.X > max(o.X, o.X + d.X * s1) + 30 or \
           bb.max.Y < o.Y - 30 or bb.min.Y > o.Y + 30:
            continue
        try:
            sec = shp.intersect(cut)
        except Exception:
            continue
        if sec is None:
            continue
        for f in sec.faces():
            verts, codes = [], []
            for w in [f.outer_wire()] + list(f.inner_wires()):
                pts = []
                for e in w.order_edges() if hasattr(w, "order_edges") else w.edges():
                    n = 2 if e.geom_type.name == "LINE" else 16
                    pts += [e.position_at(t / n) for t in range(n)]
                pts = [((q - o).dot(d), q.Z) for q in pts]
                verts += pts + [pts[0]]
                codes += [Path.MOVETO] + [Path.LINETO] * (len(pts) - 1) + [Path.CLOSEPOLY]
            c = RENDER_COLORS.get(group, col)
            lab = labels.get(group, group)
            ax.add_patch(PathPatch(Path(verts, codes), facecolor=c, edgecolor="black", lw=0.5,
                                   label=None if lab in seen else lab))
            seen.add(lab)
    # cap at bottom-out (dashed)
    kb = (Vector(k["X"], k["Y"], 0) - o).dot(d)
    zb = L["cap_bot"] - M.SW_TRAVEL
    ax.add_patch(plt.Rectangle((kb - M.CAP_W / 2, zb), M.CAP_W, M.CAP_H, fill=False, ls="--", lw=0.8,
                               ec="tab:red", label="cap at bottom-out (-%.1f)" % M.SW_TRAVEL))
    lx = s1 + 0.5 if label_x is None else label_x
    for key, txt in [("cap_top", "cap top"), ("cap_bot", "cap skirt (rest)"), ("sw_top", "switch housing top"),
                     ("plate_top", "plate top"), ("plate_bot", "plate underside"), ("wall_top", "wall top (tape below plate)"),
                     ("pcb_top", "PCB top (Z 0)"),
                     ("pcb_bot", "PCB bottom"), ("floor_top", "case floor top"), ("floor_bot", "case floor bottom"),
                     ("foot_bot", "foot bottom")]:
        z = L[key]
        ax.axhline(z, color="0.75", lw=0.4, zorder=0)
        ax.text(lx, z - (0.5 if key == "wall_top" else 0.0) + (0.35 if key == "plate_bot" else 0.0), "%s  %+.2f" % (txt, z), va="center", fontsize=7.5)
    ax.set_xlim(s0, lx + 14)
    ax.set_ylim(L["foot_bot"] - 1.5, L["cap_top"] + 1.5)
    ax.set_aspect("equal")
    ax.set_xlabel(xlabel)
    ax.set_ylabel("Z mm")
    ax.legend(loc="upper center", bbox_to_anchor=(0.45, -0.13), fontsize=7.5, ncol=6, frameon=False)
    ax.set_title(title, fontsize=10)
    fig.tight_layout()
    fig.savefig(path)
    plt.close(fig)


def zcut(model, path, z, x0, x1, y0, y1, title, swap, extra, skip=()):
    """horizontal section at height z, CAD plan (X right, Y up the page = towards the back wall); `swap` = {part group: state shape} replaces
    those parts of the model by the given shapes (the push-push states); extra = [(shape, colour, label)] outlines"""
    cut = Box(x1 - x0, y1 - y0, 0.02).moved(Location(((x0 + x1) / 2, (y0 + y1) / 2, z)))
    fig, ax = plt.subplots(figsize=(11, 8), dpi=110)
    seen = set()

    def paint(shp, col, label, alpha=1.0, edge="#8d9298"):
        sec = shp.intersect(cut)
        if sec is None:
            return
        for f in sec.faces():
            verts, codes = [], []
            for w in [f.outer_wire()] + list(f.inner_wires()):
                pts = [e.position_at(t / 12) for e in w.edges() for t in range(12)]
                pts = [(q.X, q.Y) for q in pts]
                verts += pts + [pts[0]]
                codes += [Path.MOVETO] + [Path.LINETO] * (len(pts) - 1) + [Path.CLOSEPOLY]
            ax.add_patch(PathPatch(Path(verts, codes), facecolor=col, edgecolor=edge, lw=0.6, alpha=alpha, label=None if label in seen else label))
            seen.add(label)
    for name, group, shp, col, ref, p in model.instances():
        if group in swap or group in skip:
            continue
        bb = shp.bounding_box()
        if bb.max.X < x0 or bb.min.X > x1 or bb.max.Y < y0 or bb.min.Y > y1 or bb.min.Z > z or bb.max.Z < z:
            continue
        paint(shp, RENDER_COLORS["case_grey"] if group == "case" else col, group)
    for group, (shp, col) in swap.items():
        paint(shp, col, group)
    for shp, col, lab in extra:
        paint(shp, col, lab, 0.5, col)
    ax.set_xlim(x0, x1)
    ax.set_ylim(y0, y1)
    ax.set_aspect("equal")
    ax.set_xlabel("X mm")
    ax.set_ylabel("Y mm (back wall at the top)")
    ax.legend(loc="upper center", bbox_to_anchor=(0.5, -0.07), fontsize=7.5, ncol=6, frameon=False)
    ax.set_title(title, fontsize=9)
    fig.tight_layout()
    fig.savefig(path)
    plt.close(fig)


def pushpush_views(m, folder):
    """three section renders (latched, pushed in, ejected) at the carrier mid plane, and the cam groove with the follower positions"""
    import os
    import pp
    import wireless as W
    from build123d import Location
    q = pp.geom(M, m)
    g = q["g"]
    out = lambda n: os.path.join(folder, n)                                   # noqa: E731
    rx = next(p["shape"] for p in m.parts if p["name"] == "receiver")
    car = next(p["shape"] for p in m.parts if p["name"] == "pp carrier")
    metal = (0.80, 0.81, 0.84)
    for fname, label, d, key in (("pp-section-latched.png", "latched (tail flush)", 0.0, "L"), ("pp-section-pushed.png", "pushed in (+%.1f, just before it lets go)" % M.PP_PUSH, -M.PP_PUSH, "A"),
                                 ("pp-section-ejected.png", "ejected (tail %.1f proud)" % M.PP_PROUD, M.PP_PROUD, "E")):
        mv = Location((0, d, 0))
        swap = {"receiver": (rx.moved(mv), (0.10, 0.10, 0.11)), "pp_carrier": (car.moved(mv), (0.03, 0.03, 0.035)),
                "pp_spring": (W.rx_place(M, m, pp.spring_shape(M, m, d)), metal), "pp_pin": (W.rx_place(M, m, pp.pin_shape(M, m, q["pts"][key][1], key)), metal)}
        X, Y = g["X"], g["Y"]
        zcut(m, out(fname), q["zm"], X - 11, X + 11, Y - M.RX_SLOT_DEPTH - 4, Y + 8,
             "Push-push, %s: section at the carrier mid height (dongle, carrier, spring, follower wire, +y wall ridge and channel)" % label, swap, [])
    # cam groove, flat: the carrier's +y face with the groove loop and the follower at its four stops
    G = M.PP_GROOVE
    fig, ax = plt.subplots(figsize=(11, 4.2), dpi=120)
    L, H = M.PP_CARRIER_L, M.PP_CARRIER_H
    ax.add_patch(plt.Rectangle((0, -H / 2), L, H, facecolor="#1a1a1c", edgecolor="#8d9298"))
    P = q["pts"]
    pts = [P["E"], P["A"], P["L"], P["B"], P["E"]]
    ax.plot([p_[0] for p_ in pts], [p_[1] for p_ in pts], color="#c8ccd2", lw=G["w"] * 24, solid_capstyle="round", solid_joinstyle="round", zorder=2)
    ax.plot([p_[0] for p_ in pts], [p_[1] for p_ in pts], color="#1a1a1c", lw=1.0, zorder=3)
    for k, (c, z) in P.items():
        ax.add_patch(plt.Circle((c, z), M.PP_PIN_D / 2, facecolor="#d9a441", edgecolor="black", zorder=4))
        ax.annotate({"E": "E ejected", "A": "A push", "L": "L latched", "B": "B push"}[k], (c, z), xytext=(c + 0.2, z + 0.5), fontsize=8, color="white", zorder=5)
    ax.set_xlim(-0.5, L + 0.5)
    ax.set_ylim(-H / 2 - 0.4, H / 2 + 0.4)
    ax.set_aspect("equal")
    ax.set_xlabel("mm behind the carrier front (prongs at 0)")
    ax.set_ylabel("height from the carrier mid plane")
    ax.set_title("Heart cam groove on the carrier's side face (%.1f wide, 0.4 deep legs, 0.8 deep pockets at A and B, release legs ramp up; printed face up): E -> A (first push) -> L (latched) -> B (second push) -> E (ejected)" % (G["w"],), fontsize=8)
    fig.tight_layout()
    fig.savefig(out("pp-cam.png"))
    plt.close(fig)
