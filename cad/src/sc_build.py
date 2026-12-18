#!/usr/bin/env python3
"""Make the SolidCraft batch files that turn the imported assembly STEP into the project cad/lykboard.sc.

    python3 cad/src/sc_build.py COMPONENT_LIST.json OUTDIR

COMPONENT_LIST.json is the reply of `component.list {"compact": true}` run in SolidCraft on a fresh import of
cad/step/lykboard-assembly.step (the tool saves a reply that large to a file).  OUTDIR gets three files for the
`batch` tool (`path`): step1.json (unlock the import, ground the case, one rigid group for everything that does not
move), step2.json (a slider joint "Travel <key>" from each switch base to its stem, 0 to -travel along Z, and a rigid
joint from the stem to its cap), step3.json (readable component names, the colours of the real parts, the motion study
"Press all keys").  Run them in that order, hide the joint glyphs (`browser.visibility {"folder": "joints",
"visible": false}`), return every key to 0, save.  Numbers come from cad/params.json (written by `make cad`).

STEP carries neither joints nor (in SolidCraft) colours, so both are made here; the switch comes in as two components,
the clear upper housing and the teal base, the base is the part the stem slides in."""
import collections, json, os, sys

HERE = os.path.dirname(os.path.abspath(__file__))
P = json.load(open(os.path.join(os.path.dirname(HERE), "params.json")))
TRAVEL = P["travel"]
COL = P["colors"]


def hexcol(rgb):
    return "#%02x%02x%02x" % tuple(round(255 * c) for c in rgb[:3])


def load(path):
    t = open(path).read()
    return json.loads(t[t.index("{"):])["components"]


def main(lst, out):
    comps = load(lst)
    byid = {c["id"]: c for c in comps}
    kids = collections.defaultdict(list)                  # parent component id -> [(component, occurrence)]
    for c in comps:
        for o in c["occurrences"]:
            kids[o["parent"]].append((c, o))

    def child_comps(name):
        """the components placed inside the component called `name` (first one with that name)"""
        top = next(c for c in comps if c["name"] == name)
        seen = collections.OrderedDict()
        for c, o in kids[top["id"]]:
            seen.setdefault(c["id"], c)
        return top, list(seen.values())

    def occs(cid):
        return [(o["id"], tuple(round(v, 3) for v in o["transform"][3][:2]) if o.get("transform") else (0.0, 0.0))
                for o in byid[cid]["occurrences"]]

    _, sw = child_comps("Switches")
    top_c = next(c for c in sw if "top" in c["name"])
    base_c = next(c for c in sw if "base" in c["name"])
    _, st = child_comps("Stems")
    _, cp = child_comps("Caps")
    base, stem, cap = (dict((xy, o) for o, xy in occs(c["id"])) for c in (base_c, st[0], cp[0]))
    assert set(base) == set(stem) == set(cap) and len(base) == len(P["keys"]), "key positions differ"
    keyat = {(k["X"], k["Y"]): k for k in P["keys"]}
    assert set(keyat) == set(base), "model keys and switch positions differ"

    leaf = [(o["id"], c["name"]) for c in comps if c["bodies"] for o in c["occurrences"]]
    moving = set(stem.values()) | set(cap.values()) | {o for o, n in leaf if n == "button cap"}   # the power button cap is not in the rigid group
    # the dongle (real shell halves + PCB + every part, wireless.dongle_pieces) is one rigid group that slides out of the back-wall pocket; in the
    # push-push variant it is rigid with the carrier, which is what slides
    DONGLE = "Dongle (stowed in the back wall)"
    dongle, dongle_comps = [], []
    if any(c["name"] == DONGLE for c in comps):
        dongle_comps = [c for c in child_comps(DONGLE)[1] if c["name"].startswith("dongle ")]       # not the push-push carrier, spring, pin
        dongle = [o for c in dongle_comps for o in (x["id"] for x in c["occurrences"])]
    pp = {n: o for o, n in leaf if n in ("pp carrier", "pp spring", "pp pin")}
    latch = P.get("wireless", {}).get("latch", "arm")
    moving |= set(dongle) | ({pp["pp carrier"]} if "pp carrier" in pp else set())
    case = next(o for o, n in leaf if n == "case")
    static = [case] + [o for o, n in leaf if o not in moving and o != case]
    root = next(c for c in comps if c["parent"] == 0)["id"]
    step1 = [{"command": "component.unlock", "params": {"component": root}},
             {"command": "occurrence.ground", "params": {"occurrence": case, "grounded": True}},
             {"command": "joint.rigid_group", "params": {"occurrences": static, "quiet": True}}]
    if len(dongle) + (1 if "pp carrier" in pp else 0) > 1:
        step1.append({"command": "joint.rigid_group", "params": {"occurrences": dongle + ([pp["pp carrier"]] if "pp carrier" in pp else []), "quiet": True}})
    step2 = []
    for xy in sorted(base, key=lambda p: keyat[p]["id"]):
        k = keyat[xy]
        step2.append({"command": "joint.as_built", "params": {"type": "slider", "a": base[xy], "b": stem[xy], "name": "Travel " + k["id"],
                                                               "limits": [[-TRAVEL, 0]], "quiet": True}})
        step2.append({"command": "joint.as_built", "params": {"type": "rigid", "a": stem[xy], "b": cap[xy], "name": "Cap " + k["id"],
                                                               "quiet": True}})

    # names and colours, by the container each component sits in
    step3, paint = [], collections.defaultdict(list)

    def name(c, new, colour=None):
        step3.append({"command": "component.rename", "params": {"component": c["id"], "name": new}})
        if colour:
            paint[colour].append(new)
    name(byid[root], "lykboard assembly")
    name(top_c, "Switch top (clear)", "switch_top")
    name(base_c, "Switch base (teal)", "switch")
    name(st[0], "Stem", "stem")
    name(cp[0], "Keycap F5 flat", "cap")
    so = P["standoff"]
    us = so["upper_stack"]
    sw_top_l, sw_bot_l = P["screws"]["top"]["length"], P["screws"]["bottom"]["length"]
    for cname, new, col in (("Standoffs", "Standoff M2 F-F hex AF %.1f x %g mm" % (so["across_flats"], so["lower_height"]), "standoff"),
                            ("Spacers", "Spacer M2 round %g mm" % us["spacer_h"], "spacer"),
                            ("Washers", "Washer ISO 7092 M2 %g mm" % us["washer_t"], "washer")):
        hexes = 0
        for c in child_comps(cname)[1]:
            if cname == "Standoffs" and len(c["occurrences"]) == 1:           # the round one of STANDOFF_ROUND (H22)
                name(c, "Standoff M2 F-F round OD %g x %g mm (H22)" % (P["standoff"].get("round_od", 3.0), so["lower_height"]), col)
            else:
                name(c, new + (" (rotated)" if hexes else ""), col)
                hexes += 1
    for cname, new, col in (("Screws (top)", "Screw top M2x%g button head" % sw_top_l, "screw"),
                            ("Screws (bottom)", "Screw bottom M2x%g countersunk" % sw_bot_l, "screw"),
                            ("Feet", "Foot %.1f mm" % P["thin"]["foot_h"], "foot")):
        name(child_comps(cname)[1][0], new, col)
    plate_kids = {c["name"]: c for c in child_comps("Top plate")[1]}
    name(plate_kids["plate"], "Top plate FR4 1.2 mm", "plate")
    name(plate_kids["guide"], "Plate glue guide line (white, underside)", "guide")
    case_kids = {c["name"]: c for c in child_comps("Case")[1]}
    name(case_kids["case"], "Case tray", "case")
    name(case_kids["tape"], "Tape", "tape")
    pcb_kids = {c["name"]: c for c in child_comps("PCB assembly")[1]}
    name(pcb_kids["pcb"], "PCB 4-layer 1.2 mm", "pcb")
    name(pcb_kids["J1"], "USB-C receptacle J1", "usb")
    # rev C parts (names as written by build.py / stepasm.py).  Run for real 2026-12-17 (solidcraft-cli); the slider axis must be given, the default is world Z.
    # Black cap / shell, natural colours for the bought parts; the button gets a slider joint "Travel power button" (0 to -PWR_SW_FULL along the
    # plunger axis, -Y in the CAD frame) between the switch and the cap, so the push can be driven like a key.
    wl = P.get("wireless", {})
    leafn = {n: o for o, n in leaf}
    for src, new, col in (("button cap", "Power button cap", "case"), ("SW700", "Power switch SW700 XKB5858-Z-F", "part"),
                          ("J700", "Cell connector J700 JST PH", "spacer"), ("U800", "Radio U800 E73", "part"), ("cell", "Battery YDL 403450", "cell"),
                          ):
        c = next((c for c in comps if c["bodies"] and c["name"] == src), None)
        if c:
            name(c, new, col)
    if "button cap" in leafn and "SW700" in leafn:
        sw_t = next(o for o in byid[next(c["id"] for c in comps if c["name"] == "SW700")]["occurrences"])["transform"][3][:3]
        step2.append({"command": "joint.as_built", "params": {"type": "slider", "a": leafn["SW700"], "b": leafn["button cap"], "name": "Travel power button",
                                                               "at": {"occurrence": leafn["SW700"], "point": sw_t, "z": [0, 1, 0]},
                                                               "limits": [[-wl.get("button_full_push", 2.0), 0]], "quiet": True}})
        step3.append({"command": "motion.study", "params": {"name": "Press power button", "steps": 10,
                      "keys": [{"joint": "Travel power button", "points": [[0, 0], [10, -wl.get("button_full_push", 2.0)]]}]}})
    if dongle:
        dn = {c["name"]: c for c in dongle_comps}
        lead = next((c for c in dongle_comps if c["name"] == "dongle PCB"), dongle_comps[0])
        lead_o = next(iter(byid[lead["id"]]["occurrences"]))["id"]
        lead_p = next(iter(byid[lead["id"]]["occurrences"]))["transform"][3][:3]
        ej = P.get("wireless", {}).get("dongle_eject", {}).get("max", 45.0)
        if latch == "arm":
            # axis = the pocket's outward direction (CAD +Y); 0 = seated with the tail flush, positive = pulled out of the back wall
            step2.append({"command": "joint.as_built", "params": {"type": "slider", "a": case, "b": lead_o, "name": "Eject dongle",
                                                                   "at": {"occurrence": lead_o, "point": lead_p, "z": [0, 1, 0]},
                                                                   "limits": [[0, ej]], "quiet": True}})
            step3.append({"command": "motion.study", "params": {"name": "Insert and eject dongle", "steps": 20,
                          "keys": [{"joint": "Eject dongle", "points": [[0, 0], [10, ej], [20, 0]]}]}})
        elif "pp carrier" in pp:
            pw = P["wireless"]["pushpush"]
            step2.append({"command": "joint.as_built", "params": {"type": "slider", "a": case, "b": pp["pp carrier"], "name": "Push-push carrier",
                                                                   "at": {"occurrence": pp["pp carrier"], "point": lead_p, "z": [0, 1, 0]},
                                                                   "limits": [[-pw["push"], pw["proud"]]], "quiet": True}})
            step3.append({"command": "motion.study", "params": {"name": "Push-push eject", "steps": 20,
                          "keys": [{"joint": "Push-push carrier", "points": [[0, 0], [10, pw["proud"]], [15, -pw["push"]], [20, 0]]}]}})
        for c in dongle_comps:
            col = "receiver" if c["name"].startswith("dongle shell") else "pcb" if c["name"] == "dongle PCB" else "usb" if "plug" in c["name"] else "part"
            paint[col].append(c["name"])
    for src, new in (("pp carrier", "Push-push carrier"), ("pp spring", "Push-push spring"), ("pp pin", "Push-push follower pin")):
        c = next((c for c in comps if c["bodies"] and c["name"] == src), None)
        if c:
            name(c, new, "receiver" if "carrier" in src else "metal")
    paint["part"] += [c["name"] for c in child_comps("Components (underside)")[1]]
    for col, names in paint.items():
        step3.append({"command": "appearance.assign", "params": {"components": names, "color": hexcol(COL[col]),
                                                                   "opacity": COL[col][3] if len(COL[col]) == 4 else 1}})
    step3.append({"command": "motion.study", "params": {"name": "Press all keys", "steps": 10,
                  "keys": [{"joint": "Travel " + k["id"], "points": [[0, 0], [10, -TRAVEL]]} for k in sorted(P["keys"], key=lambda k: k["id"])]}})
    os.makedirs(out, exist_ok=True)
    for fn, cmds in (("step1.json", step1), ("step2.json", step2), ("step3.json", step3)):
        json.dump({"commands": cmds}, open(os.path.join(out, fn), "w"))
    print("%d keys, %d static parts, %d commands (rename/colour/study)" % (len(base), len(static), len(step3)))


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])
