#!/usr/bin/env python3
"""Wall thickness audit of the printed dongle shell halves (reads the STLs shell.py wrote).

    ~/.cache/steno-cad-venv/bin/python cad/receiver/walls.py [limit_mm ...]      # default: 0.8 1.0

Method: voxelise at 0.1 mm, open the solid with a ball of radius limit/2 (erode, then dilate); what the opening removes is
material thinner than the limit.  Edge rounding of the voxel grid is removed by one more erosion of the difference, then
the remaining blobs are listed with their position in the shell frame (x across, s = -y from the plug edge, z = 0 PCB
underside).  Needs about 7 GB of RAM (trimesh voxelising) and 2 minutes: run it alone, with `bus acquire build`.  Exit 1 if anything thinner than the FIRST limit remains.  Sharp convex corners and the pin tips are not walls
and show up as small blobs of a few hundredths mm3: blobs under 0.02 mm3 are ignored."""
import os
import sys

import numpy as np
import trimesh
from scipy import ndimage

HERE = os.path.dirname(os.path.abspath(__file__))
PITCH = 0.1


def voxels(path):
    mesh = trimesh.load(path)
    vox = mesh.voxelized(PITCH).fill()
    return vox.matrix, vox.transform


def thin(matrix, limit):
    """solid voxels in material thinner than limit: not covered by any ball of diameter limit that fits inside the solid
    (Euclidean distance transforms: erosion = distance to the outside >= r, dilation = within r of the eroded core)"""
    r = limit / 2
    pad = np.pad(matrix, 1)
    core = ndimage.distance_transform_edt(pad, sampling=PITCH) >= r - 1e-9
    opened = ndimage.distance_transform_edt(~core, sampling=PITCH) <= r + 1e-9
    diff = pad & ~opened
    diff = ndimage.distance_transform_edt(diff, sampling=PITCH) > PITCH * 1.0      # one voxel of edge rounding off
    return diff[1:-1, 1:-1, 1:-1]


def audit(limits=(0.8, 1.0)):
    bad = False
    for name in ("bottom", "top"):
        matrix, tf = voxels(os.path.join(HERE, f"receiver-shell-{name}.stl"))
        for i, limit in enumerate(limits):
            blobs, n = ndimage.label(thin(matrix, limit))
            out = []
            for k in range(1, n + 1):
                idx = np.argwhere(blobs == k)
                vol = len(idx) * PITCH ** 3
                if vol < 0.02:
                    continue
                lo = trimesh.transform_points(idx.min(axis=0)[None] * 1.0, tf)[0]
                hi = trimesh.transform_points(idx.max(axis=0)[None] * 1.0, tf)[0]
                out.append((vol, lo, hi))
            tag = f"{name}: walls under {limit:.1f} mm: "
            if not out:
                print(tag + "none")
                continue
            if i == 0:
                bad = True
            print(tag + f"{len(out)} blob(s)")
            for vol, lo, hi in sorted(out, key=lambda t: -t[0])[:8]:
                print(f"    {vol:7.2f} mm3  x {lo[0]:+.1f}..{hi[0]:+.1f}  s {-hi[1]:.1f}..{-lo[1]:.1f}  z {lo[2]:+.1f}..{hi[2]:+.1f}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(audit(tuple(float(a) for a in sys.argv[1:]) or (0.8, 1.0)))
