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
| 32 | 67.4 % | 67.4 % | 165 / 109 / 821 us | 600 / 528 us / 1 ms | 585 us / 1 ms |
| 64 | 69.8 % | 69.8 % | 215 / 131 us / 1 ms | 782 / 676 us / 2 ms | 768 us / 2 ms |
| 128 | 71.3 % | 71.3 % | 289 / 162 us / 2 ms | 1 ms / 896 us / 3 ms | 1 ms / 3 ms |
| 512 (lyk) | 72.0 % | 72.0 % | 510 / 257 us / 3 ms | 2 / 2 / 5 ms | 2 ms / 5 ms |

(Re-run after the polish pass, flat format 2 and the model generic over its storage, 2026-12-05 evening; the first
run, format 1 before the page window, was within 1-3 % of it.)

Max per call 16-20 ms at every beam (the first calls, cold caches).

**Equivalence**: at beam 512, 0 of 5,034 answers and 0 of 5,034 five-best lists (text, cost, pieces) differ from
lyk's own decoder; lyk's time per miss on the same machine was mean 2 ms, p99 4 ms (the port is as fast).

## What it says about the ESP32-S3 (estimate, not measured)

A Zen 3 core at about 4.5 GHz does very roughly 50-70 times the integer work of one ESP32-S3 core at 240 MHz
(CoreMark per core, published figures), before the flash cache: the solver walks a 10 MB trie (14 MB in format 1), so many reads miss
the 64 KB cache and go to QSPI flash. Scaled, beam 512 is tens of ms per stroke (far from the 2-5 ms target),
beam 32-64 about 8-15 ms plus cache misses. Accuracy costs 4.6 points from 512 down to 32. So: the hard deadline
(`Scratch::set_deadline`, best-so-far, resumes on the next stroke) is needed on the brain, beam 32-64 is the
starting point, keymux offload stays useful, and check 5 (a dev board reading the mapped lexicon) decides.

**What the board does (2026-12-28):** beam 512, as keymux. A best-so-far answer is no answer for a word read inside
one stroke: cut short there, the stroke is its keys read back as sounds (`STWI` typed "stwih" for *city* on the
board), and keymux never types that. Through the brain's own path (dictionary lookups included, 26,159 strokes of
lyk's backups, every 700th, this machine loaded): per stroke mean 1.0 ms, p50 0.4, p90 3.1, p99 7.5, max 22 ms;
30 deadline checks a stroke on average, 434 at most, 35 us apart. Times 50-70, 40-49 % of strokes pass 30 ms, 18-26 %
pass 80 ms. A narrower beam is no way out for parity: at beam 32 only 58 % of those runs type exactly what beam 512
types. So the brain gives a stroke keymux's 30 ms first and, when that runs out, takes it back and reads it again
with up to 1.5 s once its ack is out, the F723 waiting patiently (`brain/README.md`, "Slow solver strokes").

**Remembered readings (2026-12-28):** a run's readings (the beam search, the solver's whole cost) do not depend on the
text before it, only their ranking does, by at most `CONTEXT_CAP` points either way. The brain's working memory keeps,
for the last 8192 runs read in full (`MEMO_RUNS`), the readings any word before could put first, and answers a run asked
again from them: the same answer (`tests/equivalence.rs`, `steno-diff TYPED=1`: 0 of 3,354 sequences differ from
keymux), in microseconds. Through the whole keyboard with time (`steno-diff TYPED=1`, lyk's backups every 3000th, each
run twice, a deadline check costing 2.1 ms of the brain's clock), stroke to typed p50 / p90 / p95 / p99 went from
28 / 312 / 459 / 743 ms to 17 / 144 / 281 / 591 ms; 64 % of the solver's questions were answered from memory. A run
struck for the first time costs what it did: a host-made table of single-stroke runs would be worth nothing measurable
(`WARM1=1`: the cost is in the joined runs), and the beam must stay at 512 for parity. What is left for a word struck the
first time is the solver's own speed on the chip, which only a measurement on the brain settles (its status detail
reports the longest hold-up of its loop, firmware 38dcf27 on).

## Faster on the chip (2026-12-29)

The owner's board, an hour of steno on brain `7597092`: the longest hold-up of the brain's loop 1,085 ms (one second
reading of a stroke), and solver words "way too slow". No time of a stroke on the chip had been measured; the brain
now measures it (below). What changed, each step held to keymux's and lyk's answers:

| Step | What | Measured (host; lyk's backups, beam 512, stroke by stroke) |
|---|---|---|
| Flat format 3 | A trie node is one word (class, vowel, below, letters, lookahead, the skip's gap, drop) and a count byte in a block of twelve; a position carries its node's lookahead and gap; a consonant's cost against an edge is a table by the edge's class; the beam's slots are eight bytes | Lexicon reads a stroke mean 139,882 -> 75,439, p95 557,883 -> 284,403. Cache lines fetched a stroke (`--dcache`: 64 KB, 8 ways, 32 B lines in front of the image) mean 9,546 -> 4,534, p95 28,591 -> 10,688, p99 49,968 -> 16,896. Trie 10.4 -> 4.6 MB, image 34.3 -> 27.6 MB. Page-window remaps a stroke (14 MB pinned + 64 pages) 76 -> 35 |
| The trie in RAM | The hottest 5.4 MB (node words, count blocks, masks, word text ends, known-word table) are copied into the PSRAM at start (`LEXICON_RAM`); the beam's lists are allocated first, so they lie in internal RAM | Not measurable on the host. A PSRAM line comes over eight data lines, a flash line over two or four; the brain times both at start (`brain status`) |
| A joined stroke alone | keymux looks every stroke up alone first, the solver included, and uses that answer only when no longer outline matched. The solver's answers are never macros (the packer checks every text, header flag `plain`), so the board asks about a joined stroke alone only then | Solver questions for 8,623 strokes 29,502 -> 12,057; see the table below |
| Slices | A stroke out of its first 30 ms is read on in slices of 25 ms between the link's transfers; the solver keeps the walk a slice cut short (the calls waiting, the stroke's readings) and goes on from it. Before: one second reading of up to 1.5 s, the stroke read from its start | `--slices` (1 to 8 steps a call): 0 of 12,150 strokes differ from one go |

`64 B` cache lines were tried in the model: 4,173 lines a stroke instead of 4,513, each twice as long: not taken.
Reading the run so far ahead while the board waits was tried and dropped: no gain on this sample (its first strokes
are solver strokes already), and it cost a few ms on every stroke.

The whole keyboard with time (`steno-diff TYPED=1 PASSES=1`, lyk's backups every 3000th: 1,677 sequences, 8,623
strokes, one every 180 ms, **a deadline check still costing 2.1 ms of the brain's clock**, the estimate made before
format 3, so the table shows what asking less and slicing give, not what the smaller trie and the RAM give):

| Build | Stroke to typed p50 / p90 / p95 / p99 / max, ms | Longest the brain's loop was busy | Differ from keymux |
|---|---|---|---|
| `bff8990` (before) | 23.9 / 254.9 / 404.9 / 700.9 / 1,408 | 947 ms | 0 |
| slices | 19.9 / 212.9 / 366.9 / 690.9 / 1,459 | 65 ms | 0 |
| slices, a joined stroke alone asked last | **17.9 / 141.9 / 225.9 / 371.9 / 706** | **35 ms** | 0 |

No key held past 200 ms, none left down, no report written over, no stroke dropped, the brain never lost, in any
row. Remembered readings are 4096 runs now (the trie's copy has the PSRAM): the second pass of `PASSES=2` gains
nothing on this sample (3,354 sequences are more runs than that); a word struck again in ordinary text does.

**What a stroke costs on the chip is still an estimate.** Per solver question the model above charges the old cost.
Counting instead (reads, cache lines, slot probes at the brain's 240 MHz, a PSRAM line 0.75 us against a flash line
1.1 to 2 us) a question is about a quarter of what it was, so stroke to typed p95 is somewhere between 40 and 100 ms
and p99 between 70 and 180 ms: the target (p95 under 40 ms, p99 under 100 ms) is **not shown met**. The brain settles
it: `lykboard-calib brain status` prints, since the brain started, the strokes its solver read, their time from the
stroke's frame to its answer queued at the median, 95 % and 99 % (the upper edge of a bucket: 1, 2, 3, 4, 6, 8, 10, 15, 20,
30, 40, 50, 60, 80, 100, 150, ... ms), the longest, how many took more than their first 30 ms, and a cache line's
fetch from flash and from where the trie is (4,096 reads spread over megabytes, timed at start).

What is left if the chip says it is not enough, in the order the numbers point: the walk's steps shared between
readings that go on with different sounds from the same positions (a third of the trie scans), the flash read in
quad mode at 80 MHz if the board's flash is wired for it (a line in 1.1 us instead of about 2), the PSRAM at 80 MHz,
the solver on the second core.

## Where the time goes, and what was taken out (2026-12-29, evening)

The board after format 3, the trie in RAM and the slices (brain `11d0f02`, `lykboard-calib brain status`, 69 solver strokes
of the owner's typing): half within 50 ms, 95 % within 1,500 ms, the longest 2,260 ms; 26 of 69 read in more than one go;
the longest hold-up of the brain's loop 235 ms; 65,535+ transfers with no frame. An order of magnitude from the target
(95 % under 40 ms, 99 % under 100 ms, the longest under 150 ms), and ten times what the estimate above gave.

`brain-bench` (`brain-tools`) is the host's model of it: every stroke through `steno_brain_core`'s `Brain` as the brain's loop
drives it, the lexicon and the dictionary read through counting pages laid out as the brain lays them out (5.6 MB in
PSRAM, 14 MB mapped whole, 64 and 32 pages of window), the ESP32-S3's data cache (64 KB, 8 ways, 32 B lines) in front
of all of it **and of the heap's PSRAM region**, the heap as esp-alloc lays it out (first fit over its regions in
order, the holes each call walks counted), and the solver's budgets on a clock that is the sum of what was counted:

```text
time = reads * (this machine's ns per read * 60)      the core's own work (--slowdown; --read-ns fixes the product)
     + lines from PSRAM * 1.14 us + from flash * 2.32 us     (both measured on the board, brain status)
     + page remaps * 30 us                                   (unmeasured: --remap-us)
     + heap calls * 0.4 us + holes walked * 0.05 us          (estimates)

cargo run --release -p steno-brain-tools --bin brain-bench -- --lexicon LEXICON --dict DICT \
    --runs .../lyk-steno-theory/out/lyk/02-lyk-backups.json --step 6000 [--slips 30] [--heap tlsf --internal 72,160] [--ahead 30]
```

LEXICON and DICT are `steno-lexicon-pack`'s and `steno-dict-pack`'s images of lyk's `out/lyk` (the backups left out of
the dictionary: they are the solver's). The strokes: a dictionary word, then a backup's run stroke by stroke, one
stream; `--slips` toggles one key of one stroke in that share of the runs. Generated data, never a tape. Every pass
must type what the pass without deadlines types (a digest per stroke; the tool fails otherwise). A block the heap puts
in the PSRAM is charged its lines once, when it is filled: what reading it back misses is not seen, so the heap's
share is a lower bound. Only the two line prices are the chip's own numbers; the core's factor of 60 is the estimate
it always was. The model says where to look, the status pages below say what is so.

**What it found** (backups every 6,000th: 3,856 strokes, 2,185 of them the solver's; first fit, 160 KB internal):

| Where | Per solver stroke, before | Root cause |
|---|---|---|
| The heap | 9,264 calls, 1.4 MB asked for (1.0 MB of it landing in PSRAM), 790,000 holes walked: half the modelled time, and 2 s of a 2.5 s stroke | (1) The engine's whole history (100 translations, their actions, their strings) was copied **before every stroke**, dictionary strokes too, and again for every slice, to have something to put back if the solver ran out: half of all heap calls. (2) The beam's lists: the list a stroke's readings gather in grew by doubling to thousands of positions every stroke (19,097 at most, 382 KB); the beam and its slot table, once grown for one long beam (8,430 positions, a 262 KB table), stayed that size **in the PSRAM for good**, so every later step probed and copied through the 64 KB data cache and pushed the trie out of it. (3) esp-alloc's default heap is first fit: with the remembered readings on it, every call walks its holes |
| Reading back | a sixth of the heap calls | A reading cut short was turned into text (the keys read back as sounds: every reading of the stroke listed again) though the stroke was about to be read again and the text thrown away |
| The loop | longest single go 301 ms (235 ms seen on the board) | Every question of a stroke had its own 30 ms; a stroke of several questions held the loop for all of them, and the strokes that had waited behind a slow one were all read in one call |
| The link | 65,535+ transfers with no frame | A busy brain held its line low for as long as it read (up to seconds): the F723 clocked transfer after transfer into a slave that was reading, not armed. And after every transfer the line was still low for the 50 us the brain needs to see the transfer's end: the F723 clocked again at once, into nothing; a stroke or a key that went out in such a transfer was sent again 30 ms later (100 ms while the brain was busy) |
| The core itself | 55 ms mean at the factor of 60 | The beam: `read_stroke` and the walk 34 % of this machine's time, the skips 20 %, the slot table 16 % (`perf`). Not touched: it must stay lyk's beam at 512 |

**What changed**, each step held to the typing of `main` before it (`883a921`: 0 of 33,886 strokes differ, and 0 of 21,499
with a key slipped in 40 % of the runs and undo strokes between; the equivalence tests against lyk's blob; `brain-bench`
0 differ in every row below):

- **A stroke given up costs nothing to take back.** The translator asks every question of a stroke before it changes
  anything; a reader that gives the stroke up (`Reader::gave_up`) makes it stop there, the history, the screen and
  the redo list as they were (`steno-engine/tests/give_up.rs`). No copy of the history before a stroke any more (only
  where a mode is on or the stroke is a repeat). Dictionary strokes: 10.8 -> 0.3 ms in the model.
- **The beam's lists have a home.** The beam, its two lists for the skips and the slot table keep the size they are
  reserved at and go to a spare when a beam outgrows it (one step in fourteen), back home for the next; a step's result
  comes from seven lists kept and used again; the list a stroke gathers in is the working memory's own. The brain makes
  them before anything else is on its heap: 72 KB the bootloader gave back (`dram2_seg`, unused until now) and
  160 KB as before, 222 KB of lists in internal RAM, which no cache stands in front of.
- **TLSF** instead of first fit (`ESP_ALLOC_CONFIG_HEAP_ALGORITHM`): no holes walked.
- **No answer is made of a reading that is thrown away**; the questions of one go share one budget; strokes that
  waited are read one a call. Longest single go 301 -> 59 ms.
- **The brain's line**: a busy brain asks once, until the F723 has a frame that says so, then lets go until it has
  something to send; and it lets go as soon as it sees the F723 clocking, not 50 us after the end. The F723 takes
  the line as a request only once it was let go since the last transfer (or 3 ms passed).
- **Strokes are read ahead.** The keyboard chip already tells the brain of a chord when its first key comes up (the
  first-up question). The brain now reads that stroke on the time until the last key is up (`Brain::read_ahead`, goes
  of 10 ms between transfers): every question asked, nothing typed, the stroke taken back; when the stroke comes its
  readings are remembered, or the walk cut short is there to go on from. A chord that becomes another stroke costs
  at most a go.

| Build (model: 559 ns a read, backups every 6,000th) | Stroke to answer, mean / p50 / p90 / p95 / p99 / max, ms | Heap calls a stroke | Longest go | Dictionary strokes |
|---|---|---|---|---|
| `883a921` (first fit, 160 KB) | 140 / 73 / 351 / 486 / 787 / 2,502 | 9,264 | 301 ms | 10.8 ms |
| no copy of the history | 113 / 57 / 281 / 389 / 786 / 2,637 | 4,660 | 443 ms | 0.4 ms |
| + lists at home, no reading back, one budget a go | 65 / 40 / 160 / 211 / 310 / 472 | 1,833 | 177 ms | 0.4 ms |
| + TLSF, 72 + 160 KB internal (this branch) | **68 / 42 / 170 / 223 / 321 / 516** | 1,964 | **59 ms** | **0.3 ms** |
| + read ahead for 30 ms | **38 / 1.1 / 133 / 189 / 285 / 486** | | 60 ms | 0.1 ms |
| + read ahead for 60 ms | 26 / 1.0 / 104 / 160 / 258 / 443 | | 54 ms | 0.1 ms |

(The third row was run at 477 ns a read, the rest at 559: the machine was busy; its heap column is first fit.) With a
key slipped in 30 % of the runs (every 3,000th backup, 4,426 solver strokes): 67 / 40 / 170 / 221 / 316 / 518, and
32 / 1.0 / 126 / 178 / 272 / 478 read ahead for 40 ms. What is left is the core's own work, 81 % of the modelled time:
the target's median is met where a chord's keys take 30 ms to come up, its 95 % (40 ms) is **not**, on the board alone.

**On the chip it is still unmeasured.** `lykboard-calib brain status` now prints two more lines from the brain's own
clock (two pages of `steno_protocol::dict::Detail`, asked for like the overlay's status, relayed whole: no F723 update
needed for them): per solver stroke the mean from first go to answer, of that inside the solver, around it (the
dictionary, the engine) and between goes; strokes by goes (1, 2, 3-4, 5-8, more) and why a first go ran out (one
question or several); questions and how many remembered readings answered; beam steps, reads and remaps of both page
windows; strokes that waited behind another and for how long; the longest go; strokes read ahead and how many to the
end before they came. And the link and the memory: how long the slave is not armed after a transfer, how long the F723
takes to clock a frame the line asked for, how many of the solver's 12 lists lie in internal RAM, the heap's kind and
what the start left free. `brain-bench` prints the same page for its own pass, to read one against the other.

**Next, in the order the numbers point:** the solver's own steps (the skips' second and third round, the count
blocks' decoding, a slot table probe per child matched); keymux, when it is there, has every stroke's reading in two
milliseconds: asked first instead of after the brain's own (`SOLVER_OFFLOAD`, which keymux does not answer yet), a
solver stroke is a round trip; the PSRAM at 80 MHz; the F723's link task woken by a stroke instead of its 1 ms tick.

## Round two: the beam's own steps, and what the chip says (2026-12-29, night)

**The chip, measured** (`lykboard-calib brain status`, both chips on `cd9adea`, 22 solver strokes of the owner's typing,
read 22:54 UTC; a small sample): half within 4 ms (70 strokes read ahead, 66 of them to the end before they came),
95 % and the longest 276 ms; 38.6 ms from first go to answer on average = 34.9 ms in the solver + 3.2 ms around it +
0.3 ms between goes; 11 beam steps a stroke, so **3.2 ms a beam step**. The model's sample has 24 steps a stroke at
1.9 ms of the core's work each (2.4 ms with its cache lines): the chip is about a third slower than the model, a
factor near 80 where the model takes 60. 12 of 12 lists in internal RAM, TLSF, a line 2,330 ns from flash and 1,140 ns
from the PSRAM, as modelled. The longest single go 92 ms, the longest the loop was held up 174 ms.

**What a step is** (counted, backups every 6,000th, 53,205 steps in 2,185 solver strokes): 366 positions stepped,
2,202 children looked at (340 of them the root's) of which 316 match, 366 "a sound the word does not have"
candidates, then the skips: 755 positions looked at, 104 with a child to skip into, 884 children, 243 offers. 1,100
offers to the slot table in all, 808 positions in the beam built, 470 within the limit, a selection of the best 512
in three steps of ten. The scores are whole numbers already; nothing in a step divides. So a stroke is 24 steps of
about 3,000 child words read and 1,100 table probes, and the 95th percentile is 111 steps: the volume is the cost.
Pruning the candidates over the limit before they reach the table was looked at and left: the order positions enter
the beam in decides ties (which equal-cost positions the selection keeps), so a candidate dropped has to be found
again when its node comes back cheaper, and that lookup costs most of what the drop saves (about 6 % of a step).

**What changed** (typing held to `main` `cd9adea` by `brain-bench`'s new `typing digest`, one number for everything
the stream types: the same before and after on three streams, every 6,000th backup, every 1,700th with a key slipped
in 30 % of the runs, every 977th with 10 %; `solver-bench --compare --step 50`: 0 of 5,683 answers and five-best lists
differ from lyk's own decoder at beam 512; `--slices --step 100`: 0 of 2,823; the equivalence tests against lyk's
blob; `brain-bench` 0 of 3,856 and 0 of 7,736 strokes differ under the budgets):

- **A node's children without a loop** (`Model::kids`): the count block's bytes before the node's added up a word at
  a time (a step a node before, six and a half on average, for every position expanded).
- **The children as a plain slice** when the trie is in memory (`Column::mem`; it is on the brain: the copy in the
  PSRAM): before, every child read asked the column whether it was paged.
- **The slot table in 32-bit words**: an entry is two words, the node and an 8-bit stamp in the first, so a probe
  reads and compares one word (it was a 64-bit entry with a 16-bit stamp, two words read and four compared on the
  LX7). The home table is wiped every 255 beams (32 KB of internal RAM), the wide table has its own stamp and is wiped
  every 255 wide beams. The checks a probe made on the way (which table, whose stamp) are made once a beam.
- **The first round of skips copies one position in seven**: lyk copies the root's candidates and the whole beam
  (808 positions of 20 bytes) and then passes over those with no child to skip into; the same test is made before
  the copy.
- **A beam that fits its width goes straight into its list** (two of three): counted first, copied once.
- **Few enough endings are not weighed** (`keep_ends`): their texts were written out and looked up, then all kept.

| Build (`--profile brain`, backups every 6,000th, best of three runs each, back to back) | This machine per solver stroke, mean / p95 / p99, ms | Instructions a solver stroke (`perf stat`, user) | Model: stroke to answer mean / p50 / p90 / p95 / p99 / max, ms |
|---|---|---|---|
| `cd9adea` | 0.736 / 2.604 / 4.023 | 9.14 M | 56.9 / 35.5 / 140.4 / 183.6 / 265.7 / 424 |
| this branch | **0.628 / 2.175 / 3.387** | **6.91 M** | **50.5 / 31.9 / 122.5 / 160.4 / 232.9 / 368** |
| `cd9adea`, read ahead for 30 ms | | | 31.9 / 1.0 / 115.0 / 162.0 / 256.3 / 421 |
| this branch, read ahead for 30 ms | | | 24.1 / 1.0 / 89.1 / 129.1 / 204.6 / 349 |

With a key slipped in 30 % of the runs (every 3,000th, 4,426 solver strokes): 58.0 / 34.9 / 146.4 / 190.6 / 272.5 / 445
before, 50.8 / 30.9 / 127.1 / 166.0 / 236.7 / 391 now. Instructions fell by 24 %, this machine's time by 15 %: the
desktop waits for its memory (the trie is 5 MB, its cache half a megabyte), the brain's lists are in RAM with no cache
in front and its core runs an instruction in a cycle or two, so the chip should follow the instructions more than the
desktop's clock does. **Not measured on the chip.** The targets (95 % under 40 ms, 99 % under 100 ms) are **not met**
in the model, by a factor of three to four with the keys' 30 ms, and the chip is slower than the model.

`--profile brain` (`firmware/Cargo.toml`) builds the host tools at the brain's own opt-level 3; the tables above this
section were run at the workspace's `s`, where `cd9adea` reads 0.766 / 2.669 / 4.241 ms. The instructions:
`perf stat -e instructions:u` of `brain-bench --host-only --step 6000`, less the same with `--limit 0`, over the two
passes and 2,185 strokes.

**What held the loop for 174 ms**, and the longest go at 92 ms against budgets of 10, 25 and 30:

- `Session::on_frame` took a go at whatever was being read before it looked at the frame, a stroke read ahead
  included; the frame then brought that stroke and its first go followed at once: two goes, the link not served
  between them. Now only an answer that is owed is worked on there; reading ahead is the wait loop's.
- A go ends only between two steps of the beam. `brain-bench` now prints the stretches of a go with no look at the
  clock: from its start to the first look 2 ms on average (18 at most), between two looks 5 (20), and **from the last
  look to the end 13 (27)**: the last step, the stroke's beam settled, what ends there, the readings made into text.
  One look more, after the walk: out of time there, the walk is kept as one cut short with nothing waiting, and the
  next go does only the rest. A go is its budget and one stretch, not two (model: the longest go 54 -> 48 ms; the
  stretches on the chip are longer than the model's, see the 92 ms).
- The heap's internal RAM is all taken at the start (0 KB free) by design: 232 KB of heap for 222 KB of lists. It is
  not the stack's: `.stack` is 120,704 bytes of its own between `_bss_end` and `_stack_start` (`xtensa-esp32s3-elf-size
  -A`); what the heap cannot place in internal RAM goes to the PSRAM.

**The link**: the F723's brain task woke for a new stroke at its next millisecond tick; the scan now signals it
(`TO_BRAIN`, `app/src/steno.rs`) when it leaves a stroke or a first key up to send: half a millisecond sooner on
average, for the stroke and for the reading ahead. Built, not run on the board.

**Looked at and left as they are:**

- **Going on from the stroke before** is there already: a run's beams are kept stroke by stroke (`Progress`, four
  runs, `Model::advance`) and a run one stroke longer reads one stroke; a walk cut short is gone on with; readings are
  remembered by run. The 24 steps are the new stroke's alone.
- **The memory's clocks**: the caches are at esp-hal's largest (32 KB of code, 64 KB of data, 8 ways). The flash runs
  at 80 MHz. The PSRAM runs at esp-hal's default of 40 MHz; 80 MHz is in `PsramConfig` (`ram_frequency`), but esp-hal
  1.2.3 sets the octal PSRAM's clock without the timing tuning ESP-IDF does for 80 MHz (`psram/esp32s3.rs`: "this is
  unsupported for now"), and the trie's copy lives there: a bit read wrong is a word typed wrong. Not changed. What
  it could give is half of the PSRAM lines' share, about 5 % of a stroke.
- **The second core**: not done. The whole solver on core 1 keeps the link served but answers no sooner (0.3 ms of a
  38.6 ms stroke is between goes). Sooner needs the beam on both: the calls of a stroke's walk that wait side by side
  are independent and put out in a fixed order, so two cores can take them and the result stays lyk's; each core then
  needs its own slot table and lists (about 110 KB more of internal RAM: the stack has it to give) and the engine
  around the solver must not be touched from the second. At best the heavy strokes in half. It can be checked for
  equal answers on the host with two threads, but not for its timing or its stack without the chip.
- **keymux answering** (`SOLVER_OFFLOAD`): not done; keymux has no handler. With one, a solver stroke is a round
  trip of the link and USB.
- **Reading ahead from the chord's last key down** instead of its first key up would give the solver the time the
  chord is held (tens of ms) on top of the 30: the largest gain in sight for the board alone, and a change to what
  the keyboard chip tells the brain. Not done.

## Round three: what was around the solver, what held the loop, and the floor (2026-12-30)

**The chip, measured** (`lykboard-calib brain status`, brain `243eb9d`, 2.5 h of the owner's typing): 35 solver
strokes, half within 6 ms, 95 % within 500 ms, the longest 701 ms; 66.2 ms from first go to answer = 22.3 ms in the
solver + **43.5 ms around it** + 0.2 ms between goes; the longest single go **459 ms**, which was also the longest the
loop was held up; 6 strokes read in more than one go; 673 strokes read ahead, 670 of them to the end before they came.
Then the brain restarted by itself (05:36 UTC, nobody flashed it), and 8 strokes later: the longest go 92 ms, the loop
held up 195 ms.

Read together: a stroke that is read ahead to the end (670 of 673) costs nothing when it comes, so the six slow
strokes were ones that are **not read ahead**, and those are the strokes struck with a mode on (`Brain::read_ahead`
reads only where a stroke given up leaves no trace: no outline or wrap mode, no window of the board's own). The time
around the solver, the 459 ms go, the 195 ms and, most likely, the restart each have a cause in what those strokes do.

`brain-bench --mix N` is the model of it: N strokes of every kind on one history, as a session is (dictionary entries of
any length, entries that are commands or macros, undo, joined strokes after words, fresh random strokes, numbers; the
outline and wrap modes and the board's lookup and add windows among the commands unless `--no-modes`). The stream of
`--step` is the solver's runs alone, with a dictionary word between, and never has a mode on: it showed 1.2 ms around
the solver where the board showed 43.5.

**What it found, and what was done** (each held to the typing of the pass with no deadline, stroke for stroke):

| What | Evidence | Now |
|---|---|---|
| **The key groups of a reading** (`Reader::groups`: `{:outline:last}`, the outline modes after every stroke): the run read again from its first stroke with every reading traced, in working memory made new for the call (all of it in the PSRAM), with no budget and outside the solver's stopwatch | `--mix 3000` before: the longest go 451 ms = 32 ms the solver's readings + **413 ms key groups** (the board's 459 ms in kind); 8.8 s of key groups for 57 questions on this machine's time x60 | On what is left of the go's budget, and gone on with by the next go where it stopped (`Model::groups_in`; a traced walk cut short is kept like any other); one working memory kept for it, the run a stroke longer goes on from the run before; timed. `{:outline:last}` in no mode, which has nothing to put back, waits as a command and is run again (`engine::cut_at`, `Engine::resume`) |
| **A stroke in the board's own add or lookup window** was struck with no second go: its reading was typed cut short after the first budget, the keys read back as sounds (the `STWI` / "stwih" fault of 12-28, still there inside the window) | `--mix 20000`: 3,222 strokes typed differently from the pass with no deadline; `steno-diff` stops a sequence where a window opens, so it never saw it | Read on in slices like any stroke (`Brain::prompt_stroke` gives the stroke back when the solver runs out; the window is as it was). 0 of 20,003 differ |
| **The lookup window's search** read the whole packed dictionary (9.6 MB of flash, 318,019 entries) in one call | 480 ms in the model, one go | A piece a go: 32 goes, 17 ms the longest. Since 2027-01-02 the pass (`PackedDict::walk`, an 8 KB block between looks at the clock) begins at the word's first letter, 4 ms a go (`LOOK_AHEAD_US`), and keeps four bytes for each entry with that first letter, so Enter finds it over: 475 ms of flash (793 blocks, 178,000 lines at 2.33 us) and about 120 ms of the core (1.7 ms on a desktop, times 60 to 80) for a 9.5 MB image, **calculated**; what is left at Enter is 0.1 to 3.6 ms |
| **A copy of the whole history every go** while a mode is on or a stroke is a held repeat (made, put back, dropped) | `--mix 6000`: 35,000 copies, 6 ms the longest in the model | Not changed (a go that gives up needs it); counted and timed in the status now |
| **The overlay's compaction** erased its other bank when it came: seven sectors on end, some 50 ms each, with nothing serving the link | 195 ms held up after the restart, when keymux brought its entries; the longest go was 92 ms | The bank that is not live is erased ahead, a sector every 500 ms between transfers when no stroke is owed, the old header's sector first (`Overlay::tidy`); a compaction then only writes |
| **A go was its budget and up to three stretches** with no look at the clock: the stroke's readings listed before the first look (the budget started at that look), a step of the beam, and after the walk the settling, the endings and the text | Model, backups every 6,000th: start to first look 13.8 ms at most, between two looks 21.5, last look to end 27.2; the longest go 50 ms on budgets of 30 and 25 | The budget runs from the go's first question; one look more when a stroke is read (the text is the next call's); budgets 15 ms. Start to first 1.0 ms, between two 27.1, last to end 9.9; the longest go 38 ms |
| **Every reading of a stroke was listed** before all but the forty cheapest were thrown away: a list on the heap each | A dictionary stroke of 13 keys: 875,540 heap calls, 113 MB asked for, lists of 2.2 MB, 133 ms of this machine (8 s of the chip) | Costs first, a reading made only when it is among the first forty so far (`Model::readings_near`; `solver-bench --slices`: 0 of 3,174 strokes differ from all of them listed, 400 of them strokes of 11 to 20 keys). That stroke: 13 ms of this machine |
| **The heap's PSRAM (2.3 MB for everything) only filled**: remembered readings were bounded by count (4,096 runs: 1.4 MB at 2,177 runs here, 2.6 MB at the cap by that measure), the five lists a heavy stroke grows and the wide slot table each stayed the largest they had ever been (655 KB for a list of 32,768 positions) | The model's heap: 345,828 allocations found no room on the backups' stream. On the chip the first of those is a panic | Remembered readings within 640 KB (`MEMO_BYTES`), the lists kept within 768 KB from one run to the next (`KEPT_BYTES`, the largest halved first). 675 allocations still find no room in the model, 140 with its heap given the room the chip has (`--psram-kb 3241`: the model's start is 680 KB fuller than the chip's, its list heads are 64-bit): a heavy run's own lists (655 KB in one, 786 KB in the mixed stream) on top of what is kept. Not bounded: see below |
| **A panic left nothing behind**: the brain sat silent until the F723 reset it ten seconds later, and that reset clears what a start could have read | The restart at 05:36 cannot be told from here: a panic (an allocation with no room is the candidate above), a hang, or the F723's own reset | The panic handler keeps the message, the place and two return addresses in the RTC's RAM and restarts at once (after three panics right at a start it stays down, as before); the status says why the brain last started and what its last panic was |

**The numbers** (model as in round two: `--heap tlsf --internal 72,160 --read-ns 520`; times ms):

| Stream | Build | Stroke to answer mean / p50 / p95 / p99 / max | Longest go | Typing |
|---|---|---|---|---|
| backups every 6,000th, read ahead 30 ms | `1f61963` | 34.5 / 1.1 / 171.5 / 269.3 / 444 | 51 | digest `8a02db95252b2733` |
| | this branch | 38.4 / 1.6 / 184.7 / 288.0 / 470 | 38 | the same digest, 0 of 3,856 differ |
| `--mix 6000` | groups with no budget, one window stroke cut short | | 451 (mix 3000, this machine's clock x60) | 680 of 3,000 differ |
| | this branch (`--psram-kb 3241`) | 216 / 108 / 769 / 1,312 / 5,977 | 46 | digest `53820620f0afe2e9`, 0 of 6,000 differ |

The backups' stream is **slower by 11 % in the model**, and that is the price of two of the rows above: 1.6 ms a
stroke for budgets of 15 ms instead of 30 and 25 (more goes, each going through the translator again), 2.3 ms for
the memory given back (a list that was halved is doubled again by the next heavy stroke, a run forgotten is read
again, and the model charges a new block every line of its length, used or not: an upper bound). Both are one
constant each (`SOLVER_BUDGET_US` and `SOLVER_SLICE_US`; `KEPT_BYTES` and `MEMO_BYTES`): the loop back within 50 ms
and no panic for want of room were put before the tenth, and the owner can put them back. This machine's
instructions per solver stroke are what they were (6.87 M); the heaviest stroke of the mixed stream went from 133
to 13 ms of this machine.

**What one flash shows** (`lykboard-calib brain status`, two more pages, no F723 update; the tool has to be this
branch's to print them):

- `engine, every go at every stroke`: the longest go and what it was made of (the solver's readings, key groups,
  copies of the history, the rest), the most one go spent on that rest; key groups asked, cut short, their time;
  copies and their time; strokes struck with a mode on; the search's goes; the longest go at a stroke read ahead.
  The first fix holds when the longest go is under 50 ms with "key groups" a part of it and never the whole.
- `the loop held up, at most`: by a frame with a stroke, by work between transfers, by the dictionary overlay (and
  its longest single flash write or erase), by an update, by anything else; how many hold-ups reached 50 ms and
  which cause had the longest. The overlay's line is one sector's erase now, not seven.
- `the brain's last start`: the reset reason (power-on or the F723's line; software: a panic's restart or an
  update's; a watchdog; a brown-out) and the last panic's text and place. A restart with "no panic kept" and reason
  0x01 is the F723's doing or the supply's.
- In the link's page: the PSRAM free at the last look and the least at any look (one look every five minutes: it
  walks the heap).

**Still open:**

- **A beam step cannot be cut**: 27 ms at most in the model, about a third more on the chip. A go is its budget and
  one step, so the worst go is near 50 ms on the chip, not safely under it. Only the solver on the second core
  takes the link out of its reach.
- **The heap can still run out**: the pieces of one heavy run are one list that doubles (786 KB asked for in the
  mixed stream), its beams another megabyte. Nothing in the solver takes "no room" for an answer; it is a panic,
  now said in the status. More room is the lexicon's copy in RAM (5.6 of the 8 MB), which is speed: the owner's call.
- A stroke in an outline mode is still read with a copy of the history a go and its key groups traced: sliced, not
  fast. Nothing reads such a stroke ahead.

### The floor: what beam 512 costs on this chip

Counted on this machine (`perf stat -e instructions:u,cycles:u` of `brain-bench --host-only --step 6000`, less the same
with `--limit 0`, two passes, 2,185 solver strokes, 53,205 beam steps) and measured on the chip (status pages):

| | |
|---|---|
| Instructions a solver stroke (this machine's) | 6.87 M, 282,000 a beam step |
| Beam steps a solver stroke | 24 mean, 111 at the 95th percentile (the backups); 6 to 11 in the owner's typing |
| The chip, a beam step | 3.2 ms (22:54 reading, 11 steps a stroke) to 3.7 ms (this one, 6 steps): 770,000 to 890,000 cycles at 240 MHz, **2.7 to 3.1 cycles for each of this machine's instructions** (the LX7 needs more instructions for the same work, has no branch prediction to speak of, and two cycles a load) |
| Memory a step | about 100 cache lines from the PSRAM (1.14 us) and 30 from flash (2.33 us): 0.19 ms, **5 % of a step** |
| So a stroke, cold | 24 steps x 3.4 ms = 82 ms mean, 111 x 3.4 = 380 ms at the 95th percentile, as the model and the board both say |

What a step must do whatever the code (round two's count): 366 positions stepped, about 3,100 child words read and
tested, 1,100 offers to the slot table, 808 positions built, the best 512 selected. At the least the LX7 can do
them in (a load and a test 12 cycles a child, a probe 30, a position written 25, a selection of three passes of 10)
some 37,000 + 33,000 + 20,000 + 24,000 + 11,000 = **125,000 to 150,000 cycles, 0.5 to 0.6 ms a step**, and the
memory's 0.19 ms does not shrink with the code. So:

| | A step | A stroke of 24 steps | Of 111 (95th percentile) |
|---|---|---|---|
| Now | 3.2 to 3.7 ms | 77 to 89 ms | 355 to 410 ms |
| The floor for this beam on one core (hand-made inner loops, nothing else changed) | 0.7 to 0.8 ms | 17 to 19 ms | 78 to 89 ms |
| The same on both cores (the calls of a walk that wait side by side), at best | | 10 to 12 ms | 45 to 55 ms |

**A cold stroke at the 95th percentile of lyk's backups cannot be read in 40 ms at beam 512 on this chip**, not at the
floor and not on both cores; it can at the owner's 6 to 11 steps a stroke (4 to 9 ms at the floor, 20 to 40 ms now).
The factor between now and the floor is four to five, and round two's quarter fewer instructions was the cheap part
of it. What reaches the target is not reading the stroke when it comes:

- **Reading ahead hides it already**: 670 of 673 strokes were read to their end before they came (99.6 %; 158 of 159
  after the restart). The strokes that showed were the ones nothing read ahead (a mode on).
- **Reading ahead from the chord's last key down** instead of its first key up (the owner's call: it changes what the
  keyboard chip tells the brain, and a chord that grows costs a go). The model, backups every 6,000th, with the time
  a chord is held added to the 30 ms its keys take to come up:

  | Read ahead for (`--ahead`, with `--psram-kb 3241`) | Stroke to answer mean / p50 / p90 / p95 / p99 | Read to the end before they came |
  |---|---|---|
  | 30 ms (now) | 39.7 / 1.6 / 141 / 198 / 300 | 2,527 of 3,856 |
  | 80 ms (held 50 ms) | 22.3 / 0.4 / 93 / 157 / 254 | 3,296 |
  | 130 ms (held 100 ms) | 13.0 / 0.4 / 42 / 103 / 198 | 3,540 |

- **The readings of the words people strike, made on the PC and kept in the image**: what the board remembers of a
  run (its contenders, `Scratch::remember_readings`) is exactly what answers it again in a tenth of a millisecond,
  with the ranking by the word before still done on the board, so the answer is the same by construction. Made
  when the lexicon is packed, for the commonest words' outlines and every run they begin (3.5 strokes a word), a
  table of 150,000 runs is some 45 MB at 300 bytes a run: the lexicon's partition has 52 MB free. A run in the table
  is a hash probe and two flash lines instead of 20 to 400 ms: the only change in sight that is a factor of a
  hundred, and only for the runs in it (a slipped key is not). Not built: a pack step, a section of the image and
  its lookup, about a day with the checks.
- Not worth more: the PSRAM at 80 MHz (half of 5 %); the remembered readings kept across a restart (they are back
  after a few minutes of typing).

## Flash and address space

| Image | Size |
|---|---|
| lyk blob (LYKS) | 28.3 MB |
| flat lexicon (read in place, format 2) | 33.7 MB (nodes 10.4, end index 3.5, stems 9.0, names lane 3.2, spellings 1.9, rest); format 1 (sixteen-byte nodes) was 37.7 |
| packed dictionaries (lyk raw, 264,744 outlines, no word list) | 8.0 MB |

- Flash is 128 MB (W25Q01JV; `brain/partitions-128mb.csv`): two 2.5 MB app slots below 16 MB, `dict` (42.9 MB),
  `lexicon` (80 MB). The 64 MB table (`dict` 10.9 MB, `lexicon` 48 MB) still works.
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
five-best lists (re-checked with format 2: 64 and 128 pages, pinned and not, beams 32 and 512). Plover's 4,437 cases
pass through a two-page dictionary window.

**Reads**: a stroke reads the lexicon about 44,000 times at beam 32 and 141,000 at beam 512 (`--sections`): the
trie's nodes 29,000 / 90,000 and the edge masks 11,000 / 41,000; every other section a few hundred to 3,000. The
random-access tables (stem and word hash tables, spellings) touch 5-17 different pages each per stroke.

**Twelve-byte nodes (flat format 2, 2026-12-05):** a trie node is three words in the image (`PackedNode`: first child
23 bits, below 3, letters 6; lookahead; skip 16, flags 8, edge class 8), unpacked in registers; the packer refuses a
blob whose nodes do not fit (868,031 nodes of 8.4 M, 54 edge classes of 256). Nodes 13.9 -> 10.4 MB, the image 37.7
-> 33.7 MB, so the brain's 14 MB of pinned sections now hold the nodes and the next nine hottest tables (10 sections,
was 4): 98.5 % of the reads instead of 97 %. Page misses per stroke (mean / p99), lexicon only, format 1 -> 2:

| Window | Beam 32 | Beam 512 | Reads through the window a stroke |
|---|---|---|---|
| 64 pages, nothing pinned | 140 / 206 -> 136 / 198 | 234 / 824 -> 204 / 467 | all (44k / 141k) |
| 128 pages, nothing pinned | 80 / 147 -> 75 / 137 | 137 / 256 -> 127 / 230 | all |
| 14 MB pinned + 64 pages, the default | 96 / 130 -> **44 / 74** | 115 / 157 -> **69 / 105** | 2,500 / 5,250 -> 680 / 2,020 |
| 14 MB pinned + 128 pages | 31 / 63 -> **4.6 / 18** | 55 / 115 -> **14 / 36** | as above |

At 10 us a miss (estimate below) the default goes from about 1 ms of misses a stroke to 0.4 ms at beam 32, and with
4 MB more virtual space (128 pages) to 0.05 ms.

Format 1, page misses per stroke (mean / p99), lexicon only:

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
- the hot sections mapped whole and the rest through 64 pages, the brain's default (`brain/src/main.rs`: 14 MB
  pinned + 64 pages for the lexicon, 32 pages for the dictionary, 320 pages = 20 MB of virtual space above rodata
  and the 8 MB of PSRAM): with format 2 (the nodes, 10.4 MB, and nine more tables, 98.5 % of the reads) about
  0.45 / 0.7 ms of misses and 0.15 / 0.4 ms of windowed reads a stroke at beam 32 / 512 (format 1, the nodes,
  13.9 MB, and three tables, 97 %: about 1-1.3 ms of misses and 0.4-1.3 ms of windowed reads at beam 32);
- more virtual space lowers the misses fast (128 pages: 4.6 at beam 32): not mapping PSRAM (the solver's working
  memory is a few hundred KB) would give 8 MB more.

**Cost of the abstraction on the fast path (measured, host):** reading the whole-mapped model through `Col` (an
enum: slice or pages) cost 30-38 % a stroke. The model is now generic over its storage (`Model<'a, S>`, `Mapped`:
plain slices and `&str`, every call a slice's own; `Paged`: `Col` through the window or pinned sections), compiled
once per kind, and the brain holds the paged kind. Per stroke, same machine, back to back, `--step 2000` (5,034 /
2 = 2,517 misses), two runs each:

| Build | Beam 32 | Beam 512 |
|---|---|---|
| before the page window (`c87e67a^`) | 158-163 us | 500-516 us |
| page window, `Col` everywhere (`bf34eb8`) | 212-213 us | 691-714 us |
| generic, sixteen-byte nodes | 159-160 us | 508-521 us |
| generic, twelve-byte nodes (now) | 163-166 us | 504-520 us |

The unpacking of a twelve-byte node costs about 2 % at beam 32 on the desktop (none measurable at 512); on the brain,
where the nodes come through the flash cache, the smaller trie should more than pay for it (check 5).

Check 5 measures the real miss cost and per-read cost on a dev board. The lexicon could shrink further: the stem
tables at a higher load.
