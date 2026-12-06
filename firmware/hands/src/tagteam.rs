//! The F723's side of the tag-team reports (vendor protocol 6, 0x80-0x86), without the hardware.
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
//! A board without a brain (`fitted` false) still answers: the hello (with the capabilities it has), the status (not
//! fitted), and `NO_BRAIN` to updates and the ROM loader.

use crate::link::{EXTRAS, Event, Extra, HandsLink};
use crate::typing::Unicode;
use steno_protocol::link::{self as sl, MAX_CHUNK, Part, ack};
use steno_protocol::tagteam::{
    self as tt, BrainStatus, BrainUpdate, Hello, Offload, REPORT_LEN, RomLoader, RomOp, RomReply,
    StenoCommand, UPDATE_DATA, UnicodeRequest, UpdateOp, UpdateReply, caps, cmd, status,
};

/// keymux counts as gone after this long without a request or heartbeat from it.
pub const HOST_LOST_MS: u32 = 3_000;
/// An update step (begin, chunk) the brain has not acknowledged after this long fails.
pub const STEP_MS: u32 = 3_000;
/// A commit: the brain reads the whole partition back for its CRC (the lexicon: 37.7 MB) before it answers.
pub const COMMIT_MS: u32 = 60_000;
/// Host chunks are gathered into one link frame until more than this many bytes wait (4 x 56 = 224 of 237).
pub const GATHER: usize = MAX_CHUNK - UPDATE_DATA;
/// Bytes buffered each way between the host and the ROM loader's UART.
pub const ROM_BUF: usize = 512;
/// Reports waiting for the vendor task.
pub const OUTBOX: usize = 8;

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
    /// Stop the SPI link; GPIO0 low, pulse EN (the brain starts its ROM loader); UART open at `baud`.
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
    Commit,
}

#[derive(Clone, Copy)]
struct Update {
    part: Part,
    size: u32,
    /// Bytes taken from the host
    taken: u32,
    /// Bytes passed to the brain (and acknowledged)
    sent: u32,
    gather: [u8; MAX_CHUNK],
    gathered: usize,
    waiting: Option<(Wait, u32)>,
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
    brain: BrainInfo,
    up: bool,
    update: Option<Update>,
    rom: bool,
    rom_cmds: [Option<RomCmd>; 4],
    pub rom_tx: Ring<ROM_BUF>,
    rom_rx: Ring<ROM_BUF>,
    outbox: [[u8; REPORT_LEN]; OUTBOX],
    out_head: usize,
    out_len: usize,
    unicode_id: u16,
    /// Engine commands no one runs (keymux not there), reports dropped on a full outbox
    pub commands_dropped: u32,
    pub reports_dropped: u32,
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
            rom: false,
            rom_cmds: [None; 4],
            rom_tx: Ring::new(),
            rom_rx: Ring::new(),
            outbox: [[0; REPORT_LEN]; OUTBOX],
            out_head: 0,
            out_len: 0,
            unicode_id: 0,
            commands_dropped: 0,
            reports_dropped: 0,
        }
    }

    /// keymux was heard (any vendor request, its heartbeat 0x62).
    pub const fn host_seen(&mut self, now_ms: u32) {
        self.host_seen = Some(now_ms);
    }

    fn host_here(&self, now_ms: u32) -> bool {
        self.host_seen
            .is_some_and(|t| now_ms.wrapping_sub(t) < HOST_LOST_MS)
    }

    /// What the board offers keymux now.
    pub const fn board_caps(&self, alive: bool) -> u32 {
        let mut c = caps::CMD_KEYS | caps::PROFILE_EVENTS | caps::UNICODE;
        if self.fitted {
            c |= caps::BRAIN_UPDATE | caps::ROM_LOADER;
        }
        if alive && self.brain.caps & sl::caps::ENGINE != 0 {
            c |= caps::STENO_ON_BOARD;
        }
        if alive && self.brain.caps & sl::caps::SOLVER_OFFLOAD != 0 {
            c |= caps::SOLVER_OFFLOAD;
        }
        c
    }

    /// The jobs agreed with keymux now (0 when keymux is not there).
    pub fn agreed(&self, alive: bool, now_ms: u32) -> u32 {
        if self.host_here(now_ms) {
            tt::agreed(self.board_caps(alive), self.host_caps)
        } else {
            0
        }
    }

    /// How the typer types what US QWERTY lacks: keymux when it agreed, else ASCII spellings.
    pub fn unicode_policy(&self, now_ms: u32) -> Unicode {
        if self.agreed(true, now_ms) & caps::UNICODE != 0 {
            Unicode::Keymux
        } else {
            Unicode::Ascii
        }
    }

    pub const fn rom_active(&self) -> bool {
        self.rom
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
    /// policy says so).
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
        let alive = link.alive(now_ms);
        match r[0] {
            cmd::HELLO => {
                let Ok(h) = Hello::decode(r) else {
                    return Some(short(cmd::HELLO, status::BAD_ARGUMENT));
                };
                self.host_caps = h.caps;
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
                    }
                    .encode(),
                )
            }
            cmd::ROM_LOADER => Some(self.rom_request(r)),
            cmd::UNICODE | cmd::STENO_COMMAND => Some(short(r[0], status::BAD_ARGUMENT)),
            other => Some(short(other, status::UNKNOWN_COMMAND)),
        }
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
        if !self.fitted || !link.alive(now_ms) || self.rom {
            return answer(status::NO_BRAIN, 0);
        }
        if self.update.is_some_and(|u| u.waiting.is_some()) {
            return answer(status::BUSY, self.update.map_or(0, |u| u.taken));
        }
        match req.op {
            UpdateOp::Begin => {
                if req.data.len() < 8 {
                    return answer(status::BAD_ARGUMENT, 0);
                }
                if link.extras_free() < 2 {
                    return answer(status::BUSY, 0);
                }
                let crc = u32::from_le_bytes([req.data[0], req.data[1], req.data[2], req.data[3]]);
                let version =
                    u32::from_le_bytes([req.data[4], req.data[5], req.data[6], req.data[7]]);
                if let Some(old) = self.update.take() {
                    let _ = link.send(Extra::PartAbort { part: old.part });
                }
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
                    sent: 0,
                    gather: [0; MAX_CHUNK],
                    gathered: 0,
                    waiting: Some((Wait::Begin, now_ms)),
                });
                None
            }
            UpdateOp::Chunk => {
                let Some(u) = self.update.as_mut().filter(|u| u.part == req.target) else {
                    return answer(status::WRONG_PHASE, 0);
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
                    return answer(status::WRONG_PHASE, 0);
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
                if let Some(u) = self.update.take() {
                    let _ = link.send(Extra::PartAbort { part: u.part });
                }
                answer(status::OK, 0)
            }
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
        match *ev {
            Event::Up {
                caps,
                slot,
                blob_id,
                dict_version,
                fw,
            } => {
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
                // The brain restarted: an update step in flight died with its old session
                self.fail_update(status::NO_BRAIN);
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
            Event::Ack { code, .. } => self.on_ack(link, code, now_ms),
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
                match question {
                    Some(r)
                        if self.agreed(true, now_ms) & caps::SOLVER_OFFLOAD != 0
                            && self.out_len < OUTBOX =>
                    {
                        self.push(r);
                    }
                    // keymux is not there (or the question does not fit): the brain need not wait
                    _ => {
                        let _ = link.send(Extra::offload_answer(stroke_seq, ""));
                    }
                }
            }
            Event::Command {
                kind: sl::CommandKind::Engine,
                text,
            } => {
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

    fn fail_update(&mut self, st: u8) {
        if let Some(u) = self.update.take()
            && let Some((w, _)) = u.waiting
        {
            let op = match w {
                Wait::Begin => UpdateOp::Begin,
                Wait::Chunk => UpdateOp::Chunk,
                Wait::Flush | Wait::Commit => UpdateOp::Commit,
            };
            self.update_reply(st, ack::OK, u.part, op, u.taken);
        }
    }

    fn on_ack(&mut self, link: &mut HandsLink, code: u8, now_ms: u32) {
        let Some(mut u) = self.update else { return };
        let Some((w, _)) = u.waiting else { return };
        u.waiting = None;
        let st = if code == ack::OK {
            status::OK
        } else {
            status::BRAIN
        };
        let op = match w {
            Wait::Begin => UpdateOp::Begin,
            Wait::Chunk => UpdateOp::Chunk,
            Wait::Flush | Wait::Commit => UpdateOp::Commit,
        };
        if matches!(w, Wait::Chunk | Wait::Flush) && code == ack::OK {
            u.sent += u.gathered as u32;
            u.gathered = 0;
        }
        if w == Wait::Flush && code == ack::OK {
            // The last bytes are in: now the commit (the extra queue had room for this when the commit came)
            if link.send(Extra::PartCommit { part: u.part }) {
                u.waiting = Some((Wait::Commit, now_ms));
                self.update = Some(u);
                return;
            }
        }
        self.update = (code == ack::OK && w != Wait::Commit).then_some(u);
        self.update_reply(st, code, u.part, op, u.taken);
    }

    /// Time passing: update steps that timed out, keymux gone, the brain told what keymux agreed to.
    pub fn poll(&mut self, link: &mut HandsLink, now_ms: u32) {
        let alive = link.alive(now_ms);
        if let Some(u) = self.update
            && let Some((w, since)) = u.waiting
        {
            let limit = if matches!(w, Wait::Commit) {
                COMMIT_MS
            } else {
                STEP_MS
            };
            if !alive {
                self.fail_update(status::NO_BRAIN);
            } else if now_ms.wrapping_sub(since) >= limit {
                self.fail_update(status::TIMEOUT);
                let _ = link.send(Extra::PartAbort { part: u.part });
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
