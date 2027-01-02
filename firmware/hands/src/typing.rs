//! Typing the brain's output as keyboard reports: backspaces, text, key combinations.
//!
//! The host's layout is assumed to be US QWERTY (ARCHITECTURE.md 5.3), as keymux assumes. What becomes of each
//! character is `crate::unicode`'s decision, made when its turn comes ([`Typer::env`] as it is then); this module
//! only plays the result.
//!
//! Everything is queued as steps; [`Typer::poll`] gives one keyboard report per call (the scan task calls
//! [`Typer::poll_paced`] once a scan, so a tap is two reports, a shifted one three) but only once the last report it
//! gave has been taken by the USB
//! side: the report the scan task hands over is a latest-value signal, and a host polling every millisecond would
//! never see the presses and releases written over in between. The same key twice in a row gets its release in
//! between. While the typer has something going its report is the whole keyboard report, so keys held by hand
//! (modifiers too) are up until it is done.
//!
//! A shifted character goes down with Shift and comes up before it (`Shift+A`, `Shift`, nothing), as a hand types
//! it and as keymux's own typing does: a host remapper that decides a key at its release (keymux's mod-tap on `A`,
//! the owner's home-row mods) sees Shift still down when it types the key. Released together, the kernel reports
//! Shift up first (the modifier byte leads the report) and the remapper typed `a` for `A`.
//!
//! [`Typer::poll_paced`] gives the host no more than its readers can hold unread. Whoever reads the keyboard (the
//! compositor, a remapper that grabs it) reads through the kernel's queue of 63 input events per reader, and when
//! one more arrives the kernel throws that reader's whole queue away: ten characters and more gone at once, or a
//! release lost and its key repeated (`A-------`). A report costs a scan code and a key event for every key that
//! changed and one event to end it, so a tap is 6 events and a capital 11. keymux's own typing counts on a reader
//! that is back within 15 ms and sends at most 48 events in that time (`SAFE_EVENTS`, `UNREAD_WINDOW`); the typer
//! keeps to the same budget ([`HOST_EVENTS`] in any [`HOST_WINDOW_MS`]): up to 7 characters go out at the scan rate
//! (2 ms), a long text at about 500 characters a second, and never more unread than a 64-event queue holds. A
//! report a millisecond, as it was, put 55 events into 15 ms with capitals and made a short word wait 16 ms.
//!
//! The brain counts the characters it asked to type; the screen gets what the typer spelled (`...` for `\u{2026}`,
//! nothing for a character with no spelling), so the typer remembers how many characters each one made
//! ([`HISTORY`] of them) and [`Typer::backspaces`] translates the brain's count.

use crate::combo;
use crate::unicode::{self, Env, Op, Seq};
use steno_common::hid::{NkroReport, key as k};

/// The shifted flag of [`ascii_key`].
const SHIFT: u8 = 0x80;

/// A printable ASCII character (or `\n`, `\t`) as a US QWERTY usage, `SHIFT` set when it needs Shift.
pub const fn ascii_key(c: u8) -> Option<u8> {
    let u = match c {
        b'a'..=b'z' => k::A + (c - b'a'),
        b'A'..=b'Z' => SHIFT | (k::A + (c - b'A')),
        b'1'..=b'9' => k::N1 + (c - b'1'),
        b'0' => k::N1 + 9,
        b'\n' => k::ENTER,
        b'\t' => k::TAB,
        b' ' => k::SPACE,
        b'-' => k::MINUS,
        b'_' => SHIFT | k::MINUS,
        b'=' => k::EQUAL,
        b'+' => SHIFT | k::EQUAL,
        b'[' => k::LBRACKET,
        b'{' => SHIFT | k::LBRACKET,
        b']' => k::RBRACKET,
        b'}' => SHIFT | k::RBRACKET,
        b'\\' => k::BACKSLASH,
        b'|' => SHIFT | k::BACKSLASH,
        b';' => k::SEMICOLON,
        b':' => SHIFT | k::SEMICOLON,
        b'\'' => k::QUOTE,
        b'"' => SHIFT | k::QUOTE,
        b'`' => k::GRAVE,
        b'~' => SHIFT | k::GRAVE,
        b',' => k::COMMA,
        b'<' => SHIFT | k::COMMA,
        b'.' => k::DOT,
        b'>' => SHIFT | k::DOT,
        b'/' => k::SLASH,
        b'?' => SHIFT | k::SLASH,
        b'!' => SHIFT | k::N1,
        b'@' => SHIFT | (k::N1 + 1),
        b'#' => SHIFT | (k::N1 + 2),
        b'$' => SHIFT | (k::N1 + 3),
        b'%' => SHIFT | (k::N1 + 4),
        b'^' => SHIFT | (k::N1 + 5),
        b'&' => SHIFT | (k::N1 + 6),
        b'*' => SHIFT | (k::N1 + 7),
        b'(' => SHIFT | (k::N1 + 8),
        b')' => SHIFT | (k::N1 + 9),
        _ => return None,
    };
    Some(u)
}

/// One queued step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// A character of the text.
    Char(char),
    /// Take back one character the brain typed.
    Erase,
    /// Hold a usage down (a key combination's `name(`) until its [`Step::Up`].
    Down(u8),
    Up(u8),
}

/// Steps the queue holds: a long translation of a few hundred characters with some room to spare.
pub const QUEUE: usize = 1024;

/// Characters whose width on screen the typer remembers, for the brain's backspaces.
pub const HISTORY: usize = 256;
/// Scans a report may wait to be taken before the typer gives up: 2000 at 8 kHz is 250 ms.
///
/// A host that is not polling (suspended, unplugged): it drops what is queued and lets everything up ([`Typer::interrupt`]); going on
/// instead would write over every press and release until the host polls again, losing characters in the middle of
/// the text (a host that resumes sees only the last report).
pub const STALL_SCANS: u16 = 2000;

/// The most input events the host is given in any [`HOST_WINDOW_MS`]: what a reader of the keyboard may have unread
/// when it comes back, of the 63 the kernel keeps for it (keymux's `SAFE_EVENTS`).
pub const HOST_EVENTS: u16 = 48;
/// How long an event counts as possibly unread: keymux's `UNREAD_WINDOW` of 15 ms, and one more because the
/// typer's clock counts whole milliseconds.
pub const HOST_WINDOW_MS: u32 = 16;
/// The room a new report needs: the events of the dearest step of plain text, a shifted key going down (two keys:
/// two scan codes, two key events, the end of the report).
const STEP_EVENTS: u16 = 5;
/// Reports the pacer remembers: none costs less than 3 events, so no more than these fit the budget.
const PACED: usize = (HOST_EVENTS / 3) as usize;

/// The kernel's input events for a report that follows `before`.
///
/// A scan code and a key event for every key that changed, and one for the end of the report; none when nothing
/// changed (the report is not sent).
pub fn host_events(before: &NkroReport, after: &NkroReport) -> u16 {
    let changed: u32 = before
        .0
        .iter()
        .zip(after.0.iter())
        .map(|(a, b)| (a ^ b).count_ones())
        .sum();
    if changed == 0 {
        0
    } else {
        (2 * changed + 1) as u16
    }
}

/// What was sent in the last [`HOST_WINDOW_MS`]: when, and how many events.
#[derive(Clone, Copy)]
struct Pace {
    at: [u32; PACED],
    cost: [u8; PACED],
    head: usize,
    len: usize,
    used: u16,
}

impl Pace {
    const fn new() -> Self {
        Self {
            at: [0; PACED],
            cost: [0; PACED],
            head: 0,
            len: 0,
            used: 0,
        }
    }

    /// Whether another report may go at `ms`: what is still unread, at worst, leaves room for it.
    const fn room(&mut self, ms: u32) -> bool {
        while self.len > 0 && ms.wrapping_sub(self.at[self.head]) >= HOST_WINDOW_MS {
            self.used -= self.cost[self.head] as u16;
            self.head = (self.head + 1) % PACED;
            self.len -= 1;
        }
        self.len < PACED && self.used + STEP_EVENTS <= HOST_EVENTS
    }

    /// A report of `events` went at `ms`.
    const fn sent(&mut self, ms: u32, events: u16) {
        if events == 0 {
            return;
        }
        let events = if events > 255 { 255 } else { events as u8 };
        if self.len == PACED {
            // Never with `room` asked first: counted with the newest
            let newest = (self.head + PACED - 1) % PACED;
            self.cost[newest] = self.cost[newest].saturating_add(events);
        } else {
            let slot = (self.head + self.len) % PACED;
            self.at[slot] = ms;
            self.cost[slot] = events;
            self.len += 1;
        }
        self.used += events as u16;
    }
}

/// Steps queued past which no more strokes go to the brain (`HandsLink::set_hold_strokes`).
///
/// Room is left for an answer as long as the longest translation of a few hundred characters, so text the brain
/// sends is never cut.
pub const BACKLOG: usize = QUEUE / 2;

/// Whether the radio task takes the keyboard report the scan task handed over, with the radio on or not.
///
/// The hand-over is a latest-value slot with one taker. On a cable that is the USB task, and the typer moves on when
/// the slot is empty ("taken": the report is on its way to the host, in order). Over the radio there is no USB task
/// to empty it, the reports travel in the radio's own queue, and the radio task empties the slot so the typer goes
/// on. It did so on a cable too, whenever it ran between the scan's hand-over and the USB task (both woken in one
/// pass of the executor, the radio task first): the report was gone, the typer took it for sent, and the host never
/// saw that press (a letter missing) or that release (the second of two same letters missing, or the last key of
/// the text held until the host repeated it). No counter saw it: a taken slot is not a report written over.
pub const fn radio_takes_reports(radio_on: bool) -> bool {
    radio_on
}

/// The queue was full: the text was cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

const NONE_DOWN: NkroReport = NkroReport([0; steno_common::hid::NKRO_REPORT_LEN]);

/// Queued typing, one report at a time.
pub struct Typer {
    steps: [Step; QUEUE],
    head: usize,
    len: usize,
    /// The ops of the step being played
    seq: Seq,
    /// Usages held by a `Down`
    held: NkroReport,
    /// The report last given
    last: NkroReport,
    /// Half-done tap: pressed, release next
    releasing: bool,
    /// The modifiers of that tap, let up a report after its key
    lifting: u8,
    /// The millisecond [`Self::poll_paced`] last gave a new report in
    stepped: Option<u32>,
    /// What the host was sent lately ([`Self::poll_paced`])
    pace: Pace,
    /// The report last given was part of a wait: the next one comes a millisecond later too
    timed: bool,
    /// Reports left to wait
    pause: u16,
    /// A report was given and not yet seen taken (see [`Self::poll`])
    unconfirmed: bool,
    /// Scans it has waited
    waited: u16,
    /// How many characters on screen each of the last typed characters made, oldest first in a ring
    widths: [u8; HISTORY],
    w_head: usize,
    w_len: usize,
    /// What decisions are made from; the owner keeps it current
    pub env: Env,
    /// A run of typing is going on
    running: bool,
    /// The LEDs as they were when it began. Used for the whole run: every sequence puts the locks back, and the
    /// host's reports of the toggles in between come late.
    leds: Option<u8>,
    /// `unicode::open` bits: what an interruption now would leave changed on the host
    open: u8,
    /// The consumer-control usage down in the report last given (0: none)
    media: u16,
    /// [`Self::interrupt`] dropped text the brain thinks is on screen ([`Self::take_dropped`])
    dropped: bool,
}

impl Default for Typer {
    fn default() -> Self {
        Self::new()
    }
}

impl Typer {
    pub const fn new() -> Self {
        Self {
            steps: [Step::Erase; QUEUE],
            head: 0,
            len: 0,
            seq: Seq::new(),
            held: NONE_DOWN,
            last: NONE_DOWN,
            releasing: false,
            lifting: 0,
            stepped: None,
            pace: Pace::new(),
            timed: false,
            pause: 0,
            unconfirmed: false,
            waited: 0,
            widths: [1; HISTORY],
            w_head: 0,
            w_len: 0,
            env: Env {
                mode: unicode::Mode::Auto,
                os: unicode::Os::Unknown,
                keymux: false,
                boot: false,
                mods: 0,
                leds: None,
            },
            running: false,
            leds: None,
            open: 0,
            media: 0,
            dropped: false,
        }
    }

    /// The consumer-control usage that goes with the last report (0: none).
    pub const fn media(&self) -> u16 {
        self.media
    }

    /// Nothing queued and nothing held.
    pub fn idle(&self) -> bool {
        self.len == 0
            && self.seq.done()
            && !self.releasing
            && self.held == NONE_DOWN
            && self.pause == 0
    }

    /// [`Self::poll_paced`] has nothing to give and nothing to wait for: the keyboard report is the keys' own.
    pub fn rests(&self) -> bool {
        !self.unconfirmed && !self.running && self.idle()
    }

    pub const fn queued(&self) -> usize {
        self.len
    }

    /// More is queued than [`BACKLOG`]: no more strokes for the brain until some of it is typed.
    pub const fn backlogged(&self) -> bool {
        self.len > BACKLOG
    }

    /// A full queue cuts the text: what was cut is text the brain thinks is on screen ([`Self::take_dropped`]).
    const fn push(&mut self, step: Step) -> Result<(), Full> {
        if self.len == QUEUE {
            self.dropped = true;
            return Err(Full);
        }
        self.steps[(self.head + self.len) % QUEUE] = step;
        self.len += 1;
        Ok(())
    }

    /// Remember that the character just typed made `width` characters on screen.
    const fn remember(&mut self, width: u8) {
        if self.w_len == HISTORY {
            self.w_head = (self.w_head + 1) % HISTORY;
            self.w_len -= 1;
        }
        self.widths[(self.w_head + self.w_len) % HISTORY] = width;
        self.w_len += 1;
    }

    /// The width of the character typed last, forgotten (1 when it is not remembered).
    const fn forget(&mut self) -> u8 {
        if self.w_len == 0 {
            return 1;
        }
        self.w_len -= 1;
        self.widths[(self.w_head + self.w_len) % HISTORY]
    }

    /// Queue backspaces for the last `n` characters the brain asked to type: one per character on screen, which is
    /// not `n` when a character was spelled out (`...`) or had no spelling (nothing). A character the typer does
    /// not remember counts as one.
    pub fn backspaces(&mut self, n: usize) -> Result<(), Full> {
        for _ in 0..n {
            self.push(Step::Erase)?;
        }
        Ok(())
    }

    /// [`Self::backspaces`] for a line the brain's own window takes back (Esc, or the next stroke, while it is still
    /// being typed): a character still waiting in the queue is taken out of it, never having been on screen, and only
    /// the others are taken back with a Backspace. The same text on screen, without typing all of the line first. A
    /// stroke's answer keeps [`Self::backspaces`]: its keys are keymux's, one by one.
    pub fn take_back(&mut self, n: usize) -> Result<(), Full> {
        let mut left = n;
        while left > 0
            && self.len > 0
            && matches!(
                self.steps[(self.head + self.len - 1) % QUEUE],
                Step::Char(_)
            )
        {
            self.len -= 1;
            left -= 1;
        }
        self.backspaces(left)
    }

    /// The brain's output for the stroke `answers` (`HandsLink::answered_stroke`; 0: for none, its own window's).
    pub fn output(&mut self, answers: u32, backspaces: u16, text: &str) -> Result<(), Full> {
        if answers == 0 && text.is_empty() {
            return self.take_back(usize::from(backspaces));
        }
        self.backspaces(usize::from(backspaces))?;
        self.text(text)
    }

    /// Queue `text`.
    pub fn text(&mut self, text: &str) -> Result<(), Full> {
        for c in text.chars() {
            self.push(Step::Char(c))?;
        }
        Ok(())
    }

    /// Queue a key combination in Plover's language (`Control_L(BackSpace)`, `Return`, `super(l)`). False (and
    /// nothing queued) when a key name is not known.
    pub fn combo(&mut self, text: &str) -> Result<bool, Full> {
        let mut events = [(0u8, false); combo::MAX_EVENTS];
        let Some(n) = combo::parse(text, &mut events) else {
            return Ok(false);
        };
        if QUEUE - self.len < n {
            self.dropped = true;
            return Err(Full);
        }
        for &(usage, down) in &events[..n] {
            self.push(if down {
                Step::Down(usage)
            } else {
                Step::Up(usage)
            })?;
        }
        Ok(true)
    }

    /// The next keyboard report, and the character to send keymux when a Unicode request comes up. `None` when
    /// there is nothing to type. The same as [`Self::poll`] with the last report always taken.
    pub fn next_report(&mut self) -> Option<(NkroReport, Option<char>)> {
        self.poll(true)
    }

    /// Like [`Self::next_report`], for a caller whose reports go through a latest-value signal: `delivered` says
    /// the last report this gave has been taken. While it has not, the same report is given again (so the caller's
    /// keyboard report stays the typer's and nothing is written over) and the queue does not move. After
    /// [`STALL_SCANS`] without it the typer stops (a host that is not polling): what is queued is dropped and
    /// everything is let up once the host takes reports again, so nothing is written over and no key stays down.
    pub fn poll(&mut self, delivered: bool) -> Option<(NkroReport, Option<char>)> {
        if delivered {
            self.unconfirmed = false;
        }
        if self.unconfirmed {
            if self.waited < STALL_SCANS {
                self.waited += 1;
                return Some((self.last, None));
            }
            // Given up: the report waiting is still the host's to take, then the cleanup (everything up)
            self.interrupt();
            self.unconfirmed = true;
            return Some((self.last, None));
        }
        self.waited = 0;
        let report = self.advance();
        self.unconfirmed = report.is_some();
        report
    }

    /// [`Self::poll`], as fast as the host's readers take it and no faster (see the module notes): a new report only
    /// while the events sent in the last [`HOST_WINDOW_MS`] leave room for it. The reports of a wait come a
    /// millisecond apart (`ms`), as a wait is counted. Until then the report last given is given again and the queue
    /// waits.
    pub fn poll_paced(&mut self, delivered: bool, ms: u32) -> Option<(NkroReport, Option<char>)> {
        if delivered {
            self.unconfirmed = false;
        }
        // The next report is one of a wait (`Op::Wait`: so many reports, a millisecond each)
        let waits = !self.releasing && (self.pause > 0 || self.seq.next_is_wait());
        if !self.unconfirmed
            && (self.running || !self.idle())
            && (((waits || self.timed) && self.stepped == Some(ms)) || !self.pace.room(ms))
        {
            return Some((self.last, None));
        }
        let fresh = !self.unconfirmed;
        let before = self.last;
        let report = self.poll(delivered);
        if fresh && let Some((r, _)) = report {
            self.stepped = Some(ms);
            self.timed = waits;
            self.pace.sent(ms, host_events(&before, &r));
        }
        report
    }

    const fn give(&mut self, r: NkroReport) -> (NkroReport, Option<char>) {
        self.last = r;
        (r, None)
    }

    // Not inlined: the scan's pass calls `poll_paced` from the ITCM on every scan, and all of the typing is in here
    #[inline(never)]
    fn advance(&mut self) -> Option<(NkroReport, Option<char>)> {
        if self.releasing {
            // The key first, its modifiers a report later
            let mut r = self.held;
            if self.lifting != 0 {
                r.0[0] |= self.lifting;
                self.lifting = 0;
            } else {
                self.releasing = false;
            }
            return Some(self.give(r));
        }
        if self.pause > 0 {
            self.pause -= 1;
            return Some(self.give(self.held));
        }
        loop {
            if !self.running {
                if self.seq.done() && self.len == 0 {
                    return None;
                }
                self.running = true;
                self.leds = self.env.leds;
                // Modifiers held by hand go up on their own, before anything is pressed
                if self.env.mods != 0 {
                    return Some(self.give(self.held));
                }
            }
            let Some(op) = self.seq.take() else {
                if self.len == 0 {
                    self.running = false;
                    return None;
                }
                self.load();
                continue;
            };
            let mut r = self.held;
            match op {
                Op::Mark { bits, set } => {
                    self.open = if set {
                        self.open | bits
                    } else {
                        self.open & !bits
                    };
                    continue;
                }
                Op::Tap { mods, usage } => {
                    // The same key still down from the last report: let it up first
                    if self.last.contains(usage) && !self.held.contains(usage) {
                        self.seq.untake();
                        return Some(self.give(self.held));
                    }
                    r.0[0] |= mods;
                    r.set(usage);
                    self.releasing = true;
                    self.lifting = mods & !self.held.0[0];
                }
                // A consumer control in a combination, with whatever modifiers are held
                Op::Down(usage) if usage >= combo::MEDIA => {
                    self.media = combo::consumer(usage);
                }
                Op::Up(usage) if usage >= combo::MEDIA => {
                    self.media = 0;
                }
                Op::Down(usage) => {
                    self.held.set(usage);
                    r = self.held;
                }
                Op::Up(usage) => {
                    clear(&mut self.held, usage);
                    r = self.held;
                }
                Op::Lift => {
                    self.held = NONE_DOWN;
                    r = NONE_DOWN;
                }
                Op::Wait(reports) => {
                    self.pause = reports.saturating_sub(1);
                }
                Op::Keymux(c) => {
                    self.last = self.held;
                    return Some((self.held, Some(c)));
                }
            }
            return Some(self.give(r));
        }
    }

    /// The next queued step's ops.
    fn load(&mut self) {
        let step = self.steps[self.head];
        self.head = (self.head + 1) % QUEUE;
        self.len -= 1;
        self.seq.clear();
        match step {
            Step::Char(c) => {
                let env = Env {
                    leds: self.leds,
                    ..self.env
                };
                let plan = unicode::decide(c, &env);
                self.remember(plan.width());
                unicode::expand(c, &plan, &mut self.seq);
            }
            Step::Erase => {
                for _ in 0..self.forget() {
                    self.seq.tap(0, k::BACKSPACE);
                }
            }
            Step::Down(usage) => {
                // A combination that toggles a lock changes what the rest of this run starts from
                let bit = match usage {
                    k::CAPS_LOCK => unicode::LED_CAPS,
                    k::NUM_LOCK => unicode::LED_NUM,
                    _ => 0,
                };
                self.leds = self.leds.map(|l| l ^ bit);
                self.seq.push(Op::Down(usage));
            }
            Step::Up(usage) => self.seq.push(Op::Up(usage)),
        }
    }

    /// Something the host cannot be given now: calibration, a failed scan, a suspended bus. Drops everything
    /// queued and queues what undoes a half-typed sequence (all keys up, hex entry cancelled, Caps and Num Lock
    /// back), to be sent when the typer is polled again. Safe to call repeatedly. (A Windows or macOS `Alt` code
    /// cannot be cancelled: releasing `Alt` ends it with the digits so far.)
    pub fn interrupt(&mut self) {
        // What the brain asked for and the screen never got: its record of the text is wrong from here
        self.dropped |= self.len > 0 || !self.seq.done();
        // `last` and `open` say what the host still has: kept until the cleanup has gone out
        let (last, open) = (self.last, self.open);
        let down = last != NONE_DOWN;
        self.reset();
        (self.last, self.open) = (last, open);
        self.seq.cleanup(down, open);
    }

    /// Whether [`Self::interrupt`] dropped text since the last call: the brain is to forget the text before the caret
    /// (`link::keys::FENCE`), as keymux's history does when it cannot know what is there.
    pub const fn take_dropped(&mut self) -> bool {
        core::mem::replace(&mut self.dropped, false)
    }

    /// A new session with the host (bus reset): it has released everything itself, so nothing is left to send.
    pub const fn reset(&mut self) {
        self.dropped |= self.len > 0 || !self.seq.done();
        self.len = 0;
        self.seq.clear();
        self.releasing = false;
        self.lifting = 0;
        self.stepped = None;
        self.timed = false;
        self.pause = 0;
        self.unconfirmed = false;
        self.waited = 0;
        // What was queued is not on screen: what is, is not known any more
        self.w_len = 0;
        self.media = 0;
        self.held = NONE_DOWN;
        self.last = NONE_DOWN;
        self.running = false;
        self.open = 0;
    }
}

const fn clear(r: &mut NkroReport, usage: u8) {
    if k::is_modifier(usage) {
        r.0[0] &= !(1 << (usage - k::LCTRL));
    } else if usage <= steno_common::hid::NKRO_MAX_USAGE {
        r.0[1 + (usage as usize >> 3)] &= !(1 << (usage & 7));
    }
}
