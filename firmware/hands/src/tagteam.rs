//! The F723's side of the tag-team reports (vendor protocol 6, 0x80-0x8E), without the hardware.
//!
//! The handshake with keymux, brain updates relayed to the brain over the link, the brain's status, the ROM
//! loader's byte streams, and the reports the board sends unasked (Unicode, solver offload questions, engine
//! commands), as `steno_protocol::tagteam` defines them.
//!
//! The vendor task hands each request in the range to [`TagTeam::request`] and writes the answer it returns; an
//! update step the brain must do first is answered later, through the outbox ([`TagTeam::take_report`]), as are the
//! unasked reports. The link task hands every [`Event`] to [`TagTeam::on_event`] and calls [`TagTeam::poll`] often
//! (timeouts, keymux gone, the host's capabilities passed to the brain). In ROM-loader mode the link task stops the
//! SPI link and moves bytes between the UART and [`TagTeam::rom_tx`] / [`TagTeam::rom_rx_push`].
//!
//! Board sync (tag-team version 3, `docs/board-sync.md`): dictionary overlay requests (0x88-0x8C) are relayed to
//! the brain unchanged, one in flight, and its answer passed back; the settings fingerprint (0x8D) is answered from
//! [`TagTeam::settings`], which the app keeps current; during a dictionary push with keymux agreed to it, strokes go
//! to keymux (0x8E) instead of the brain.
//!
//! A board without a brain (`fitted` false) still answers: the hello (with the capabilities it has), the status (not
//! fitted), and `NO_BRAIN` to updates and the ROM loader.

use crate::link::{EXTRAS, Event, Extra, HandsLink};
use crate::unicode::{Choice, Env, Os};
use steno_protocol::link::{self as sl, MAX_CHUNK, Part, ack};
use steno_protocol::tagteam::{
    self as tt, BrainStatus, BrainUpdate, Hello, Offload, REPORT_LEN, RomLoader, RomOp, RomReply,
    StenoCommand, UPDATE_DATA, UnicodeRequest, UpdateOp, UpdateReply, caps, cmd, status,
};

/// keymux counts as gone after this long without a request or heartbeat from it.
pub const HOST_LOST_MS: u32 = 3_000;
/// An update or ROM session with no step in flight and no request for it this long is taken as abandoned (the host
/// tool was killed): the board stops showing it ([`TagTeam::flashing`]).
pub const FLASH_QUIET_MS: u32 = 10_000;
/// An update step (begin, chunk) the brain has not acknowledged after this long fails.
///
/// A 64 KB block erase at the flash's worst (2 s) and a store erase on this side (0.25-0.5 s, the whole F723
/// stalls) fit with room. Time this
/// side could not clock the brain (`steno_hands::link::STALL_MS`) does not count ([`TagTeam::on_event`]).
pub const STEP_MS: u32 = 10_000;
/// An update is its tool's for this long after its last step: another begin waits (`BUSY`).
///
/// A tool sends its next step within milliseconds; one that is gone gives way after this.
pub const UPDATE_OWNED_MS: u32 = 5_000;
/// An update nobody has driven for this long (no step waiting for the brain, none asked) is dropped on both chips.
pub const UPDATE_IDLE_MS: u32 = 30_000;
/// A commit: the brain reads the whole partition back for its CRC (the lexicon: 37.7 MB) before it answers.
pub const COMMIT_MS: u32 = 60_000;
/// After a commit the brain restarts: how long to wait for it to come back (its new version is the answer).
pub const RECONNECT_MS: u32 = 20_000;
/// Host chunks are gathered into one link frame until more than this many bytes wait (4 x 56 = 224 of 237).
pub const GATHER: usize = MAX_CHUNK - UPDATE_DATA;
/// Bytes buffered each way between the host and the ROM loader's UART.
pub const ROM_BUF: usize = 512;
/// Reports waiting for the vendor task.
pub const OUTBOX: usize = 8;
/// A dictionary overlay request the brain has not answered after this long fails (a compaction erases 7 sectors:
/// about 0.3 s, 2.8 s at the flash's worst).
pub const DICT_MS: u32 = 3_000;

/// A byte ring.
pub struct Ring<const N: usize> {
    buf: [u8; N],
    head: usize,
    len: usize,
}

impl<const N: usize> Ring<N> {
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            head: 0,
            len: 0,
        }
    }
    pub const fn len(&self) -> usize {
        self.len
    }
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub const fn free(&self) -> usize {
        N - self.len
    }
    pub const fn clear(&mut self) {
        self.len = 0;
    }
    /// Push what fits, return how much did.
    pub fn push(&mut self, bytes: &[u8]) -> usize {
        let n = bytes.len().min(self.free());
        for &b in &bytes[..n] {
            self.buf[(self.head + self.len) % N] = b;
            self.len += 1;
        }
        n
    }
    /// Pop up to `out.len()` bytes.
    pub fn pop(&mut self, out: &mut [u8]) -> usize {
        let n = out.len().min(self.len);
        for o in &mut out[..n] {
            *o = self.buf[self.head];
            self.head = (self.head + 1) % N;
            self.len -= 1;
        }
        n
    }
}

impl<const N: usize> Default for Ring<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// What the link task must do to the brain's pins and UART for the ROM loader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RomCmd {
    /// GPIO0 low, pulse EN (the brain starts its ROM loader); UART open at `baud`. The SPI link keeps clocking (the
    /// brain's app logs what it sees of it during `brain bootlog`).
    Enter { baud: u32 },
    /// The UART to `baud`.
    Baud { baud: u32 },
    /// GPIO0 high, pulse EN (a normal boot); the SPI link starts again.
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    Begin,
    Chunk,
    /// The last gathered bytes, then the commit
    Flush,
    /// The last bytes are in; the commit waits for room in the link's queue (sent by [`TagTeam::poll`])
    SendCommit,
    Commit,
    /// The commit was sent and the brain went away (it restarts into what it just checked): its coming back with
    /// the new version is the answer
    Reconnect,
}

#[derive(Clone, Copy)]
struct Update {
    part: Part,
    size: u32,
    /// Bytes taken from the host
    taken: u32,
    /// What the brain reported before this update (the running slot), and the version it is given: how a
    /// restart into it is recognised
    slot: u8,
    version: u32,
    /// Bytes passed to the brain (and acknowledged)
    sent: u32,
    gather: [u8; MAX_CHUNK],
    gathered: usize,
    waiting: Option<(Wait, u32)>,
    /// When the host last sent a step of it: whose it still is ([`UPDATE_OWNED_MS`]), whether anybody drives it
    /// ([`UPDATE_IDLE_MS`])
    asked: u32,
}

#[derive(Clone, Copy)]
struct BrainInfo {
    caps: u32,
    slot: u8,
    blob_id: u64,
    dict_version: u32,
    fw: [u8; tt::STATUS_FW],
    fw_len: u8,
    state: u8,
    detail: u16,
}

pub struct TagTeam {
    fitted: bool,
    host_caps: u32,
    host_seen: Option<u32>,
    /// The caps the brain was last told (`None`: not since it came up)
    told: Option<u32>,
    /// When the link last exchanged a frame with the brain ([`Self::on_event`]): a long gap is this side stalled
    last_exchange: Option<u32>,
    brain: BrainInfo,
    up: bool,
    update: Option<Update>,
    /// A `PartAbort` the link had no room for yet: the brain's half of a failed or abandoned update
    abort: Option<Part>,
    rom: bool,
    rom_cmds: [Option<RomCmd>; 4],
    pub rom_tx: Ring<ROM_BUF>,
    rom_rx: Ring<ROM_BUF>,
    outbox: [[u8; REPORT_LEN]; OUTBOX],
    out_head: usize,
    out_len: usize,
    unicode_id: u16,
    /// The Unicode input mode (strokes and [`cmd::UNICODE_MODE`] change it)
    pub unicode: Choice,
    /// The host's OS as the USB side detected it
    pub os: Os,
    /// A stroke asked to leave steno (`{:engine:suspend}` / `{:engine:toggle}`)
    leave: bool,
    /// Engine commands no one runs (keymux not there), reports dropped on a full outbox
    pub commands_dropped: u32,
    pub reports_dropped: u32,
    /// The dictionary overlay request relayed to the brain and not answered yet: command, id, since
    dict: Option<(u8, u8, u32)>,
    /// Requests relayed to the brain and answered: how many, those that took `detail::turn::SLOW_MS` or more, the
    /// longest (ms)
    pub relays: (u32, u32, u32),
    /// The stored settings' fingerprint (0x8D), kept current by the app (at boot and after every save)
    pub settings: steno_protocol::dict::Fingerprint,
    /// A shutdown waits for the brain's flash work in flight: no new work is taken ([`TagTeam::set_closing`])
    closing: bool,
    /// An update that ended with no step in flight to say so (the brain restarted under it, nobody drove it): its
    /// partition and the status its tool's next chunk or commit is answered with, instead of "out of order"
    lost: Option<(Part, u8)>,
    /// A commit went through and the brain restarts into what it checked (since when): a begin waits for it to be
    /// back ([`RECONNECT_MS`] at most) instead of dying with the old session
    restarting: Option<u32>,
    /// The last brain update or ROM loader request ([`TagTeam::flashing`])
    flash_asked: Option<u32>,
    /// The PC's levels keymux sent last ([`cmd::HOST_LEVELS`]) and when, until the LEDs take them
    host_levels: Option<(tt::HostLevels, u32)>,
    /// What keymux's open window takes ([`cmd::CAPTURE`], [`tt::capture`]), and when it last said so
    capture: u8,
    capture_ms: u32,
}

/// The board's Esc goes to keymux as an echo of its own.
const ESC_ECHO: u32 = caps::STROKE_ECHO | caps::ESC_ECHO;

/// Milliseconds from `since` to `now_ms`, 0 when `since` is the later of the two.
///
/// The link task reads its clock before it clocks a frame (about 0.2 ms) and handles the frame with that reading;
/// a request the vendor task took meanwhile carries a later one. The plain wrapping difference of the two is then
/// 49 days, so a step just asked for timed out at once ("the brain did not answer in time", at random places of
/// every long push), and keymux counted as gone for that instant.
const fn elapsed(now_ms: u32, since: u32) -> u32 {
    let d = now_ms.wrapping_sub(since);
    if d > u32::MAX / 2 { 0 } else { d }
}

const fn short(command: u8, st: u8) -> [u8; REPORT_LEN] {
    let mut r = [0u8; REPORT_LEN];
    r[0] = command;
    r[1] = st;
    r
}

impl TagTeam {
    /// `fitted`: this firmware drives a brain (feature `brain`).
    pub const fn new(fitted: bool) -> Self {
        Self {
            fitted,
            host_caps: 0,
            host_seen: None,
            told: None,
            last_exchange: None,
            brain: BrainInfo {
                caps: 0,
                slot: 0,
                blob_id: 0,
                dict_version: 0,
                fw: [0; tt::STATUS_FW],
                fw_len: 0,
                state: sl::BrainState::Booting as u8,
                detail: 0,
            },
            up: false,
            update: None,
            abort: None,
            rom: false,
            rom_cmds: [None; 4],
            rom_tx: Ring::new(),
            rom_rx: Ring::new(),
            outbox: [[0; REPORT_LEN]; OUTBOX],
            out_head: 0,
            out_len: 0,
            unicode_id: 0,
            unicode: Choice::new(),
            os: Os::Unknown,
            leave: false,
            commands_dropped: 0,
            reports_dropped: 0,
            dict: None,
            relays: (0, 0, 0),
            settings: steno_protocol::dict::Fingerprint {
                crc: 0,
                image_seq: 0,
                stored: false,
            },
            closing: false,
            lost: None,
            restarting: None,
            flash_asked: None,
            host_levels: None,
            capture: tt::capture::OFF,
            capture_ms: 0,
        }
    }

    /// The PC's levels keymux sent since the last call, and when they came (for the knob meters).
    pub const fn take_host_levels(&mut self) -> Option<(tt::HostLevels, u32)> {
        self.host_levels.take()
    }

    /// keymux was heard (any vendor request, its heartbeat 0x62).
    pub const fn host_seen(&mut self, now_ms: u32) {
        self.host_seen = Some(now_ms);
    }

    fn host_here(&self, now_ms: u32) -> bool {
        self.host_seen
            .is_some_and(|t| elapsed(now_ms, t) < HOST_LOST_MS)
    }

    /// What the board offers keymux now.
    pub const fn board_caps(&self, alive: bool) -> u32 {
        // The board's typing is final (its own keymaps): keymux backs off; it answers the settings fingerprint
        let mut c = caps::CMD_KEYS
            | caps::PROFILE_EVENTS
            | caps::UNICODE
            | caps::BOARD_KEYMAP
            | caps::SETTINGS_SYNC
            | caps::HOST_LEVELS;
        if self.fitted {
            c |= caps::BRAIN_UPDATE
                | caps::ROM_LOADER
                | caps::STROKE_HANDOFF
                | caps::STROKE_ECHO
                | caps::KEYS_MIRROR
                | caps::HOST_KEYS
                | caps::STROKE_CAPTURE
                | caps::TEXT_ENTRY
                | caps::ESC_ECHO;
        }
        // The brain cannot translate while its dictionary is rewritten: steno is not on the board then
        if alive && self.brain.caps & sl::caps::ENGINE != 0 && !self.dict_updating() {
            c |= caps::STENO_ON_BOARD;
        }
        if alive && self.brain.caps & sl::caps::DICT_OVERLAY != 0 {
            c |= caps::DICT_OVERLAY;
        }
        if alive && self.brain.caps & sl::caps::SOLVER_OFFLOAD != 0 {
            c |= caps::SOLVER_OFFLOAD;
        }
        if alive && self.brain.caps & sl::caps::SOLVER_RACE != 0 {
            c |= caps::SOLVER_RACE;
        }
        c
    }

    /// A dictionary partition update runs.
    pub const fn dict_updating(&self) -> bool {
        matches!(
            self.update,
            Some(Update {
                part: Part::Dict,
                ..
            })
        )
    }

    /// Strokes go to keymux now: the brain cannot translate them ([`Self::brain_lost`]) and keymux agreed to the
    /// handoff, or keymux takes them for its open window ([`cmd::CAPTURE`]). `alive`: the link to the brain is up.
    pub fn handing_off(&self, alive: bool, now_ms: u32) -> bool {
        self.brain_lost(alive, now_ms)
            || self.capture != tt::capture::OFF
                && self.agreed(alive, now_ms) & caps::STROKE_CAPTURE != 0
    }

    /// keymux's open window takes typed text ([`tt::capture::KEYS`]): the steno keys are plain keys meanwhile (keymux
    /// reads them from the board's keyboard), until it says otherwise or [`tt::TEXT_ENTRY_MS`] after it last said so.
    /// Asked every scan pass (from the ITCM): only the first comparison is inline.
    #[inline]
    pub fn text_entry(&self, now_ms: u32) -> bool {
        self.capture == tt::capture::KEYS && self.text_entry_lasts(now_ms)
    }

    /// (Neither cap depends on the brain being up.)
    #[inline(never)]
    fn text_entry_lasts(&self, now_ms: u32) -> bool {
        elapsed(now_ms, self.capture_ms) < tt::TEXT_ENTRY_MS
            && self.agreed(true, now_ms) & (caps::STROKE_CAPTURE | caps::TEXT_ENTRY)
                == caps::STROKE_CAPTURE | caps::TEXT_ENTRY
    }

    /// The brain cannot translate (booting, reset, silent, no dictionary, or its dictionary being rewritten) and
    /// keymux takes its strokes meanwhile.
    fn brain_lost(&self, alive: bool, now_ms: u32) -> bool {
        let ready =
            alive && self.up && self.brain.caps & sl::caps::ENGINE != 0 && !self.dict_updating();
        !ready && self.agreed(alive, now_ms) & caps::STROKE_HANDOFF != 0
    }

    /// What a brain answer typed, for keymux's overlay. Display only: dropped rather than crowding out the other
    /// reports.
    fn echo(
        &mut self,
        link: &HandsLink,
        backspaces: u16,
        text: &str,
        more: bool,
        combo: bool,
        now_ms: u32,
    ) {
        let agreed = self.agreed(true, now_ms);
        if agreed & caps::STROKE_ECHO == 0 {
            return;
        }
        let bits = link.answered_stroke();
        let before_esc = agreed & caps::ESC_ECHO != 0 && link.answered_before_esc();
        let count = sl::text_pieces(text, tt::ECHO_TEXT).count().max(1);
        if self.out_len + count > OUTBOX - 2 {
            self.reports_dropped += 1;
            return;
        }
        let mut pieces = sl::text_pieces(text, tt::ECHO_TEXT);
        for i in 0..count {
            let report = tt::StrokeEcho {
                more: more || i + 1 < count,
                combo,
                before_esc,
                bits,
                backspaces: if i == 0 { backspaces } else { 0 },
                text: pieces.next().unwrap_or("").as_bytes(),
            }
            .encode();
            self.push(report);
        }
    }

    /// keymux wants the steno keys mirrored on Plover HID for its overlay (`caps::KEYS_MIRROR` agreed, keymux there):
    /// [`crate::scankeys::ScanKeys::set_keys_mirror`].
    pub fn keys_mirror(&self, now_ms: u32) -> bool {
        self.agreed(true, now_ms) & caps::KEYS_MIRROR != 0
    }

    /// The jobs agreed with keymux now (0 when keymux is not there).
    pub fn agreed(&self, alive: bool, now_ms: u32) -> u32 {
        if self.host_here(now_ms) {
            tt::agreed(self.board_caps(alive), self.host_caps)
        } else {
            0
        }
    }

    /// What the typer's decisions are made from (`crate::unicode`), but for the modifiers held now. `boot`: the
    /// boot protocol; `leds`: the host's keyboard LEDs, if it set any.
    pub fn unicode_env(&self, boot: bool, leds: Option<u8>, now_ms: u32) -> Env {
        Env {
            mode: self.unicode.mode(),
            os: self.os,
            keymux: self.agreed(true, now_ms) & caps::UNICODE != 0,
            boot,
            mods: 0,
            leds,
        }
    }

    /// A stroke asked to leave steno and [`Self::take_leave`] has not taken it yet.
    pub const fn leave_pending(&self) -> bool {
        self.leave
    }

    /// Whether a stroke asked to leave steno, once.
    pub const fn take_leave(&mut self) -> bool {
        core::mem::replace(&mut self.leave, false)
    }

    pub const fn rom_active(&self) -> bool {
        self.rom
    }

    /// An update or the ROM loader runs: the brain may be silent on purpose.
    pub const fn busy(&self) -> bool {
        self.rom || self.update.is_some()
    }

    /// The brain is being updated or recovered now, for the board's indicator (the T3 LED): [`Self::busy`], minus a
    /// session nobody drives any more (no step waiting for the brain and no request for [`FLASH_QUIET_MS`]). An end,
    /// an abort, a failed step and a ROM exit stop it at once.
    pub fn flashing(&self, now_ms: u32) -> bool {
        self.busy()
            && (self.update.is_some_and(|u| u.waiting.is_some())
                || self
                    .flash_asked
                    .is_some_and(|t| elapsed(now_ms, t) < FLASH_QUIET_MS))
    }

    /// A step that writes the brain's flash has been sent and not answered: an update's begin, chunk or commit (the
    /// commit: its CRC pass, then the partition made live), or a dictionary overlay write or clear. Cutting the
    /// brain's power or reset now could tear it; each such step ends within [`STEP_MS`] / [`DICT_MS`] (answered or
    /// timed out), and between steps nothing is being written. The ROM loader's writes are not seen here (the host
    /// streams them; the ROM loader stays reachable for a recovery whatever happens).
    pub const fn flash_busy(&self) -> bool {
        let update = match self.update {
            Some(Update {
                waiting: Some((w, _)),
                ..
            }) => !matches!(w, Wait::Reconnect),
            _ => false,
        };
        let dict = match self.dict {
            Some((c, _, _)) => c == cmd::DICT_WRITE || c == cmd::DICT_CLEAR,
            None => false,
        };
        update || dict
    }

    /// While a shutdown waits for [`Self::flash_busy`] to end: new update steps (all but an abort) and dictionary
    /// writes and clears are refused with `BUSY`, so the step in flight is the last one.
    pub const fn set_closing(&mut self, on: bool) {
        self.closing = on;
    }

    /// The next thing the link task must do for the ROM loader.
    pub fn take_rom_cmd(&mut self) -> Option<RomCmd> {
        let c = self.rom_cmds[0].take();
        self.rom_cmds.rotate_left(1);
        c
    }

    fn rom_cmd(&mut self, c: RomCmd) {
        if let Some(slot) = self.rom_cmds.iter_mut().find(|s| s.is_none()) {
            *slot = Some(c);
        } else {
            // Full: the newest wins over the oldest (an Exit after a run of baud changes)
            self.rom_cmds.rotate_left(1);
            self.rom_cmds[3] = Some(c);
        }
    }

    /// Bytes the ROM loader sent (from the UART); returns how many fit.
    pub fn rom_rx_push(&mut self, bytes: &[u8]) -> usize {
        self.rom_rx.push(bytes)
    }

    /// The next report for the host, if any.
    pub const fn take_report(&mut self) -> Option<[u8; REPORT_LEN]> {
        if self.out_len == 0 {
            return None;
        }
        let r = self.outbox[self.out_head];
        self.out_head = (self.out_head + 1) % OUTBOX;
        self.out_len -= 1;
        Some(r)
    }

    pub const fn reports_waiting(&self) -> usize {
        self.out_len
    }

    const fn push(&mut self, r: [u8; REPORT_LEN]) {
        if self.out_len == OUTBOX {
            self.reports_dropped += 1;
            return;
        }
        self.outbox[(self.out_head + self.out_len) % OUTBOX] = r;
        self.out_len += 1;
    }

    /// A character the typer could not type, for keymux (sent only while keymux agreed to Unicode; the typer's
    /// decision says so).
    pub fn unicode_char(&mut self, c: char, now_ms: u32) {
        if self.agreed(true, now_ms) & caps::UNICODE == 0 {
            return;
        }
        let mut b = [0u8; 4];
        let text = c.encode_utf8(&mut b).as_bytes();
        self.unicode_id = self.unicode_id.wrapping_add(1);
        if let Ok(r) = (UnicodeRequest {
            id: self.unicode_id,
            more: false,
            text,
        })
        .encode()
        {
            self.push(r);
        }
    }

    /// A request in the tag-team range from the host. The answer to write now, if any (`None`: answered later
    /// through the outbox, or a report that gets no answer).
    pub fn request(
        &mut self,
        link: &mut HandsLink,
        r: &[u8; REPORT_LEN],
        board_fw: &[u8],
        dropped: u32,
        now_ms: u32,
    ) -> Option<[u8; REPORT_LEN]> {
        self.host_seen(now_ms);
        if matches!(r[0], cmd::BRAIN_UPDATE | cmd::ROM_LOADER) {
            self.flash_asked = Some(now_ms);
        }
        let alive = link.alive(now_ms);
        match r[0] {
            cmd::HELLO => {
                let Ok(h) = Hello::decode(r) else {
                    return Some(short(cmd::HELLO, status::BAD_ARGUMENT));
                };
                self.host_caps = h.caps;
                if h.caps & caps::STROKE_CAPTURE == 0
                    || h.caps & caps::TEXT_ENTRY == 0 && self.capture == tt::capture::KEYS
                {
                    self.capture = tt::capture::OFF;
                }
                let up = alive && self.up;
                let reply = Hello {
                    version: tt::TAGTEAM_VERSION,
                    caps: self.board_caps(up),
                    blob_id: if up { self.brain.blob_id } else { 0 },
                    dict_version: if up { self.brain.dict_version } else { 0 },
                    board_fw,
                    brain_fw: if up {
                        &self.brain.fw[..self.brain.fw_len as usize]
                    } else {
                        &[]
                    },
                }
                .encode();
                self.poll(link, now_ms);
                Some(reply)
            }
            cmd::SOLVER_OFFLOAD => match Offload::decode(r) {
                Ok(Offload::Answer { id, text }) => {
                    let text = core::str::from_utf8(text).unwrap_or("");
                    // No room: the brain's deadline passes and it types its own reading
                    let _ = link.send(Extra::offload_answer(id, text));
                    None
                }
                // The race: only a brain that races gets the new kind. No room: the brain reads on by itself (it
                // never waits for keymux)
                Ok(Offload::Verified {
                    id,
                    blob_id,
                    reading,
                }) => {
                    if self.brain.caps & sl::caps::SOLVER_RACE != 0
                        && let Some(answer) = Extra::race_answer(id, blob_id, reading)
                    {
                        let _ = link.send(answer);
                    }
                    None
                }
                _ => Some(short(cmd::SOLVER_OFFLOAD, status::BAD_ARGUMENT)),
            },
            cmd::BRAIN_UPDATE => self.update_request(link, r, now_ms),
            cmd::BRAIN_STATUS => {
                let mut flags = 0;
                if self.fitted {
                    flags |= tt::status_flags::FITTED;
                }
                if alive && self.up {
                    flags |= tt::status_flags::UP;
                }
                if self.rom {
                    flags |= tt::status_flags::ROM;
                }
                if self.update.is_some() {
                    flags |= tt::status_flags::UPDATING;
                }
                Some(
                    BrainStatus {
                        flags,
                        state: self.brain.state,
                        slot: self.brain.slot,
                        detail: self.brain.detail,
                        caps: self.brain.caps,
                        blob_id: self.brain.blob_id,
                        dict_version: self.brain.dict_version,
                        errors: link.errors,
                        dropped,
                        agreed: self.agreed(alive, now_ms),
                        fw: &self.brain.fw[..self.brain.fw_len as usize],
                        no_frames: link.no_frames,
                        no_frame_head: link.no_frame_head,
                    }
                    .encode(),
                )
            }
            cmd::ROM_LOADER => Some(self.rom_request(r)),
            cmd::UNICODE_MODE => {
                let ok = r[1] == 0xFF || self.unicode.set(r[1]);
                let mut reply = short(
                    cmd::UNICODE_MODE,
                    if ok { status::OK } else { status::BAD_ARGUMENT },
                );
                reply[2] = self.unicode.mode().code();
                reply[3] = self.os.code();
                Some(reply)
            }
            cmd::DICT_STATUS..=cmd::DICT_CLEAR => self.dict_request(link, r, alive, now_ms),
            cmd::SETTINGS_FINGERPRINT => Some(self.settings.encode(r[1])),
            cmd::HOST_KEYS => Some(short(cmd::HOST_KEYS, Self::host_keys(link, r, alive))),
            cmd::HOST_LEVELS => Some(short(
                cmd::HOST_LEVELS,
                tt::HostLevels::decode(r).map_or(status::BAD_ARGUMENT, |l| {
                    self.host_levels = Some((l, now_ms));
                    status::OK
                }),
            )),
            cmd::CAPTURE => {
                let agreed = self.agreed(alive, now_ms);
                let keys = agreed & caps::TEXT_ENTRY != 0;
                let st = if agreed & caps::STROKE_CAPTURE == 0
                    || r[1] > tt::capture::KEYS
                    || r[1] == tt::capture::KEYS && !keys
                {
                    status::BAD_ARGUMENT
                } else {
                    self.capture = r[1];
                    self.capture_ms = now_ms;
                    self.poll(link, now_ms);
                    status::OK
                };
                Some(short(cmd::CAPTURE, st))
            }
            cmd::UNICODE | cmd::STENO_COMMAND | cmd::HANDOFF_STROKE | cmd::STROKE_ECHO => {
                Some(short(r[0], status::BAD_ARGUMENT))
            }
            other => Some(short(other, status::UNKNOWN_COMMAND)),
        }
    }

    /// What reached the PC besides the board ([`cmd::HOST_KEYS`]): passed to the brain in order with the strokes, as the
    /// board's own typing by hand is (`link::keys`). The status of the answer.
    fn host_keys(link: &mut HandsLink, r: &[u8; REPORT_LEN], alive: bool) -> u8 {
        let n = usize::from(r[1]);
        let Some(text) = r
            .get(2..2 + n)
            .and_then(|bytes| core::str::from_utf8(bytes).ok())
        else {
            return status::BAD_ARGUMENT;
        };
        if !alive {
            return status::NO_BRAIN;
        }
        if text.chars().all(|c| link.key(c)) {
            status::OK
        } else {
            // The link's queue is full: what did not fit is lost, and the brain cannot trust its record now
            let _ = link.key(steno_protocol::link::keys::DISTRUST);
            status::BUSY
        }
    }

    /// A dictionary overlay request: relayed to the brain as it is; its answer comes through the outbox.
    fn dict_request(
        &mut self,
        link: &mut HandsLink,
        r: &[u8; REPORT_LEN],
        alive: bool,
        now_ms: u32,
    ) -> Option<[u8; REPORT_LEN]> {
        let no = |st: u8| Some(steno_protocol::dict::answer(r[0], st, 0, r[1]));
        if !self.fitted || !alive || !self.up || self.rom {
            return no(status::NO_BRAIN);
        }
        if self.brain.caps & sl::caps::DICT_OVERLAY == 0 {
            return no(status::UNSUPPORTED);
        }
        let writes = r[0] == cmd::DICT_WRITE || r[0] == cmd::DICT_CLEAR;
        if self.dict.is_some() || link.extras_free() == 0 || (self.closing && writes) {
            return no(status::BUSY);
        }
        let _ = link.send(Extra::DictRequest { report: *r });
        self.dict = Some((r[0], r[1], now_ms));
        None
    }

    fn rom_request(&mut self, r: &[u8; REPORT_LEN]) -> [u8; REPORT_LEN] {
        let reply = |st: u8, op: RomOp, data: &[u8]| {
            RomReply {
                status: st,
                op,
                data,
            }
            .encode()
            .unwrap_or_else(|_| short(cmd::ROM_LOADER, status::BAD_ARGUMENT))
        };
        let Ok(req) = RomLoader::decode(r) else {
            return short(cmd::ROM_LOADER, status::BAD_ARGUMENT);
        };
        if !self.fitted {
            return reply(status::NO_BRAIN, req.op, &[]);
        }
        match req.op {
            RomOp::Enter => {
                if req.baud == 0 {
                    return reply(status::BAD_ARGUMENT, req.op, &[]);
                }
                // An update in progress dies with the brain's reset
                self.update = None;
                self.rom = true;
                self.rom_tx.clear();
                self.rom_rx.clear();
                self.rom_cmd(RomCmd::Enter { baud: req.baud });
                reply(status::OK, req.op, &[])
            }
            _ if !self.rom => reply(status::WRONG_PHASE, req.op, &[]),
            RomOp::Data => {
                if self.rom_tx.free() < req.data.len() {
                    return reply(status::BUSY, req.op, &[]);
                }
                self.rom_tx.push(req.data);
                reply(status::OK, req.op, &[])
            }
            RomOp::Read => {
                let mut buf = [0u8; tt::ROM_REPLY_DATA];
                let n = self.rom_rx.pop(&mut buf);
                reply(status::OK, req.op, &buf[..n])
            }
            RomOp::Baud => {
                if req.baud == 0 {
                    return reply(status::BAD_ARGUMENT, req.op, &[]);
                }
                self.rom_cmd(RomCmd::Baud { baud: req.baud });
                reply(status::OK, req.op, &[])
            }
            RomOp::Exit => {
                self.rom = false;
                self.rom_cmd(RomCmd::Exit);
                reply(status::OK, req.op, &[])
            }
        }
    }

    /// Tell the brain to drop its half of an update; if the link has no room now, [`Self::poll`] does it later.
    const fn send_abort(&mut self, link: &mut HandsLink, part: Part) {
        if !link.send(Extra::PartAbort { part }) {
            self.abort = Some(part);
        }
    }

    fn update_reply(&mut self, st: u8, code: u8, part: Part, op: UpdateOp, taken: u32) {
        self.push(
            UpdateReply {
                status: st,
                code,
                target: part,
                op,
                taken,
            }
            .encode(),
        );
    }

    fn update_request(
        &mut self,
        link: &mut HandsLink,
        r: &[u8; REPORT_LEN],
        now_ms: u32,
    ) -> Option<[u8; REPORT_LEN]> {
        let Ok(req) = BrainUpdate::decode(r) else {
            return Some(short(cmd::BRAIN_UPDATE, status::BAD_ARGUMENT));
        };
        let answer = |st: u8, taken: u32| {
            Some(
                UpdateReply {
                    status: st,
                    code: ack::OK,
                    target: req.target,
                    op: req.op,
                    taken,
                }
                .encode(),
            )
        };
        // A commit just went through: the brain restarts into what it checked. A begin waits for it to be back
        // (`BUSY`: asked again), instead of finding no brain or dying with the old session
        if req.op == UpdateOp::Begin
            && self.fitted
            && !self.rom
            && self
                .restarting
                .is_some_and(|t| elapsed(now_ms, t) < RECONNECT_MS)
        {
            return answer(status::BUSY, 0);
        }
        if !self.fitted || !link.alive(now_ms) || self.rom {
            return answer(status::NO_BRAIN, 0);
        }
        if self.update.is_some_and(|u| u.waiting.is_some())
            || (self.closing && req.op != UpdateOp::Abort)
        {
            return answer(status::BUSY, self.update.map_or(0, |u| u.taken));
        }
        if let Some(u) = self.update.as_mut()
            && u.part == req.target
            && matches!(req.op, UpdateOp::Chunk | UpdateOp::Commit)
        {
            u.asked = now_ms;
        }
        match req.op {
            UpdateOp::Begin => {
                // One update at a time, and it is its tool's until it ends: another program's begin (a second
                // tool, the web page) waits while the one running is still driven (the answer's `taken` says how
                // far that one is). It used to take over, and the two ended each other
                if let Some(u) = self.update
                    && elapsed(now_ms, u.asked) < UPDATE_OWNED_MS
                {
                    return answer(status::BUSY, u.taken);
                }
                if req.data.len() < 8 {
                    return answer(status::BAD_ARGUMENT, 0);
                }
                // Refused here when the brain says it cannot write that partition: nothing is sent for nothing
                if req.target == Part::Lexicon && self.brain.caps & sl::caps::LEXICON_UPDATE == 0 {
                    return Some(
                        UpdateReply {
                            status: status::BRAIN,
                            code: ack::UNSUPPORTED,
                            target: req.target,
                            op: req.op,
                            taken: 0,
                        }
                        .encode(),
                    );
                }
                if link.extras_free() < 2 {
                    return answer(status::BUSY, 0);
                }
                let crc = u32::from_le_bytes([req.data[0], req.data[1], req.data[2], req.data[3]]);
                let version =
                    u32::from_le_bytes([req.data[4], req.data[5], req.data[6], req.data[7]]);
                if let Some(old) = self.update.take() {
                    self.send_abort(link, old.part);
                }
                self.lost = None;
                self.restarting = None;
                let _ = link.send(Extra::PartBegin {
                    part: req.target,
                    size: req.offset,
                    crc,
                    version,
                });
                self.update = Some(Update {
                    part: req.target,
                    size: req.offset,
                    taken: 0,
                    slot: self.brain.slot,
                    version,
                    sent: 0,
                    gather: [0; MAX_CHUNK],
                    gathered: 0,
                    waiting: Some((Wait::Begin, now_ms)),
                    asked: now_ms,
                });
                None
            }
            UpdateOp::Chunk => {
                let Some(u) = self.update.as_mut().filter(|u| u.part == req.target) else {
                    return answer(self.gone(req.target), 0);
                };
                if req.offset != u.taken || u.taken + req.data.len() as u32 > u.size {
                    return answer(status::WRONG_PHASE, u.taken);
                }
                let flush = u.gathered + req.data.len() > GATHER;
                if flush && link.extras_free() == 0 {
                    return answer(status::BUSY, u.taken);
                }
                u.gather[u.gathered..u.gathered + req.data.len()].copy_from_slice(req.data);
                u.gathered += req.data.len();
                u.taken += req.data.len() as u32;
                if !flush {
                    return answer(status::OK, u.taken);
                }
                let _ = link.send(Self::chunk(u));
                u.waiting = Some((Wait::Chunk, now_ms));
                None
            }
            UpdateOp::Commit => {
                let Some(u) = self.update.as_mut().filter(|u| u.part == req.target) else {
                    return answer(self.gone(req.target), 0);
                };
                if u.taken != u.size {
                    return answer(status::WRONG_PHASE, u.taken);
                }
                if link.extras_free() == 0 {
                    return answer(status::BUSY, u.taken);
                }
                if u.gathered > 0 {
                    let _ = link.send(Self::chunk(u));
                    u.waiting = Some((Wait::Flush, now_ms));
                } else {
                    let _ = link.send(Extra::PartCommit { part: u.part });
                    u.waiting = Some((Wait::Commit, now_ms));
                }
                None
            }
            UpdateOp::Abort => {
                // Another partition's update is running: it is not this tool's to end (its own is over already),
                // and the brain has one job, which an abort passed on would drop
                if self.update.is_some_and(|u| u.part != req.target) {
                    return answer(status::OK, 0);
                }
                if self.lost.is_some_and(|(part, _)| part == req.target) {
                    self.lost = None;
                }
                // Passed on: the brain may hold a job this side has already forgotten (a step that failed)
                self.update = None;
                self.send_abort(link, req.target);
                answer(status::OK, 0)
            }
        }
    }

    /// What a chunk or commit with no update to belong to is answered: why its update ended, when it ended behind
    /// its tool's back ([`Self::lost`]: the tool starts over), else out of order.
    fn gone(&self, part: Part) -> u8 {
        match self.lost {
            Some((lost, st)) if lost == part => st,
            _ => status::WRONG_PHASE,
        }
    }

    fn chunk(u: &Update) -> Extra {
        let mut data = [0u8; MAX_CHUNK];
        data[..u.gathered].copy_from_slice(&u.gather[..u.gathered]);
        Extra::PartChunk {
            part: u.part,
            offset: u.sent,
            len: u.gathered as u8,
            data,
        }
    }

    /// An event from the link (the caller types `Output` and key combinations itself).
    pub fn on_event(&mut self, link: &mut HandsLink, ev: &Event<'_>, now_ms: u32) {
        // Called after every exchange. A long gap since the last one is time this side could not clock the brain (a
        // store erase stalls the whole F723, a busy executor): the step in flight was not the brain's to answer
        // meanwhile, so its wait starts that much later
        if let Some(prev) = self.last_exchange.replace(now_ms) {
            let gap = elapsed(now_ms, prev);
            if gap >= crate::link::STALL_MS {
                // Only the part of the gap the step was waiting through: one asked for during the gap starts now,
                // never later than now (a start in the future reads as a wait of 49 days: an instant time-out)
                let moved = |since: u32| since.wrapping_add(gap.min(elapsed(now_ms, since)));
                if let Some(u) = self.update.as_mut()
                    && let Some((w, since)) = u.waiting
                {
                    u.waiting = Some((w, moved(since)));
                }
                if let Some((c, id, since)) = self.dict {
                    self.dict = Some((c, id, moved(since)));
                }
            }
        }
        match *ev {
            Event::Up {
                caps,
                slot,
                blob_id,
                dict_version,
                fw,
            } => {
                // An update's commit makes the brain restart: coming back with what it was given is the answer
                self.resolve_commit_on_up(slot, blob_id, dict_version);
                self.restarting = None;
                // A dictionary request the old session had is not answered any more
                if let Some((c, id, _)) = self.dict.take() {
                    self.push(steno_protocol::dict::answer(c, status::NO_BRAIN, 0, id));
                }
                let n = fw.len().min(tt::STATUS_FW);
                let mut n2 = n;
                while !fw.is_char_boundary(n2) {
                    n2 -= 1;
                }
                self.brain.fw[..n2].copy_from_slice(&fw.as_bytes()[..n2]);
                self.brain.fw_len = n2 as u8;
                self.brain.caps = caps;
                self.brain.slot = slot;
                self.brain.blob_id = blob_id;
                self.brain.dict_version = dict_version;
                self.up = true;
                self.told = None;
                self.abort = None;
                self.poll(link, now_ms);
            }
            Event::Status {
                state,
                slot,
                detail,
            } => {
                self.brain.state = state as u8;
                self.brain.slot = slot;
                self.brain.detail = detail;
            }
            Event::Ack { of_seq, code } => self.on_ack(link, of_seq, code, now_ms),
            Event::Output {
                backspaces,
                text,
                more,
            } => self.echo(link, backspaces, text, more, false, now_ms),
            Event::Command {
                kind: sl::CommandKind::KeyCombo,
                text,
                more,
            } => self.echo(link, 0, text, more, true, now_ms),
            Event::DictReply { report } => {
                // The answer to the request in flight (a late one, after a timeout, is dropped)
                if let Some((_, _, since)) = self
                    .dict
                    .take_if(|(c, id, _)| report[0] == *c && report[3] == *id)
                {
                    let took = now_ms.wrapping_sub(since);
                    self.relays.0 = self.relays.0.saturating_add(1);
                    if took >= steno_protocol::dict::detail::turn::SLOW_MS {
                        self.relays.1 = self.relays.1.saturating_add(1);
                    }
                    self.relays.2 = self.relays.2.max(took);
                    let mut report = *report;
                    // The link's turn page: the brain's half came, the F723's goes in beside it
                    if let Some(mut page) = steno_protocol::dict::Detail::read(&report)
                        .filter(|d| d.page == steno_protocol::dict::detail::turn::PAGE)
                    {
                        use steno_protocol::dict::detail::turn as at;
                        link.turns.write(link.handshake(), &mut page);
                        page.set(at::F_RELAYS, u64::from(self.relays.0));
                        page.set(at::F_RELAY_SLOW, u64::from(self.relays.1));
                        page.set(at::F_RELAY_MAX_MS, u64::from(self.relays.2));
                        page.write_from(at::F723_FROM, &mut report);
                    }
                    self.push(report);
                }
            }
            Event::Offload {
                stroke_seq,
                lane,
                outline,
                context,
            } => {
                let question =
                    Offload::question(stroke_seq, lane, outline.as_bytes(), context.as_bytes())
                        .ok()
                        .and_then(|q| q.encode().ok());
                let racing = self.brain.caps & sl::caps::SOLVER_RACE != 0;
                let asked = if racing {
                    caps::SOLVER_RACE
                } else {
                    caps::SOLVER_OFFLOAD
                };
                match question {
                    Some(r) if self.agreed(true, now_ms) & asked != 0 && self.out_len < OUTBOX => {
                        self.push(r);
                    }
                    // keymux is not there (or the question does not fit): the brain need not wait for it
                    _ if racing => {
                        let _ = link.send(Extra::race_declined(stroke_seq));
                    }
                    _ => {
                        let _ = link.send(Extra::offload_answer(stroke_seq, ""));
                    }
                }
            }
            Event::Command {
                kind: sl::CommandKind::Engine,
                text,
                ..
            } => {
                // What the keyboard does itself
                if matches!(text, "suspend" | "toggle") {
                    self.leave = true;
                    return;
                }
                if self.unicode.command(text) {
                    return;
                }
                if self.agreed(true, now_ms) & caps::STENO_ON_BOARD == 0 {
                    self.commands_dropped += 1;
                    return;
                }
                let pieces = sl::text_pieces(text, tt::COMMAND_TEXT);
                let count = sl::text_pieces(text, tt::COMMAND_TEXT).count();
                for (i, piece) in pieces.enumerate() {
                    if let Ok(r) = (StenoCommand {
                        more: i + 1 < count,
                        kind: sl::CommandKind::Engine as u8,
                        text: piece.as_bytes(),
                    })
                    .encode()
                    {
                        self.push(r);
                    }
                }
            }
            _ => {}
        }
    }

    const fn wait_op(w: Wait) -> UpdateOp {
        match w {
            Wait::Begin => UpdateOp::Begin,
            Wait::Chunk => UpdateOp::Chunk,
            Wait::Flush | Wait::SendCommit | Wait::Commit | Wait::Reconnect => UpdateOp::Commit,
        }
    }

    fn fail_update(&mut self, st: u8) {
        let Some(u) = self.update.take() else { return };
        match u.waiting {
            Some((w, _)) => self.update_reply(st, ack::OK, u.part, Self::wait_op(w), u.taken),
            // No step in flight to answer: its tool's next one is told (it was "out of order", with no reason)
            None => self.lost = Some((u.part, st)),
        }
    }

    /// The brain (re)started with this slot, solver blob and dictionary version. An update waiting for its
    /// commit's answer (it never came, or the brain is already gone) is a success when the brain now runs what was
    /// written: the new slot, the dictionary or lexicon version given. Any other update step died with the old
    /// session.
    fn resolve_commit_on_up(&mut self, slot: u8, blob_id: u64, dict_version: u32) {
        let Some(u) = self.update else { return };
        if matches!(u.waiting, Some((Wait::Commit | Wait::Reconnect, _))) {
            let now_running = match u.part {
                Part::Image => slot != u.slot,
                Part::Dict => dict_version == u.version,
                // The version of a lexicon is the low half of its blob id
                Part::Lexicon => blob_id as u32 == u.version,
            };
            if now_running {
                self.update = None;
                self.update_reply(status::OK, ack::OK, u.part, UpdateOp::Commit, u.taken);
                return;
            }
        }
        self.fail_update(status::NO_BRAIN);
    }

    fn on_ack(&mut self, link: &mut HandsLink, of_seq: u16, code: u8, now_ms: u32) {
        let Some(mut u) = self.update else { return };
        let Some((w, _)) = u.waiting else { return };
        // Only the answer to the step in flight: an abort's ack, or a late one to a step given up, taken for it
        // would move the update a step ahead of the brain (and report a commit done before its check)
        if link.step_seq() != Some(of_seq) {
            return;
        }
        // Not an answer to anything sent: the commit has not gone out yet, or the brain is restarting
        if matches!(w, Wait::SendCommit | Wait::Reconnect) {
            return;
        }
        u.waiting = None;
        let op = Self::wait_op(w);
        if code != ack::OK {
            // The step failed: the update is over here, and the brain is told to drop its half
            self.update = None;
            self.send_abort(link, u.part);
            self.update_reply(status::BRAIN, code, u.part, op, u.taken);
            return;
        }
        match w {
            Wait::Begin => self.update = Some(u),
            Wait::Chunk | Wait::Flush => {
                u.sent += u.gathered as u32;
                u.gathered = 0;
                if w == Wait::Flush {
                    // The last bytes are in: now the commit. If the link has no room for it yet, it waits (`poll`):
                    // the host is not told OK for a commit that was never sent.
                    u.waiting = Some((
                        if link.send(Extra::PartCommit { part: u.part }) {
                            Wait::Commit
                        } else {
                            Wait::SendCommit
                        },
                        now_ms,
                    ));
                    self.update = Some(u);
                    return;
                }
                self.update = Some(u);
            }
            Wait::Commit => {
                // Checked and live: the brain restarts into it once this ack is out
                self.update = None;
                self.restarting = Some(now_ms);
            }
            Wait::SendCommit | Wait::Reconnect => return,
        }
        self.update_reply(status::OK, code, u.part, op, u.taken);
    }

    /// Time passing: update steps that timed out, keymux gone, the brain told what keymux agreed to.
    pub fn poll(&mut self, link: &mut HandsLink, now_ms: u32) {
        let alive = link.alive(now_ms);
        if let Some((c, id, since)) = self.dict {
            let st = if !alive {
                Some(status::NO_BRAIN)
            } else if elapsed(now_ms, since) >= DICT_MS {
                Some(status::TIMEOUT)
            } else {
                None
            };
            if let Some(st) = st {
                self.dict = None;
                self.push(steno_protocol::dict::answer(c, st, 0, id));
            }
        }
        // keymux gone: its window is too (it asks again when it is back and still has one). Typed text it stopped
        // saying it takes (its closing lost) is over too: the strokes go to the brain again
        if !self.host_here(now_ms)
            || self.capture == tt::capture::KEYS
                && elapsed(now_ms, self.capture_ms) >= tt::TEXT_ENTRY_MS
        {
            self.capture = tt::capture::OFF;
        }
        // Stroke handoff: while the brain cannot translate and keymux takes them, or keymux's window is open,
        // strokes go to keymux
        link.set_divert(self.handing_off(alive, now_ms));
        if link.take_escape() && self.agreed(alive, now_ms) & ESC_ECHO == ESC_ECHO {
            self.push(tt::StrokeEcho::ESCAPE);
        }
        let lost = self.brain_lost(alive, now_ms);
        // Strokes queued for a brain that was lost go first: they are older
        while lost && let Some(bits) = link.take_unsent(now_ms) {
            self.push(
                steno_protocol::dict::HandoffStroke {
                    bits,
                    repeat: 0,
                    time_ms: now_ms,
                }
                .encode(),
            );
        }
        while let Some((bits, repeat, time_ms)) = link.take_handed() {
            self.push(
                steno_protocol::dict::HandoffStroke {
                    bits,
                    repeat,
                    time_ms,
                }
                .encode(),
            );
        }
        // The brain erases and writes flash for a while without answering while an update runs, and while a
        // dictionary overlay request compacts (7 sector erases, about 0.3 s)
        link.set_patient(self.update.is_some() || self.dict.is_some());
        if let Some(part) = self.abort
            && alive
            && link.send(Extra::PartAbort { part })
        {
            self.abort = None;
        }
        if self
            .restarting
            .is_some_and(|t| elapsed(now_ms, t) >= RECONNECT_MS)
        {
            self.restarting = None;
        }
        // Nobody drives it any more (its tool was killed): over on both chips, or the brain stays "updating" with
        // a half-written partition's solver paused, and the board says an update is in progress, for ever
        if let Some(u) = self.update
            && u.waiting.is_none()
            && elapsed(now_ms, u.asked) >= UPDATE_IDLE_MS
        {
            self.fail_update(status::TIMEOUT);
            self.send_abort(link, u.part);
        }
        if let Some(mut u) = self.update
            && let Some((w, since)) = u.waiting
        {
            let waited = elapsed(now_ms, since);
            match w {
                Wait::Commit if !alive => {
                    // The brain restarts into what it checked: wait for it to say so
                    u.waiting = Some((Wait::Reconnect, now_ms));
                    self.update = Some(u);
                }
                Wait::Reconnect if waited >= RECONNECT_MS => self.fail_update(status::NO_BRAIN),
                Wait::Reconnect => {}
                _ if !alive => self.fail_update(status::NO_BRAIN),
                Wait::SendCommit if waited < STEP_MS => {
                    if link.send(Extra::PartCommit { part: u.part }) {
                        u.waiting = Some((Wait::Commit, now_ms));
                        self.update = Some(u);
                    }
                }
                Wait::Commit if waited < COMMIT_MS => {}
                _ if waited < STEP_MS => {}
                _ => {
                    self.fail_update(status::TIMEOUT);
                    self.send_abort(link, u.part);
                }
            }
        }
        if !alive {
            self.told = None;
            return;
        }
        let agreed = self.agreed(alive, now_ms);
        if self.told != Some(agreed) && link.extras_free() >= EXTRAS / 2 {
            let _ = link.send(Extra::Host { caps: agreed });
            self.told = Some(agreed);
        }
    }
}

impl Default for TagTeam {
    fn default() -> Self {
        Self::new(false)
    }
}
