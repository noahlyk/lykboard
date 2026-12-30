//! The whole keyboard on the host, with time: the board's real steno path and what a host computer makes of it.
//!
//! Keys go down and up on the board (`steno_hands::scankeys`, lyk's map), strokes go over the SPI link
//! (`HandsLink`, every frame encoded and decoded) to the brain (`Session` and `Brain`, as `brain/src/main.rs` runs
//! them), its answers come back and the typer (`steno_hands::typing`) turns them into keyboard reports, paced as the
//! app paces them (`Typer::poll_paced`, within the host's event budget, only once the last one was taken) and handed to a
//! modelled USB endpoint that the host polls. The host is a US QWERTY Linux desktop: it keeps the text on screen, takes
//! `Ctrl+Shift+U` hex entry as IBus does, and records every key it saw go down and up.
//!
//! Time is modelled in microseconds: the F723's scan every [`Timing::scan_us`], its link task (a transfer when one is
//! due or the brain's IRQ line asks, each [`TRANSFER_US`]), the brain's loop (busy for what its work costs: every
//! deadline check of the solver costs [`Timing::check_us`] of the brain's clock, every frame
//! [`Timing::frame_us`], every stroke [`Timing::stroke_us`]; its SPI slave answers only while it is armed), and the
//! host's polls every [`Timing::poll_us`].
//!
//! What is checked ([`Faults`]): every key that goes down comes up (no key held longer than [`HELD_TOO_LONG_US`],
//! where a host starts repeating it), no report is written over before the host took it, no stroke is dropped, and
//! the brain is never lost. Shared by `tests/typed.rs` and `tools/steno-diff` (`TYPED=1`).

#![allow(
    dead_code,
    clippy::cast_possible_truncation,
    clippy::missing_panics_doc,
    clippy::doc_markdown,
    clippy::struct_field_names
)]

use std::cell::Cell;
use std::collections::VecDeque;
use steno_brain_core::session::{Identity, Session};
use steno_brain_core::steno::Brain;
use steno_brain_core::update::Flash;
use steno_common::hid::{NkroReport, key as k};
use steno_common::keytable::NUM_KEYS;
use steno_hands::capture::StenoMap;
use steno_hands::link::{Event, HandsLink};
use steno_hands::scankeys::ScanKeys;
use steno_hands::tagteam::TagTeam;
use steno_hands::typing::{Typer, ascii_key};
use steno_hands::unicode::{Env, Mode, Os};
use steno_protocol::link::{CommandKind, FRAME_LEN, Part};

/// One SPI transfer of a frame each way.
pub const TRANSFER_US: u64 = 150;
/// A key held this long repeats on most hosts (keymux's `REPEATS_AFTER`, the shortest repeat delay in common use).
pub const HELD_TOO_LONG_US: u64 = 200_000;

thread_local! {
    static BRAIN_US: Cell<u64> = const { Cell::new(0) };
    static CHECK_US: Cell<u64> = const { Cell::new(2_100) };
}

/// The brain's clock as the solver's deadline reads it: each look at it is a deadline check and costs
/// [`Timing::check_us`] (set by [`Sim::new`]).
pub fn brain_us() -> u64 {
    BRAIN_US.with(|t| {
        let now = t.get();
        t.set(now + CHECK_US.with(Cell::get));
        now
    })
}

/// The modelled durations.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub scan_us: u64,
    /// The host polls the keyboard endpoint this often (1000: a full-speed interrupt endpoint at bInterval 1)
    pub poll_us: u64,
    /// A deadline check of the solver on the brain: a desktop core's 35 us between checks (lyk's backups, beam 512)
    /// times 60, the middle of the ESP32-S3's estimated 50-70
    pub check_us: u64,
    /// What the brain's loop takes for any frame, and on top for a stroke (dictionary lookups through the page window)
    pub frame_us: u64,
    pub stroke_us: u64,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            scan_us: 125,
            poll_us: 1_000,
            check_us: 2_100,
            frame_us: 50,
            stroke_us: 1_500,
        }
    }
}

/// What went wrong on the way, besides the text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// Keys the host saw held longer than [`HELD_TOO_LONG_US`] (it would repeat them), and keys still down at the end
    pub held_too_long: usize,
    pub still_down: usize,
    /// Reports written over before the host took them (the typer's own)
    pub overwritten: usize,
    /// Strokes the F723 could not queue or dropped for a lost brain
    pub strokes_dropped: usize,
    /// Times the F723 called the brain lost
    pub brain_lost: usize,
    /// The typer's queue was full (text cut)
    pub typer_full: usize,
    /// Reports the radio task took from the hand-over on a cable: the host never saw them
    pub taken_by_radio: usize,
}

impl Faults {
    pub const fn clean(&self) -> bool {
        self.held_too_long == 0
            && self.still_down == 0
            && self.overwritten == 0
            && self.strokes_dropped == 0
            && self.brain_lost == 0
            && self.typer_full == 0
            && self.taken_by_radio == 0
    }
}

/// A key the host saw go down: its usage, with Shift held or not; other modifiers held make it a chord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tap {
    Key {
        usage: u8,
        shift: bool,
    },
    /// A key pressed with Ctrl, Alt or GUI held (modifier byte without Shift's bits, usage)
    Chord {
        mods: u8,
        usage: u8,
    },
    /// A character entered with `Ctrl+Shift+U`
    Unicode(char),
}

impl Tap {
    /// The tap that types `c` on US QWERTY (`None`: no key has it).
    pub fn of(c: char) -> Option<Self> {
        let u = ascii_key(u8::try_from(c).ok()?)?;
        Some(Self::Key {
            usage: u & 0x7F,
            shift: u & 0x80 != 0,
        })
    }
}

const MOD_CTRL: u8 = 0x11;
const MOD_SHIFT: u8 = 0x22;
const MOD_ALT: u8 = 0x44;
const MOD_GUI: u8 = 0x88;

/// A US QWERTY Linux desktop with IBus: the text on screen and the keys it saw.
#[derive(Default)]
pub struct Host {
    pub screen: Vec<char>,
    pub taps: Vec<Tap>,
    last: NkroReport,
    /// When each usage went down (keyboard page, modifiers as 0xE0-0xE7)
    down_at: Vec<Option<u64>>,
    /// `Ctrl+Shift+U` hex entry in progress: its digits
    hex: Option<String>,
    caps: bool,
    pub held_too_long: usize,
    /// Characters keymux typed (the board asked it to)
    pub from_keymux: usize,
}

impl Host {
    pub fn new() -> Self {
        Self {
            down_at: vec![None; 256],
            ..Self::default()
        }
    }

    pub fn text(&self) -> String {
        self.screen.iter().collect()
    }

    /// A report taken at `us`.
    pub fn take(&mut self, r: &NkroReport, us: u64) {
        let mods = r.modifiers();
        for u in (0u8..=255).filter(|&u| u != 0) {
            let now = r.contains(u);
            let was = self.last.contains(u);
            if now && !was {
                self.down_at[usize::from(u)] = Some(us);
                if !k::is_modifier(u) {
                    self.press(u, mods);
                }
            } else if !now
                && was
                && let Some(at) = self.down_at[usize::from(u)].take()
                && us - at > HELD_TOO_LONG_US
            {
                self.held_too_long += 1;
            }
        }
        self.last = *r;
    }

    /// Keys down now for longer than [`HELD_TOO_LONG_US`].
    pub fn held_now(&self, us: u64) -> usize {
        self.down_at
            .iter()
            .flatten()
            .filter(|&&at| us - at > HELD_TOO_LONG_US)
            .count()
    }

    pub fn down_now(&self) -> usize {
        self.down_at.iter().flatten().count()
    }

    /// A character keymux typed for the board.
    pub fn keymux_types(&mut self, c: char) {
        self.from_keymux += 1;
        self.taps.push(Tap::Unicode(c));
        self.screen.push(c);
    }

    fn press(&mut self, u: u8, mods: u8) {
        let shift = mods & MOD_SHIFT != 0;
        if let Some(hex) = self.hex.as_mut() {
            match u {
                k::SPACE | k::ENTER => {
                    let c = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32);
                    self.hex = None;
                    if let Some(c) = c {
                        self.taps.push(Tap::Unicode(c));
                        self.screen.push(c);
                    }
                }
                k::ESC => self.hex = None,
                k::BACKSPACE => {
                    hex.pop();
                }
                _ => {
                    let digit = (b'0'..=b'9')
                        .chain(b'a'..=b'f')
                        .find(|&c| ascii_key(c).is_some_and(|x| x & 0x7F == u));
                    if let Some(d) = digit {
                        hex.push(char::from(d));
                    }
                }
            }
            return;
        }
        if mods & MOD_CTRL != 0 && shift && u == k::U {
            self.hex = Some(String::new());
            return;
        }
        if mods & (MOD_CTRL | MOD_ALT | MOD_GUI) != 0 {
            self.taps.push(Tap::Chord {
                mods: mods & !MOD_SHIFT,
                usage: u,
            });
            return;
        }
        self.taps.push(Tap::Key { usage: u, shift });
        match u {
            k::BACKSPACE => {
                self.screen.pop();
            }
            k::CAPS_LOCK => self.caps = !self.caps,
            _ => {
                let c = (0u8..128).find(|&c| {
                    ascii_key(c).is_some_and(|x| x & 0x7F == u && (x & 0x80 != 0) == shift)
                });
                if let Some(c) = c {
                    let c = char::from(c);
                    let c = if self.caps && c.is_ascii_alphabetic() {
                        if c.is_ascii_uppercase() {
                            c.to_ascii_lowercase()
                        } else {
                            c.to_ascii_uppercase()
                        }
                    } else {
                        c
                    };
                    self.screen.push(c);
                }
            }
        }
    }
}

pub struct NoFlash;
impl Flash for NoFlash {
    const SECTOR: u32 = 4096;
    fn capacity(&self, _: Part) -> u32 {
        0
    }
    fn erase(&mut self, _: Part, _: u32) -> Result<(), ()> {
        Err(())
    }
    fn write(&mut self, _: Part, _: u32, _: &[u8]) -> Result<(), ()> {
        Err(())
    }
    fn read(&self, _: Part, _: u32, _: &mut [u8]) -> Result<(), ()> {
        Err(())
    }
    fn activate(&mut self, _: Part, _: u32) -> Result<(), ()> {
        Err(())
    }
}

/// How a run of strokes is struck.
#[derive(Clone, Copy, Debug)]
pub struct Strike {
    /// From one stroke's first key down to the next one's (a typist at 200 words a minute: about 250 ms)
    pub every_us: u64,
    /// Keys held down this long, pressed and released this far apart
    pub hold_us: u64,
    pub stagger_us: u64,
}

impl Default for Strike {
    fn default() -> Self {
        Self {
            every_us: 180_000,
            hold_us: 50_000,
            stagger_us: 2_000,
        }
    }
}

/// Faults to inject.
#[derive(Clone, Copy, Debug, Default)]
pub struct Inject {
    /// About one frame in this many is corrupted, each way (0: none)
    pub corrupt_every: u64,
    /// The host stops polling for this long, about once every `stall_every` polls (0: never)
    pub stall_us: u64,
    pub stall_every: u64,
    /// keymux types a character this long after the board asks (Unicode through keymux)
    pub keymux_us: u64,
    /// The radio task runs between the scan's hand-over and the USB task about once in this many scans (0: never):
    /// both were woken in one pass of the executor, the radio task first. The board is on a cable, so it takes the
    /// report only if `typing::radio_takes_reports` lets it
    pub radio_every: u64,
    /// The radio task as it was before 2026-12-29: it takes the report on a cable too
    pub radio_unguarded: bool,
}

/// The board, the link, the brain and the host.
pub struct Sim<'a> {
    pub keys: ScanKeys,
    pub link: HandsLink,
    pub typer: Typer,
    pub tagteam: TagTeam,
    pub session: Session,
    pub brain: Brain<'a>,
    pub id: Identity<'static>,
    pub host: Host,
    pub timing: Timing,
    pub inject: Inject,
    /// The Unicode environment the typer decides in (`keymux`: keymux types what US QWERTY lacks)
    pub env: Env,
    pub faults: Faults,
    held: [bool; NUM_KEYS],
    pub us: u64,
    // The brain
    armed: Option<[u8; FRAME_LEN]>,
    received: Option<[u8; FRAME_LEN]>,
    free_at: u64,
    pub longest_busy_us: u64,
    /// Strokes the brain read, and how long from the stroke's last key up to the end of its typing (us), each
    pub latencies: Vec<u64>,
    stroke_up: VecDeque<u64>,
    // The F723's link task
    link_free_at: u64,
    link_checked: u64,
    /// The brain's IRQ line as its loop drives it (`steno_brain_core::turn`), when its hello offers the ready line
    /// (`link::caps::READY_LINE` in [`Identity::caps`]): the F723 then clocks a frame of its own only on the grant
    line: steno_brain_core::turn::Line,
    /// The line was low at the brain's last look (the F723's task wakes on that edge, also when a slice lets it go)
    pulled: bool,
    /// Since when the F723 has asked for a transfer of its own
    asking: Option<u64>,
    // USB
    signal: Option<NkroReport>,
    endpoint: Option<NkroReport>,
    last_report: NkroReport,
    next_poll: u64,
    stalled_until: u64,
    polls: u64,
    keymux_due: VecDeque<(u64, char)>,
    rng: u64,
    was_alive: bool,
    /// What happened, when asked for (`Sim::trace` set to `Some`)
    pub trace: Option<Vec<String>>,
    /// Strokes the F723 queued for the brain (repeats of a held stroke too)
    pub strokes: usize,
    /// Every stroke the F723 sent the brain, once, in order: when its frame first went out (us), its bits, its
    /// `link::repeat` kind
    pub sent: Vec<(u64, u32, u8)>,
    sent_seq: Option<u16>,
    /// When the F723 made each of them (us): its capture had the stroke and queued it for the brain
    pub made: Vec<u64>,
}

impl<'a> Sim<'a> {
    pub fn new(brain: Brain<'a>, id: Identity<'static>, timing: Timing, inject: Inject) -> Self {
        CHECK_US.with(|c| c.set(timing.check_us));
        let mut s = Self {
            keys: ScanKeys::new(),
            link: HandsLink::new(b"sim", 0),
            typer: Typer::new(),
            tagteam: TagTeam::new(true),
            session: Session::new(),
            brain,
            id,
            host: Host::new(),
            timing,
            inject,
            env: Env {
                mode: Mode::Linux,
                os: Os::Linux,
                keymux: false,
                boot: false,
                mods: 0,
                leds: Some(0),
            },
            faults: Faults::default(),
            held: [false; NUM_KEYS],
            us: 0,
            armed: None,
            received: None,
            free_at: 0,
            longest_busy_us: 0,
            latencies: Vec::new(),
            stroke_up: VecDeque::new(),
            link_free_at: 0,
            link_checked: 0,
            line: steno_brain_core::turn::Line::new(),
            pulled: false,
            asking: None,
            signal: None,
            endpoint: None,
            last_report: NkroReport::default(),
            next_poll: 0,
            stalled_until: 0,
            polls: 0,
            keymux_due: VecDeque::new(),
            rng: 0x9E37_79B9_7F4A_7C15 ^ inject.corrupt_every ^ (inject.stall_every << 20),
            was_alive: false,
            trace: None,
            strokes: 0,
            sent: Vec::new(),
            sent_seq: None,
            made: Vec::new(),
        };
        s.run_for(40_000);
        assert!(s.link.alive(s.ms()), "the link comes up");
        s.was_alive = true;
        s
    }

    pub const fn ms(&self) -> u32 {
        (self.us / 1000) as u32
    }

    /// The brain's line is also its ready line.
    const fn turn(&self) -> bool {
        self.id.caps & steno_protocol::link::caps::READY_LINE != 0
    }

    const fn coin(&mut self, every: u64) -> bool {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        every > 0 && self.rng.is_multiple_of(every)
    }

    /// Run `f` on the brain; its core is busy for what the work costs.
    fn brain_runs(&mut self, cost_us: u64, f: impl FnOnce(&mut Session, &mut Brain<'a>, u32)) {
        let start = BRAIN_US.with(Cell::get);
        // The brain's own clock goes on from the simulation's
        let start = start.max(self.us);
        BRAIN_US.with(|t| t.set(start));
        let ms = self.ms();
        f(&mut self.session, &mut self.brain, ms);
        let busy = BRAIN_US.with(Cell::get) - start + cost_us;
        self.longest_busy_us = self.longest_busy_us.max(busy);
        self.free_at = self.us + busy;
    }

    /// The brain's loop: a frame that came in is handled once its core is free, then the next one is armed (and a slow
    /// stroke read while it is, as `main.rs` does).
    fn brain_step(&mut self) {
        if self.us < self.free_at {
            return;
        }
        if let Some(rx) = self.received.take() {
            let decoded = steno_protocol::link::decode(&rx);
            let stroke = matches!(
                decoded,
                Ok((_, steno_protocol::link::Message::Stroke { .. }))
            );
            if let Some(t) = self.trace.as_mut()
                && let Ok((h, m)) = &decoded
                && !matches!(
                    m,
                    steno_protocol::link::Message::Idle
                        | steno_protocol::link::Message::Heartbeat { .. }
                )
            {
                t.push(format!(
                    "{} brain in seq {} ack {}: {m:?}",
                    self.us / 1000,
                    h.seq,
                    h.ack
                ));
            }
            let cost = self.timing.frame_us + if stroke { self.timing.stroke_us } else { 0 };
            let id = self.id;
            self.brain_runs(cost, |s, b, now| s.on_frame(b, &mut NoFlash, &id, now, &rx));
            return;
        }
        if self.armed.is_none() {
            let mut frame = [0u8; FRAME_LEN];
            self.session.link.next_frame(self.ms(), &mut frame);
            self.armed = Some(frame);
            self.line.armed();
        }
        let turn = self.turn();
        if turn {
            // A look at the pads: the line is pulled for a frame of its own or for the F723's request
            let wants = self.session.link.wants_irq();
            self.pulled = self.line.look(self.us, wants, self.asking.is_some(), false);
        }
        // While it waits for the F723 to clock: the next slice of a slow stroke (a frame that is asked for first)
        if self.brain.reading_slow() {
            if turn && !self.line.may_work(self.us) {
                return;
            }
            self.brain_runs(50, |s, b, now| s.work(b, now));
        }
    }

    /// Whether the F723's link task clocks a frame now.
    fn link_due(&mut self, ms: u32) -> bool {
        let turn = self.turn();
        // The F723's own line: low from the moment it has a frame of its own to send, also while it still clocks the
        // one before
        let due = turn && self.link.wants_transfer(ms);
        let asks = due && self.link.handshake();
        if turn {
            if asks {
                self.asking.get_or_insert(self.us);
            } else {
                self.asking = None;
            }
        }
        if self.us < self.link_free_at {
            return false;
        }
        if turn {
            // The brain's line asks, or grants a frame of the F723's own; a brain that never grants is clocked after
            // `GRANT_MS`
            let low = (std::mem::take(&mut self.pulled) || self.line.low()) && self.armed.is_some();
            let waited = self.asking.is_some_and(|since| {
                self.us - since >= u64::from(steno_protocol::link::GRANT_MS) * 1000
            });
            if !(low || (due && !asks) || waited) {
                return false;
            }
            self.asking = None;
            self.line.done();
        } else {
            let irq = self.armed.is_some() && self.session.link.wants_irq();
            let looked = self.us - self.link_checked >= 1_000;
            if !irq && !looked {
                return false;
            }
            self.link_checked = self.us;
            if !irq && !self.link.wants_transfer(ms) {
                return false;
            }
        }
        true
    }

    /// The F723's link task: a transfer when one is due or the brain's IRQ asks (it looks at least every millisecond).
    fn link_step(&mut self) {
        let ms = self.ms();
        if !self.link_due(ms) {
            return;
        }
        self.link_free_at = self.us + TRANSFER_US;
        let mut hands_tx = [0u8; FRAME_LEN];
        self.link.next_frame(ms, &mut hands_tx);
        if let Ok((h, steno_protocol::link::Message::Stroke { bits, repeat, .. })) =
            steno_protocol::link::decode(&hands_tx)
            && self.sent_seq != Some(h.seq)
        {
            self.sent_seq = Some(h.seq);
            self.sent.push((self.us, bits, repeat));
        }
        let corrupt = self.inject.corrupt_every;
        if self.coin(corrupt) {
            hands_tx[40] ^= 0x55;
        }
        let mut brain_tx = self.armed.take().map_or([0u8; FRAME_LEN], |frame| {
            self.received = Some(hands_tx);
            frame
        });
        if self.coin(corrupt) {
            brain_tx[60] ^= 0x55;
        }
        let event = self.link.on_frame(ms, &brain_tx);
        if let Some(t) = self.trace.as_mut()
            && let Ok((h, m)) = steno_protocol::link::decode(&brain_tx)
            && !matches!(m, steno_protocol::link::Message::Heartbeat { .. })
        {
            t.push(format!(
                "{ms} F723 in seq {} ack {}: {m:?} -> {event:?}",
                h.seq, h.ack
            ));
        }
        match event {
            Event::Output {
                backspaces, text, ..
            } => {
                if self.typer.backspaces(usize::from(backspaces)).is_err()
                    || self.typer.text(text).is_err()
                {
                    self.faults.typer_full += 1;
                }
            }
            Event::Command {
                kind: CommandKind::KeyCombo,
                text,
                ..
            } => {
                if self.typer.combo(text).is_err() {
                    self.faults.typer_full += 1;
                }
            }
            Event::SendEarly { stroke, send, rule } => {
                let pending = self.link.pending();
                self.keys.send_early(&mut self.link, stroke, send, rule, ms);
                if self.link.pending() > pending {
                    self.stroke_up.push_back(self.us);
                    self.strokes += self.link.pending() - pending;
                }
                for _ in pending..self.link.pending() {
                    self.made.push(self.us);
                }
            }
            _ => {}
        }
        self.tagteam.on_event(&mut self.link, &event, ms);
        self.tagteam.poll(&mut self.link, ms);
        while !self.link.alive(ms)
            && let Some(_) = self.link.take_stale(ms)
        {
            self.faults.strokes_dropped += 1;
        }
        let alive = self.link.alive(ms);
        if self.was_alive && !alive {
            self.faults.brain_lost += 1;
        }
        self.was_alive = alive;
    }

    /// The scan task's typing step and the USB side.
    fn usb_step(&mut self) {
        let delivered = self.signal.is_none();
        // The host's Caps Lock, as its LED report tells the board
        self.typer.env = Env {
            leds: Some(if self.host.caps {
                steno_hands::unicode::LED_CAPS
            } else {
                0
            }),
            ..self.env
        };
        let typed = self.typer.poll_paced(delivered, self.ms());
        // As the app does: text the typer dropped is not on screen, the brain forgets the text before the caret
        if self.typer.take_dropped() {
            let _ = self.link.key(steno_protocol::link::keys::FENCE);
        }
        let report = typed.map_or_else(NkroReport::default, |(r, _)| r);
        if let Some((_, Some(c))) = typed {
            self.keymux_due
                .push_back((self.us + self.inject.keymux_us, c));
        }
        if report != self.last_report {
            if self.signal.is_some() {
                self.faults.overwritten += 1;
            }
            self.signal = Some(report);
            self.last_report = report;
        }
        // The radio task, run before the USB task: the board is on a cable (radio off)
        if self.inject.radio_every > 0
            && self.coin(self.inject.radio_every)
            && (self.inject.radio_unguarded || steno_hands::typing::radio_takes_reports(false))
            && self.signal.take().is_some()
        {
            self.faults.taken_by_radio += 1;
        }
        // The HID task takes the signal as soon as the endpoint is free
        if self.endpoint.is_none() {
            self.endpoint = self.signal.take();
        }
        if self.us >= self.next_poll {
            self.next_poll += self.timing.poll_us;
            self.polls += 1;
            let (stall_every, stall_us) = (self.inject.stall_every, self.inject.stall_us);
            if self.us >= self.stalled_until && self.coin(stall_every) {
                self.stalled_until = self.us + stall_us;
            }
            if self.us >= self.stalled_until
                && let Some(r) = self.endpoint.take()
            {
                self.host.take(&r, self.us);
                self.endpoint = self.signal.take();
            }
        }
        while let Some(&(at, c)) = self.keymux_due.front() {
            if at > self.us {
                break;
            }
            self.keymux_due.pop_front();
            self.host.keymux_types(c);
        }
    }

    /// One scan period.
    pub fn tick(&mut self) {
        self.us += self.timing.scan_us;
        let ms = self.ms();
        // As `app/src/steno.rs` `pace_strokes`: no stroke faster than its text is typed
        self.keys
            .set_output_busy(!self.typer.idle() || self.link.pending() > 0);
        self.link.set_hold_strokes(self.typer.backlogged());
        let pending = self.link.pending();
        self.keys.scan(&mut self.link, true, false, self.held, ms);
        if self.link.pending() > pending {
            self.stroke_up.push_back(self.us);
            self.strokes += self.link.pending() - pending;
            for _ in pending..self.link.pending() {
                self.made.push(self.us);
            }
        }
        self.brain_step();
        self.link_step();
        self.usb_step();
        let typing_done = self.typer.idle() && self.signal.is_none() && self.endpoint.is_none();
        if typing_done
            && self.link.pending() == 0
            && self.session.link.pending() == 0
            && !self.brain.reading_slow()
            && self.received.is_none()
            && self.us >= self.free_at
        {
            while let Some(up) = self.stroke_up.pop_front() {
                self.latencies.push(self.us - up);
            }
        }
    }

    pub fn run_for(&mut self, us: u64) {
        let end = self.us + us;
        while self.us < end {
            self.tick();
        }
    }

    /// Nothing left to do anywhere.
    pub fn quiet(&self) -> bool {
        self.us >= self.free_at
            && !self.brain.reading_slow()
            && self.session.link.pending() == 0
            && self.link.pending() == 0
            && self.received.is_none()
            && self.typer.idle()
            && self.signal.is_none()
            && self.endpoint.is_none()
            && self.keymux_due.is_empty()
            && !self.held.iter().any(|&h| h)
            // no key waits behind a first-up question
            && self.keys.calm()
    }

    /// What is still going on (for a run that never got quiet).
    pub fn busy(&self) -> String {
        let mut why = Vec::new();
        if self.us < self.free_at {
            why.push("brain core busy".to_string());
        }
        if self.brain.reading_slow() {
            why.push("brain reading slow".into());
        }
        if self.session.link.pending() > 0 {
            why.push(format!(
                "brain link pending {}",
                self.session.link.pending()
            ));
        }
        if self.link.pending() > 0 {
            why.push(format!("F723 strokes pending {}", self.link.pending()));
        }
        if self.received.is_some() {
            why.push("a frame for the brain".into());
        }
        if !self.typer.idle() {
            why.push(format!("typer busy ({} queued)", self.typer.queued()));
        }
        if self.signal.is_some() || self.endpoint.is_some() {
            why.push("a report on its way".into());
        }
        if self.held.iter().any(|&h| h) {
            why.push("keys held".into());
        }
        why.push(format!(
            "alive {}, brain busy flag {}",
            self.link.alive(self.ms()),
            self.link.brain_busy()
        ));
        why.join(", ")
    }

    /// Run until everything is typed (at most `max_us` more); false when it never got quiet.
    pub fn settle(&mut self, max_us: u64) -> bool {
        let end = self.us + max_us;
        while !self.quiet() && self.us < end {
            self.tick();
        }
        let quiet = self.quiet();
        // The host has time to see the last release (heartbeats keep the link busy now and then meanwhile)
        self.run_for(5_000);
        quiet
    }

    /// Board keys that make `bits`, one a bit, in key order (`None`: a bit no key has).
    pub fn keys_of(bits: u32) -> Option<Vec<usize>> {
        (0..32)
            .filter(|b| bits & (1 << b) != 0)
            .map(|b| (0..NUM_KEYS).find(|&key| StenoMap::LYK.bits(key) == 1 << b))
            .collect()
    }

    /// Strike `strokes` (keymux's stroke bits) as a typist does, however busy the board is.
    pub fn strike(&mut self, strokes: &[u32], how: Strike) {
        for &bits in strokes {
            let start = self.us;
            let keys = Self::keys_of(bits).expect("keys for every bit");
            for &key in &keys {
                self.held[key] = true;
                self.run_for(how.stagger_us);
            }
            self.run_for(how.hold_us);
            for &key in &keys {
                self.held[key] = false;
                self.run_for(how.stagger_us);
            }
            let next = start + how.every_us;
            if self.us < next {
                self.run_for(next - self.us);
            }
        }
    }

    /// When the scan sees a key event of [`Self::play`] that is `us` after `start`: the scan after that time, as the
    /// F723's millisecond clock reads then (us).
    pub const fn seen_at(&self, start: u64, us: u64) -> u64 {
        let scan = self.timing.scan_us;
        ((start + us).div_ceil(scan) * scan + scan) / 1000 * 1000
    }

    /// Keys down and up at their own times: `(us after now, key, down)`, in time order.
    pub fn play(&mut self, events: &[(u64, usize, bool)]) {
        let start = self.us;
        for &(at, key, down) in events {
            let at = start + at;
            if self.us < at {
                self.run_for(at - self.us);
            }
            self.held[key] = down;
        }
        // The scan that sees the last of them
        self.tick();
    }

    /// Tap `bits`, then press it again and hold it `hold_us` (hold to repeat: `steno_hands::capture`), and let go.
    pub fn hold(&mut self, bits: u32, hold_us: u64) {
        let keys = Self::keys_of(bits).expect("keys for every bit");
        for press in [30_000, hold_us] {
            for &key in &keys {
                self.held[key] = true;
            }
            self.run_for(press);
            for &key in &keys {
                self.held[key] = false;
            }
            self.run_for(60_000);
        }
    }

    /// keymux tells the board what reached the PC besides it (tag-team `HOST_KEYS`, as `link::keys` text): the
    /// answer's status.
    pub fn host_keys(&mut self, text: &str) -> u8 {
        let mut r = [0u8; steno_protocol::tagteam::REPORT_LEN];
        r[0] = steno_protocol::tagteam::cmd::HOST_KEYS;
        r[1] = u8::try_from(text.len()).expect("fits a report");
        r[2..2 + text.len()].copy_from_slice(text.as_bytes());
        let ms = self.ms();
        self.tagteam
            .request(&mut self.link, &r, b"sim", 0, ms)
            .map_or(0xFF, |answer| answer[1])
    }

    /// The brain restarts (a brown-out, the F723's watchdog): it answers nothing for `down_us`, then starts with no
    /// text, no modes and a new link.
    pub fn restart_brain(&mut self, down_us: u64) {
        self.brain.restart();
        self.session = Session::new();
        self.armed = None;
        self.received = None;
        self.free_at = self.us + down_us;
    }

    /// The faults so far, with the keys the host has held now.
    pub fn check(&self) -> Faults {
        let mut f = self.faults.clone();
        f.held_too_long = self.host.held_too_long + self.host.held_now(self.us);
        f.still_down = self.host.down_now();
        f
    }

    /// A fresh start: the brain forgets the text (as at a focus change), the screen and the keys seen are cleared.
    pub fn fresh(&mut self) {
        self.brain.reset();
        self.host.screen.clear();
        self.host.taps.clear();
    }
}

/// What the brain's engine (or keymux's translator) asks of the keyboard, typed the way keymux types it (a tap per
/// character, Shift with it, `Ctrl+Shift+U` hex for what US QWERTY lacks, key combinations event by event) into the
/// same [`Host`]: the taps and the screen the board's reports are held to.
pub struct Expected {
    pub host: Host,
    us: u64,
    /// What key combinations hold down now
    report: NkroReport,
}

impl Default for Expected {
    fn default() -> Self {
        Self {
            host: Host::new(),
            us: 0,
            report: NkroReport::default(),
        }
    }
}

impl Expected {
    fn send(&mut self, r: NkroReport) {
        self.us += 1_000;
        self.host.take(&r, self.us);
    }

    fn tap(&mut self, mods: u8, usage: u8) {
        let mut r = self.report;
        r.0[0] |= mods;
        r.set(usage);
        self.send(r);
        self.send(self.report);
    }

    pub fn backspaces(&mut self, n: usize) {
        for _ in 0..n {
            self.tap(0, k::BACKSPACE);
        }
    }

    /// Text, a character US QWERTY lacks entered with `Ctrl+Shift+U`.
    pub fn text(&mut self, text: &str) {
        for c in text.chars() {
            if let Some(u) = u8::try_from(c).ok().and_then(ascii_key) {
                self.tap(if u & 0x80 != 0 { 0x02 } else { 0 }, u & 0x7F);
            } else if !c.is_control() {
                self.tap(0x03, k::U);
                for d in format!("{:x}", u32::from(c)).bytes() {
                    let u = ascii_key(d).expect("a hex digit");
                    self.tap(0, u & 0x7F);
                }
                self.tap(0, k::SPACE);
            }
        }
    }

    /// Key events (usage, down) of a key combination, one report each.
    pub fn events(&mut self, events: &[(u8, bool)]) {
        for &(u, down) in events {
            if down {
                self.report.set(u);
            } else if k::is_modifier(u) {
                self.report.0[0] &= !(1 << (u - k::LCTRL));
            } else if usize::from(u) < 8 * (self.report.0.len() - 1) {
                self.report.0[1 + usize::from(u >> 3)] &= !(1 << (u & 7));
            }
            self.send(self.report);
        }
    }

    pub fn taps(&self) -> &[Tap] {
        &self.host.taps
    }

    pub fn screen(&self) -> &[char] {
        &self.host.screen
    }

    pub fn text_now(&self) -> String {
        self.host.text()
    }
}

/// The first tap where two tap lists part, if they do.
pub fn first_difference(a: &[Tap], b: &[Tap]) -> Option<usize> {
    (0..a.len().max(b.len())).find(|&i| a.get(i) != b.get(i))
}
