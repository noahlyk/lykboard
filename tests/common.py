"""Shared helpers for the steno-board test suite: repo paths, lazy pcbnew, cached file loads.

Standard library only (unittest).  pcbnew (KiCad 10 python), numpy (diffpair) and the CAD venv are
optional: tests that need them skip with a message instead of failing.
"""
import functools
import json
import os
import re
import shutil
import subprocess
import sys
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
PCB = os.path.join(ROOT, "pcb")
KICAD = os.path.join(PCB, "kicad")
TOOLS = os.path.join(PCB, "tools")
CAD = os.path.join(ROOT, "cad")
CAD_PY = os.environ.get("CAD_PY", os.path.expanduser("~/.cache/steno-cad-venv/bin/python"))
SLOW = os.environ.get("STENO_SLOW", "") not in ("", "0")

skip_unless_slow = unittest.skipUnless(SLOW, "slow test: run `make test-all` (sets STENO_SLOW=1)")


def need_cad_venv():
    if not os.path.exists(CAD_PY):
        raise unittest.SkipTest("CAD venv missing (%s): see cad/README.md" % CAD_PY)


def pcbnew():
    """The pcbnew module, or skip the test."""
    try:
        import pcbnew as p
        return p
    except ImportError:
        sys.path.insert(0, "/usr/lib/python3/site-packages")
        try:
            import pcbnew as p
            return p
        except ImportError:
            raise unittest.SkipTest("python pcbnew (KiCad) not importable")


def jload(path):
    with open(path) as f:
        return json.load(f)


@functools.lru_cache(maxsize=None)
def layout():
    return jload(os.path.join(PCB, "layout.json"))


@functools.lru_cache(maxsize=None)
def analog():
    return jload(os.path.join(KICAD, "libhmk-analog.json"))


@functools.lru_cache(maxsize=None)
def board(name="steno"):
    return pcbnew().LoadBoard(os.path.join(KICAD, name + ".kicad_pcb"))


@functools.lru_cache(maxsize=None)
def text(path):
    with open(path) as f:
        return f.read()


def mm(v):
    return v / 1e6


def py_assign(path, names):
    """Literal top-level assignments of a python file, read with ast (the file is not run)."""
    import ast
    out = {}
    for n in ast.parse(text(path)).body:
        if isinstance(n, ast.Assign) and isinstance(n.targets[0], ast.Name) and n.targets[0].id in names:
            try:
                out[n.targets[0].id] = ast.literal_eval(n.value)
            except ValueError:
                pass
    missing = set(names) - set(out)
    assert not missing, "not literal / not found in %s: %s" % (path, missing)
    return out


def run(cmd, timeout=900, **kw):
    return subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, **kw)
