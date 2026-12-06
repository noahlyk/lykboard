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

- The flat lexicon, the dictionary and two 3 MB app slots do not fit the 32 MB flash: `brain/partitions.csv` gives
  the lexicon 17 MB. `partitions-64mb.csv` (W25Q512 class) fits.
- The ESP32-S3's MMU maps 512 pages of 64 KB (32 MB) for code, rodata and PSRAM together (TRM, to be confirmed for
  this use): with 8 MB of PSRAM mapped, 8 MB of dictionary and 30+ MB of lexicon cannot be mapped at once. Check 3
  of 5.5 is not met as planned. Ways out: map pages on demand (a small window cache over 64 KB pages), not map
  PSRAM (the solver's working memory is now a few hundred KB, not 7 MB), and shrink the lexicon (node index packed
  into the node, 16 -> 12 bytes; tables at a higher load; names lane optional): about 30 MB, still too much for
  one window with the dictionary.
