//! Which board keys are steno keys, and the chord they make.
//!
//! The map follows keymux's default QWERTY steno layout (`keymux/src/steno/layouts/qwerty.ron`, Plover's keyboard
//! machine) on this board's keys, with the vowels on the tilted thumb pairs as `layout/layout.html` marks them
//! (`A O | E U`). [`StenoMap::LYK`] is lyk's, as the owner's keymux builds it (`config.ron`'s steno layer, the
//! Glove80's too): the star on `Y` and `H`, the join key `+` (bit 23) on `T` and `G`, the vowel key `ə` (bit 24) on
//! `Q` (`S-` is `A` alone) and the number bar `#` also on `Z`.
//!
//! A stroke ends when every key is up (keymux's `ChordState`); a key that shares its bits with another held key
//! (`Q` and `A` are both `S-`) releases only the bits no other held key still presses.
//!
//! As keymux's engine does around its `ChordState`:
//! - **First-up** (`{:firstup}`, `{:firstup:except=KEYS}`): a key coming up with others still down makes a question
//!   for the brain, which has the dictionary ([`Capture::take_question`], [`Capture::answer`]): the stroke so far and
//!   the keys that came up with that key, as keymux's engine asks its dictionary. The keys that follow wait for the
//!   answer and are read after it, so the strokes do not depend on how long it took ([`Capture::pump`]).
//! - **Sticky `+`** (lyk's `06-lyk-sticky-plus` mod): hold `+` and every stroke goes as its other keys come up.
//! - **Hold to repeat**: tap a stroke, press it again and hold: after [`REPEAT_DELAY_MS`] it is sent again every
//!   [`REPEAT_RATE_MS`] ([`Capture::pump`]), but never before the last one's output is typed: a long translation
//!   takes longer to type than the rate, and repeats that came faster would pile up in the typer until it cut the
//!   text. As keymux's own repeat, whose typing holds its loop until it is done.

use crate::chord::ChordState;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_protocol::link::{FirstUp, repeat};

/// Stroke bits (keymux's): `S-` 0 ... `-Z` 21, `#` 22, extra keys after.
pub mod bit {
    pub const S: u32 = 1 << 0;
    pub const T: u32 = 1 << 1;
    pub const K: u32 = 1 << 2;
    pub const P: u32 = 1 << 3;
    pub const W: u32 = 1 << 4;
    pub const H: u32 = 1 << 5;
    pub const R: u32 = 1 << 6;
    pub const A: u32 = 1 << 7;
    pub const O: u32 = 1 << 8;
    pub const STAR: u32 = 1 << 9;
    pub const E: u32 = 1 << 10;
    pub const U: u32 = 1 << 11;
    pub const RF: u32 = 1 << 12;
    pub const RR: u32 = 1 << 13;
    pub const RP: u32 = 1 << 14;
    pub const RB: u32 = 1 << 15;
    pub const RL: u32 = 1 << 16;
    pub const RG: u32 = 1 << 17;
    pub const RT: u32 = 1 << 18;
    pub const RS: u32 = 1 << 19;
    pub const RD: u32 = 1 << 20;
    pub const RZ: u32 = 1 << 21;
    pub const NUM: u32 = 1 << 22;
    /// lyk's join key.
    pub const JOIN: u32 = 1 << 23;
    /// lyk's vowel key `ə` (keymux's second extra key).
    pub const SCHWA: u32 = 1 << 24;
}

/// (key id, stroke bits) shared by both maps.
const COMMON: &[(&str, u32)] = &[
    ("R4C2", bit::S),   // A
    ("R3C3", bit::T),   // W
    ("R4C3", bit::K),   // S
    ("R3C4", bit::P),   // E
    ("R4C4", bit::W),   // D
    ("R3C5", bit::H),   // R
    ("R4C5", bit::R),   // F
    ("T1", bit::A),     // left thumb, outer (Space)
    ("T2", bit::O),     // left thumb, inner (Enter)
    ("T3", bit::E),     // right thumb, inner (Del)
    ("T4", bit::U),     // right thumb, outer (Bksp)
    ("R3C8", bit::RF),  // U
    ("R4C8", bit::RR),  // J
    ("R3C9", bit::RP),  // I
    ("R4C9", bit::RB),  // K
    ("R3C10", bit::RL), // O
    ("R4C10", bit::RG), // L
    ("R3C11", bit::RT), // P
    ("R4C11", bit::RS), // ;
    ("R3C12", bit::RD), // [
    ("R4C12", bit::RZ), // '
    ("R2C2", bit::NUM),
    ("R2C3", bit::NUM),
    ("R2C4", bit::NUM),
    ("R2C5", bit::NUM),
    ("R2C6", bit::NUM),
    ("R2C7", bit::NUM),
    ("R2C8", bit::NUM),
    ("R2C9", bit::NUM),
    ("R2C10", bit::NUM),
    ("R2C11", bit::NUM),
];

/// keymux's default: `Q` is `S-` too, the star on T, G, H and Y.
const PLOVER_KEYS: &[(&str, u32)] = &[
    ("R3C2", bit::S),
    ("R3C6", bit::STAR),
    ("R4C6", bit::STAR),
    ("R4C7", bit::STAR),
    ("R3C7", bit::STAR),
];
/// lyk's (the owner's keymux `layout_overrides`): the star on Y and H, the join key on T and G, `ə` on Q, `#` on Z too.
const LYK_KEYS: &[(&str, u32)] = &[
    ("R3C7", bit::STAR),
    ("R4C7", bit::STAR),
    ("R3C6", bit::JOIN),
    ("R4C6", bit::JOIN),
    ("R3C2", bit::SCHWA),
    ("R5C2", bit::NUM),
];

/// Stroke bits by key index; 0 for a key that is not a steno key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StenoMap {
    bits: [u32; NUM_KEYS],
}

const fn build(a: &[(&str, u32)], b: &[(&str, u32)]) -> StenoMap {
    let mut bits = [0u32; NUM_KEYS];
    let mut i = 0;
    while i < a.len() + b.len() {
        let (id, value) = if i < a.len() { a[i] } else { b[i - a.len()] };
        let Some(k) = key_index(id) else {
            panic!("steno map names a key id that is not in pcb/layout.json");
        };
        assert!(bits[k] == 0, "steno map binds a key twice");
        bits[k] = value;
        i += 1;
    }
    StenoMap { bits }
}

impl StenoMap {
    /// keymux's default QWERTY steno layout on this board.
    pub const PLOVER: Self = build(COMMON, PLOVER_KEYS);
    /// lyk's.
    pub const LYK: Self = build(COMMON, LYK_KEYS);

    pub const fn bits(&self, key: usize) -> u32 {
        if key < NUM_KEYS { self.bits[key] } else { 0 }
    }

    pub const fn is_steno(&self, key: usize) -> bool {
        self.bits(key) != 0
    }
}

/// A second press of the last stroke this soon after it may be held to repeat (keymux's `double_tap_window_ms`).
pub const DOUBLE_TAP_MS: u32 = 300;
/// How long that press is held before it repeats (`repeat_delay_ms`).
pub const REPEAT_DELAY_MS: u32 = 300;
/// Between repeats (`repeat_rate_ms`).
pub const REPEAT_RATE_MS: u32 = 40;

/// Key events the capture holds while a first-up question is out (the answer takes a link round trip, a millisecond
/// or two; behind a stroke the brain's solver is reading, a slice of its work more).
pub const WAITING: usize = 48;
/// A question not answered after this long is answered no: the chord goes when its last key is up.
pub const ANSWER_MS: u32 = 250;
/// After that no key is asked about for this long: a brain that does not answer (it restarts, its link is going)
/// holds the strokes up once, not once a key.
pub const SILENT_MS: u32 = 1_000;

/// A key down or up, at its time.
#[derive(Clone, Copy, Debug)]
struct KeyEvent {
    key: u8,
    down: bool,
    ms: u32,
}

/// The first-up question that is out: the chord asked about, when its key came up, when it was asked.
#[derive(Clone, Copy, Debug)]
struct Asked {
    stroke: u32,
    at: u32,
    since: u32,
}

/// Steno keys down, and the strokes they make.
///
/// The brain has the dictionary, so whether a chord is sent when a key comes up with others still down is a question
/// to it, and its answer comes a moment later. Until it does nothing after that key is decided: the key events that
/// follow wait ([`WAITING`] of them) and are read once the answer is in, each at its own time, so the strokes are the
/// ones keymux's engine makes of the same keys whatever the answer took: the keys still down stay in the chord, a
/// key that went down meanwhile starts the next stroke with them, a double tap is told by the times of its keys.
#[derive(Debug)]
pub struct Capture {
    map: StenoMap,
    chord: ChordState,
    /// The keys down, as far as the events have been read
    down: [bool; NUM_KEYS],
    /// Key events not read yet: a first-up question is out
    waiting: [KeyEvent; WAITING],
    head: usize,
    len: usize,
    asked: Option<Asked>,
    /// The brain gave no answer: nothing is asked until then ([`SILENT_MS`])
    silent_until: Option<u32>,
    /// The question to ask, until it is taken: (stroke so far, the keys that came up)
    question: Option<(u32, u32)>,
    /// What the brain said of a stroke's `{:firstup}` with its last answer: (the stroke, the keys that do not send
    /// it, or `None` without the marker). While that is the chord held no key of it is asked about again; forgotten
    /// when every key is up.
    rule: Option<(u32, Option<u32>)>,
    /// The last stroke sent and when
    last: Option<(u32, u32)>,
    /// A double tap being held: (stroke, since)
    arming: Option<(u32, u32)>,
    /// A stroke repeating: (stroke, when the next is due)
    repeating: Option<(u32, u32)>,
}

impl Capture {
    pub const fn new(map: StenoMap) -> Self {
        Self {
            map,
            chord: ChordState::new(),
            down: [false; NUM_KEYS],
            waiting: [KeyEvent {
                key: 0,
                down: false,
                ms: 0,
            }; WAITING],
            head: 0,
            len: 0,
            asked: None,
            silent_until: None,
            question: None,
            rule: None,
            last: None,
            arming: None,
            repeating: None,
        }
    }

    pub const fn map(&self) -> &StenoMap {
        &self.map
    }

    /// Change the map; only between strokes ([`Self::idle`]), so a stroke is read with one map.
    pub fn set_map(&mut self, map: StenoMap) {
        if self.idle() {
            self.map = map;
        }
    }

    /// Whether no steno key is down and none waits to be read.
    pub fn idle(&self) -> bool {
        self.len == 0 && !self.down.contains(&true)
    }

    /// A key went down, with no brain to ask and no clock (tests, tools). False when it is not a steno key.
    pub fn press(&mut self, key: usize) -> bool {
        self.press_at(key, 0)
    }

    /// [`Self::press`] at `ms`: a second press of the last stroke soon after it may be held to repeat.
    pub fn press_at(&mut self, key: usize, ms: u32) -> bool {
        if self.map.bits(key) == 0 {
            return false;
        }
        let _ = self.read(Self::event(key, true, ms), false, ms);
        true
    }

    /// A key came up, with no brain to ask: the finished stroke, once every steno key is up or when `+` alone is
    /// left held. `(consumed, stroke)`.
    pub fn release(&mut self, key: usize) -> (bool, Option<u32>) {
        (self.map.bits(key) != 0, self.release_at(key, 0))
    }

    /// [`Self::release`] at `ms`.
    pub fn release_at(&mut self, key: usize, ms: u32) -> Option<u32> {
        if self.map.bits(key) == 0 {
            return None;
        }
        self.read(Self::event(key, false, ms), false, ms)
    }

    const fn event(key: usize, down: bool, ms: u32) -> KeyEvent {
        KeyEvent {
            key: key as u8,
            down,
            ms,
        }
    }

    /// A steno key went down or came up at `ms` (the scan's way in): it is read in its turn by [`Self::pump`]. False
    /// when it is not a steno key. `out`: as [`Self::pump`]'s, for the strokes of the keys that waited when there is
    /// no room for one more (the question is then given up).
    pub fn key(
        &mut self,
        key: usize,
        down: bool,
        ms: u32,
        out: &mut impl FnMut(u32, u8, u32),
    ) -> bool {
        if self.map.bits(key) == 0 {
            return false;
        }
        if self.len == WAITING {
            self.give_up();
            self.pump(ms, true, out);
        }
        self.waiting[(self.head + self.len) % WAITING] = Self::event(key, down, ms);
        self.len += 1;
        true
    }

    /// The question that is out gets no answer: no.
    const fn give_up(&mut self) {
        self.asked = None;
        self.question = None;
    }

    const fn front(&self) -> Option<KeyEvent> {
        if self.len == 0 {
            None
        } else {
            Some(self.waiting[self.head])
        }
    }

    /// Read the key events that wait, each at its time, and what the clock does between them (a held double tap
    /// starts to repeat, a repeat is due), up to `ms`: every stroke made goes to
    /// `out(stroke, link::repeat kind, when)`. It stops at a key that makes a first-up question
    /// ([`Self::take_question`]) until [`Self::answer`] or [`ANSWER_MS`]. `ready`: the output of the strokes sent so
    /// far has been typed; until it is, a repeat that is due waits.
    pub fn pump(&mut self, ms: u32, ready: bool, out: &mut impl FnMut(u32, u8, u32)) {
        self.pump_asking(ms, ready, true, out);
    }

    /// Keys wait to be read, or a question is out.
    pub const fn waits(&self) -> bool {
        self.len > 0 || self.asked.is_some()
    }

    /// [`Self::pump`] with nobody to ask any more (steno is being left, the brain is gone): the question that is out
    /// and those the keys that wait would make are answered no, so every stroke whose keys are all up is made now.
    pub fn settle(&mut self, ms: u32, ready: bool, out: &mut impl FnMut(u32, u8, u32)) {
        self.unanswered();
        self.pump_asking(ms, ready, false, out);
    }

    fn pump_asking(&mut self, ms: u32, ready: bool, ask: bool, out: &mut impl FnMut(u32, u8, u32)) {
        loop {
            if let Some(asked) = self.asked {
                if ms.wrapping_sub(asked.since) < ANSWER_MS {
                    return;
                }
                self.give_up();
                self.silent_until = Some(ms.wrapping_add(SILENT_MS));
            }
            if self
                .silent_until
                .is_some_and(|until| ms.wrapping_sub(until).cast_signed() >= 0)
            {
                self.silent_until = None;
            }
            let ask = ask && self.silent_until.is_none();
            // What the clock does comes first, up to the next key's time (keymux's loop runs its deadlines so)
            let next = self.front();
            let (until, live) = next.map_or((ms, true), |event| (event.ms, false));
            if let Some((stroke, kind, at)) = self.timer(until, live, ready) {
                out(stroke, kind, at);
                continue;
            }
            let Some(event) = next else {
                return;
            };
            self.head = (self.head + 1) % WAITING;
            self.len -= 1;
            if let Some(stroke) = self.read(event, ask, ms) {
                out(stroke, repeat::NO, event.ms);
            }
        }
    }

    /// One key event: the stroke it finished. `ask`: a key that comes up with others still down makes a question
    /// (`now`: the clock, for how long it may stay out).
    fn read(&mut self, event: KeyEvent, ask: bool, now: u32) -> Option<u32> {
        let key = usize::from(event.key);
        let bits = self.map.bits(key);
        if event.down {
            self.down[key] = true;
            let before = self.chord.held();
            self.chord.press(bits);
            if self.chord.held() != before {
                self.repeating = None;
                self.arming = self.last.and_then(|(stroke, at)| {
                    (self.chord.is_fresh()
                        && self.chord.pending() == stroke
                        && event.ms.wrapping_sub(at) <= DOUBLE_TAP_MS)
                        .then_some((stroke, event.ms))
                });
            }
            return None;
        }
        if !self.down[key] {
            return None;
        }
        self.down[key] = false;
        let still: u32 = self
            .down
            .iter()
            .enumerate()
            .filter(|(_, d)| **d)
            .fold(0, |acc, (k, _)| acc | self.map.bits(k));
        let up = bits & !still;
        // Letting go of a key ends a repeat in progress and cancels one about to start
        self.arming = None;
        self.repeating = None;
        let mut stroke = self.chord.release(up);
        if stroke.is_none() && up != 0 && self.chord.held() != 0 && self.chord.is_fresh() {
            let pending = self.chord.pending();
            if self.chord.held() == bit::JOIN && pending & !bit::JOIN != 0 {
                stroke = self.chord.send_early();
            } else if let Some((_, rule)) = self.rule.filter(|(known, _)| *known == pending) {
                if rule.is_some_and(|exempt| up & !exempt != 0) {
                    stroke = self.chord.send_early();
                }
            } else if ask {
                self.asked = Some(Asked {
                    stroke: pending,
                    at: event.ms,
                    since: now,
                });
                self.question = Some((pending, up));
            }
        }
        if let Some(stroke) = stroke {
            self.last = Some((stroke, event.ms));
        }
        if self.chord.held() == 0 {
            self.rule = None;
        }
        stroke
    }

    /// The first-up question the last key read made, once: `(stroke so far, the keys that came up with it)`.
    pub const fn take_question(&mut self) -> Option<(u32, u32)> {
        self.question.take()
    }

    /// The brain's answer to the question about `stroke`, and the entry's rule if it says it: the stroke to send now
    /// and when its key came up, if the answer is yes. The keys still down stay in the chord. [`Self::pump`] reads on
    /// from there.
    pub fn answer(&mut self, stroke: u32, send: bool, rule: FirstUp) -> Option<(u32, u32)> {
        let asked = self.asked.filter(|asked| asked.stroke == stroke)?;
        self.give_up();
        self.silent_until = None;
        match rule {
            FirstUp::Unknown => {}
            FirstUp::No => self.rule = Some((stroke, None)),
            FirstUp::Except(keys) => self.rule = Some((stroke, Some(keys))),
        }
        if !send {
            return None;
        }
        let stroke = self.chord.send_early()?;
        self.last = Some((stroke, asked.at));
        Some((stroke, asked.at))
    }

    /// The question that is out gets no answer (the brain is gone): no, and [`Self::pump`] reads on.
    pub const fn unanswered(&mut self) {
        if self.asked.is_some() {
            self.give_up();
        }
    }

    /// The repeat due by `until`, if any: `(stroke, link::repeat kind, when)`. `live`: `until` is now, and the repeat
    /// goes now, once the output so far is typed (`ready`); else a key waits to be read and the repeat went when it
    /// was due.
    fn timer(&mut self, until: u32, live: bool, ready: bool) -> Option<(u32, u8, u32)> {
        if live && !ready {
            return None;
        }
        if let Some((stroke, since)) = self.arming {
            let due = since.wrapping_add(REPEAT_DELAY_MS);
            if until.wrapping_sub(due).cast_signed() < 0
                || !self.chord.is_fresh()
                || self.chord.pending() != stroke
            {
                return None;
            }
            let at = if live { until } else { due };
            self.arming = None;
            // Sent now, so letting go of the keys must not send it again
            self.chord.mark_sent();
            self.repeating = Some((stroke, at.wrapping_add(REPEAT_RATE_MS)));
            self.last = Some((stroke, at));
            return Some((stroke, repeat::FIRST, at));
        }
        let (stroke, due) = self.repeating?;
        if until.wrapping_sub(due).cast_signed() < 0 {
            return None;
        }
        let at = if live { until } else { due };
        self.repeating = Some((stroke, at.wrapping_add(REPEAT_RATE_MS)));
        self.last = Some((stroke, at));
        Some((stroke, repeat::AGAIN, at))
    }

    /// [`Self::pump`] has nothing to do at any time: no key waits, no question is out, no double tap is armed and no
    /// stroke repeats.
    pub const fn timers_idle(&self) -> bool {
        self.len == 0
            && self.asked.is_none()
            && self.question.is_none()
            && self.arming.is_none()
            && self.repeating.is_none()
    }

    /// Abandon the stroke in progress: the keys still down (and those that waited to be read) send nothing, and a
    /// repeat or a first-up question is forgotten. The last stroke (for a double tap) stays.
    pub fn discard(&mut self) {
        let last = self.last;
        self.give_up();
        while let Some(event) = self.front() {
            self.head = (self.head + 1) % WAITING;
            self.len -= 1;
            let _ = self.read(event, false, 0);
        }
        self.last = last;
        self.chord.mark_sent();
        self.arming = None;
        self.repeating = None;
    }

    /// Drop the chord in progress (profile switch, the brain lost mid-stroke).
    pub const fn clear(&mut self) {
        self.chord.clear();
        self.down = [false; NUM_KEYS];
        self.head = 0;
        self.len = 0;
        self.asked = None;
        self.silent_until = None;
        self.question = None;
        self.rule = None;
        self.arming = None;
        self.repeating = None;
    }
}
