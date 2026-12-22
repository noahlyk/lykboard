# Finding any part: KiCad and the terminal

Every part on the board can be looked up by its LCSC number (`C151296`), its MPN or value (`SMF5.0A`), or its reference (`D300`). The data comes from `pcb/kicad/bom.csv`, the sorting sheet, the LCSC snapshot and the netlist, joined by `pcb/tools/parts_index.py`.

| You have | Do this |
|---|---|
| any number, name or reference, at a terminal | `python3 pcb/tools/part.py C151296` (also `D300`, `SMF5.0A`, `usb-c`, `group:A`): what it is, the bag, every reference, each pin and its net, the product link |
| a part number and want a page to search | `docs/parts-index.md` (by LCSC number, with MPN, value, package, references, bag, Mouser number, description) |
| a spreadsheet | `pcb/kicad/parts.csv`, one row per reference |
| KiCad, schematic editor | every symbol has hidden fields `LCSC`, `MPN`, `Description`, and its `Datasheet` field is the LCSC (or Mouser) product page. *Tools > Edit Symbol Fields* lists them as columns; select a symbol and press `E` to see them on one part |
| KiCad, a BOM with those columns | `kicad-cli sch export bom --fields 'Reference,Value,LCSC,MPN,Datasheet' --group-by LCSC -o bom.csv pcb/kicad/steno.kicad_sch` |
| KiCad, PCB editor | the same fields are on every footprint (hidden properties `LCSC`, `MPN`, `Description`, and `Datasheet`): select a footprint, press `E`, open the *Fields* tab; *Find* (`Ctrl+F`) and the Footprint Properties dialog read them too. The reference (`D300`) and the value (`SMF5.0A`) are always searchable |

What was checked: `kicad-cli` loads the schematic with 0 ERC violations and 0 differences to the board netlist, and a BOM export with the `LCSC` column returns `D300, SMF5.0A, C151296`. The board edit only adds or fills text properties: all 28 Gerber and drill files exported before and after are identical (timestamps ignored), and DRC is unchanged. What was **not** checked: the KiCad windows themselves (Edit Symbol Fields, the `E` dialogs, the Find box with all fields). The LCSC and Mouser links are built from the part numbers and were not opened.

## Keeping it current

- `python3 pcb/tools/parts_index.py` rewrites `parts.csv`, `parts-index.md` and the schematic fields (safe to run twice). Run it after `make_solder_groups.py` or a new order line.
- `pcb/tools/generate.py` calls the schematic part right after it writes the schematic, so a regenerated schematic keeps the fields.
- `check_all.sh` has a "Parts index" step and `make test` has `tests/test_parts_index.py`; both fail when the files are stale.
- The edits to `steno.kicad_sch` and `steno.kicad_pcb` only add or fill properties; nothing about copper, holes or the netlist changes. `generate.py` re-adds the schematic fields; after any board regeneration run `python3 pcb/tools/parts_index.py` once more for the footprints (`--check` tells you when to).
- A mistyped part number gets a suggestion: `part.py BLM21A6601SN1D` says `did you mean BLM21AG601SN1D?`.
