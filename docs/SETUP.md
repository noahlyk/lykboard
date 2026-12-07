# Setup: tools to reproduce and check the board

Everything here runs on Linux (Arch). Nothing needs a cloud service.

| Tool | Used for | Notes |
|---|---|---|
| KiCad 10 (`kicad-cli`, python `pcbnew`) | generate, DRC, ERC, Gerbers | `pacman -S kicad`; the scripts import `pcbnew` from `/usr/lib/python3/site-packages` |
| Python 3 | all `pcb/tools/*.py` | run checks with `python3 -I` |
| Node.js | `pcb/tools/export-layout.js` | regenerates `pcb/layout.json` from `layout/layout.html` |
| Freerouting 2.5.0 jar + a Java 25 runtime | autorouter leftovers | the native CLI crashes; see `pcb/README.md` section 3 for the checksum-verified jar and a user-space Temurin JRE 25 |
| `rsvg-convert` | 1:1 layout print | `layout/print/make-print.py` |
| Rust (rustup, target `thumbv7em-none-eabihf`) | firmware (`firmware/`) | `rustup target add thumbv7em-none-eabihf`; commands in `firmware/README.md` |
| `dfu-util` | the first flash (USB-C, PP1 bridged) and every update | `cargo fw-flash` calls it |
| `probe-rs` or OpenOCD, with a CMSIS-DAP or ST-Link probe | optional: flash over SWD (J2); the first flash needs only the USB-C and `dfu-util` | chip name `STM32F723VETx` unverified |
| `uv` + Python 3.12 venv in `~/.cache/steno-cad-venv` | `make cad` (build123d) | the system Python is 3.14 and build123d has no wheels for it: `uv` needs network access to fetch Python 3.12 and the packages; commands in `cad/README.md` |
| `python-numpy` | field solver (`pcb/tools/diffpair.py`) and its tests | `pacman -S python-numpy` |
| `arm-none-eabi-objcopy` (or `llvm-objcopy`) | `cargo fw-flash` and the first-flash commands | `tools/flash.sh` picks the first one it finds |
| `stm32flash`, `tshark` + `usbmon` | optional: ROM UART recovery; polling measurement (`firmware/docs/benchmarking.md`) | not installed here |
| udev rule `firmware/tools/50-lykboard.rules` | non-root access to the calibration tool and DFU | **install before the first flash** (`firmware/README.md` "Flash" step 0); without it `cargo fw-flash` waits for ever |
| `espup`, `espflash` | brain firmware (`firmware/brain/README.md`) | |

## Common commands

```
make check      # every PCB check on the committed board; prints one summary
make fab        # Gerbers + drill into pcb/fab/ (never committed, ask before uploading anywhere)
make layout     # layout.html -> pcb/layout.json
```

`make pcb` regenerates an **unrouted** board and overwrites `pcb/kicad/steno.kicad_pcb`, and also rewrites `steno.kicad_pro`, the schematic and the UUIDs in `steno_fp.pretty/*.kicad_mod`: route afterwards
(`pcb/README.md`, section 3). Do not run it on a board you want to keep without a git commit.

`make test` (a few minutes; what it covers: `tests/README.md`) needs `python-numpy` for the field-solver tests;
`make test-all` also runs the checks, `make cad` and the firmware tests. Scratch goes under `~/.cache` (set
`TMPDIR=~/.cache/tmp`, never the RAM-backed `/tmp`).

## Where things are

- `layout/`: the locked key layout page and the 1:1 print.
- `pcb/`: the generator, router, checks, docs and the KiCad project (`pcb/kicad/`).
- `firmware/`: the Rust workspace (host-tested, never run on hardware; see `firmware/README.md`).
- `cad/`: 3D model and printable case (`make cad`).
- `docs/shopping-list.md` and `docs/bringup.md`: parts with prices, and the first power-up plan.
- Nothing is ordered. Ordering needs a human decision and the open items in `docs/STATUS.md`.
