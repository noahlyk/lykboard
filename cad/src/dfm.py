#!/usr/bin/env python3
"""Design-for-manufacture audit of every printed part, straight from the STL meshes (mm).

    ~/.cache/steno-cad-venv/bin/python cad/src/dfm.py [--md out.md] [part ...]

What it measures (voxel model, pitch per part; coarse pitch = a feature can hide below it, so thresholds are tested with the pitch as margin):
  * thin walls   : material that no ball of diameter T fits into (opening of the solid by a ball of radius T/2); components listed with
                   bounding box, local thickness (2 x the deepest ball centre in the component) and volume
  * thin gaps    : same for the empty space INSIDE the bounding box shell (slots, grooves, holes narrower than G) - what powder / the
                   printer cannot resolve or what fuses shut
  * trapped void : empty voxel components that do not touch the outside (powder cannot leave an MJF / SLS part)
  * overhangs    : area of faces that face down more shallow than 45 deg above the bed, for each of the 6 axis-aligned print orientations
                   (MJF / SLS need none: powder supports; FDM / SLA do), and the best orientation
  * large flat   : thickness of plate-like regions (the 2.0 mm rule of JLC3DP for areas of 100 x 100 mm and up)
The vendor numbers (VENDOR below) are in docs/manufacturing.md section 3d with their source and read date.
"""
import argparse
import json
import os
import sys

import numpy as np
import trimesh
from scipy import ndimage as ndi

HERE = os.path.dirname(os.path.abspath(__file__))
CAD = os.path.dirname(HERE)

# part -> (stl, pitch mm, print orientation = axis that points up in the printer, text)
PARTS = {
    "case-left": ("stl/case-left.stl", 0.2),
    "case-right": ("stl/case-right.stl", 0.2),
    "button-cap-nominal": ("stl/button-cap.stl", 0.05),
    "button-cap-plus0.1": ("stl/button-cap-socket-plus0.1.stl", 0.05),
    "button-cap-plus0.2": ("stl/button-cap-socket-plus0.2.stl", 0.05),
    "dongle-bottom": ("receiver/receiver-shell-bottom.stl", 0.05),
    "dongle-top": ("receiver/receiver-shell-top.stl", 0.05),
    "pushpush-carrier": ("stl/pushpush-carrier.stl", 0.05),
    "pushpush-slot-piece": ("stl/pushpush-slot-piece.stl", 0.1),
}

# minimum values used for the status column (MJF PA12 unless said otherwise). Sources: docs/manufacturing.md 3d.
VENDOR = dict(
    wall_small=1.0,        # JLC3DP MJF/SLS min wall, areas up to about 5 x 5 mm; Xometry MJF 0.75 supported, 0.5 unsupported feature
    wall_large=2.0,        # JLC3DP, areas of 100 x 100 mm and up
    gap_min=0.5,           # slot / groove width a MJF printer resolves and powder can leave (Protolabs: 0.5 mm min slot; JLC3DP not found)
    feature_min=0.5,       # smallest free-standing feature (pin, rib) height < 4x width
)


def load(name):
    rel, pitch = PARTS[name]
    return trimesh.load(os.path.join(CAD, rel), process=True), pitch


def voxelise(mesh, pitch):
    """boolean solid grid (padded by 4 voxels) and its origin (mm of voxel 0 centre).  Parity ray casting along z: every triangle is
    rasterised on the XY pixel grid (centres shifted by an irrational fraction of a pixel so that no ray hits an edge), the z of each
    hit is kept, and each column is filled between hit pairs.  Needs only numpy (no shapely / networkx) and is robust against the
    long sliver triangles of STEP exports."""
    lo, hi = mesh.bounds
    pad = 4
    nx, ny, nz = [int(np.ceil((hi[i] - lo[i]) / pitch)) + 2 * pad for i in range(3)]
    org = lo - pad * pitch + pitch / 2
    jit = np.array([0.3183, 0.2718]) * pitch * 0.01
    tri = mesh.triangles.astype(np.float64)
    hits_p, hits_z = [], []
    for t in tri:
        a = (t[:, :2] - org[:2] - jit) / pitch
        lo_i = np.maximum(np.floor(a.min(0)).astype(int), 0)
        hi_i = np.minimum(np.ceil(a.max(0)).astype(int), [nx - 1, ny - 1])
        if hi_i[0] < lo_i[0] or hi_i[1] < lo_i[1]:
            continue
        gx, gy = np.meshgrid(np.arange(lo_i[0], hi_i[0] + 1), np.arange(lo_i[1], hi_i[1] + 1), indexing="ij")
        px = np.stack([gx.ravel(), gy.ravel()], 1).astype(float)
        v0, v1, v2 = a[0], a[1], a[2]
        den = (v1[1] - v2[1]) * (v0[0] - v2[0]) + (v2[0] - v1[0]) * (v0[1] - v2[1])
        if abs(den) < 1e-12:
            continue
        l0 = ((v1[1] - v2[1]) * (px[:, 0] - v2[0]) + (v2[0] - v1[0]) * (px[:, 1] - v2[1])) / den
        l1 = ((v2[1] - v0[1]) * (px[:, 0] - v2[0]) + (v0[0] - v2[0]) * (px[:, 1] - v2[1])) / den
        l2 = 1 - l0 - l1
        ok = (l0 >= 0) & (l1 >= 0) & (l2 >= 0)
        if not ok.any():
            continue
        z = l0[ok] * t[0, 2] + l1[ok] * t[1, 2] + l2[ok] * t[2, 2]
        hits_p.append(px[ok, 0].astype(np.int64) * ny + px[ok, 1].astype(np.int64))
        hits_z.append(z)
    p = np.concatenate(hits_p)
    z = (np.concatenate(hits_z) - org[2]) / pitch
    order = np.lexsort((z, p))
    p, z = p[order], z[order]
    m = np.zeros((nx * ny, nz), bool)
    # pair up hits within each column: entry, exit, entry, exit ...
    start = np.r_[True, p[1:] != p[:-1]]
    first = np.maximum.accumulate(np.where(start, np.arange(len(p)), 0))
    rank = np.arange(len(p)) - first
    inside_from = z[rank % 2 == 0]
    col = p[rank % 2 == 0]
    ex_idx = np.nonzero(rank % 2 == 0)[0] + 1
    keep = (ex_idx < len(p)) & (p[np.minimum(ex_idx, len(p) - 1)] == col)
    z0 = np.ceil(inside_from[keep] - 0.5).astype(int)
    z1 = np.ceil(z[ex_idx[keep]] - 0.5).astype(int)
    for c, a0, a1 in zip(col[keep], z0, z1):
        m[c, max(a0, 0):max(a1, 0)] = True
    return m.reshape(nx, ny, nz), org


def idx_to_mm(idx, org, pitch):
    return org + np.asarray(idx) * pitch


def opening(mask, r_mm, pitch):
    """voxels of mask that are inside no ball of radius r_mm that fits inside mask (the thin part)"""
    r = r_mm / pitch
    d = ndi.distance_transform_edt(mask)
    core = d >= max(r - 0.5, 0.5)          # half a voxel of leniency: a wall exactly T thick must not be flagged
    reach = ndi.distance_transform_edt(~core) <= r + 0.5
    return mask & ~reach, d


def components(mask, d, org, pitch, min_vox=3, min_thick=0.0, max_thick=1e9, min_vol=0.0):
    lab, n = ndi.label(mask, structure=np.ones((3, 3, 3)))
    out = []
    for i, sl in enumerate(ndi.find_objects(lab), 1):
        sub = lab[sl] == i
        cnt = int(sub.sum())
        if cnt < min_vox:
            continue
        dd = d[sl][sub]
        th = 2 * float(dd.max()) * pitch
        if th < min_thick or th > max_thick or cnt * pitch ** 3 < min_vol:
            continue
        lo = idx_to_mm([s.start for s in sl], org, pitch) - pitch / 2
        hi = idx_to_mm([s.stop for s in sl], org, pitch) - pitch / 2
        out.append(dict(vol=round(cnt * pitch ** 3, 3), thick=round(2 * float(dd.max()) * pitch, 2), lo=[round(float(v), 1) for v in lo],
                        hi=[round(float(v), 1) for v in hi]))
    out.sort(key=lambda c: -c["vol"])
    return out


def thin_walls(mask, org, pitch, t):
    thin, d = opening(mask, t / 2, pitch)
    # a wall that is exactly t thick measures t - 1 voxel: only components clearly below t count; fringes thinner than 0.3 mm are the
    # voxel stair-step on edges and corners, not walls
    return components(thin, d, org, pitch, min_thick=0.3, max_thick=t - 0.04, min_vol=0.05)


def thin_gaps(mask, org, pitch, g):
    """empty space narrower than g that is a slot / groove / hole of the part: the outside air is excluded by closing the part with a
    ball of radius g (gaps wider than g stay open). Only the gap component voxels that the closing filled are reported."""
    r = g / pitch / 2
    empty = ~mask
    dE = ndi.distance_transform_edt(empty)
    core = dE >= max(r - 0.5, 0.5)
    reach = ndi.distance_transform_edt(~core) <= r + 0.5
    narrow = empty & ~reach
    # empty space that is only narrow because it is outside the part's reach is not a feature: keep voxels with solid on two sides
    ax = 0
    cnt = 0
    for a in range(3):
        fwd = np.zeros_like(mask)
        bwd = np.zeros_like(mask)
        n = int(g / pitch) + 3
        cum = np.cumsum(mask, axis=a)
        tot = cum.take([-1], axis=a)
        # solid exists at both ends of the axis line through the voxel
        before = cum > 0
        after = (tot - cum + mask) > 0
        both = before & after
        cnt = cnt + both.astype(np.uint8)
    narrow &= cnt >= 2
    return components(narrow, dE, org, pitch, min_thick=0.08, max_thick=g - 0.04, min_vol=0.02)


def trapped(mask, org, pitch):
    lab, n = ndi.label(~mask)                      # 6-connected empty space
    outside = lab[0, 0, 0]
    out = []
    for i, sl in enumerate(ndi.find_objects(lab), 1):
        if i == outside:
            continue
        sub = lab[sl] == i
        cnt = int(sub.sum())
        if cnt < 5:
            continue
        lo = idx_to_mm([s.start for s in sl], org, pitch) - pitch / 2
        hi = idx_to_mm([s.stop for s in sl], org, pitch) - pitch / 2
        out.append(dict(vol=round(cnt * pitch ** 3, 2), lo=[round(float(v), 1) for v in lo], hi=[round(float(v), 1) for v in hi]))
    return out


def overhang(mesh, ang=45.0):
    """per print orientation (up axis): area of faces facing down within ang of the horizontal and not on the bed"""
    res = {}
    n = mesh.face_normals
    a = mesh.area_faces
    c = mesh.triangles_center
    for ax, nm in ((0, "x"), (1, "y"), (2, "z")):
        for sg in (1, -1):
            up = np.zeros(3)
            up[ax] = sg
            h = c @ up
            low = h.min()
            nz = n @ up
            down = nz < -np.cos(np.radians(ang))
            off_bed = h > low + 0.05
            res[("+" if sg > 0 else "-") + nm] = round(float(a[down & off_bed].sum()), 1), round(float(a[down & ~off_bed].sum()), 1)
    return res


def audit(name):
    mesh, pitch = load(name)
    m, org = voxelise(mesh, pitch)
    r = dict(name=name, pitch=pitch, size=[round(float(v), 2) for v in mesh.extents], volume=round(float(m.sum()) * pitch ** 3, 1),
             watertight=bool(mesh.is_watertight))
    r["thin_1.0"] = thin_walls(m, org, pitch, VENDOR["wall_small"])
    r["thin_0.8"] = thin_walls(m, org, pitch, 0.8)
    r["thin_0.5"] = thin_walls(m, org, pitch, 0.5)
    r["thin_2.0"] = thin_walls(m, org, pitch, VENDOR["wall_large"]) if max(mesh.extents) > 90 else []
    r["gaps_0.5"] = thin_gaps(m, org, pitch, 0.5)
    r["trapped"] = trapped(m, org, pitch)
    r["overhang"] = overhang(mesh)
    return r


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("parts", nargs="*")
    ap.add_argument("--json")
    args = ap.parse_args()
    names = args.parts or list(PARTS)
    out = []
    for nm in names:
        if not os.path.isfile(os.path.join(CAD, PARTS[nm][0])):
            print("skip (no file)", nm)
            continue
        r = audit(nm)
        out.append(r)
        print("== %s  %s mm  vol %s  pitch %s  watertight %s" % (nm, r["size"], r["volume"], r["pitch"], r["watertight"]))
        for k in ("thin_1.0", "thin_0.8", "thin_0.5", "thin_2.0", "gaps_0.5", "trapped"):
            print("  %s: %d" % (k, len(r[k])), "(top 6)" if len(r[k]) > 6 else "")
            for c in r[k][:6]:
                print("     ", c)
        print("  overhang area [offbed, onbed] by up axis:", r["overhang"])
    if args.json:
        json.dump(out, open(args.json, "w"), indent=1)


if __name__ == "__main__":
    main()
