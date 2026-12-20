#!/usr/bin/env python3
"""Builds docs/webhid/index.html from firmware/tools/webhid/{template.html,lib.js}, the Rust golden file, pcb/layout.json
and the calibration timings in firmware/calib/src/main.rs.
Run from anywhere: python3 firmware/tools/build-webhid.py
Then check it: node firmware/tools/check-webhid.js"""
import json
import pathlib
import re
import sys

root = pathlib.Path(__file__).resolve().parents[2]
fw = root / "firmware"
golden = json.loads((fw / "common/tests/golden/webhid.json").read_text())
layout = json.loads((root / "pcb/layout.json").read_text())
cli = (fw / "calib/src/main.rs").read_text()


def cli_number(pattern, what):
    m = re.search(pattern, cli)
    if not m:
        sys.exit(f"build-webhid: cannot find {what} in firmware/calib/src/main.rs (pattern {pattern})")
    return int(m.group(1))


# The CLI's own calibration timings, read from its source so the page cannot disagree with it.
timings = {
    "max_skipped": cli_number(r"const MAX_SKIPPED: usize = (\d+);", "MAX_SKIPPED"),
    "skip_after_s": cli_number(r"const SKIP_AFTER: Duration = Duration::from_secs\((\d+)\);", "SKIP_AFTER"),
    "give_up_after_s": cli_number(r"const GIVE_UP_AFTER: Duration = Duration::from_secs\((\d+)\);", "GIVE_UP_AFTER"),
    "rest_wait_s": cli_number(r"Measuring rest levels in (\d+) s", "the hands-off wait"),
}

# The config file's identity, from the CLI's config.rs (the page names and reads files exactly like it).
cfg_rs = (fw / "calib/src/config.rs").read_text()


def cfg_const(name, kind):
    m = re.search(rf'pub const {name}: {kind} = "?([^";]+)"?;', cfg_rs)
    if not m:
        sys.exit(f"build-webhid: cannot find {name} in firmware/calib/src/config.rs")
    return m.group(1)


config = {
    "config_format": cfg_const("FORMAT", "&str"),
    "config_version": int(cfg_const("VERSION", "i64")),
    "config_prefix": cfg_const("DOWNLOAD_PREFIX", "&str"),
    "config_ext": cfg_const("EXT", "&str"),
}

# Key index = position in layout.json (the firmware's key table is generated from the same file).
keys = [{"id": k["id"], "base": k["base"], "x": k["x"], "y": k["y"], "rot": k["rot"]} for k in layout["keys"]]
if len(keys) != golden["constants"]["num_keys"]:
    sys.exit("build-webhid: layout.json and the golden file disagree on the key count; regenerate the golden file")

data = {
    "K": {**golden["constants"], **timings, **config, "key_ids": [k["id"] for k in keys]},
    "layout": {"pitch": layout["pitch"], "keycap": layout["keycap"], "area": layout["keyArea"], "keys": keys},
}

template = (fw / "tools/webhid/template.html").read_text()
lib = (fw / "tools/webhid/lib.js").read_text()
if "</script" in lib:
    sys.exit("build-webhid: lib.js must not contain a closing script tag")
page = template.replace("/*DATA*/", json.dumps(data, separators=(",", ":")))
page = page.replace("/*LIB*/", lib)
out = root / "docs/webhid/index.html"
out.parent.mkdir(parents=True, exist_ok=True)
out.write_text(page)
print(f"{out} ({len(page) // 1024} KB)")
