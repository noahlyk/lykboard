# Solver benchmark (ARCHITECTURE.md 5.5, open check 4)

`solver-bench` (`brain-tools`), 2026-12-05, AMD Ryzen 9 5900X, one thread, release build, while two other builds ran
on the machine (times are indicative). lyk-steno-theory 294958c, its blob (`05-lyk-solver.bin`, LYKS v12, 28.3 MB,
64,910 words, 868,031 trie nodes) and its backups in raw keys (`lyk build --raw --out DIR`).

```
cargo run --release -p steno-brain-tools --bin solver-bench -- --blob DIR/05-lyk-solver.bin --dict DIR --step 1000
LYK_SOLVER_CORE=.../lyk-steno-theory/src/rules/solve/core.rs \
  cargo run --release -p steno-brain-tools --features reference --bin solver-bench -- ... --compare
```

Misses: every 1000th backup (outline -> the word lyk's rules made it for, as lyk's `solve --eval` takes them): 5,034
runs, 18,336 strokes, 3.64 strokes a run. "Right" = the solver's answer (what the board types) is the word;
"top 1" = its best reading is. Per stroke = the run asked again after each stroke, as keymux and the brain ask
(the working memory goes on from the run before).

| Beam | Right | Top 1 | Per stroke mean / p50 / p99 | Per miss (all its strokes) mean / p50 / p99 | Cold, whole run at once, mean / p99 |
|---|---|---|---|---|---|
| 32 | 67.4 % | 67.4 % | 168 / 111 / 834 us | 612 / 537 us / 1 ms | 629 us / 2 ms |
| 64 | 69.8 % | 69.8 % | 219 / 133 us / 1 ms | 797 / 689 us / 2 ms | 828 us / 2 ms |
| 128 | 71.3 % | 71.3 % | 289 / 162 us / 2 ms | 1 ms / 891 us / 3 ms | 1 ms / 3 ms |
| 512 (lyk) | 72.0 % | 72.0 % | 510 / 255 us / 3 ms | 2 / 2 / 5 ms | 2 ms / 5 ms |

Max per call 16-20 ms at every beam (the first calls, cold caches).

**Equivalence**: at beam 512, 0 of 5,034 answers and 0 of 5,034 five-best lists (text, cost, pieces) differ from
lyk's own decoder; lyk's time per miss on the same machine was mean 2 ms, p99 4 ms (the port is as fast).

## What it says about the ESP32-S3 (estimate, not measured)

A Zen 3 core at about 4.5 GHz does very roughly 50-70 times the integer work of one ESP32-S3 core at 240 MHz
(CoreMark per core, published figures), before the flash cache: the solver walks a 14 MB trie, so many reads miss
the 64 KB cache and go to QSPI flash. Scaled, beam 512 is tens of ms per stroke (far from the 2-5 ms target),
beam 32-64 about 8-15 ms plus cache misses. Accuracy costs 4.6 points from 512 down to 32. So: the hard deadline
(`Scratch::set_deadline`, best-so-far, resumes on the next stroke) is needed on the brain, beam 32-64 is the
starting point, keymux offload stays useful, and check 5 (a dev board reading the mapped lexicon) decides.

## Flash and address space

| Image | Size |
|---|---|
| lyk blob (LYKS) | 28.3 MB |
| flat lexicon (read in place) | 37.7 MB (nodes 13.9, end index 3.5, stems 9.0, names lane 3.8, spellings 1.9, rest) |
| packed dictionaries (lyk raw, 264,744 outlines, no word list) | 8.0 MB |

- Flash is 64 MB (W25Q512JV, rev B; `brain/partitions-64mb.csv`): two 3 MB app slots and `dict` (9.9 MB) below
  16 MB, `lexicon` (48 MB) above. The 32 MB table is gone.
- The ESP32-S3's MMU maps 512 pages of 64 KB (32 MB) of data-bus space for rodata, PSRAM and everything else: the
  dictionary and the lexicon cannot be mapped at once. They are read through a page window instead (next section).

## Page window (check 3 of 5.5, 2026-12-05)

`firmware/pages`: a partition is read through a window of 64 KB slots, each showing one page of it, the least
recently used remapped on a miss (on the brain: ROM `Cache_Dbus_MMU_Set` + `Cache_Invalidate_Addr`; on the host a
copy, `MemMapper`). The dictionary and the solver read through it value by value (copies, never references into a
page), or, the fast path, from a slice when the image (or a section of it) is mapped whole. Same blob and sample as
above (5,034 misses, 18,336 strokes, asked stroke by stroke):

```
solver-bench --blob 05-lyk-solver.bin --dict DIR --step 1000 --beams 32,512 --window 64,128,256 [--pin 14] [--compare]
steno-dict-pack --layout lyk --keymux-order --window 16,32,48 -o dict.bin $(ls DIR/0[23]-*.json | grep -v backups)
```

**Answers**: through every window size, pinned or not, 0 of 18,336 per-stroke answers differ from the model mapped
whole, at beams 32, 64 and 512; at beam 512 the whole model still matches lyk's own decoder on all 5,034 answers and
five-best lists. Plover's 4,437 cases pass through a two-page dictionary window.

**Reads**: a stroke reads the lexicon about 44,000 times at beam 32 and 141,000 at beam 512 (`--sections`): the
trie's nodes 29,000 / 90,000 and the edge masks 11,000 / 41,000; every other section a few hundred to 3,000. The
random-access tables (stem and word hash tables, spellings) touch 5-17 different pages each per stroke.

Page misses per stroke (mean / p99), lexicon only:

| Window | Beam 32 | Beam 512 | Reads through the window a stroke |
|---|---|---|---|
| 64 pages (4.2 MB) | 140 / 206 | 234 / 824 | all (44k / 141k) |
| 128 pages (8.4 MB) | 80 / 147 | 137 / 256 | all |
| 192 pages (12.6 MB) | 27 / 80 | 75 / 195 | all |
| 256 pages (16.8 MB) | 7 / 38 | 29 / 118 | all |
| 320 pages (21.0 MB) | 3 / 21 | 10 / 60 | all |
| 14.7 MB hot sections mapped whole + 64 pages (18.9 MB), the default | 96 / 130 | 115 / 157 | 2,500 / 5,250 |
| 14.7 MB whole + 96 pages (21.0 MB) | 67 / 110 | 91 / 143 | 2,500 / 5,250 |
| 14.7 MB whole + 128 pages (23.1 MB) | 31 / 63 | 55 / 115 | 2,500 / 5,250 |
| 21.0 MB whole + 64 pages (25.2 MB) | 57 / 87 | 67 / 100 | 840 / 1,580 |

Dictionary (8.0 MB), 20,000 lookups of its outlines in a random order and as many misses: 2.5 page misses a lookup
through 8 pages, 2.0 through 16, 1.2 through 32, 0.7 through 48, none through 128 (the whole image).

**Cost on the brain (estimates, not measured):** a miss is one MMU entry written and the old page's lines
invalidated in the data cache, then the usual cache refills from flash: say 10 us (the invalidate walks 64 KB of
tags; unmeasured). A read through the window instead of a slice costs a call, a page-table lookup and a copy: on the
host about 9 ns, so perhaps 30-60 cycles (0.15-0.25 us) on a 240 MHz core. So:

- everything through a 320-page window: about 30 / 100 us of misses but 44k / 141k windowed reads, 7-10 / 20-35 ms
  a stroke: too slow;
- the hot sections (the nodes, 13.9 MB, and the masks and word tables: 97 % of the reads) mapped whole and the rest
  through 64 pages: about 1-1.3 ms of misses and 0.4-1.3 ms of windowed reads a stroke at beam 32. This is the
  brain's default (`brain/src/main.rs`: 14 MB pinned + 64 pages for the lexicon, 32 pages for the dictionary, 320
  pages = 20 MB of virtual space above rodata and the 8 MB of PSRAM);
- more virtual space lowers the misses fast (128 pages: 31): not mapping PSRAM (the solver's working memory is a few
  hundred KB) would give 8 MB more.

**Cost of the abstraction on the fast path (measured, host):** the model mapped whole now reads through `Col`
(an enum: slice or pages) instead of plain slices: per stroke 162 -> 210-217 us at beam 32 and 510 -> 702-710 us at
beam 512 (+30-38 %, same machine, two back-to-back runs each, `--step 2000`). Answers unchanged. Making the model
generic over its storage (one copy compiled per kind) would remove it; not done yet.

Check 5 measures the real miss cost and per-read cost on a dev board. A smaller lexicon helps directly: the nodes as
12 bytes instead of 16 (3.5 MB less to pin), the stem tables at a higher load.
