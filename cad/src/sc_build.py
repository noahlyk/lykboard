#!/usr/bin/env python3
"""Build the SolidCraft project cad/lykboard.sc from the assembly STEP, headless, in four bounded runs.

    python3 cad/src/sc_build.py [OUTDIR] [--step cad/step/lykboard-assembly.step] [--out cad/lykboard.sc]

Needs `solidcraft-cli` on PATH.  Runs, each timed and each saved with SolidCraft's model cache (`run --save` writes it: the
file then opens with `saved_model:true, adopted:true` and does not recompute the STEP import):

  0 import   file.new + file.insert_step (the STEP's repeated parts are already ONE component with an occurrence per place) + component.list
  1 tree     unlock; one component `Key <id>` per key under `Keys` holding its switch top, switch base, stem, cap and SK6812 LED
             (occurrence.reparent keeps the shared definitions: still one mesh per distinct part); `Push-push latch` (carrier, spring,
             follower pin) and `Dongle` as their own sub-assemblies; readable names; colours
  2 joints   grounded case, ONE rigid group for everything that never moves, a slider `Travel <id>` per key (stem in the switch base,
             0 to -travel along Z), a rigid `Cap <id>` stem to cap, `Travel power button`, `Push-push carrier`, `Pull dongle out`;
             the 6 mm case's hook latch instead: `Press latch button`, `Latch pusher`, `Pull dongle out`
  3 studies  motion studies, joint glyphs hidden, every joint at 0

Numbers come from cad/params.json (written by `make cad`).  STEP carries neither joints nor colours (in SolidCraft), so both are made here."""
import argparse, collections, json, os, re, subprocess, sys, time

HERE = os.path.dirname(os.path.abspath(__file__))
CAD = os.path.dirname(HERE)
P = json.load(open(os.path.join(CAD, "params.json")))
TRAVEL = P["travel"]
COL = P["colors"]
WL = P.get("wireless", {})
LATCH_PRESS, LATCH_EJECT, DONGLE_OUT = 0.8, 5.0, 45.0      # hook latch: button travel, LB_EJECT of model.py, far enough to clear the wall


def hexcol(rgb):
    return "#%02x%02x%02x" % tuple(round(255 * c) for c in rgb[:3])


def cli(script, inp, out, results=None):
    """run one script with solidcraft-cli, return (seconds, results list)"""
    jp = os.path.join(os.path.dirname(script), os.path.basename(out) + ".json")      # next to the script, not next to the result
    cmd = ["solidcraft-cli", "run", script, "--save", out, "--results", "--json-out", jp, "--quiet"] + (["--in", inp] if inp else [])
    t = time.time()
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)
    dt = time.time() - t
    d = json.load(open(jp))
    return dt, (d["results"] if isinstance(d, dict) else d)


def write(path, cmds):
    json.dump({"commands": cmds}, open(path, "w"))


class Model:
    """the component list of the fresh import, indexed by the names the STEP gives"""

    def __init__(self, comps):
        self.comps = comps
        self.byid = {c["id"]: c for c in comps}
        self.occ = {}
        for c in comps:
            for o in c["occurrences"]:
                self.occ[o["id"]] = (c, o)
        self.leaf = [(o["id"], c["name"]) for c in comps if c["bodies"] for o in c["occurrences"]]

    def child_comps(self, name):
        top = next(c for c in self.comps if c["name"] == name)
        seen = collections.OrderedDict()
        for ch in top["children"]:
            c = self.occ[ch][0]
            seen.setdefault(c["id"], c)
        return top, list(seen.values())

    def occ_by_name(self, c):
        """occurrences of component c by the reference at the end of their name (SW45, LED7, H1 ...)"""
        return {o["name"].rsplit(" ", 1)[-1]: o for o in c["occurrences"]}


def build_stage1(M):
    comps, byid = M.comps, M.byid
    cmds, paint = [], collections.defaultdict(list)
    root = next(c for c in comps if c["parent"] == 0)["id"]

    def rename(c, new, colour=None):
        cmds.append({"command": "component.rename", "params": {"component": c["id"], "name": new}})
        if colour:
            paint[colour].append(new)

    cmds.append({"command": "component.unlock", "params": {"component": root}})
    rename(byid[root], "lykboard assembly")

    # ---- the keys: one component per key ---------------------------------------------------------------------------------------------
    _, sw = M.child_comps("Switches")
    top_c = next(c for c in sw if "top" in c["name"])
    base_c = next(c for c in sw if "base" in c["name"])
    _, st = M.child_comps("Stems")
    _, cp = M.child_comps("Caps")
    leds = [c for c in M.child_comps("Components (underside)")[1] if c["occurrences"][0]["name"].startswith("part LED_SK6812")]
    parts = {"top": M.occ_by_name(top_c), "base": M.occ_by_name(base_c), "stem": M.occ_by_name(st[0]), "cap": M.occ_by_name(cp[0])}
    assert all(len(v) == len(P["keys"]) for v in parts.values()), "key counts differ"
    led_occ = [o for c in leds for o in c["occurrences"]]
    assert len(led_occ) == len(P["keys"]), "one SK6812 per key expected"
    free = list(led_occ)
    cmds.append({"command": "component.create", "params": {"name": "Keys", "parent": root, "activate": False}})
    key_occ = {}
    for k in sorted(P["keys"], key=lambda k: k["id"]):
        name = "Key " + k["id"]
        cmds.append({"command": "component.create", "params": {"name": name, "parent": "Keys", "activate": False}})
        # the LED of a key is the nearest one on the board (all inside the key's 19.05 mm cell)
        led = min(free, key=lambda o: (o["transform"][3][0] - k["X"]) ** 2 + (o["transform"][3][1] - k["Y"]) ** 2)
        d = ((led["transform"][3][0] - k["X"]) ** 2 + (led["transform"][3][1] - k["Y"]) ** 2) ** .5
        assert d < 10, "no LED near %s (%.1f mm)" % (k["id"], d)
        free.remove(led)
        key_occ[k["id"]] = {p: v[k["ref"]] for p, v in parts.items()}
        key_occ[k["id"]]["led"] = led
        # the stem and the cap move as one: they are the children of one `Keycap` component, and the slider joint drives that component
        cmds.append({"command": "component.create", "params": {"name": "Keycap " + k["id"], "parent": name, "activate": False}})
        for p, o in key_occ[k["id"]].items():
            cmds.append({"command": "occurrence.reparent", "params": {"occurrence": o["id"], "parent": "Keycap " + k["id"] if p in ("stem", "cap") else name}})

    # ---- the dongle and the push-push latch -----------------------------------------------------------------------------------------
    DONGLE = "Dongle (stowed in the back wall)"
    dongle_comps, pp = [], {}
    if any(c["name"] == DONGLE for c in comps):
        _, kids = M.child_comps(DONGLE)
        dongle_comps = [c for c in kids if c["name"].startswith("dongle ")]
        pp = {c["name"]: c for c in kids if c["name"] in ("pp carrier", "pp spring", "pp pin")}
        assert len(pp) in (0, 3), "push-push parts missing: rebuild the STEP"
        if pp:
            cmds.append({"command": "component.create", "params": {"name": "Push-push latch", "parent": root, "activate": False}})
        for c in pp.values():
            cmds.append({"command": "occurrence.reparent", "params": {"occurrence": c["occurrences"][0]["id"], "parent": "Push-push latch"}})
        rename(next(c for c in comps if c["name"] == DONGLE), "Dongle")
        for c in dongle_comps:
            col = "receiver" if c["name"].startswith("dongle shell") else "pcb" if c["name"] == "dongle PCB" else "usb" if "plug" in c["name"] else "part"
            paint[col].append(c["name"])
        for src, new, col in (("receiver", "Dongle shell (closed)", "receiver"), ("latch pusher", "Latch pusher", "receiver"),
                              ("latch button", "Latch release button", "case"), ("latch spring", "Latch spring", "metal")):      # the 6 mm case (hook latch)
            c = next((c for c in comps if c["bodies"] and c["name"] == src), None)
            if c:
                rename(c, new, col)
        for src, new in () if not pp else (("pp carrier", "Push-push carrier"), ("pp spring", "Push-push spring"), ("pp pin", "Push-push follower pin")):
            rename(pp[src], new, "receiver" if "carrier" in src else "metal")

    # ---- names and colours of the shared definitions ---------------------------------------------------------------------------------
    rename(top_c, "Switch top (clear)", "switch_top")
    rename(base_c, "Switch base (teal)", "switch")
    rename(st[0], "Stem", "stem")
    rename(cp[0], "Cap F5 flat", "cap")
    so = P["standoff"]
    us = so["upper_stack"]
    sw_top_l, sw_bot_l = P["screws"]["top"]["length"], P["screws"]["bottom"]["length"]
    for cname, new, col in (("Standoffs", "Standoff M2 F-F hex AF %.1f x %g mm" % (so["across_flats"], so["lower_height"]), "standoff"),
                            ("Spacers", "Upper spacer, printed ring OD %g x %.2f mm" % (us["spacer_od"], us["spacer_h"]), "spacer"),
                            ("Washers", "Washer ISO 7092 M2 %g mm" % us["washer_t"], "washer")):
        hexes = 0
        if not any(c["name"] == cname for c in comps):                 # no washers with the one-piece printed ring
            continue
        for c in M.child_comps(cname)[1]:
            if cname == "Standoffs" and len(c["occurrences"]) == 1:           # the round one of STANDOFF_ROUND (H22)
                rename(c, "Standoff M2 F-F round OD %g x %g mm (H22)" % (so.get("round_od", 3.0), so["lower_height"]), col)
            else:
                rename(c, new + (" (rotated)" if hexes else ""), col)
                hexes += 1
    for cname, new, col in (("Screws (top)", "Screw top M2x%g %s" % (sw_top_l, P["screws"]["top"]["mode"].replace("button", "button head")), "screw"),
                            ("Screws (bottom)", "Screw bottom M2x%g countersunk" % sw_bot_l, "screw"),
                            ("Feet", "Foot %.1f mm" % P["thin"]["foot_h"], "foot")):
        rename(M.child_comps(cname)[1][0], new, col)
    pk = {c["name"]: c for c in M.child_comps("Top plate")[1]}
    rename(pk["plate"], "Top plate FR4 1.2 mm", "plate")
    rename(pk["guide"], "Plate glue guide line (white, underside)", "guide")
    ck = {c["name"]: c for c in M.child_comps("Case")[1]}
    rename(ck["case"], "Case tray", "case")
    if "tape" in ck:
        rename(ck["tape"], "Tape", "tape")
    bk = {c["name"]: c for c in M.child_comps("PCB assembly")[1]}
    rename(bk["pcb"], "PCB 4-layer 1.2 mm", "pcb")
    rename(bk["J1"], "USB-C receptacle J1", "usb")
    for src, new, col in (("button cap", "Power button cap", "case"), ("SW700", "Power switch SW700 XKB5858-Z-F", "part"),
                          ("J700", "Cell connector J700 JST PH", "spacer"), ("U800", "Radio U800 E73", "part"), ("cell", "Battery %g x %g x %g" % tuple(sorted(WL["cell"])), "cell")):
        c = next((c for c in comps if c["bodies"] and c["name"] == src), None)
        if c:
            rename(c, new, col)
    # the underside parts: the STEP names the definitions "lykboard 1.1.2.N"; their placements are named "part <footprint>@0 <ref>"
    seen = collections.Counter()
    for c in M.child_comps("Components (underside)")[1]:
        fp = re.sub(r"^part ", "", c["occurrences"][0]["name"].rsplit(" ", 1)[0]).replace("@0", "").replace("@", " rot ")
        seen[fp] += 1
        led = fp.startswith("LED_SK6812")
        new = ("LED " + fp[4:] if led else "Underside " + fp) + ("" if seen[fp] == 1 else " (%d)" % seen[fp])
        rename(c, new, "part")                                      # LEDs keep the part colour as before
    for c in ("Switches", "Stems", "Caps", "Keycaps"):                 # now empty: every placement lives in its Key component
        cmds.append({"command": "component.delete", "params": {"component": next(x for x in comps if x["name"] == c)["id"]}})
    return cmds, paint, key_occ, pp, dongle_comps


def build_stage2(M, key_occ, pp, dongle_comps, made):
    """joints.  `made` maps a component name made in stage 1 to its occurrence id.  A joint on a component's occurrence moves everything
    inside it, so the stem and cap (component `Keycap <id>`) need no rigid joint to each other, and the dongle (component `Dongle`) none
    between its 20 parts: the hierarchy holds them.  What never moves stays where the import put it, under the grounded case."""
    comps = M.comps
    leafn = {n: o for o, n in M.leaf}
    case = leafn["case"]
    # what a joint hangs on is grounded (the case, each switch base, the power switch): no rigid joint needed, the grounded flag is the anchor;
    # everything else is held by the hierarchy
    cmds = [{"command": "occurrence.ground", "params": {"occurrence": case, "grounded": True}}]
    cmds += [{"command": "occurrence.ground", "params": {"occurrence": key_occ[kid]["base"]["id"], "grounded": True}} for kid in sorted(key_occ)]
    if "SW700" in leafn:
        cmds.append({"command": "occurrence.ground", "params": {"occurrence": leafn["SW700"], "grounded": True}})
    for kid in sorted(key_occ):
        cmds.append({"command": "joint.as_built", "params": {"type": "slider", "a": key_occ[kid]["base"]["id"], "b": made["Keycap " + kid],
                                                             "name": "Travel " + kid, "limits": [[-TRAVEL, 0]], "quiet": True}})
    btn = leafn.get("button cap")
    if btn and "SW700" in leafn:
        sw_t = next(o for o in next(c for c in comps if c["name"] == "SW700")["occurrences"])["transform"][3][:3]
        cmds.append({"command": "joint.as_built", "params": {"type": "slider", "a": leafn["SW700"], "b": btn, "name": "Travel power button",
                                                             "at": {"occurrence": leafn["SW700"], "point": sw_t, "z": [0, 1, 0]},
                                                             "limits": [[-WL.get("button_full_push", 2.0), 0]], "quiet": True}})
    if "latch button" in leafn:                                         # hook latch: the arm is part of the case and does not bend here
        for part, name, lim in (("latch button", "Press latch button", [-LATCH_PRESS, 0]), ("latch pusher", "Latch pusher", [0, LATCH_EJECT]),
                                ("receiver", "Pull dongle out", [0, DONGLE_OUT])):
            c = next(c for c in comps if c["name"] == part)
            cmds.append({"command": "joint.as_built", "params": {"type": "slider", "a": case, "b": leafn[part], "name": name,
                                                                 "at": {"occurrence": leafn[part], "point": c["occurrences"][0]["transform"][3][:3], "z": [0, 1, 0]},
                                                                 "limits": [lim], "quiet": True}})
    if pp:
        pw = WL["pushpush"]
        carrier = pp["pp carrier"]["occurrences"][0]["id"]
        dongle = next(c for c in comps if c["name"] == "Dongle (stowed in the back wall)")["occurrences"][0]["id"]
        lead = next(c for c in dongle_comps if c["name"] == "dongle PCB")["occurrences"][0]["transform"][3][:3]
        cmds.append({"command": "joint.as_built", "params": {"type": "slider", "a": case, "b": carrier, "name": "Push-push carrier",
                                                             "at": {"occurrence": carrier, "point": lead, "z": [0, 1, 0]},
                                                             "limits": [[-pw["push"], pw["proud"]]], "quiet": True}})
        ej = (WL.get("dongle_eject") or {}).get("max", 45.2)
        cmds.append({"command": "joint.as_built", "params": {"type": "slider", "a": carrier, "b": dongle, "name": "Pull dongle out",
                                                             "at": {"occurrence": dongle, "point": lead, "z": [0, 1, 0]},
                                                             "limits": [[0, ej]], "quiet": True}})
    return cmds


def build_stage3(paint):
    cmds = []
    for col, names in paint.items():
        cmds.append({"command": "appearance.assign", "params": {"components": names, "color": hexcol(COL[col]),
                                                                  "opacity": COL[col][3] if len(COL[col]) == 4 else 1}})
    btn = WL.get("button_full_push", 2.0)
    pw = WL.get("pushpush") or {"proud": 5.0, "push": 1.5}
    ej = (WL.get("dongle_eject") or {}).get("max", 45.2)
    cmds.append({"command": "motion.study", "params": {"name": "Press all keys", "steps": 10,
                 "keys": [{"joint": "Travel " + k["id"], "points": [[0, 0], [10, -TRAVEL]]} for k in sorted(P["keys"], key=lambda k: k["id"])]}})
    cmds.append({"command": "motion.study", "params": {"name": "Press power button", "steps": 10,
                 "keys": [{"joint": "Travel power button", "points": [[0, 0], [10, -btn]]}]}})
    if not WL.get("pushpush"):
        # button in: the hook lets go, the spring throws the dongle out LATCH_EJECT (pusher and dongle together), then it is pulled out by hand
        cmds.append({"command": "motion.study", "params": {"name": "Eject dongle", "steps": 30,
                     "keys": [{"joint": "Press latch button", "points": [[0, 0], [5, -LATCH_PRESS], [10, -LATCH_PRESS], [15, 0]]},
                              {"joint": "Latch pusher", "points": [[0, 0], [5, 0], [10, LATCH_EJECT]]},
                              {"joint": "Pull dongle out", "points": [[0, 0], [5, 0], [10, LATCH_EJECT], [30, DONGLE_OUT]]}]}})
    else:
        # latched (0) -> first push (-push) -> let go: the spring throws it out (+proud) -> second push (-push) -> let go: latched (0)
        cmds.append({"command": "motion.study", "params": {"name": "Push-push eject", "steps": 40,
                     "keys": [{"joint": "Push-push carrier", "points": [[0, 0], [8, -pw["push"]], [16, pw["proud"]], [24, -pw["push"]], [32, 0]]}]}})
        cmds.append({"command": "motion.study", "params": {"name": "Pull dongle out", "steps": 20,
                     "keys": [{"joint": "Pull dongle out", "points": [[0, 0], [20, ej]]}]}})
    cmds.append({"command": "browser.visibility", "params": {"folder": "joints", "visible": False}})
    return cmds


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("outdir", nargs="?", default=os.path.expanduser("~/.cache/tmp/sc_build"))
    ap.add_argument("--step", default=os.path.join(CAD, "step", "lykboard-assembly.step"))
    ap.add_argument("--out", default=os.path.join(CAD, "lykboard.sc"))
    a = ap.parse_args()
    os.makedirs(a.outdir, exist_ok=True)
    j = lambda n: os.path.join(a.outdir, n)       # noqa: E731
    write(j("s0.json"), [{"command": "file.new", "params": {"name": "lykboard"}},
                         {"command": "file.insert_step", "params": {"path": os.path.abspath(a.step), "name": "lykboard assembly"}},
                         {"command": "component.list", "params": {"compact": True}}])
    dt, res = cli(j("s0.json"), None, j("s0.sc"))
    print("0 import   %6.1f s" % dt)
    M = Model(res[-1]["components"])
    c1, paint, key_occ, pp, dcomps = build_stage1(M)
    write(j("s1.json"), c1)
    dt, res1 = cli(j("s1.json"), j("s0.sc"), j("s1.sc"))
    made = {c["params"]["name"]: r["occurrence"] for c, r in zip(c1, res1) if c["command"] == "component.create"}
    print("1 tree     %6.1f s  (%d commands)" % (dt, len(c1)))
    c2 = build_stage2(M, key_occ, pp, dcomps, made)
    write(j("s2.json"), c2)
    dt, _ = cli(j("s2.json"), j("s1.sc"), j("s2.sc"))
    print("2 joints   %6.1f s  (%d commands)" % (dt, len(c2)))
    c3 = build_stage3(paint)
    write(j("s3.json"), c3)
    dt, _ = cli(j("s3.json"), j("s2.sc"), a.out)
    print("3 studies  %6.1f s  (%d commands) -> %s" % (dt, len(c3), a.out))


if __name__ == "__main__":
    main()
