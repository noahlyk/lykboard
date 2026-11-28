# Setup: tools to reproduce and check the board

Everything here runs on Linux (Arch). Nothing needs a cloud service.

| Tool | Used for | Notes |
|---|---|---|
| KiCad 10 (`kicad-cli`, python `pcbnew`) | generate, DRC, ERC, Gerbers | `pacman -S kicad`; the scripts import `pcbnew` from `/usr/lib/python3/site-packages` |
| Python 3 | all `pcb/tools/*.py` | run checks with `python3 -I` |
| Node.js | `pcb/tools/export-layout.js` | regenerates `pcb/layout.json` from `layout/layout.html` |
| Freerouting 2.5.0 jar + a Java 25 runtime | autorouter leftovers | the native CLI crashes; see `pcb/HANDOFF.md` section 4a for the checksum-verified jar and a user-space Temurin JRE 25 |
| `rsvg-convert` | 1:1 layout print | `layout/print/make-print.py` |

## Common commands

```
make check      # every PCB check on the committed board; prints one summary
make fab        # Gerbers + drill into pcb/fab/ (never committed, ask before uploading anywhere)
make layout     # layout.html -> pcb/layout.json
```

`make pcb` regenerates an **unrouted** board and overwrites `pcb/kicad/steno.kicad_pcb`: route afterwards
(`pcb/HANDOFF.md`, sections 4a and 5). Do not run it on a board you want to keep without a git commit.

## Where things are

- `layout/`: the locked key layout page and the 1:1 print.
- `pcb/`: the generator, router, checks, docs and the KiCad project (`pcb/kicad/`).
- `firmware/`: research and plan; the Rust firmware lives here once it exists (see `firmware/README.md`).
- Nothing is ordered. Ordering needs a human decision and the open blockers in `pcb/BUILD-REPORT.md`.
