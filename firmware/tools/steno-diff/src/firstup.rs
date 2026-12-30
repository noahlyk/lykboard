//! `firstup` mode: keys down and up at their own times, on keymux's engine and on the board.
//!
//! keymux's side is its whole engine (`StenoEngine`, built from the config's steno layer as the daemon builds it,
//! with a runner that refuses commands and no tape file): each key event goes to `press` / `release_at` at its time
//! and `tick` runs at every deadline the engine names, as the daemon's loop does. The board's side is the whole chain
//! with time (`brain-core/tests/sim`: the F723's scan and capture, the link, the brain, the typer, a host). The same
//! timeline goes to both (keymux's engine gets each key at the time the board's scan sees it, on the F723's
//! millisecond clock) and three things are held equal:
//!
//! - the strokes sent, in order: their bits and whether each is a repeat of a held stroke (keymux's from its overlay
//!   tape, the board's from the stroke frames the F723 sends the brain);
//! - when each was sent: the F723 has the stroke (its capture made it and queued it for the brain) within `LATE_MS`
//!   (default 25) after keymux's engine has it, never before. A stroke sent when its first key comes up costs the
//!   board one link round trip, a millisecond or two; while the brain's solver reads an earlier stroke the answer
//!   comes between two slices of that work (15 ms and a beam step). One sent only when every key is up would be
//!   later by the time the rest of the hand takes;
//! - what the host got, key by key, and its screen.
//!
//! The timelines are made from the entries of the config's own dictionaries that carry `{:firstup}`: taps with the
//! keys coming up in any order, a held base with the other keys tapped again and again (the same ones twice, a tap
//! held until it repeats, rolled into the next), an exempt key lifted first, words between, and keys of two entries
//! going down and up at random. Entries that run engine commands are left out (keymux's engine would run them here)
//! and counted.

use crate::sim;
use keymux::config::{Config, LayerKind, StenoConfig};
use keymux::keycode::KeyCode;
use keymux::steno::StenoEngine;
use keymux::steno::answer::EngineSetup;
use keymux::steno::overlay::OverlayHub;
use keymux::steno::translate::{OutputOp as KOp, StenoOutput, Translator as KTranslator};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};
use steno_brain_core::steno::Brain;
use steno_common::keytable::NUM_KEYS;
use steno_hands::capture::StenoMap;

/// One key event of a timeline: `key` is (stroke bit, which of the keys that press it).
#[derive(Clone, Copy, Debug)]
pub struct Ev {
    pub us: u64,
    pub key: (u8, u8),
    pub down: bool,
}

/// A stroke sent: when (us from the timeline's start), its bits, a repeat of a held stroke.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sent {
    pub us: u64,
    pub bits: u32,
    pub repeat: bool,
}

/// The keys that press each stroke bit alone, on the board and on keymux's keyboard, paired in order.
pub struct Keys {
    board: Vec<Vec<usize>>,
    keymux: Vec<Vec<KeyCode>>,
}

impl Keys {
    pub fn new(setup: &EngineSetup) -> Self {
        let main = setup.keys_by_bit().expect("the layer's key map");
        let aliases = setup.alias_keys().expect("the layer's aliases");
        let mut board = Vec::new();
        let mut keymux = Vec::new();
        for bit in 0..32u32 {
            let b: Vec<usize> = (0..NUM_KEYS)
                .filter(|&key| StenoMap::LYK.bits(key) == 1 << bit)
                .collect();
            let mut k: Vec<KeyCode> = main.get(&(1 << bit)).copied().into_iter().collect();
            k.extend(
                aliases
                    .iter()
                    .filter(|(slot, _)| *slot == bit as usize)
                    .map(|&(_, key)| key),
            );
            let n = b.len().min(k.len());
            board.push(b[..n].to_vec());
            keymux.push(k[..n].to_vec());
        }
        Self { board, keymux }
    }

    /// How many keys press `bit` on both.
    pub fn count(&self, bit: u8) -> usize {
        self.board[usize::from(bit)].len()
    }

    pub fn has_all(&self, bits: u32) -> bool {
        (0..32u8).all(|b| bits & (1 << b) == 0 || self.count(b) > 0)
    }
}

/// keymux's engine, fed key events with their times.
pub struct Keymux {
    engine: StenoEngine,
    /// The time of the running timeline's start
    base: Instant,
    seen_seq: u64,
    seen_repeats: u32,
}

/// The config's steno layer (the one named `steno`, else the first by name), as `EngineSetup::load` picks it.
fn steno_layer(config: &Config) -> StenoConfig {
    let mut layers: Vec<_> = config
        .layers
        .iter()
        .filter_map(|(layer, cfg)| match &cfg.kind {
            LayerKind::Steno(steno) => Some((layer.0.clone(), steno.clone())),
            LayerKind::Remap => None,
        })
        .collect();
    layers.sort_by(|a, b| a.0.cmp(&b.0));
    let at = layers.iter().position(|(n, _)| n == "steno").unwrap_or(0);
    layers.swap_remove(at).1
}

impl Keymux {
    pub fn new(cfg: &Path) -> Self {
        let config = Config::load_or_hint(&cfg.join("config.ron")).expect("the config loads");
        let mut steno = steno_layer(&config);
        // As the translator the other modes hold the board to: nothing before the first word, and a plugin's reading
        // never late
        steno.start_attached = true;
        steno.plugin_deadline_ms = 10_000;
        let history =
            keymux::steno::journal::new_shared(keymux::steno::formatter::Formatter::default());
        let mut engine = StenoEngine::from_config(&steno, false, cfg, None, &history, "steno")
            .expect("keymux's engine");
        // The dictionaries load on their own thread: `tick` takes them when they are there
        let began = Instant::now();
        while engine.dictionary_handle().is_none() {
            assert!(
                began.elapsed() < Duration::from_secs(300),
                "keymux's dictionaries never loaded"
            );
            std::thread::sleep(Duration::from_millis(20));
            let _ = engine.tick(Instant::now());
        }
        Self {
            engine,
            base: Instant::now(),
            seen_seq: 0,
            seen_repeats: 0,
        }
    }

    /// A fresh start, well after anything before it.
    fn fresh(&mut self) {
        self.engine.discard_chord();
        self.engine.normal();
        self.engine.start_fresh();
        OverlayHub::global().clear_tape();
        self.seen_seq = 0;
        self.seen_repeats = 0;
        self.base += Duration::from_secs(60);
    }

    /// The strokes the engine sent since the last look, from its tape.
    fn sent(&mut self, us: u64, out: &mut Vec<Sent>) {
        let snap = OverlayHub::global().snapshot();
        for entry in &snap.tape {
            if entry.seq < self.seen_seq {
                continue;
            }
            let from = if entry.seq == self.seen_seq {
                self.seen_repeats
            } else {
                out.push(Sent {
                    us,
                    bits: entry.stroke,
                    repeat: false,
                });
                0
            };
            for _ in from..entry.repeats {
                out.push(Sent {
                    us,
                    bits: entry.stroke,
                    repeat: true,
                });
            }
            self.seen_seq = entry.seq;
            self.seen_repeats = entry.repeats;
        }
    }

    fn take(
        &mut self,
        us: u64,
        output: Option<StenoOutput>,
        sent: &mut Vec<Sent>,
        ops: &mut Vec<KOp>,
    ) {
        self.sent(us, sent);
        ops.extend(output.map_or_else(Vec::new, StenoOutput::into_ops));
    }

    /// The engine's deadlines up to `us` (a held stroke's repeats), each at its own time.
    fn tick_to(&mut self, us: u64, sent: &mut Vec<Sent>, ops: &mut Vec<KOp>) {
        let end = self.base + Duration::from_micros(us);
        let mut last = None;
        for _ in 0..100_000 {
            let Some(at) = self.engine.next_deadline() else {
                break;
            };
            if at > end || last == Some(at) {
                break;
            }
            last = Some(at);
            let output = self.engine.tick(at);
            let at_us = at.saturating_duration_since(self.base).as_micros() as u64;
            self.take(at_us, output, sent, ops);
        }
    }

    /// Play a timeline, then `tail_us` more: the strokes sent and what was asked of the keyboard.
    pub fn play(&mut self, keys: &Keys, events: &[Ev], tail_us: u64) -> (Vec<Sent>, Vec<KOp>) {
        self.fresh();
        let (mut sent, mut ops) = (Vec::new(), Vec::new());
        for ev in events {
            self.tick_to(ev.us, &mut sent, &mut ops);
            let key = keys.keymux[usize::from(ev.key.0)][usize::from(ev.key.1)];
            let now = self.base + Duration::from_micros(ev.us);
            let output = if ev.down {
                self.engine.press(key, now);
                None
            } else {
                self.engine.release_at(key, now)
            };
            self.take(ev.us, output, &mut sent, &mut ops);
        }
        let end = events.last().map_or(0, |e| e.us) + tail_us;
        self.tick_to(end, &mut sent, &mut ops);
        (sent, ops)
    }
}

/// An entry that is sent early: its stroke and the keys whose coming up does not send it.
#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub bits: u32,
    pub exempt: u32,
}

struct Rng(u64);

impl Rng {
    const fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    const fn between(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo + 1)
    }
    const fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            v.swap(i, self.below(i + 1));
        }
    }
    /// A gap between two key events of one hand movement, us: from a scan apart to a slow finger.
    fn gap(&mut self) -> u64 {
        match self.below(10) {
            0 => self.between(250, 600),
            1..4 => self.between(600, 3_000),
            4..8 => self.between(3_000, 12_000),
            _ => self.between(12_000, 40_000),
        }
    }
}

/// A timeline being written.
struct Line<'a> {
    keys: &'a Keys,
    rng: &'a mut Rng,
    us: u64,
    events: Vec<Ev>,
    down: Vec<(u8, u8)>,
}

impl Line<'_> {
    fn key_of(&mut self, bit: u8) -> (u8, u8) {
        // Now and then the other key of a pair that shares a bit
        let n = self.keys.count(bit);
        let alias = if n > 1 && self.rng.chance(20) {
            self.rng.below(n) as u8
        } else {
            0
        };
        (bit, alias)
    }

    fn keys_of(&mut self, bits: u32) -> Vec<(u8, u8)> {
        (0..32u8)
            .filter(|b| bits & (1 << b) != 0)
            .map(|b| self.key_of(b))
            .collect()
    }

    fn set(&mut self, key: (u8, u8), down: bool) {
        if self.down.contains(&key) == down {
            return;
        }
        if down {
            self.down.push(key);
        } else {
            self.down.retain(|k| *k != key);
        }
        self.events.push(Ev {
            us: self.us,
            key,
            down,
        });
        self.us += self.rng.gap();
    }

    const fn wait(&mut self, lo_ms: u64, hi_ms: u64) {
        self.us += self.rng.between(lo_ms * 1000, hi_ms * 1000);
    }

    /// The keys of `bits` down in any order.
    fn press(&mut self, bits: u32) -> Vec<(u8, u8)> {
        let mut keys = self.keys_of(bits);
        self.rng.shuffle(&mut keys);
        for &k in &keys {
            self.set(k, true);
        }
        keys
    }

    fn release(&mut self, keys: &[(u8, u8)]) {
        let mut keys = keys.to_vec();
        self.rng.shuffle(&mut keys);
        for k in keys {
            self.set(k, false);
        }
    }

    fn release_all(&mut self) {
        let keys = self.down.clone();
        self.release(&keys);
    }

    /// A stroke struck: every key down, held, every key up.
    fn tap(&mut self, bits: u32) {
        let keys = self.press(bits);
        self.wait(15, 70);
        self.release(&keys);
    }
}

/// What a run of timelines found.
#[derive(Default)]
pub struct Found {
    pub timelines: usize,
    pub events: usize,
    pub strokes: usize,
    pub repeats: usize,
    pub differ: usize,
    pub kinds: BTreeMap<String, usize>,
    pub by_gesture: BTreeMap<&'static str, (usize, usize)>,
    /// How long after keymux the board sent each stroke, us
    pub late: Vec<u64>,
    pub left_out_commands: usize,
    pub left_out_keys: usize,
    shown: usize,
}

pub struct Run {
    pub keys: Keys,
    pub keymux: Keymux,
    /// keymux's translator with nothing typed: what an entry asks of the keyboard, and which entries are sent early
    pub fresh: KTranslator,
    pub dict: &'static [u8],
    pub lexicon: &'static [u8],
    pub brain: Option<Brain<'static>>,
    pub first_up: Vec<Entry>,
    pub words: Vec<u32>,
    pub found: Found,
    pub late_us: u64,
    usable: HashMap<u32, bool>,
    rng: Rng,
}

impl Run {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        setup: &EngineSetup,
        cfg: &Path,
        fresh: KTranslator,
        entries: &[(Vec<u32>, String)],
        dict: &'static [u8],
        lexicon: &'static [u8],
        seed: u64,
        late_ms: u64,
    ) -> Self {
        let keys = Keys::new(setup);
        let mut run = Self {
            keys,
            keymux: Keymux::new(cfg),
            fresh,
            dict,
            lexicon,
            brain: None,
            first_up: Vec::new(),
            words: Vec::new(),
            found: Found::default(),
            late_us: late_ms * 1000,
            usable: HashMap::new(),
            rng: Rng(seed),
        };
        for (strokes, _) in entries {
            let [bits] = strokes[..] else { continue };
            match run.fresh.first_up_exempt(bits) {
                Some(exempt) => {
                    if !run.keys.has_all(bits) {
                        run.found.left_out_keys += 1;
                    } else if run.usable(bits) {
                        run.first_up.push(Entry { bits, exempt });
                    } else {
                        run.found.left_out_commands += 1;
                    }
                }
                None => run.words.push(bits),
            }
        }
        run.first_up.sort_by_key(|e| e.bits);
        run.words.sort_unstable();
        run
    }

    /// Whether `bits` can be struck in a timeline: the board has its keys and it runs no engine command.
    fn usable(&mut self, bits: u32) -> bool {
        if let Some(&u) = self.usable.get(&bits) {
            return u;
        }
        let ops = self
            .fresh
            .clone()
            .stroke(bits)
            .map_or_else(Vec::new, StenoOutput::into_ops);
        let u = self.keys.has_all(bits) && !ops.iter().any(|op| matches!(op, KOp::Command(_)));
        self.usable.insert(bits, u);
        u
    }

    fn word(&mut self) -> u32 {
        loop {
            let bits = self.words[self.rng.below(self.words.len())];
            if self.usable(bits) {
                return bits;
            }
        }
    }

    fn entry(&mut self) -> Entry {
        self.first_up[self.rng.below(self.first_up.len())]
    }

    /// Entries held with the same base as `e`: the same exempt keys, the same ones of them in the stroke.
    fn family(&self, e: Entry) -> Vec<Entry> {
        self.first_up
            .iter()
            .filter(|o| o.exempt == e.exempt && o.bits & o.exempt == e.bits & e.exempt)
            .copied()
            .collect()
    }

    /// One timeline of a few gestures; the names of the gestures in it.
    fn timeline(&mut self) -> (Vec<Ev>, Vec<&'static str>) {
        let mut names = Vec::new();
        let mut rng = Rng(self.rng.next().max(1));
        let gestures = 1 + rng.below(4);
        // What each gesture strikes is chosen first: the line borrows the keys
        let mut plan = Vec::new();
        for _ in 0..gestures {
            // `ONLY=N`: every gesture is the one the number N picks below
            let kind = std::env::var("ONLY")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or_else(|| rng.below(100));
            let e = self.entry();
            let family = self.family(e);
            let other = self.entry();
            let words = [self.word(), self.word(), self.word()];
            plan.push((kind, e, family, other, words));
        }
        let mut line = Line {
            keys: &self.keys,
            rng: &mut rng,
            us: 0,
            events: Vec::new(),
            down: Vec::new(),
        };
        for (kind, e, family, other, words) in plan {
            let base = e.bits & e.exempt;
            let pick = |line: &mut Line<'_>| family[line.rng.below(family.len())];
            match kind {
                // Struck as any stroke: the keys come up in any order
                0..15 => {
                    names.push("tap");
                    line.tap(e.bits);
                }
                // A base held, the other keys tapped again and again
                15..45 if base != 0 => {
                    names.push("held base, taps");
                    let held = line.press(base);
                    line.wait(0, 60);
                    for _ in 0..=line.rng.below(5) {
                        let e = if line.rng.chance(35) {
                            e
                        } else {
                            pick(&mut line)
                        };
                        let rest = line.press(e.bits & !base);
                        line.wait(10, 70);
                        line.release(&rest);
                        match line.rng.below(10) {
                            0..2 => {}
                            2..7 => line.wait(5, 90),
                            _ => line.wait(90, 400),
                        }
                    }
                    line.release(&held);
                }
                // Rolled: the next keys go down while the last are coming up
                45..58 if base != 0 => {
                    names.push("held base, rolled");
                    let held = line.press(base);
                    let mut last: Vec<(u8, u8)> = Vec::new();
                    for _ in 0..2 + line.rng.below(4) {
                        let e = pick(&mut line);
                        let mut next = line.keys_of(e.bits & !base);
                        line.rng.shuffle(&mut next);
                        line.rng.shuffle(&mut last);
                        // interleave the last keys' ups with the next keys' downs
                        let (mut up, mut dn) = (last.into_iter(), next.clone().into_iter());
                        loop {
                            let go_up = line.rng.chance(60);
                            match (go_up, up.next(), dn.next()) {
                                (_, None, None) => break,
                                (true, Some(u), d) => {
                                    line.set(u, false);
                                    if let Some(d) = d {
                                        line.set(d, true);
                                    }
                                }
                                (false, u, Some(d)) => {
                                    line.set(d, true);
                                    if let Some(u) = u {
                                        line.set(u, false);
                                    }
                                }
                                (_, Some(u), None) => line.set(u, false),
                                (_, None, Some(d)) => line.set(d, true),
                            }
                        }
                        line.wait(5, 50);
                        last = next;
                    }
                    line.release(&last);
                    line.release(&held);
                }
                // An exempt key comes up first
                58..68 if base != 0 => {
                    names.push("exempt key up first");
                    let keys = line.press(e.bits);
                    line.wait(10, 60);
                    let (exempt, rest): (Vec<_>, Vec<_>) =
                        keys.iter().partition(|k| e.exempt & (1 << k.0) != 0);
                    let n = 1 + line.rng.below(exempt.len());
                    line.release(&exempt[..n]);
                    if line.rng.chance(40) {
                        // and goes down again before the rest
                        line.wait(5, 40);
                        for &k in &exempt[..n] {
                            line.set(k, true);
                        }
                    }
                    line.release(&rest);
                    line.release_all();
                }
                // Tapped, pressed again soon and held: it repeats (once it has been held long enough)
                68..78 => {
                    names.push("double tap held");
                    line.tap(e.bits);
                    line.wait(10, 250);
                    let keys = line.press(e.bits);
                    line.wait(200, 520);
                    line.release(&keys);
                }
                // A base held and one tap held on
                78..84 if base != 0 => {
                    names.push("held base, tap held");
                    let held = line.press(base);
                    for _ in 0..2 {
                        let rest = line.press(e.bits & !base);
                        if line.rng.chance(50) {
                            line.wait(10, 60);
                        } else {
                            line.wait(250, 500);
                        }
                        line.release(&rest);
                        line.wait(5, 120);
                    }
                    line.release(&held);
                }
                // The keys of two entries down and up at random
                84..94 => {
                    names.push("random keys");
                    let all = line.keys_of(e.bits | other.bits);
                    for _ in 0..6 + line.rng.below(24) {
                        let k = all[line.rng.below(all.len())];
                        let down = !line.down.contains(&k);
                        line.set(k, down);
                        if line.rng.chance(15) {
                            line.wait(20, 120);
                        }
                    }
                    line.release_all();
                }
                _ => {
                    names.push("words");
                    for w in &words[..=line.rng.below(3)] {
                        line.tap(*w);
                        line.wait(20, 150);
                    }
                }
            }
            line.wait(30, 300);
        }
        (line.events, names)
    }

    /// One timeline on both; false when they differ.
    pub fn one(&mut self) -> bool {
        let (events, names) = self.timeline();
        let tail_us = 700_000;
        let brain = self.brain.take().map_or_else(
            || crate::typed_brain(self.dict, self.lexicon),
            |mut brain| {
                brain.restart();
                brain
            },
        );
        let mut board = sim::Sim::new(
            brain,
            steno_brain_core::session::Identity {
                // As the brain's glue offers it: the F723 clocks its own frames on the brain's grant
                caps: crate::typed_identity().caps | steno_protocol::link::caps::READY_LINE,
                ..crate::typed_identity()
            },
            sim::Timing::default(),
            sim::Inject::default(),
        );
        let start = board.us;
        // keymux's engine gets each key at the time the board's scan sees it, on the F723's millisecond clock: the
        // same keys in the same order with the same times between them, as far as the board can tell them
        let seen: Vec<Ev> = events
            .iter()
            .map(|e| Ev {
                us: board.seen_at(start, e.us) - start,
                ..*e
            })
            .collect();
        let (want_sent, ops) = self.keymux.play(&self.keys, &seen, tail_us);
        let mut want = sim::Expected::default();
        for op in ops {
            match op {
                KOp::Backspaces(n) => want.backspaces(n),
                KOp::Text(t) => want.text(&t),
                KOp::Keys(k) => {
                    let k: Vec<(u8, bool)> = k
                        .iter()
                        .filter_map(|&(key, down)| crate::usage_of(key.code()).map(|u| (u, down)))
                        .collect();
                    want.events(&k);
                }
                KOp::Command(_) => {}
            }
        }
        let traced = std::env::var("TRACE")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            == Some(self.found.timelines);
        if traced {
            board.trace = Some(Vec::new());
        }
        let play: Vec<(u64, usize, bool)> = events
            .iter()
            .map(|e| {
                (
                    e.us,
                    self.keys.board[usize::from(e.key.0)][usize::from(e.key.1)],
                    e.down,
                )
            })
            .collect();
        board.play(&play);
        board.run_for(tail_us);
        let settled = board.settle(60_000_000);
        let faults = board.check();
        if let Some(trace) = board.trace.take() {
            println!(
                "TRACE of timeline {} (it starts at {} ms)",
                self.found.timelines,
                start / 1000
            );
            for line in trace {
                // What the entries type is the owner's: the kinds of the messages only
                let cut = ["Output", "Command", "Keys"]
                    .iter()
                    .filter_map(|k| line.find(k).map(|at| at + k.len()))
                    .min()
                    .unwrap_or(line.len());
                println!("   {}", &line[..cut]);
            }
        }
        // When the F723 had each stroke (its frame may wait behind the one before it, as its text waits to be typed)
        let all_sent = board.sent.len() == board.made.len();
        let got_sent: Vec<Sent> = board
            .sent
            .iter()
            .zip(&board.made)
            .map(|(&(_, bits, repeat), &made)| Sent {
                us: made.saturating_sub(start),
                bits,
                repeat: repeat != 0,
            })
            .collect();
        let f = &mut self.found;
        f.timelines += 1;
        f.events += events.len();
        f.strokes += want_sent.len();
        f.repeats += want_sent.iter().filter(|s| s.repeat).count();
        let same_strokes = all_sent
            && want_sent.len() == got_sent.len()
            && want_sent
                .iter()
                .zip(&got_sent)
                .all(|(w, g)| w.bits == g.bits && w.repeat == g.repeat);
        let mut worst_late = 0i64;
        if same_strokes {
            for (w, g) in want_sent.iter().zip(&got_sent) {
                let late = g.us.cast_signed() - w.us.cast_signed();
                worst_late = worst_late.max(late).max(-(late.min(0)) * 1_000_000);
                f.late.push(late.max(0) as u64);
            }
        }
        let kind = if !same_strokes {
            Some("strokes differ".to_string())
        } else if worst_late > self.late_us.cast_signed() {
            Some(if worst_late >= 1_000_000 {
                "a stroke sent before keymux sends it".to_string()
            } else {
                format!(
                    "a stroke sent more than {} ms after keymux sends it",
                    self.late_us / 1000
                )
            })
        } else if sim::first_difference(want.taps(), &board.host.taps).is_some() {
            Some("the same strokes, typed differently".to_string())
        } else if board.host.screen != want.screen() {
            Some("the same strokes and keys, another screen".to_string())
        } else if !settled {
            Some("never settled".to_string())
        } else if !faults.clean() {
            Some(format!("faults {faults:?}"))
        } else {
            None
        };
        self.brain = Some(board.brain);
        let f = &mut self.found;
        for name in &names {
            let g = f.by_gesture.entry(name).or_default();
            g.0 += 1;
            g.1 += usize::from(kind.is_some());
        }
        let Some(kind) = kind else {
            return true;
        };
        f.differ += 1;
        *f.kinds.entry(kind.clone()).or_default() += 1;
        if f.shown < 40 && std::env::var("SHOW").is_ok() {
            f.shown += 1;
            // Outlines of the owner's dictionary are not printed: the timeline in key slots and times only
            let line = |sent: &[Sent]| {
                sent.iter()
                    .map(|s| {
                        format!(
                            "{}{:x}@{}",
                            if s.repeat { "r" } else { "" },
                            s.bits,
                            s.us / 1000
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            let keys: Vec<String> = events
                .iter()
                .map(|e| {
                    format!(
                        "{}{}{}@{:.1}",
                        if e.down { '+' } else { '-' },
                        e.key.0,
                        if e.key.1 > 0 { "'" } else { "" },
                        e.us as f64 / 1000.0
                    )
                })
                .collect();
            println!(
                "DIFF [{kind}] timeline {} {names:?}\n   keys   {}\n   keymux {}\n   board  {}",
                f.timelines - 1,
                keys.join(" "),
                line(&want_sent),
                line(&got_sent)
            );
        }
        false
    }

    pub fn report(&self) {
        let f = &self.found;
        println!(
            "firstup: timelines {}, key events {}, strokes keymux sent {} ({} repeats of a held stroke), timelines that differ {}",
            f.timelines, f.events, f.strokes, f.repeats, f.differ
        );
        println!(
            "  entries sent early: {} used, {} left out (engine commands), {} left out (keys the board lacks); other single strokes {}",
            self.first_up.len(),
            f.left_out_commands,
            f.left_out_keys,
            self.words.len()
        );
        let mut late = f.late.clone();
        late.sort_unstable();
        let ms = |us: u64| us as f64 / 1000.0;
        println!(
            "  the F723 has the stroke after keymux's engine has it: p50 {:.1} / p90 {:.1} / p99 {:.1} / max {:.1} ms over {} strokes",
            ms(crate::percentile(&late, 0.5)),
            ms(crate::percentile(&late, 0.9)),
            ms(crate::percentile(&late, 0.99)),
            ms(late.last().copied().unwrap_or(0)),
            late.len()
        );
        for (name, (n, differ)) in &f.by_gesture {
            println!("  timelines with \"{name}\": {n}, differ {differ}");
        }
        for (kind, n) in &f.kinds {
            println!("  {kind}: {n}");
        }
    }
}
