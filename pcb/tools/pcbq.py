"""Small shared helpers for the board audit checkers (check_connectivity / check_mfg / check_power / check_si / check_parity).

Everything takes a pcbnew BOARD, so the unit tests can feed the same functions a synthetic or modified in-memory board."""
import collections
import math
import os
import sys

try:
    import pcbnew
except ImportError:                                     # KiCad's python on some distros
    sys.path.insert(0, "/usr/lib/python3/site-packages")
    import pcbnew

HERE = os.path.dirname(os.path.abspath(__file__))
PCB_DIR = os.path.dirname(HERE)
DEFAULT_PCB = os.path.join(PCB_DIR, "kicad", "steno.kicad_pcb")
M = 1e6                                                 # nm per mm


def mm(v):
    return v / M


def load(path=None):
    return pcbnew.LoadBoard(path or DEFAULT_PCB)


def pos(item):
    p = item.GetPosition()
    return (p.x / M, p.y / M)


def tracks(b):
    """(segments, vias)"""
    seg, via = [], []
    for t in b.GetTracks():
        (via if t.Type() == pcbnew.PCB_VIA_T else seg).append(t)
    return seg, via


def cu_layers(b):
    return [l for l in b.GetEnabledLayers().CuStack()]


def by_net(items):
    d = collections.defaultdict(list)
    for i in items:
        d[i.GetNetname()].append(i)
    return d


def all_pads(b):
    return [p for f in b.GetFootprints() for p in f.Pads()]


def zones(b, rule_area=False):
    return [z for z in b.Zones() if bool(z.GetIsRuleArea()) == rule_area]


def seg_ends(t):
    return (t.GetStart(), t.GetEnd())


def seg_len(t):
    return t.GetLength() / M


def ang_between(u, v):
    """angle in degrees (0..180) between two direction vectors"""
    nu, nv = math.hypot(*u), math.hypot(*v)
    if nu == 0 or nv == 0:
        return 180.0
    c = max(-1.0, min(1.0, (u[0] * v[0] + u[1] * v[1]) / (nu * nv)))
    return math.degrees(math.acos(c))


def finish(name, problems, summary, limit=12):
    """print problems + one summary line, exit 1 on any problem"""
    for p in problems[:limit]:
        print("  " + p)
    if len(problems) > limit:
        print("  ... %d more" % (len(problems) - limit))
    print("%s: %s" % (name, summary))
    sys.exit(1 if problems else 0)


def known(section, key, default=None):
    """a baseline of known open findings from pcb/audit_known.json (see its note); {} / default when the file is missing"""
    import json
    try:
        with open(os.path.join(PCB_DIR, "audit_known.json")) as f:
            return json.load(f)[section].get(key, default)
    except (OSError, KeyError, ValueError):
        return default
