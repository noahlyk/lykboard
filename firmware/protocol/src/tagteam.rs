//! Board <-> keymux messages on the vendor HID interface ("tag-team", ARCHITECTURE.md 6), as 64-byte reports in
//! the vendor protocol's shape: byte 0 is the command, the rest its fields, unused bytes zero.
//!
//! Commands 0x70-0x7F are reserved here for the tag-team and the brain (proposed; the vendor protocol uses
//! 0x01-0x60 so far, `firmware/docs/hid-profiles.md`). Both directions use the same command byte: a request from
//! the host and the board's answer or event carry the same number.
//!
//! - 0x70 [`Hello`]: the handshake of 6.1, each side's protocol version, capability bits, firmware versions
//!   (board and brain), solver blob id, dictionary version. Each capability is agreed on its own: a job runs only
//!   when both sides set its bit ([`agreed`]).
//! - 0x71 heartbeat, about every second each way ([`Heartbeat`]). On loss the board stops shared jobs at once.
//! - 0x72 `CMD` key: the board sends the id only; keymux maps id -> command.
//! - 0x73 profile event: the active profile changed, and why.
//! - 0x74 Unicode request: text the board cannot type as US QWERTY keycodes; keymux types it.
//! - 0x75 solver offload: a miss the brain asks keymux to read too, and keymux's answer.
//! - 0x76 brain update: image / dictionary / lexicon chunks from the host, passed on to the brain over SPI.
//! - 0x77 brain status.
//! - 0x78 ROM loader: recovery, the host streams an ESP32 image through the F723's UART into the ROM loader.

/// Report length (the vendor interface's).
pub const REPORT_LEN: usize = 64;
/// Version of the tag-team messages.
pub const TAGTEAM_VERSION: u8 = 1;

pub mod cmd {
    pub const HELLO: u8 = 0x70;
    pub const HEARTBEAT: u8 = 0x71;
    pub const CMD_KEY: u8 = 0x72;
    pub const PROFILE_EVENT: u8 = 0x73;
    pub const UNICODE: u8 = 0x74;
    pub const SOLVER_OFFLOAD: u8 = 0x75;
    pub const BRAIN_UPDATE: u8 = 0x76;
    pub const BRAIN_STATUS: u8 = 0x77;
    pub const ROM_LOADER: u8 = 0x78;
}

/// Capability bits (6.1 step 2). A job runs only when both sides have its bit.
pub mod caps {
    /// The board sends `CMD` key ids, keymux runs the commands.
    pub const CMD_KEYS: u32 = 1 << 0;
    /// The board pushes profile changes, keymux may switch profiles on focus.
    pub const PROFILE_EVENTS: u32 = 1 << 1;
    /// keymux types text the board cannot (non-ASCII).
    pub const UNICODE: u32 = 1 << 2;
    /// The board runs steno itself (a brain is there): keymux passes its keys through untouched.
    pub const STENO_ON_BOARD: u32 = 1 << 3;
    /// keymux reads solver misses too and races the board's solver.
    pub const SOLVER_OFFLOAD: u32 = 1 << 4;
    /// The host may update the brain's image and partitions through the board.
    pub const BRAIN_UPDATE: u32 = 1 << 5;
    /// The host may stream a recovery image into the brain's ROM loader.
    pub const ROM_LOADER: u32 = 1 << 6;
}

/// The capabilities both sides have.
pub const fn agreed(board: u32, host: u32) -> u32 {
    board & host
}

/// Longest firmware version string carried (longer ones are cut).
pub const MAX_FW: usize = 22;

/// The handshake, either way.
///
/// `[0] 0x70 [1] version [2..6] caps [6..14] solver blob id [14..18] dict version [18] board fw len
/// [19..41] board fw [41] brain fw len [42..64] brain fw`. The host sends its own version and caps (blob id,
/// dict version and the brain fields zero, its own version string in the board field).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hello<'a> {
    pub version: u8,
    pub caps: u32,
    pub blob_id: u64,
    pub dict_version: u32,
    pub board_fw: &'a [u8],
    pub brain_fw: &'a [u8],
}

/// Fields of a report that do not fit or are out of range.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    WrongCommand,
    Malformed,
}

fn cut(s: &[u8], max: usize) -> &[u8] {
    if s.len() <= max {
        return s;
    }
    // Cut on a UTF-8 boundary
    let mut n = max;
    while n > 0 && (s[n] & 0xC0) == 0x80 {
        n -= 1;
    }
    &s[..n]
}

impl<'a> Hello<'a> {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::HELLO;
        r[1] = self.version;
        r[2..6].copy_from_slice(&self.caps.to_le_bytes());
        r[6..14].copy_from_slice(&self.blob_id.to_le_bytes());
        r[14..18].copy_from_slice(&self.dict_version.to_le_bytes());
        let board = cut(self.board_fw, MAX_FW);
        r[18] = board.len() as u8;
        r[19..19 + board.len()].copy_from_slice(board);
        let brain = cut(self.brain_fw, MAX_FW);
        r[41] = brain.len() as u8;
        r[42..42 + brain.len()].copy_from_slice(brain);
        r
    }

    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::HELLO {
            return Err(Error::WrongCommand);
        }
        let (nb, nr) = (r[18] as usize, r[41] as usize);
        if nb > MAX_FW || nr > MAX_FW {
            return Err(Error::Malformed);
        }
        Ok(Self {
            version: r[1],
            caps: u32::from_le_bytes([r[2], r[3], r[4], r[5]]),
            blob_id: u64::from_le_bytes([r[6], r[7], r[8], r[9], r[10], r[11], r[12], r[13]]),
            dict_version: u32::from_le_bytes([r[14], r[15], r[16], r[17]]),
            board_fw: &r[19..19 + nb],
            brain_fw: &r[42..42 + nr],
        })
    }
}

/// `[0] 0x71 [1..5] sender's uptime in ms [5] brain state (`link::BrainState`, 0xFF none)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heartbeat {
    pub uptime_ms: u32,
    pub brain: u8,
}

impl Heartbeat {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::HEARTBEAT;
        r[1..5].copy_from_slice(&self.uptime_ms.to_le_bytes());
        r[5] = self.brain;
        r
    }
    pub const fn decode(r: &[u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::HEARTBEAT {
            return Err(Error::WrongCommand);
        }
        Ok(Self { uptime_ms: u32::from_le_bytes([r[1], r[2], r[3], r[4]]), brain: r[5] })
    }
}

/// When the host counts the heartbeat as lost: three missed beats.
pub const HEARTBEAT_TIMEOUT_MS: u32 = 3_000;

/// `[0] 0x72 [1..3] id [3] 1 press, 0 release`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmdKey {
    pub id: u16,
    pub pressed: bool,
}

impl CmdKey {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::CMD_KEY;
        r[1..3].copy_from_slice(&self.id.to_le_bytes());
        r[3] = u8::from(self.pressed);
        r
    }
    pub const fn decode(r: &[u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::CMD_KEY {
            return Err(Error::WrongCommand);
        }
        if r[3] > 1 {
            return Err(Error::Malformed);
        }
        Ok(Self { id: u16::from_le_bytes([r[1], r[2]]), pressed: r[3] == 1 })
    }
}

/// Why the profile changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ProfileReason {
    /// The host asked (focus, game detection).
    Host = 0,
    /// The on-board toggle; it overrides the host until the next on-board toggle (roadmap item 4).
    OnBoard = 1,
    /// Heartbeat lost: back to the board's own choice.
    HeartbeatLost = 2,
}

/// `[0] 0x73 [1] slot [2] reason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileEvent {
    pub slot: u8,
    pub reason: ProfileReason,
}

impl ProfileEvent {
    pub const fn encode(&self) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::PROFILE_EVENT;
        r[1] = self.slot;
        r[2] = self.reason as u8;
        r
    }
    pub const fn decode(r: &[u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::PROFILE_EVENT {
            return Err(Error::WrongCommand);
        }
        let reason = match r[2] {
            0 => ProfileReason::Host,
            1 => ProfileReason::OnBoard,
            2 => ProfileReason::HeartbeatLost,
            _ => return Err(Error::Malformed),
        };
        Ok(Self { slot: r[1], reason })
    }
}

/// Text bytes in one Unicode request.
pub const UNICODE_TEXT: usize = REPORT_LEN - 5;

/// `[0] 0x74 [1..3] id (answers to one stroke share it) [3] 1 more pieces follow [4] len [5..] UTF-8`.
/// Backspaces before it were already typed by the board as keycodes, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnicodeRequest<'a> {
    pub id: u16,
    pub more: bool,
    pub text: &'a [u8],
}

impl<'a> UnicodeRequest<'a> {
    pub fn encode(&self) -> Result<[u8; REPORT_LEN], Error> {
        if self.text.len() > UNICODE_TEXT {
            return Err(Error::Malformed);
        }
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::UNICODE;
        r[1..3].copy_from_slice(&self.id.to_le_bytes());
        r[3] = u8::from(self.more);
        r[4] = self.text.len() as u8;
        r[5..5 + self.text.len()].copy_from_slice(self.text);
        Ok(r)
    }
    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::UNICODE {
            return Err(Error::WrongCommand);
        }
        let n = r[4] as usize;
        if n > UNICODE_TEXT || r[3] > 1 {
            return Err(Error::Malformed);
        }
        let text = &r[5..5 + n];
        if core::str::from_utf8(text).is_err() {
            return Err(Error::Malformed);
        }
        Ok(Self { id: u16::from_le_bytes([r[1], r[2]]), more: r[3] == 1, text })
    }
}

/// What a brain update report does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum UpdateOp {
    /// `offset` = total size, `data[0..8]` = CRC-32 then version, both little-endian.
    Begin = 0,
    Chunk = 1,
    Commit = 2,
    Abort = 3,
}

/// Data bytes in one brain update report.
pub const UPDATE_DATA: usize = REPORT_LEN - 8;

/// `[0] 0x76 [1] target (`link::Part`) [2] op [3..7] offset [7] len [8..64] data`.
/// The board answers each report with the same header and `[2]` set to the brain's `link::ack` code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrainUpdate<'a> {
    pub target: crate::link::Part,
    pub op: UpdateOp,
    pub offset: u32,
    pub data: &'a [u8],
}

impl<'a> BrainUpdate<'a> {
    pub fn encode(&self) -> Result<[u8; REPORT_LEN], Error> {
        if self.data.len() > UPDATE_DATA {
            return Err(Error::Malformed);
        }
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::BRAIN_UPDATE;
        r[1] = self.target as u8;
        r[2] = self.op as u8;
        r[3..7].copy_from_slice(&self.offset.to_le_bytes());
        r[7] = self.data.len() as u8;
        r[8..8 + self.data.len()].copy_from_slice(self.data);
        Ok(r)
    }
    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::BRAIN_UPDATE {
            return Err(Error::WrongCommand);
        }
        let target = crate::link::Part::from_u8(r[1]).ok_or(Error::Malformed)?;
        let op = match r[2] {
            0 => UpdateOp::Begin,
            1 => UpdateOp::Chunk,
            2 => UpdateOp::Commit,
            3 => UpdateOp::Abort,
            _ => return Err(Error::Malformed),
        };
        let n = r[7] as usize;
        if n > UPDATE_DATA {
            return Err(Error::Malformed);
        }
        Ok(Self { target, op, offset: u32::from_le_bytes([r[3], r[4], r[5], r[6]]), data: &r[8..8 + n] })
    }
}

/// What a ROM loader report does (recovery, ARCHITECTURE.md 5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RomOp {
    /// Hold GPIO0 low, pulse EN: the brain starts in its ROM loader; the F723's UART opens at `baud`.
    Enter = 0,
    /// Bytes to send to the ROM loader as they are (SLIP frames, built by the host tool).
    Data = 1,
    /// The board answers with what the ROM loader sent back since the last report.
    Read = 2,
    /// Release GPIO0, pulse EN: the brain boots normally.
    Exit = 3,
}

/// Data bytes in one ROM loader report.
pub const ROM_DATA: usize = REPORT_LEN - 7;

/// `[0] 0x78 [1] op [2..6] baud (Enter) [6] len [7..64] data`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RomLoader<'a> {
    pub op: RomOp,
    pub baud: u32,
    pub data: &'a [u8],
}

impl<'a> RomLoader<'a> {
    pub fn encode(&self) -> Result<[u8; REPORT_LEN], Error> {
        if self.data.len() > ROM_DATA {
            return Err(Error::Malformed);
        }
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::ROM_LOADER;
        r[1] = self.op as u8;
        r[2..6].copy_from_slice(&self.baud.to_le_bytes());
        r[6] = self.data.len() as u8;
        r[7..7 + self.data.len()].copy_from_slice(self.data);
        Ok(r)
    }
    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::ROM_LOADER {
            return Err(Error::WrongCommand);
        }
        let op = match r[1] {
            0 => RomOp::Enter,
            1 => RomOp::Data,
            2 => RomOp::Read,
            3 => RomOp::Exit,
            _ => return Err(Error::Malformed),
        };
        let n = r[6] as usize;
        if n > ROM_DATA {
            return Err(Error::Malformed);
        }
        Ok(Self { op, baud: u32::from_le_bytes([r[2], r[3], r[4], r[5]]), data: &r[7..7 + n] })
    }
}

/// Solver offload, both ways: `[0] 0x75 [1..3] id [3] 0 question / 1 answer [4] outline or answer len [5..]`
/// outline (question) or answer text, UTF-8. The question's context (text before) is left out: keymux has its own
/// screen text. An empty answer is "no reading".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Offload<'a> {
    pub id: u16,
    pub answer: bool,
    pub text: &'a [u8],
}

/// Text bytes in one offload report.
pub const OFFLOAD_TEXT: usize = REPORT_LEN - 5;

impl<'a> Offload<'a> {
    pub fn encode(&self) -> Result<[u8; REPORT_LEN], Error> {
        if self.text.len() > OFFLOAD_TEXT {
            return Err(Error::Malformed);
        }
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::SOLVER_OFFLOAD;
        r[1..3].copy_from_slice(&self.id.to_le_bytes());
        r[3] = u8::from(self.answer);
        r[4] = self.text.len() as u8;
        r[5..5 + self.text.len()].copy_from_slice(self.text);
        Ok(r)
    }
    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::SOLVER_OFFLOAD {
            return Err(Error::WrongCommand);
        }
        let n = r[4] as usize;
        if n > OFFLOAD_TEXT || r[3] > 1 || core::str::from_utf8(&r[5..5 + n]).is_err() {
            return Err(Error::Malformed);
        }
        Ok(Self { id: u16::from_le_bytes([r[1], r[2]]), answer: r[3] == 1, text: &r[5..5 + n] })
    }
}
