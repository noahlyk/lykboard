//! Board <-> keymux messages on the vendor HID interface ("tag-team", ARCHITECTURE.md 6), as 64-byte reports in
//! the vendor protocol's shape: byte 0 is the command, the rest its fields, unused bytes zero. Vendor protocol 6
//! (`firmware/docs/hid-profiles.md`, "Protocol 6").
//!
//! Commands 0x80-0xBF are the steno / tag-team range (`common::protocol_keymap::cmd::STENO_FIRST`). Both directions
//! use the same command byte. A host request gets one answer, `[0] cmd [1] status` then the fields below; reports
//! the board sends unasked (0x81, a 0x82 question, 0x86) and the host's 0x82 answer get none. The host heartbeat
//! (0x62), `CMD` key events (0x71) and profile events (0x70) are protocol 5's own (`common::protocol_keymap`).
//!
//! - 0x80 [`Hello`]: the handshake of 6.1, each side's version, capability bits, firmware versions (board and
//!   brain), solver blob id, dictionary version. Each capability is agreed on its own: a job runs only when both
//!   sides set its bit ([`agreed`]). The board answers the host's hello with its own (no status byte: the version
//!   is there).
//! - 0x81 [`UnicodeRequest`]: text the board cannot type as US QWERTY keycodes; keymux types it.
//! - 0x82 [`Offload`]: a solver miss the brain asks keymux to read too (question, board to host), and keymux's
//!   answer (host to board). The brain waits for it until its deadline, then types its own reading.
//! - 0x83 [`BrainUpdate`] / [`UpdateReply`]: image / dictionary / lexicon chunks from the host, passed on to the
//!   brain over SPI.
//! - 0x84 brain status: [`BrainStatus`].
//! - 0x85 [`RomLoader`] / [`RomReply`]: recovery, the host streams an ESP32 image through the F723's UART into
//!   the brain's ROM loader (the host tool speaks the ROM loader's protocol, `lykboard-calib`'s `esp_rom`).
//! - 0x86 [`StenoCommand`]: an engine command the brain's text made (`{:run:NAME}`, `{:lookup}`), for keymux to run.

/// Report length (the vendor interface's).
pub const REPORT_LEN: usize = 64;
/// Version of the tag-team messages.
/// Version of the tag-team messages. 3: board sync (`docs/board-sync.md`): caps 7-10, commands 0x88-0x8E, status
/// 19; a version-2 peer sets none of the new bits, nothing else changed.
pub const TAGTEAM_VERSION: u8 = 3;

pub mod cmd {
    pub const HELLO: u8 = 0x80;
    pub const UNICODE: u8 = 0x81;
    pub const SOLVER_OFFLOAD: u8 = 0x82;
    pub const BRAIN_UPDATE: u8 = 0x83;
    pub const BRAIN_STATUS: u8 = 0x84;
    pub const ROM_LOADER: u8 = 0x85;
    pub const STENO_COMMAND: u8 = 0x86;
    /// Get or set how the board types characters US QWERTY lacks without keymux ([`super::unicode_mode`]):
    /// request `[0x87, mode]` (0xFF: only ask), answer
    /// `[0x87, status, mode, detected OS ([`super::host_os`])]`.
    pub const UNICODE_MODE: u8 = 0x87;
    /// The brain's dictionary overlay (`crate::dict`, relayed to the brain): status, write a batch, get an outline,
    /// list entries by seq, clear.
    pub const DICT_STATUS: u8 = 0x88;
    pub const DICT_WRITE: u8 = 0x89;
    pub const DICT_GET: u8 = 0x8A;
    pub const DICT_LIST: u8 = 0x8B;
    pub const DICT_CLEAR: u8 = 0x8C;
    /// The board's stored settings fingerprint (`crate::dict::Fingerprint`), answered by the F723.
    pub const SETTINGS_FINGERPRINT: u8 = 0x8D;
    /// Board to host, unasked: a stroke for keymux while the brain's dictionary is rewritten
    /// (`crate::dict::HandoffStroke`).
    pub const HANDOFF_STROKE: u8 = 0x8E;
    /// Board to host, unasked: what a stroke the brain translated typed, for keymux's overlay only
    /// ([`super::StrokeEcho`]).
    pub const STROKE_ECHO: u8 = 0x8F;
    /// Host to board ([`super::caps::HOST_KEYS`] agreed): what reached the PC that the board did not type, for the
    /// brain's record of the text before the caret, as `link::keys` text: `[0x90, length, UTF-8 ...]` (`link::keys::FENCE`
    /// when focus moved or a shortcut was pressed on another keyboard, `DISTRUST` after a mouse click, a backspace or
    /// characters typed on another keyboard). Answer `[0x90, status]` (`NO_BRAIN` while the brain is not up: nothing
    /// to keep in step).
    pub const HOST_KEYS: u8 = 0x90;
    /// Host to board ([`super::caps::HOST_LEVELS`] agreed): the PC's volume, microphone and display brightness as keymux
    /// reads them, for the board's knob meters ([`super::HostLevels`]). Sent when one changes and again every second;
    /// the board shows a level for 3 s after it came. Answer `[0x91, status]`.
    pub const HOST_LEVELS: u8 = 0x91;
    /// Host to board ([`super::caps::STROKE_CAPTURE`] agreed): `[0x92, 1]` hand every stroke to keymux (0x8E) instead
    /// of the brain, `[0x92, 0]` stop: keymux's lookup or add window is open. `[0x92, 2]` ([`super::caps::TEXT_ENTRY`]
    /// agreed too): the window takes typed text, so the steno keys are plain QWERTY keys until it closes (keymux reads
    /// them from the board's keyboard), and Esc on the board is a stroke with no keys (keymux's escape); sent again
    /// at least every second while it lasts, the board goes back to steno [`super::TEXT_ENTRY_MS`] after the last one
    /// and on Esc. Answer `[0x92, status]`. It ends by itself with a new hello or keymux gone. Values:
    /// [`super::capture`].
    pub const CAPTURE: u8 = 0x92;
    /// The typer's self-test ([`super::TypeTest`]): the board's keyboard-report counters, and with the key the fixed
    /// test text typed once through the real typer. Only `lykboard-calib typetest` sends it; keymux never does.
    pub const TYPE_TEST: u8 = 0x93;
    /// The range this module owns.
    pub const FIRST: u8 = 0x80;
    pub const LAST: u8 = 0xBF;
}

/// The PC's Unicode input method, chosen by a stroke (`{:board:unicode:NAME}`) or [`cmd::UNICODE_MODE`], saved on
/// the board. What each one does: `steno_hands::unicode`.
pub mod unicode_mode {
    /// By the detected OS (the default: an unset flash byte).
    pub const AUTO: u8 = 0;
    /// GTK / IBus `Ctrl+Shift+U`.
    pub const LINUX: u8 = 1;
    /// Windows Alt codes.
    pub const WINDOWS: u8 = 2;
    /// macOS "Unicode Hex Input".
    pub const MAC: u8 = 3;
    /// ASCII spellings: works everywhere.
    pub const ASCII: u8 = 4;
    pub const COUNT: u8 = 5;
    pub const NAMES: [&str; COUNT as usize] = ["auto", "linux", "windows", "mac", "ascii"];

    /// A name from [`NAMES`], or `macos`.
    pub fn parse(name: &str) -> Option<u8> {
        let name = name.trim();
        if name.eq_ignore_ascii_case("macos") {
            return Some(MAC);
        }
        NAMES
            .iter()
            .position(|n| n.eq_ignore_ascii_case(name))
            .map(|i| i as u8)
    }
}

/// The OS the board detected (byte 3 of the [`cmd::UNICODE_MODE`] answer).
pub mod host_os {
    pub const UNKNOWN: u8 = 0;
    pub const LINUX: u8 = 1;
    pub const WINDOWS: u8 = 2;
    pub const MAC: u8 = 3;
    pub const IOS: u8 = 4;
    pub const NAMES: [&str; 5] = ["unknown", "linux", "windows", "mac", "ios"];
}

/// Status bytes of the board's answers (the vendor protocol's `Status`; `common::protocol` has the same numbers).
pub mod status {
    pub const OK: u8 = 0;
    pub const UNKNOWN_COMMAND: u8 = 1;
    /// Out of order: an update step before its begin, a chunk at the wrong offset, a ROM op outside the loader.
    pub const WRONG_PHASE: u8 = 2;
    pub const BAD_ARGUMENT: u8 = 5;
    /// No brain fitted (firmware without `brain`), or the brain is not answering.
    pub const NO_BRAIN: u8 = 15;
    /// Not now: the buffer is full or another step is in flight; send the same report again.
    pub const BUSY: u8 = 16;
    /// The brain refused the step; byte 2 is its `link::ack` code.
    pub const BRAIN: u8 = 17;
    /// The brain did not answer the step in time.
    pub const TIMEOUT: u8 = 18;
    /// The brain's firmware does not have it (a dictionary overlay request to a brain without the link cap).
    pub const UNSUPPORTED: u8 = 19;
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
    /// The brain's dictionary overlay answers 0x88-0x8C (version 3).
    pub const DICT_OVERLAY: u32 = 1 << 7;
    /// The board's typed output is final (it runs the owner's keymaps, layers, mod-taps): keymux backs off from its
    /// keyboard (version 3).
    pub const BOARD_KEYMAP: u32 = 1 << 8;
    /// During a full dictionary push the board sends strokes to keymux (0x8E) instead of typing raw keys (version 3).
    pub const STROKE_HANDOFF: u32 = 1 << 9;
    /// The board answers 0x8D, its settings fingerprint (version 3).
    pub const SETTINGS_SYNC: u32 = 1 << 10;
    /// The board sends each stroke its brain translated with what it typed (0x8F), so keymux can show it.
    pub const STROKE_ECHO: u32 = 1 << 11;
    /// The board mirrors its steno keys on Plover HID (USB interface 7) as they go down and come up, while its brain
    /// translates and types as ever: the steno profile's Plover HID mode is `Mirror` where it was `Off`. keymux
    /// reads the reports for its overlay only (each key lit as it goes down) and types nothing from them; what the
    /// stroke typed still comes as 0x8F. Off again when keymux stops asking (a hello without the bit, or keymux
    /// gone).
    pub const KEYS_MIRROR: u32 = 1 << 12;
    /// keymux tells the board what reached the PC besides the board (a focus change, a mouse click, typing on another
    /// keyboard: [`super::cmd::HOST_KEYS`]), as it tells its own steno history, so the board's brain does not go by text
    /// that is not before the caret any more (a suffix or `*` backspacing in the wrong place).
    pub const HOST_KEYS: u32 = 1 << 13;
    /// keymux sends the PC's levels for the knob meters ([`super::cmd::HOST_LEVELS`]). The board offers it always.
    pub const HOST_LEVELS: u32 = 1 << 14;
    /// keymux takes the strokes while one of its windows is open ([`super::cmd::CAPTURE`]): the board types nothing
    /// for them.
    pub const STROKE_CAPTURE: u32 = 1 << 15;
    /// The solver race (0x82, [`super::Offload`]): the brain asks keymux about every solver question it cannot answer
    /// at once and goes on reading it itself meanwhile; the first answer wins. keymux's answer carries the id of the
    /// solver blob it read with ([`super::Offload::Verified`]), and the brain takes it only when that is its own blob's.
    /// Replaces [`SOLVER_OFFLOAD`], whose hold-and-wait answers the brain no longer asks for.
    pub const SOLVER_RACE: u32 = 1 << 16;
    /// keymux's window takes typed text ([`super::cmd::CAPTURE`] `[0x92, 2]`): the board's steno keys type plain QWERTY
    /// keys into it while it is open, and are steno again when it closes.
    pub const TEXT_ENTRY: u32 = 1 << 17;
    /// The board tells keymux of its Esc in steno, which its brain obeys ([`super::StrokeEcho::ESCAPE`]), and marks
    /// what strokes from before it still type ([`super::StrokeEcho::before_esc`]): keymux's overlay lets go of the
    /// keys it shows, as for Esc on its own steno layer.
    pub const ESC_ECHO: u32 = 1 << 18;
}

/// What [`cmd::CAPTURE`] asks for (byte 1).
pub mod capture {
    /// Strokes go to the brain as ever.
    pub const OFF: u8 = 0;
    /// Every stroke goes to keymux for its window.
    pub const STROKES: u8 = 1;
    /// The steno keys are plain keys for keymux's window ([`super::caps::TEXT_ENTRY`]).
    pub const KEYS: u8 = 2;
}

/// How long the board keeps the steno keys plain for keymux's window ([`capture::KEYS`]) after keymux last said so:
/// a window whose closing was never heard (keymux stopped, the report lost) gives the steno keys back by itself.
pub const TEXT_ENTRY_MS: u32 = 3000;

/// The PC's levels (0x91, host to board): `[1]` which are known (bit 0 volume, 1 microphone, 2 display brightness)
/// `[2]` which are muted (bit 0 volume, 1 microphone) `[3..5]` volume `[5..7]` microphone `[7..9]` display
/// brightness, each 0-1000 permille, little endian (more than 1000, a volume over 100 %, is shown full).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HostLevels {
    /// Volume, microphone, display brightness: permille and muted, `None` where the PC has none or keymux cannot read
    /// it.
    pub levels: [Option<(u16, bool)>; 3],
}

impl HostLevels {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::HOST_LEVELS;
        for (i, l) in self.levels.iter().enumerate() {
            if let Some((permille, muted)) = *l {
                r[1] |= 1 << i;
                r[2] |= u8::from(muted) << i;
                r[3 + 2 * i..5 + 2 * i].copy_from_slice(&permille.to_le_bytes());
            }
        }
        r
    }

    /// `None` for another command or a bit set past the three levels.
    pub fn decode(r: &[u8; REPORT_LEN]) -> Option<Self> {
        if r[0] != cmd::HOST_LEVELS || r[1] & !0b111 != 0 {
            return None;
        }
        let mut levels = [None; 3];
        for (i, l) in levels.iter_mut().enumerate() {
            if r[1] & (1 << i) != 0 {
                let permille = u16::from_le_bytes([r[3 + 2 * i], r[4 + 2 * i]]);
                *l = Some((permille, r[2] & (1 << i) != 0));
            }
        }
        Some(Self { levels })
    }
}

/// What [`cmd::TYPE_TEST`] types: small letters, capitals (Shift), digits, spaces and runs of one letter, with a
/// space at the end so that repeats stay apart. Nothing in it is a command anywhere a line is not sent (no Enter).
pub const TYPE_TEST_TEXT: &str = "the Quick brown fff ssss Jumps over lazzy dogs 00112 xX ";

/// A [`cmd::TYPE_TEST`] request types only with this at `[2..6]`: a stray or mistaken report never makes the board
/// type.
pub const TYPE_TEST_KEY: [u8; 4] = *b"TYPE";

/// The typer's self-test (0x93). Request `[1]` 0: only the counters, 1: type [`TYPE_TEST_TEXT`] once, with
/// [`TYPE_TEST_KEY`] at `[2..6]` (refused with `BUSY` while the typer has text of its own or a stroke is
/// unanswered, `BAD_ARGUMENT` without the key). Answer: `[1]` status `[2]` flags (bit 0: the typer is busy)
/// `[3..5]` steps queued, then five counters since power-up, each 4 bytes little endian from `[5]`: keyboard
/// reports the scan task handed over, reports written to the USB endpoint, writes that failed, reports written over
/// before the USB task took them (diag's report drops), reports the radio task took.
///
/// At rest `given == sent + write_errors + overwritten + radio`: a report that is in none of them never left the
/// board, and its press or release never reached the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TypeTest {
    pub busy: bool,
    pub queued: u16,
    pub given: u32,
    pub sent: u32,
    pub write_errors: u32,
    pub overwritten: u32,
    pub radio: u32,
}

impl TypeTest {
    /// The host's request: the counters, and with `type_it` the test text typed once.
    pub fn request(type_it: bool) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::TYPE_TEST;
        if type_it {
            r[1] = 1;
            r[2..6].copy_from_slice(&TYPE_TEST_KEY);
        }
        r
    }

    /// What a request asks: `Some(true)` type the text, `Some(false)` only the counters, `None` a request to type
    /// without the key or an unknown operation.
    pub fn asks(r: &[u8; REPORT_LEN]) -> Option<bool> {
        match r[1] {
            0 => Some(false),
            1 if r[2..6] == TYPE_TEST_KEY => Some(true),
            _ => None,
        }
    }

    /// The board's answer with `status`.
    pub fn encode(&self, status: u8) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::TYPE_TEST;
        r[1] = status;
        r[2] = u8::from(self.busy);
        r[3..5].copy_from_slice(&self.queued.to_le_bytes());
        let counters = [
            self.given,
            self.sent,
            self.write_errors,
            self.overwritten,
            self.radio,
        ];
        for (i, c) in counters.iter().enumerate() {
            r[5 + 4 * i..9 + 4 * i].copy_from_slice(&c.to_le_bytes());
        }
        r
    }

    /// The counters of an answer (whatever its status), `None` for another command.
    pub fn decode(r: &[u8; REPORT_LEN]) -> Option<Self> {
        if r[0] != cmd::TYPE_TEST {
            return None;
        }
        let c =
            |i: usize| u32::from_le_bytes([r[5 + 4 * i], r[6 + 4 * i], r[7 + 4 * i], r[8 + 4 * i]]);
        Some(Self {
            busy: r[2] & 1 != 0,
            queued: u16::from_le_bytes([r[3], r[4]]),
            given: c(0),
            sent: c(1),
            write_errors: c(2),
            overwritten: c(3),
            radio: c(4),
        })
    }

    /// Reports that are in no counter: handed over and never sent, written over or taken by the radio. Not 0 at
    /// rest means presses or releases were lost on the board.
    pub const fn unaccounted(&self) -> u32 {
        self.given
            .wrapping_sub(self.sent)
            .wrapping_sub(self.write_errors)
            .wrapping_sub(self.overwritten)
            .wrapping_sub(self.radio)
    }
}

/// Text bytes one [`StrokeEcho`] carries.
pub const ECHO_TEXT: usize = REPORT_LEN - 9;

/// What a stroke typed on the board (0x8F, unasked, only with [`caps::STROKE_ECHO`] agreed; display only):
/// `[1]` flags (bit 0 more pieces of the same output follow, bit 1 the text is a key combination; with
/// [`caps::ESC_ECHO`] agreed too: bit 2 no stroke but the board's Esc ([`StrokeEcho::ESCAPE`]), bit 3 Esc was pressed
/// since the stroke) `[2..6]` stroke bits (keymux's; 0: not known) `[6..8]` backspaces `[8]` length `[9..]` UTF-8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrokeEcho<'a> {
    pub more: bool,
    pub combo: bool,
    /// Esc was pressed after the stroke, before this answer came: keymux writes its line and lights nothing.
    pub before_esc: bool,
    pub bits: u32,
    pub backspaces: u16,
    pub text: &'a [u8],
}

impl StrokeEcho<'_> {
    /// The board's Esc in steno: a report of its own, which may come between the pieces of an answer and is none of
    /// them.
    pub const ESCAPE: [u8; REPORT_LEN] = {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::STROKE_ECHO;
        r[1] = 1 << 2;
        r
    };

    /// Text past [`ECHO_TEXT`] bytes is cut.
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::STROKE_ECHO;
        r[1] = u8::from(self.more) | u8::from(self.combo) << 1 | u8::from(self.before_esc) << 3;
        r[2..6].copy_from_slice(&self.bits.to_le_bytes());
        r[6..8].copy_from_slice(&self.backspaces.to_le_bytes());
        let n = self.text.len().min(ECHO_TEXT);
        r[8] = n as u8;
        r[9..9 + n].copy_from_slice(&self.text[..n]);
        r
    }
}

/// The capabilities both sides have.
pub const fn agreed(board: u32, host: u32) -> u32 {
    board & host
}

/// Longest firmware version string carried (longer ones are cut).
pub const MAX_FW: usize = 22;

/// The handshake, either way.
///
/// `[0] 0x80 [1] version [2..6] caps [6..14] solver blob id [14..18] dict version [18] board fw len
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

/// Text bytes in one Unicode request.
pub const UNICODE_TEXT: usize = REPORT_LEN - 5;

/// `[0] 0x81 [1..3] id (answers to one stroke share it) [3] 1 more pieces follow [4] len [5..] UTF-8`.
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
        Ok(Self {
            id: u16::from_le_bytes([r[1], r[2]]),
            more: r[3] == 1,
            text,
        })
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

/// `[0] 0x83 [1] target (`link::Part`) [2] op [3..7] offset [7] len [8..64] data`; answered with an
/// [`UpdateReply`]. Begin: `offset` = total size, `data[0..8]` = CRC-32 of the whole, then its version. Chunks in
/// order without gaps (`offset` = bytes sent before). Commit: the brain checks the CRC and makes it live (an image:
/// the next boot slot; the brain restarts). Abort: drop it.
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
        let op = update_op(r[2])?;
        let n = r[7] as usize;
        if n > UPDATE_DATA {
            return Err(Error::Malformed);
        }
        Ok(Self {
            target,
            op,
            offset: u32::from_le_bytes([r[3], r[4], r[5], r[6]]),
            data: &r[8..8 + n],
        })
    }
}

/// The board's answer to a [`BrainUpdate`]: `[0] 0x83 [1] status [2] the brain's `link::ack` code [3] target [4] op
/// [5..9] bytes of the partition taken so far` (the next chunk's offset).
///
/// The board gathers chunks into SPI frames of about 224 bytes: three of four chunks are answered at once, the
/// fourth when the brain has written the frame; a commit when the brain has checked the CRC of the whole
/// partition (seconds for the lexicon).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UpdateReply {
    pub status: u8,
    pub code: u8,
    pub target: crate::link::Part,
    pub op: UpdateOp,
    pub taken: u32,
}

impl UpdateReply {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::BRAIN_UPDATE;
        r[1] = self.status;
        r[2] = self.code;
        r[3] = self.target as u8;
        r[4] = self.op as u8;
        r[5..9].copy_from_slice(&self.taken.to_le_bytes());
        r
    }
    pub fn decode(r: &[u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::BRAIN_UPDATE {
            return Err(Error::WrongCommand);
        }
        Ok(Self {
            status: r[1],
            code: r[2],
            target: crate::link::Part::from_u8(r[3]).ok_or(Error::Malformed)?,
            op: update_op(r[4])?,
            taken: u32::from_le_bytes([r[5], r[6], r[7], r[8]]),
        })
    }
}

const fn update_op(v: u8) -> Result<UpdateOp, Error> {
    Ok(match v {
        0 => UpdateOp::Begin,
        1 => UpdateOp::Chunk,
        2 => UpdateOp::Commit,
        3 => UpdateOp::Abort,
        _ => return Err(Error::Malformed),
    })
}

/// Bit of [`BrainStatus::flags`].
pub mod status_flags {
    /// The firmware drives a brain (built with `brain`).
    pub const FITTED: u8 = 1 << 0;
    /// The brain answered the link's hello and is heard.
    pub const UP: u8 = 1 << 1;
    /// The board is in the brain's ROM loader (recovery).
    pub const ROM: u8 = 1 << 2;
    /// A partition update is in progress.
    pub const UPDATING: u8 = 1 << 3;
}

/// Longest brain firmware version in a [`BrainStatus`].
pub const STATUS_FW: usize = 22;

/// Answer to 0x84 (the request has no fields): `[0] 0x84 [1] status [2] flags ([`status_flags`]) [3] brain state
/// (`link::BrainState`) [4] running slot [5..7] detail [7..11] brain caps (`link::caps`) [11..19] solver blob id
/// [19..23] dictionary version [23..27] link errors [27..31] strokes dropped [31..35] caps agreed with the host
/// [35] fw len [36..58] brain fw [58..60] transfers that held no frame (wrong first byte; saturates) [60..64] the
/// first four bytes of the last of them` (zeros from a firmware before these: they were unused).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrainStatus<'a> {
    pub flags: u8,
    pub state: u8,
    pub slot: u8,
    pub detail: u16,
    pub caps: u32,
    pub blob_id: u64,
    pub dict_version: u32,
    pub errors: u32,
    pub dropped: u32,
    pub agreed: u32,
    pub fw: &'a [u8],
    /// Transfers whose first byte was not the link's magic: the brain's slave was not armed, MISO is not driven,
    /// or the bits come shifted (SPI mode or timing). Not counted in `errors`.
    pub no_frames: u16,
    /// What the last such transfer started with: 0xFF or 0x00 throughout says nothing drove MISO, a shifted magic
    /// says timing.
    pub no_frame_head: [u8; 4],
}

impl<'a> BrainStatus<'a> {
    pub fn encode(&self) -> [u8; REPORT_LEN] {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::BRAIN_STATUS;
        r[2] = self.flags;
        r[3] = self.state;
        r[4] = self.slot;
        r[5..7].copy_from_slice(&self.detail.to_le_bytes());
        r[7..11].copy_from_slice(&self.caps.to_le_bytes());
        r[11..19].copy_from_slice(&self.blob_id.to_le_bytes());
        r[19..23].copy_from_slice(&self.dict_version.to_le_bytes());
        r[23..27].copy_from_slice(&self.errors.to_le_bytes());
        r[27..31].copy_from_slice(&self.dropped.to_le_bytes());
        r[31..35].copy_from_slice(&self.agreed.to_le_bytes());
        let fw = cut(self.fw, STATUS_FW);
        r[35] = fw.len() as u8;
        r[36..36 + fw.len()].copy_from_slice(fw);
        r[58..60].copy_from_slice(&self.no_frames.to_le_bytes());
        r[60..64].copy_from_slice(&self.no_frame_head);
        r
    }
    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::BRAIN_STATUS {
            return Err(Error::WrongCommand);
        }
        let n = r[35] as usize;
        if n > STATUS_FW {
            return Err(Error::Malformed);
        }
        let u32_at = |at: usize| u32::from_le_bytes([r[at], r[at + 1], r[at + 2], r[at + 3]]);
        let mut id = [0u8; 8];
        id.copy_from_slice(&r[11..19]);
        Ok(Self {
            flags: r[2],
            state: r[3],
            slot: r[4],
            detail: u16::from_le_bytes([r[5], r[6]]),
            caps: u32_at(7),
            blob_id: u64::from_le_bytes(id),
            dict_version: u32_at(19),
            errors: u32_at(23),
            dropped: u32_at(27),
            agreed: u32_at(31),
            fw: &r[36..36 + n],
            no_frames: u16::from_le_bytes([r[58], r[59]]),
            no_frame_head: [r[60], r[61], r[62], r[63]],
        })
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
    /// The F723's UART changes to `baud` (after the host told the ROM loader to change its own).
    Baud = 4,
}

/// Data bytes in one ROM loader report.
pub const ROM_DATA: usize = REPORT_LEN - 7;

/// `[0] 0x85 [1] op [2..6] baud (Enter) [6] len [7..64] data`.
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
            4 => RomOp::Baud,
            _ => return Err(Error::Malformed),
        };
        let n = r[6] as usize;
        if n > ROM_DATA {
            return Err(Error::Malformed);
        }
        Ok(Self {
            op,
            baud: u32::from_le_bytes([r[2], r[3], r[4], r[5]]),
            data: &r[7..7 + n],
        })
    }
}

/// Data bytes in one [`RomReply`].
pub const ROM_REPLY_DATA: usize = REPORT_LEN - 4;

/// The board's answer to a [`RomLoader`] report: `[0] 0x85 [1] status [2] op [3] len [4..64] data` (a read: what
/// the ROM loader sent since the last read; a data report: busy when the UART's buffer has no room for it, send it
/// again).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RomReply<'a> {
    pub status: u8,
    pub op: RomOp,
    pub data: &'a [u8],
}

impl<'a> RomReply<'a> {
    pub fn encode(&self) -> Result<[u8; REPORT_LEN], Error> {
        if self.data.len() > ROM_REPLY_DATA {
            return Err(Error::Malformed);
        }
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::ROM_LOADER;
        r[1] = self.status;
        r[2] = self.op as u8;
        r[3] = self.data.len() as u8;
        r[4..4 + self.data.len()].copy_from_slice(self.data);
        Ok(r)
    }
    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::ROM_LOADER {
            return Err(Error::WrongCommand);
        }
        let n = r[3] as usize;
        if n > ROM_REPLY_DATA {
            return Err(Error::Malformed);
        }
        let op = match r[2] {
            0 => RomOp::Enter,
            1 => RomOp::Data,
            2 => RomOp::Read,
            3 => RomOp::Exit,
            4 => RomOp::Baud,
            _ => return Err(Error::Malformed),
        };
        Ok(Self {
            status: r[1],
            op,
            data: &r[4..4 + n],
        })
    }
}

/// Text bytes in an offload answer.
pub const OFFLOAD_TEXT: usize = REPORT_LEN - 5;
/// Text bytes in a verified offload answer ([`Offload::Verified`]).
pub const OFFLOAD_VERIFIED_TEXT: usize = REPORT_LEN - 14;

/// The end of `context` that fits beside an outline of `outline_len` bytes in a question (cut on a character
/// boundary): what [`Offload::question`] sends, so the brain can tell whether the solver reads it as it reads the
/// whole context.
pub fn offload_context(outline_len: usize, context: &[u8]) -> &[u8] {
    let room = OFFLOAD_QUESTION.saturating_sub(outline_len);
    let mut start = context.len().saturating_sub(room);
    while start < context.len() && (context[start] & 0xC0) == 0x80 {
        start += 1;
    }
    &context[start..]
}
/// Outline and context bytes together in an offload question.
pub const OFFLOAD_QUESTION: usize = REPORT_LEN - 7;

/// Solver offload (`id` is the brain's stroke frame number; answers carry it back).
///
/// - question, board to host: `[0] 0x82 [1..3] id [3] 0 [4] flags (bit 0: name lane) [5] outline len [6] context
///   len [7..] outline, then context`: the run in lyk's notation (`KOPL/+PU/+TER`), the text before it (its end,
///   cut to fit). keymux reads it as its lyk plugin would, with that context.
/// - answer, host to board: `[0] 0x82 [1..3] id [3] 1 [4] len [5..]` UTF-8, empty for "no reading". No reply.
/// - verified answer, host to board (the race, [`caps::SOLVER_RACE`]): `[0] 0x82 [1..3] id [3] 2 [4] 1 a reading, 0
///   none [5] len [6..14] solver blob id (FNV-1a of the LYKS blob keymux's plugin reads) [14..]` UTF-8, at most
///   [`OFFLOAD_VERIFIED_TEXT`] bytes (keymux sends nothing for a longer reading). No reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offload<'a> {
    Question {
        id: u16,
        lane: bool,
        outline: &'a [u8],
        context: &'a [u8],
    },
    Answer {
        id: u16,
        text: &'a [u8],
    },
    Verified {
        id: u16,
        blob_id: u64,
        /// `None`: the solver has no reading
        reading: Option<&'a [u8]>,
    },
}

impl<'a> Offload<'a> {
    pub const fn id(&self) -> u16 {
        match self {
            Self::Question { id, .. } | Self::Answer { id, .. } | Self::Verified { id, .. } => *id,
        }
    }

    /// A question with as much of the context's end as fits beside the outline. `Err` when the outline alone does
    /// not fit.
    pub fn question(
        id: u16,
        lane: bool,
        outline: &'a [u8],
        context: &'a [u8],
    ) -> Result<Self, Error> {
        if outline.len() > OFFLOAD_QUESTION {
            return Err(Error::Malformed);
        }
        Ok(Self::Question {
            id,
            lane,
            outline,
            context: offload_context(outline.len(), context),
        })
    }

    pub fn encode(&self) -> Result<[u8; REPORT_LEN], Error> {
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::SOLVER_OFFLOAD;
        r[1..3].copy_from_slice(&self.id().to_le_bytes());
        match *self {
            Self::Question {
                lane,
                outline,
                context,
                ..
            } => {
                if outline.len() + context.len() > OFFLOAD_QUESTION {
                    return Err(Error::Malformed);
                }
                r[4] = u8::from(lane);
                r[5] = outline.len() as u8;
                r[6] = context.len() as u8;
                r[7..7 + outline.len()].copy_from_slice(outline);
                r[7 + outline.len()..7 + outline.len() + context.len()].copy_from_slice(context);
            }
            Self::Answer { text, .. } => {
                if text.len() > OFFLOAD_TEXT {
                    return Err(Error::Malformed);
                }
                r[3] = 1;
                r[4] = text.len() as u8;
                r[5..5 + text.len()].copy_from_slice(text);
            }
            Self::Verified {
                blob_id, reading, ..
            } => {
                let text = reading.unwrap_or(&[]);
                if text.len() > OFFLOAD_VERIFIED_TEXT {
                    return Err(Error::Malformed);
                }
                r[3] = 2;
                r[4] = u8::from(reading.is_some());
                r[5] = text.len() as u8;
                r[6..14].copy_from_slice(&blob_id.to_le_bytes());
                r[14..14 + text.len()].copy_from_slice(text);
            }
        }
        Ok(r)
    }

    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::SOLVER_OFFLOAD {
            return Err(Error::WrongCommand);
        }
        let id = u16::from_le_bytes([r[1], r[2]]);
        let utf8 = |b: &[u8]| core::str::from_utf8(b).is_ok();
        match r[3] {
            0 => {
                let (no, nc) = (r[5] as usize, r[6] as usize);
                if r[4] > 1 || no + nc > OFFLOAD_QUESTION {
                    return Err(Error::Malformed);
                }
                let (outline, context) = (&r[7..7 + no], &r[7 + no..7 + no + nc]);
                if !utf8(outline) || !utf8(context) {
                    return Err(Error::Malformed);
                }
                Ok(Self::Question {
                    id,
                    lane: r[4] == 1,
                    outline,
                    context,
                })
            }
            1 => {
                let n = r[4] as usize;
                if n > OFFLOAD_TEXT || !utf8(&r[5..5 + n]) {
                    return Err(Error::Malformed);
                }
                Ok(Self::Answer {
                    id,
                    text: &r[5..5 + n],
                })
            }
            2 => {
                let n = r[5] as usize;
                if r[4] > 1
                    || n > OFFLOAD_VERIFIED_TEXT
                    || (r[4] == 0 && n != 0)
                    || !utf8(&r[14..14 + n])
                {
                    return Err(Error::Malformed);
                }
                let mut id8 = [0u8; 8];
                id8.copy_from_slice(&r[6..14]);
                Ok(Self::Verified {
                    id,
                    blob_id: u64::from_le_bytes(id8),
                    reading: (r[4] == 1).then(|| &r[14..14 + n]),
                })
            }
            _ => Err(Error::Malformed),
        }
    }
}

/// Text bytes in one steno command report.
pub const COMMAND_TEXT: usize = REPORT_LEN - 4;

/// `[0] 0x86 [1] 1 more pieces follow [2] kind (`link::CommandKind`) [3] len [4..]` UTF-8: an engine command the
/// brain did not run itself, for keymux (board to host).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StenoCommand<'a> {
    pub more: bool,
    pub kind: u8,
    pub text: &'a [u8],
}

impl<'a> StenoCommand<'a> {
    pub fn encode(&self) -> Result<[u8; REPORT_LEN], Error> {
        if self.text.len() > COMMAND_TEXT {
            return Err(Error::Malformed);
        }
        let mut r = [0u8; REPORT_LEN];
        r[0] = cmd::STENO_COMMAND;
        r[1] = u8::from(self.more);
        r[2] = self.kind;
        r[3] = self.text.len() as u8;
        r[4..4 + self.text.len()].copy_from_slice(self.text);
        Ok(r)
    }
    pub fn decode(r: &'a [u8; REPORT_LEN]) -> Result<Self, Error> {
        if r[0] != cmd::STENO_COMMAND {
            return Err(Error::WrongCommand);
        }
        let n = r[3] as usize;
        if n > COMMAND_TEXT || r[1] > 1 || core::str::from_utf8(&r[4..4 + n]).is_err() {
            return Err(Error::Malformed);
        }
        Ok(Self {
            more: r[1] == 1,
            kind: r[2],
            text: &r[4..4 + n],
        })
    }
}
