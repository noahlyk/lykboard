//! `lykboard-calib brain ...`, `dict push`, `lexicon push`: the brain (rev B) through the board, over the tag-team
//! reports of vendor protocol 6 (`steno_protocol::tagteam`, `firmware/docs/hid-profiles.md`).
//!
//! - `brain status`: the brain's state, versions, link counters, what keymux agreed to.
//! - `brain flash IMAGE`: an ESP32-S3 app image (`espflash save-image`, starts with 0xE9) into the brain's other
//!   app slot; the brain checks the CRC, makes it the next boot slot and restarts.
//! - `dict push DICT`: a packed dictionary (`steno-dict-pack`) into the `dict` partition.
//! - `lexicon push FILE`: the solver lexicon into the `lexicon` partition: a flat image (`steno-lexicon-pack`) or
//!   lyk's `05-lyk-solver.bin`, flattened here first.
//! - `brain recover IMAGE`: the brain's ROM loader through the board's UART (the brain cannot be bricked): IMAGE is a
//!   merged flash image (bootloader, partition table, app: `espflash save-image --merge`) written at `--offset`
//!   (default 0); `otadata` is erased so the brain boots the first app slot (`--keep-otadata` keeps it). Both are
//!   read back as an MD5 by the ROM and compared.
//! - `brain bootlog`: what the brain prints on its UART while it boots from flash (ROM, ESP-IDF bootloader, the app's
//!   log or panic), through the same path: ROM loader, sync, an RTC watchdog reset (registers only, no flash
//!   command), then the UART read for `--seconds`. Writes nothing to the flash.
//!
//! Every image is checked here before it is sent (the dictionary and the lexicon open with their CRC).

use std::time::{Duration, Instant};
use steno_protocol::esp_rom::{self, Response, Slip};
use steno_protocol::link::{BrainState, Part, ack};
use steno_protocol::tagteam::{
    self, BrainStatus, BrainUpdate, REPORT_LEN, RomLoader, RomOp, RomReply, UPDATE_DATA, UpdateOp,
    UpdateReply, cmd, status,
};

pub const USAGE: &str = "\
brain (rev B, through the board; vendor protocol 6):
  brain status                 the brain: up, state, slot, versions, link errors, what keymux agreed to
  brain flash IMAGE            app image (espflash save-image) into the other A/B slot; the brain restarts into it
  brain recover IMAGE [--offset 0x0] [--baud 921600] [--keep-otadata] [--flash-mb 128]
                               through the brain's ROM loader: a merged image (bootloader + table + app) at OFFSET
  brain bootlog [--seconds 5]  the brain's boot log from its UART (ROM, bootloader, app log or panic); writes no flash
  dict push DICT [--version N] packed dictionary (steno-dict-pack) into the dict partition
  lexicon push FILE            solver lexicon: a flat image (steno-lexicon-pack) or lyk's 05-lyk-solver.bin
  unicode [auto|linux|windows|mac|ascii]
                               how steno types characters US QWERTY lacks on a PC without keymux (saved on the board)";

/// The ESP32-S3 ROM loader's own rate, before a change.
pub const ROM_BAUD: u32 = 115_200;
/// Where `otadata` is (both tables in `brain/`) and how long.
pub const OTADATA: (u32, u32) = (0xF000, 0x2000);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Status,
    Flash {
        image: String,
    },
    Recover {
        image: String,
        offset: u32,
        baud: u32,
        keep_otadata: bool,
        flash_mb: u32,
    },
    BootLog {
        seconds: u32,
    },
    DictPush {
        file: String,
        version: Option<u32>,
    },
    LexiconPush {
        file: String,
    },
    /// The Unicode input mode: set it, or print it
    Unicode {
        mode: Option<u8>,
    },
}

fn number(s: &str) -> Result<u32, String> {
    let s = s.trim();
    let v = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .map_or_else(
            || s.replace('_', "").parse(),
            |hex| u32::from_str_radix(&hex.replace('_', ""), 16),
        );
    v.map_err(|_| format!("not a number: {s}"))
}

pub fn parse(group: &str, args: &[String]) -> Result<Cmd, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let flag = |name: &str| -> Result<Option<u32>, String> {
        words
            .iter()
            .position(|w| *w == name)
            .map(|i| {
                words
                    .get(i + 1)
                    .ok_or_else(|| format!("{name} needs a value"))
                    .and_then(|v| number(v))
            })
            .transpose()
    };
    // The positional argument: the first word that is not a flag or a flag's value
    let mut positional = None;
    let mut i = 1;
    while i < words.len() {
        if matches!(
            words[i],
            "--offset" | "--baud" | "--version" | "--flash-mb" | "--seconds"
        ) {
            i += 2;
            continue;
        }
        if !words[i].starts_with("--") && positional.is_none() {
            positional = Some(words[i].to_string());
        }
        i += 1;
    }
    let need = |p: Option<String>| p.ok_or_else(|| "a file is needed".to_string());
    if group == "unicode" {
        let mode = words
            .first()
            .map(|name| {
                tagteam::unicode_mode::parse(name)
                    .ok_or_else(|| format!("unknown mode: {name}\n\n{USAGE}"))
            })
            .transpose()?;
        return Ok(Cmd::Unicode { mode });
    }
    match (group, words.first().copied()) {
        ("brain", Some("status")) => Ok(Cmd::Status),
        ("brain", Some("flash")) => Ok(Cmd::Flash {
            image: need(positional)?,
        }),
        ("brain", Some("recover")) => Ok(Cmd::Recover {
            image: need(positional)?,
            offset: flag("--offset")?.unwrap_or(0),
            baud: flag("--baud")?.unwrap_or(921_600),
            keep_otadata: words.contains(&"--keep-otadata"),
            flash_mb: flag("--flash-mb")?.unwrap_or(128),
        }),
        ("brain", Some("bootlog")) => Ok(Cmd::BootLog {
            seconds: flag("--seconds")?.unwrap_or(5).clamp(1, 120),
        }),
        ("dict", Some("push")) => Ok(Cmd::DictPush {
            file: need(positional)?,
            version: flag("--version")?,
        }),
        ("lexicon", Some("push")) => Ok(Cmd::LexiconPush {
            file: need(positional)?,
        }),
        _ => Err(format!(
            "unknown command: {group} {}\n\n{USAGE}",
            words.join(" ")
        )),
    }
}

/// The vendor interface, as this module needs it.
pub trait Wire {
    /// Write `body`, return the first report with the same command byte, waiting up to `timeout`.
    fn exchange(
        &self,
        body: &[u8; REPORT_LEN],
        timeout: Duration,
    ) -> Result<[u8; REPORT_LEN], String>;

    /// An update step ([`push`]): write `body` and return the first report `accept` takes, waiting up to `timeout`.
    /// Reports already queued are not thrown away first: only this tool sends `0x83`, so nothing queued can be
    /// another program's answer, and `accept` (the step's target, op and, for a chunk, the bytes taken) tells a late
    /// answer to an earlier step from this one's. Draining before every one of a push's 32,000 steps cost it about 7x
    /// its speed on the board (2026-12-28: 37 KB/s without, 5 KB/s with).
    fn exchange_step(
        &self,
        body: &[u8; REPORT_LEN],
        timeout: Duration,
        accept: &dyn Fn(&[u8; REPORT_LEN]) -> bool,
    ) -> Result<[u8; REPORT_LEN], String> {
        let _ = accept;
        self.exchange(body, timeout)
    }
}

const fn status_name(st: u8) -> &'static str {
    match st {
        status::OK => "ok",
        status::UNKNOWN_COMMAND => "unknown command (firmware older than protocol 6?)",
        status::WRONG_PHASE => "out of order",
        status::BAD_ARGUMENT => "bad argument",
        status::NO_BRAIN => "no brain (not fitted, or not answering)",
        status::BUSY => "busy",
        status::BRAIN => "the brain refused",
        status::TIMEOUT => "the brain did not answer in time",
        _ => "unknown status",
    }
}

const fn ack_name(code: u8) -> &'static str {
    match code {
        ack::OK => "ok",
        ack::BAD_MESSAGE => "bad message",
        ack::OUT_OF_ORDER => "out of order",
        ack::BAD_CRC => "CRC mismatch",
        ack::FLASH_ERROR => "flash erase or write failed",
        ack::TOO_BIG => {
            "does not fit the partition (a brain without 4-byte flash writes takes a dictionary only up to 16 MB: \
             10.9 MB; `brain status` says `lexicon-update yes` when it has them)"
        }
        ack::REJECTED => "rejected after the write (not a valid image)",
        ack::UNSUPPORTED => {
            "not supported by this brain (the lexicon partition lies above 16 MB, which needs 4-byte flash commands: \
             an older brain firmware, or its 4-byte check at start failed, see `brain bootlog`; `espflash write-bin \
             0x3000000 FILE` meanwhile, 0x1000000 on the 64 MB table)"
        }
        _ => "unknown",
    }
}

/// Set (or with `None` only read) the board's Unicode input mode: its name and the OS the board detected.
pub fn unicode_mode(w: &dyn Wire, mode: Option<u8>) -> Result<String, String> {
    let mut r = [0u8; REPORT_LEN];
    r[0] = cmd::UNICODE_MODE;
    r[1] = mode.unwrap_or(0xFF);
    let a = w.exchange(&r, Duration::from_secs(5))?;
    if a[1] != status::OK {
        return Err(format!("board: {}", status_name(a[1])));
    }
    let name = tagteam::unicode_mode::NAMES
        .get(usize::from(a[2]))
        .ok_or_else(|| format!("bad answer: mode {}", a[2]))?;
    let os = tagteam::host_os::NAMES
        .get(usize::from(a[3]))
        .ok_or_else(|| format!("bad answer: OS {}", a[3]))?;
    Ok(format!("{name} (detected OS: {os})"))
}

pub fn status_text(w: &dyn Wire) -> Result<String, String> {
    let mut r = [0u8; REPORT_LEN];
    r[0] = cmd::BRAIN_STATUS;
    let a = w.exchange(&r, Duration::from_secs(5))?;
    if a[1] != status::OK {
        return Err(format!("board: {}", status_name(a[1])));
    }
    let s = BrainStatus::decode(&a).map_err(|e| format!("bad answer: {e:?}"))?;
    let f = |bit: u8| s.flags & bit != 0;
    let mut out = String::new();
    use std::fmt::Write as _;
    if f(tagteam::status_flags::FITTED) {
        let state = BrainState::from_u8(s.state).map_or_else(|| "?".into(), |st| format!("{st:?}"));
        let _ = writeln!(
            out,
            "brain: {}{}{}",
            if f(tagteam::status_flags::UP) {
                "up"
            } else {
                "not answering"
            },
            if f(tagteam::status_flags::ROM) {
                ", in its ROM loader"
            } else {
                ""
            },
            if f(tagteam::status_flags::UPDATING) {
                ", update in progress"
            } else {
                ""
            }
        );
        let _ = writeln!(
            out,
            "state {state} (detail {}: the longest the brain's loop was held up, ms, on firmware after 29b849c), \
             app slot {}, firmware {}",
            s.detail,
            s.slot,
            String::from_utf8_lossy(s.fw)
        );
        let _ = writeln!(
            out,
            "dictionary version {}, solver blob {:016x}, brain caps {:#x}",
            s.dict_version, s.blob_id, s.caps
        );
        let _ = writeln!(
            out,
            "lexicon-update {} (4-byte flash writes above 16 MB: `lexicon push`, a dictionary over 10.9 MB)",
            if s.caps & steno_protocol::link::caps::LEXICON_UPDATE != 0 {
                "yes"
            } else {
                "no"
            }
        );
        let _ = writeln!(
            out,
            "link errors {}, strokes dropped {}",
            s.errors, s.dropped
        );
        if s.no_frames > 0 {
            let h = s.no_frame_head;
            let _ = writeln!(
                out,
                "transfers with no frame {}{}, the last began {:02x} {:02x} {:02x} {:02x} (a frame begins {:02x} {:02x}; \
                 ff or 00 throughout: MISO not driven, the brain's slave not armed; else bits shifted: SPI mode or timing)",
                s.no_frames,
                if s.no_frames == u16::MAX { "+" } else { "" },
                h[0],
                h[1],
                h[2],
                h[3],
                steno_protocol::link::MAGIC,
                steno_protocol::link::LINK_VERSION
            );
        }
    } else {
        out.push_str("brain: not fitted (firmware built without `brain`)\n");
    }
    let _ = writeln!(out, "agreed with keymux: {:#x}", s.agreed);
    if f(tagteam::status_flags::FITTED) && f(tagteam::status_flags::UP) {
        out.push_str(&solver_text(w));
        out.push_str(&detail_text(w));
    }
    Ok(out)
}

/// The solver's timing on the chip (`steno_protocol::dict::SolverStats`, in the free bytes of a dictionary overlay
/// status the F723 relays): one line, empty when the brain sends none (a firmware before it, or no overlay to ask).
/// The request carries no time (0), so it changes nothing on the brain.
fn solver_text(w: &dyn Wire) -> String {
    use steno_protocol::dict::{Request, SolverStats, solver_flags};
    let Ok(request) = (Request::Status { id: 0, time: 0 }).encode() else {
        return String::new();
    };
    let Ok(answer) = w.exchange(&request, Duration::from_secs(5)) else {
        return String::new();
    };
    let Some(t) = SolverStats::read(&answer) else {
        return String::new();
    };
    let ns = |v: u16| {
        if v == 0 {
            "not measured".to_string()
        } else {
            format!("{} ns", u32::from(v) * 10)
        }
    };
    format!(
        "solver: {}{} strokes read since the brain started: half within {} ms, 95 % within {} ms, 99 % within {} ms, \
         the longest {} ms; {} read in more than one go. A cache line's fetch: {} from flash, {} where the trie is \
         ({}){}\n",
        t.strokes,
        if t.strokes == u16::MAX { "+" } else { "" },
        t.p50_ms,
        t.p95_ms,
        t.p99_ms,
        t.max_ms,
        t.sliced,
        ns(t.flash_fetch),
        ns(t.trie_fetch),
        if t.flags & solver_flags::TRIE_IN_RAM != 0 {
            "a copy in RAM"
        } else {
            "mapped flash"
        },
        lexicon_note(t.flags)
    )
}

/// What the brain's start found in the lexicon's two banks (`steno_brain_core::partitions::Home`), when there is
/// something to say: why there is no lexicon, or that the one in use is not the last one pushed.
fn lexicon_note(flags: u8) -> String {
    use steno_protocol::dict::solver_flags;
    let has = |bit: u8| flags & bit != 0;
    let mut note = String::new();
    if !has(solver_flags::LEXICON) {
        note.push_str("; NO LEXICON: the solver reads nothing. ");
        note.push_str(if has(solver_flags::LEXICON_CUT) {
            "The partition holds the start of one with no magic: a `lexicon push` that did not finish (cut off, \
             or ended by another update) on a brain that had no other to fall back on. Push it again"
        } else if has(solver_flags::LEXICON_UNREADABLE) {
            "A complete one is there in a format this brain firmware does not read: push one packed for this \
             firmware, or flash the firmware it was packed for"
        } else {
            "None has been pushed (`lexicon push`)"
        });
        return note;
    }
    if has(solver_flags::LEXICON_OLDER) {
        note.push_str(
            "; THE LEXICON IN USE IS THE OLDER ONE: the last one pushed is complete but in a format this brain \
             firmware does not read",
        );
    }
    if has(solver_flags::LEXICON_SPARE) {
        note.push_str(if has(solver_flags::LEXICON_BANK1) {
            "; lexicon in bank 1, the one before it in bank 0 (the next push writes over that one)"
        } else {
            "; lexicon in bank 0, the one before it in bank 1 (the next push writes over that one)"
        });
    }
    note
}

/// The brain's own account of where a solver stroke's time goes, and of its link and memory (the pages of
/// `steno_protocol::dict::Detail`, each a dictionary overlay status request the F723 relays): empty from a brain
/// that has none (it answers the overlay's status instead). The requests carry no time and change nothing.
fn detail_text(w: &dyn Wire) -> String {
    use steno_protocol::dict::{Detail, detail};
    let page = |page: u8| {
        let answer = w
            .exchange(&Detail::request(0, page), Duration::from_secs(5))
            .ok()?;
        Detail::read(&answer).filter(|d| d.page == page)
    };
    let mut out = String::new();
    if let Some(d) = page(detail::solver::PAGE) {
        let _ = detail::write_solver(&d, &mut out);
    }
    if let Some(d) = page(detail::link::PAGE) {
        let _ = detail::write_link(&d, &mut out);
    }
    // (A brain before these pages answers them with an empty page of that number: nothing to say then)
    if let Some(d) = page(detail::engine::PAGE).filter(|d| d.values.iter().any(|&v| v != 0)) {
        let _ = detail::write_engine(&d, &mut out);
    }
    if let Some(d) = page(detail::start::PAGE).filter(|d| d.values.iter().any(|&v| v != 0)) {
        let _ = detail::write_start(&d, &mut out);
    }
    if let Some(d) = page(detail::offload::PAGE).filter(|d| d.values.iter().any(|&v| v != 0)) {
        let _ = detail::write_offload(&d, &mut out);
    }
    // The link's turns from both chips (the F723 writes its half into the brain's answer as it relays it)
    if let Some(d) = page(detail::turn::PAGE).filter(|d| d.values.iter().any(|&v| v != 0)) {
        let _ = detail::write_turn(&d, &mut out);
    }
    out
}

/// Before a lexicon push: does the brain say it can write the lexicon partition (cap `LEXICON_UPDATE`: a brain
/// firmware with 4-byte flash commands whose check at start passed)? Without it every write above 16 MB is refused
/// (3-byte flash commands would land at the bottom of the flash), so the push would only fail after the first
/// chunk: refused up front with the way round it.
pub fn require_lexicon_update(w: &dyn Wire) -> Result<(), String> {
    let mut r = [0u8; REPORT_LEN];
    r[0] = cmd::BRAIN_STATUS;
    let a = w.exchange(&r, Duration::from_secs(5))?;
    if a[1] != status::OK {
        return Err(format!("board: {}", status_name(a[1])));
    }
    let s = BrainStatus::decode(&a).map_err(|e| format!("bad answer: {e:?}"))?;
    if s.flags & tagteam::status_flags::UP != 0
        && s.caps & steno_protocol::link::caps::LEXICON_UPDATE == 0
    {
        return Err(
            "this brain cannot write the lexicon over the link: the lexicon partition lies above 16 MB, which \
             needs 4-byte flash commands. Either its firmware predates them (`brain flash` a newer brain-app.bin) or \
             their check at start failed (`brain bootlog` says `4-byte read does NOT match`). Meanwhile: \
             `espflash write-bin 0x3000000 FILE`, 0x1000000 on the 64 MB table (brain/README.md)"
                .into(),
        );
    }
    Ok(())
}

/// A push that ran out of time this many times is given up (each try starts over: the brain's half is dropped).
pub const PUSH_TRIES: usize = 3;

/// Send `bytes` into partition `part` of the brain: begin, 56-byte chunks, commit. `progress` gets bytes sent.
///
/// A step the brain did not answer in time (the board's `TIMEOUT`, or no answer at all: a stall on either chip) ends
/// that try: the half written is dropped on both sides and the push starts over, up to [`PUSH_TRIES`] times. A
/// refusal (the brain said no, out of order, does not fit) ends it at once.
pub fn push(
    w: &dyn Wire,
    part: Part,
    bytes: &[u8],
    version: u32,
    progress: &mut dyn FnMut(usize),
) -> Result<(), String> {
    let mut tries = 0;
    loop {
        tries += 1;
        match push_once(w, part, bytes, version, tries > 1, progress) {
            Ok(()) => return Ok(()),
            Err((e, true)) if tries < PUSH_TRIES => {
                eprintln!("{e}; starting over (try {} of {PUSH_TRIES})", tries + 1);
            }
            Err((e, _)) => return Err(e),
        }
    }
}

/// One try of [`push`]: the error, and whether trying again may help (a step out of time).
fn push_once(
    w: &dyn Wire,
    part: Part,
    bytes: &[u8],
    version: u32,
    again: bool,
    progress: &mut dyn FnMut(usize),
) -> Result<(), (String, bool)> {
    let size = u32::try_from(bytes.len()).map_err(|_| ("image too big".to_string(), false))?;
    let crc = steno_protocol::crc::crc32(bytes);
    let mut head = [0u8; 8];
    head[..4].copy_from_slice(&crc.to_le_bytes());
    head[4..].copy_from_slice(&version.to_le_bytes());
    let step = |op: UpdateOp,
                offset: u32,
                data: &[u8],
                timeout: Duration|
     -> Result<UpdateReply, (String, bool)> {
        let report = BrainUpdate {
            target: part,
            op,
            offset,
            data,
        }
        .encode()
        .map_err(|e| (format!("{e:?}"), false))?;
        // This step's answer: its target and op, and for a chunk taken in, the bytes up to its end
        let end = offset + data.len() as u32;
        let accept = |a: &[u8; REPORT_LEN]| {
            UpdateReply::decode(a).is_ok_and(|r| {
                r.target == part
                    && r.op == op
                    && (op != UpdateOp::Chunk || r.status != status::OK || r.taken == end)
            })
        };
        let mut deadline = Instant::now() + timeout;
        let mut waits_for_other = false;
        loop {
            // No answer at all (the board stalled past the tool's wait): the try is over, another may go through
            let a = w
                .exchange_step(&report, timeout, &accept)
                .map_err(|e| (format!("{op:?} at {offset}: {e}"), op != UpdateOp::Abort))?;
            let r = UpdateReply::decode(&a).map_err(|e| (format!("bad answer: {e:?}"), false))?;
            match r.status {
                status::OK => return Ok(r),
                // Another program's update is running on the board (the board's `taken` is how far it is): this
                // one waits for it to end, as long as a lexicon takes. A tool that is gone gives way in seconds
                status::BUSY if op == UpdateOp::Begin && r.taken > 0 && !waits_for_other => {
                    waits_for_other = true;
                    deadline = Instant::now() + OTHER_UPDATE_WAIT;
                    eprintln!(
                        "the board is taking another update ({} KB of it so far): waiting for that one to end",
                        r.taken >> 10
                    );
                }
                status::BUSY if Instant::now() < deadline => {
                    // Asked again at once for a step of this push; four times a second while another's runs
                    // (its steps go through the same vendor task)
                    std::thread::sleep(Duration::from_millis(if waits_for_other {
                        250
                    } else {
                        1
                    }));
                }
                status::BUSY if waits_for_other => {
                    return Err((
                        format!(
                            "{op:?}: another update is still running on the board after {} minutes ({} KB of \
                             it taken); nothing was written",
                            OTHER_UPDATE_WAIT.as_secs() / 60,
                            r.taken >> 10
                        ),
                        false,
                    ));
                }
                // Starting over after the brain went away under the push (it restarted): until it is back
                status::NO_BRAIN if op == UpdateOp::Begin && again && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(1));
                }
                status::BRAIN => {
                    return Err((
                        format!(
                            "{op:?} at {offset}: the brain refused: {}",
                            ack_name(r.code)
                        ),
                        false,
                    ));
                }
                st => {
                    // Out of time, or the link to the brain lost half way: worth another try
                    let again =
                        st == status::TIMEOUT || (st == status::NO_BRAIN && op != UpdateOp::Begin);
                    return Err((
                        format!(
                            "{op:?} at {offset}: {} (the board took {} bytes)",
                            status_name(st),
                            r.taken
                        ),
                        again,
                    ));
                }
            }
        }
    };
    let abort = || {
        let _ = step(UpdateOp::Abort, 0, &[], Duration::from_secs(2));
    };
    // Each wait is longer than the board's own for the brain (`steno_hands::tagteam::STEP_MS`, 10 s): its answer,
    // even a `TIMEOUT`, comes first
    step(UpdateOp::Begin, size, &head, STEP_WAIT)?;
    let mut at = 0usize;
    for chunk in bytes.chunks(UPDATE_DATA) {
        if let Err(e) = step(UpdateOp::Chunk, at as u32, chunk, STEP_WAIT) {
            abort();
            return Err(e);
        }
        at += chunk.len();
        progress(at);
    }
    // The brain reads the whole partition back for its CRC before it answers
    if let Err(e) = step(UpdateOp::Commit, size, &[], Duration::from_secs(120)) {
        abort();
        return Err(e);
    }
    Ok(())
}

/// One lykboard-calib writes the brain at a time: held (a lock on a file in the temp folder) by `brain flash`,
/// `dict push`, `lexicon push` and `brain recover` while they run, so a second one started meanwhile (another
/// terminal, an agent) waits its turn instead of the two fighting over the board's one update. The board refuses a
/// second update itself too ([`steno_hands::tagteam::UPDATE_OWNED_MS`]); this is for tools on one computer, and for a
/// board whose firmware does not yet.
pub struct UpdateLock(#[allow(dead_code)] std::fs::File);

/// Where [`UpdateLock`]'s file is.
pub fn update_lock_path() -> std::path::PathBuf {
    std::env::temp_dir().join("lykboard-calib-update.lock")
}

/// Take the update lock at `path`, waiting for the tool that holds it (`waiting` is called once, before the wait).
/// `None` when the file cannot be opened or locked: the update goes on without (the board's own refusal remains).
pub fn update_lock(path: &std::path::Path, waiting: &mut dyn FnMut()) -> Option<UpdateLock> {
    use std::fs::{OpenOptions, TryLockError};
    // Another user's file (sudo) may only open for reading: a lock needs no more
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .or_else(|_| OpenOptions::new().read(true).open(path))
        .ok()?;
    match file.try_lock() {
        Ok(()) => Some(UpdateLock(file)),
        Err(TryLockError::WouldBlock) => {
            waiting();
            file.lock().ok()?;
            Some(UpdateLock(file))
        }
        Err(TryLockError::Error(_)) => None,
    }
}

/// How long the tool waits for the answer to a begin or a chunk: past the board's own wait for the brain.
const STEP_WAIT: Duration = Duration::from_secs(20);
/// How long a begin waits for another program's update to end (a 37.7 MB dictionary at 45 KB/s is 14 minutes).
const OTHER_UPDATE_WAIT: Duration = Duration::from_secs(20 * 60);

/// Where the partition table sits in a merged image, and the size of one entry.
const PARTITION_TABLE: (usize, usize) = (0x8000, 32);

/// Checks an app image before it goes to the brain: the ESP image magic, and not a merged flash image (which starts
/// with the same magic: the bootloader's).
pub fn check_app(image: &[u8]) -> Result<(), String> {
    if image.first() != Some(&0xE9) {
        return Err("not an ESP32 app image (first byte is not 0xE9): make one with `espflash save-image --chip \
                    esp32s3` from the brain's ELF (firmware/brain/README.md)"
            .into());
    }
    let entry = |n: usize| {
        let at = PARTITION_TABLE.0 + n * PARTITION_TABLE.1;
        image.get(at..at + 2) == Some(&[0xAA, 0x50])
    };
    if entry(0) && entry(1) {
        return Err("this is a merged flash image (it has a partition table at 0x8000), not an app image: flash it \
                    with `brain recover`, or make the app image with `espflash save-image --chip esp32s3` without \
                    `--merge`"
            .into());
    }
    if image.len() > 0x28_0000 {
        return Err(format!(
            "{} bytes: an app slot holds 2.5 MB (brain/partitions-128mb.csv)",
            image.len()
        ));
    }
    Ok(())
}

/// A dictionary image: opens with its CRC; its version.
pub fn check_dict(image: &[u8]) -> Result<u32, String> {
    let d = steno_engine::dict::PackedDict::open(image, true).map_err(|e| {
        format!("not a packed dictionary ({e:?}): make one with steno-dict-pack (from `lyk build --raw` output)")
    })?;
    Ok(d.version())
}

/// A lexicon: a flat image that opens and checks, or lyk's blob flattened. The image and its version word (the
/// low half of its blob id).
pub fn lexicon_image(file: &[u8]) -> Result<(Vec<u8>, u32), String> {
    let flat = if file.starts_with(b"LYKS") {
        steno_solver::flatten(file)
            .ok_or_else(|| "lyk's blob does not flatten (another LYKS version?)".to_string())?
    } else {
        file.to_vec()
    };
    let aligned = steno_solver::Aligned::from_bytes(&flat);
    steno_solver::Model::open(aligned.bytes(), true).map_err(|e| {
        format!("not a solver lexicon ({e:?}): give lyk's 05-lyk-solver.bin or steno-lexicon-pack's output")
    })?;
    let id = steno_solver::Model::blob_id(&flat).unwrap_or(0);
    Ok((flat, id as u32))
}

/// A ROM loader session through the board.
struct Rom<'a> {
    w: &'a dyn Wire,
    slip: Slip<4096>,
    /// Responses read but not yet asked for
    responses: std::collections::VecDeque<Response>,
    /// Every byte read while waiting for responses, when set (the boot log that follows a reset)
    capture: Option<Vec<u8>>,
}

impl Rom<'_> {
    fn call(&self, op: RomOp, baud: u32, data: &[u8]) -> Result<Vec<u8>, String> {
        let report = RomLoader { op, baud, data }
            .encode()
            .map_err(|e| format!("{e:?}"))?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let a = self.w.exchange(&report, Duration::from_secs(5))?;
            let r = RomReply::decode(&a).map_err(|e| format!("bad answer: {e:?}"))?;
            match r.status {
                status::OK => return Ok(r.data.to_vec()),
                status::BUSY if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                st => return Err(format!("ROM loader {op:?}: {}", status_name(st))),
            }
        }
    }

    /// Send a packet's bytes, in reports.
    fn send(&self, bytes: &[u8]) -> Result<(), String> {
        for piece in bytes.chunks(tagteam::ROM_DATA) {
            self.call(RomOp::Data, 0, piece)?;
        }
        Ok(())
    }

    /// Read until a response to `op` comes (others are dropped), or `timeout`.
    fn response(&mut self, op: u8, timeout: Duration) -> Result<Response, String> {
        let deadline = Instant::now() + timeout;
        loop {
            while let Some(r) = self.responses.pop_front() {
                if r.op == op {
                    return Ok(r);
                }
            }
            let data = self.call(RomOp::Read, 0, &[])?;
            if let Some(c) = self.capture.as_mut() {
                c.extend_from_slice(&data);
            }
            for b in data.iter().copied() {
                if let Some(frame) = self.slip.feed(b)
                    && let Some(r) = Response::parse(frame)
                {
                    self.responses.push_back(r);
                }
            }
            if self.responses.is_empty() {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "no answer from the ROM loader to command {op:#04x}"
                    ));
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
    }

    fn command(
        &mut self,
        op: u8,
        build: impl FnOnce(&mut dyn FnMut(u8)),
        timeout: Duration,
    ) -> Result<(), String> {
        let mut bytes = Vec::new();
        build(&mut |b| bytes.push(b));
        self.send(&bytes)?;
        let r = self.response(op, timeout)?;
        if r.ok() {
            Ok(())
        } else {
            Err(format!(
                "ROM loader refused command {op:#04x} (error {:#04x})",
                r.error
            ))
        }
    }

    /// Sync with the ROM loader (it prints its banner first; sync until it answers), then drop the extra answers.
    fn sync(&mut self) -> Result<(), String> {
        let mut synced = false;
        for _ in 0..20 {
            let mut bytes = Vec::new();
            esp_rom::sync(&mut |b| bytes.push(b));
            self.send(&bytes)?;
            if self
                .response(esp_rom::op::SYNC, Duration::from_millis(150))
                .is_ok_and(|r| r.ok())
            {
                synced = true;
                break;
            }
        }
        if !synced {
            return Err("the ROM loader does not answer (EN / GPIO0 / UART wiring?)".into());
        }
        // It answers a sync several times: let the rest come and drop them
        std::thread::sleep(Duration::from_millis(50));
        for _ in 0..64 {
            let data = self.call(RomOp::Read, 0, &[])?;
            if data.is_empty() {
                break;
            }
            for b in data {
                let _ = self.slip.feed(b);
            }
        }
        self.responses.clear();
        Ok(())
    }

    /// Asks the ROM for the MD5 of what the flash now holds at `offset` and compares it with `data`'s.
    fn verify(&mut self, offset: u32, data: &[u8]) -> Result<(), String> {
        use md5::Digest as _;
        let size = u32::try_from(data.len()).map_err(|_| "too big".to_string())?;
        let mut bytes = Vec::new();
        esp_rom::flash_md5(offset, size, &mut |b| bytes.push(b));
        self.send(&bytes)?;
        let timeout = Duration::from_secs(5) + Duration::from_secs(8) * size.div_ceil(1 << 20);
        let r = self.response(esp_rom::op::SPI_FLASH_MD5, timeout)?;
        let want = format!(
            "{:032x}",
            u128::from_be_bytes(md5::Md5::digest(data).into())
        );
        match r.md5 {
            Some(got) if r.ok() && got.eq_ignore_ascii_case(want.as_bytes()) => Ok(()),
            Some(_) if r.ok() => Err(format!(
                "MD5 mismatch at {offset:#x} ({size} bytes): the flash does not hold what was sent; run the recovery \
                 again, at a lower --baud"
            )),
            _ => Err(format!(
                "ROM loader refused the MD5 check (error {:#04x})",
                r.error
            )),
        }
    }

    fn write(
        &mut self,
        offset: u32,
        data: &[u8],
        progress: &mut dyn FnMut(usize),
    ) -> Result<(), String> {
        let size = u32::try_from(data.len()).map_err(|_| "too big".to_string())?;
        // Erasing takes about 50 ms a 4 KB sector at worst before the answer
        let erase =
            Duration::from_secs(5) + Duration::from_millis(60) * size.div_ceil(esp_rom::SECTOR);
        self.command(
            esp_rom::op::FLASH_BEGIN,
            |out| esp_rom::flash_begin(size, offset, &mut |b| out(b)),
            erase,
        )?;
        for (seq, block) in data.chunks(esp_rom::FLASH_BLOCK).enumerate() {
            self.command(
                esp_rom::op::FLASH_DATA,
                |out| esp_rom::flash_data(seq as u32, block, &mut |b| out(b)),
                Duration::from_secs(5),
            )?;
            progress((seq + 1) * esp_rom::FLASH_BLOCK);
        }
        Ok(())
    }
}

/// Recovery through the ROM loader: enter, sync, (faster baud), attach the flash, write the image at `offset`,
/// erase `otadata` unless kept, leave (the brain restarts).
pub fn recover(
    w: &dyn Wire,
    image: &[u8],
    offset: u32,
    baud: u32,
    keep_otadata: bool,
    flash_mb: u32,
    progress: &mut dyn FnMut(&str, usize),
) -> Result<(), String> {
    if u64::from(offset) + image.len() as u64 > 16 << 20 {
        return Err("the ROM loader writes the first 16 MB only (3-byte addresses): bootloader, partition table and \
                    the first app slot are all there"
            .into());
    }
    let mut rom = Rom {
        w,
        slip: Slip::new(),
        responses: std::collections::VecDeque::new(),
        capture: None,
    };
    rom.call(RomOp::Enter, ROM_BAUD, &[])?;
    let result = (|| -> Result<(), String> {
        rom.sync()?;
        if baud != ROM_BAUD {
            rom.command(
                esp_rom::op::CHANGE_BAUDRATE,
                |out| esp_rom::change_baud(baud, &mut |b| out(b)),
                Duration::from_secs(2),
            )?;
            rom.call(RomOp::Baud, baud, &[])?;
            std::thread::sleep(Duration::from_millis(50));
        }
        rom.command(
            esp_rom::op::SPI_ATTACH,
            |out| esp_rom::spi_attach(&mut |b| out(b)),
            Duration::from_secs(2),
        )?;
        rom.command(
            esp_rom::op::SPI_SET_PARAMS,
            |out| esp_rom::spi_set_params(flash_mb << 20, &mut |b| out(b)),
            Duration::from_secs(2),
        )?;
        rom.write(offset, image, &mut |n| progress("image", n))?;
        // Before otadata: a merged image covers it
        rom.verify(offset, image)?;
        if !keep_otadata {
            let blank = vec![0xFFu8; OTADATA.1 as usize];
            rom.write(OTADATA.0, &blank, &mut |n| progress("otadata", n))?;
            rom.verify(OTADATA.0, &blank)?;
        }
        // No FLASH_END: the ESP32-S3 ROM refuses it after the SPI_FLASH_MD5 check (error 0x06, seen on the real
        // board 2026-12-28), esptool sends none, and the board's reset (RomOp::Exit) ends the session
        Ok(())
    })();
    // Always let the brain go back to a normal boot
    let exit = rom.call(RomOp::Exit, 0, &[]);
    result?;
    exit.map(|_| ())
}

/// `bytes` without the SLIP frames in them (the loader's answers, `0xC0` to `0xC0`): the text around them.
/// `in_frame` carries a frame cut between two reads over to the next.
fn without_frames(in_frame: &mut bool, bytes: &[u8]) -> Vec<u8> {
    let mut text = Vec::with_capacity(bytes.len());
    for &b in bytes {
        if b == esp_rom::END {
            *in_frame = !*in_frame;
        } else if !*in_frame {
            text.push(b);
        }
    }
    text
}

/// The brain's boot log: into the ROM loader (the F723 restarts it with GPIO0 low, then lets GPIO0 go), sync,
/// then an RTC watchdog reset of the whole chip (`esp_rom::RTC_WDT_RESET`, registers only), which samples the
/// straps again and boots from flash while the board still passes the UART through. Whatever the ROM, the
/// bootloader and the app print in the next `seconds` goes to `out` as it comes; then the board restarts the brain
/// normally. The board keeps clocking the SPI link meanwhile, so the app's `link:` lines show the link as the brain
/// sees it (armed, CS / SCK / HOST_IRQ seen, transfers done, a verdict). No flash command is sent.
pub fn boot_log(w: &dyn Wire, seconds: u32, out: &mut dyn FnMut(&[u8])) -> Result<(), String> {
    let mut rom = Rom {
        w,
        slip: Slip::new(),
        responses: std::collections::VecDeque::new(),
        capture: None,
    };
    rom.call(RomOp::Enter, ROM_BAUD, &[])?;
    let result = (|| -> Result<(), String> {
        rom.sync()?;
        // From here every byte is the log: the reset may come while the last writes wait for their answers
        rom.capture = Some(Vec::new());
        for (i, (addr, value)) in esp_rom::RTC_WDT_RESET.iter().copied().enumerate() {
            let mut bytes = Vec::new();
            esp_rom::write_reg(addr, value, &mut |b| bytes.push(b));
            rom.send(&bytes)?;
            // The watchdog may fire before the last answers: only the unlock and the timeout must be answered
            let r = rom.response(esp_rom::op::WRITE_REG, Duration::from_millis(300));
            if i < 2 {
                match r {
                    Ok(r) if r.ok() => {}
                    Ok(r) => {
                        return Err(format!(
                            "ROM loader refused WRITE_REG {addr:#010x} (error {:#04x})",
                            r.error
                        ));
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        let mut in_frame = false;
        if let Some(early) = rom.capture.take() {
            out(&without_frames(&mut in_frame, &early));
        }
        let end = Instant::now() + Duration::from_secs(u64::from(seconds));
        while Instant::now() < end {
            let data = rom.call(RomOp::Read, 0, &[])?;
            if data.is_empty() {
                std::thread::sleep(Duration::from_millis(2));
            } else {
                out(&without_frames(&mut in_frame, &data));
            }
        }
        Ok(())
    })();
    // Always let the brain go back to a normal boot and the link
    let exit = rom.call(RomOp::Exit, 0, &[]);
    result?;
    exit.map(|_| ())
}

#[cfg(test)]
mod tests {
    //! The whole path on the host: this module's commands -> the board's tag-team handler (`steno_hands`) ->
    //! the SPI link with corrupted frames -> the brain's link and updater (`steno_brain_core`) -> a flash in RAM;
    //! and the ROM loader through the board's UART buffers into a simulated ESP32-S3 ROM loader.
    use super::*;
    use md5::Digest as _;
    use std::cell::Cell;
    use std::cell::RefCell;
    use steno_brain_core::session::{Identity, Session};
    use steno_brain_core::steno::{Brain, Solver};
    use steno_brain_core::update::Flash;
    use steno_hands::link::{Event, HandsLink};
    use steno_hands::tagteam::{RomCmd, TagTeam};
    use steno_protocol::link::FRAME_LEN;

    struct Mem {
        parts: [Vec<u8>; 3],
        live: [Option<u32>; 3],
        /// Writes at or after this offset (of any partition) fail
        fail_write_from: Option<u32>,
        /// What the chip's operations cost the brain's loop, in ms of not answering the link
        erase_ms: u32,
        read_ms_per_kb: u32,
        /// Microseconds the brain's loop has been held up since the sim last looked
        blocked: Cell<u64>,
        /// Every `.0`-th erase takes `.1` ms instead (a block at the chip's worst); 0: none does
        slow_erase: (u32, u32),
        erases: u32,
        lexicon_writable: bool,
        /// The dictionary overlay's region (NOR: programming clears bits)
        overlay: Vec<u8>,
    }

    impl Mem {
        fn new() -> Self {
            Self {
                parts: [vec![0; 0x30_0000], vec![0; 1 << 20], vec![0; 1 << 20]],
                live: [None; 3],
                fail_write_from: None,
                erase_ms: 0,
                read_ms_per_kb: 0,
                blocked: Cell::new(0),
                slow_erase: (0, 0),
                erases: 0,
                lexicon_writable: true,
                overlay: vec![0xFF; steno_brain_core::overlay::REGION_LEN as usize],
            }
        }
    }

    impl Flash for Mem {
        const SECTOR: u32 = 4096;
        fn capacity(&self, part: Part) -> u32 {
            self.parts[part as usize].len() as u32
        }
        fn writable(&self, part: Part) -> bool {
            part != Part::Lexicon || self.lexicon_writable
        }
        fn erase(&mut self, part: Part, offset: u32) -> Result<(), ()> {
            self.erases += 1;
            let (every, slow_ms) = self.slow_erase;
            let ms = if every > 0 && self.erases.is_multiple_of(every) {
                slow_ms
            } else {
                self.erase_ms
            };
            self.blocked.set(self.blocked.get() + u64::from(ms) * 1000);
            let p = &mut self.parts[part as usize];
            let end = (offset as usize + 4096).min(p.len());
            p[offset as usize..end].fill(0xFF);
            Ok(())
        }
        fn write(&mut self, part: Part, offset: u32, data: &[u8]) -> Result<(), ()> {
            if self.fail_write_from.is_some_and(|f| offset >= f) {
                return Err(());
            }
            self.parts[part as usize][offset as usize..offset as usize + data.len()]
                .copy_from_slice(data);
            Ok(())
        }
        fn read(&self, part: Part, offset: u32, out: &mut [u8]) -> Result<(), ()> {
            // Reading costs time too
            self.blocked
                .set(self.blocked.get() + u64::from(self.read_ms_per_kb) * out.len() as u64);
            out.copy_from_slice(
                &self.parts[part as usize][offset as usize..offset as usize + out.len()],
            );
            Ok(())
        }
        fn overlay_len(&self) -> u32 {
            self.overlay.len() as u32
        }
        fn overlay_read(&self, offset: u32, out: &mut [u8]) -> Result<(), ()> {
            out.copy_from_slice(&self.overlay[offset as usize..offset as usize + out.len()]);
            Ok(())
        }
        fn overlay_write(&mut self, offset: u32, data: &[u8]) -> Result<(), ()> {
            for (i, &b) in data.iter().enumerate() {
                self.overlay[offset as usize + i] &= b;
            }
            Ok(())
        }
        fn overlay_erase(&mut self, offset: u32) -> Result<(), ()> {
            self.blocked
                .set(self.blocked.get() + u64::from(self.erase_ms) * 1000);
            self.overlay[offset as usize..offset as usize + 4096].fill(0xFF);
            Ok(())
        }
        fn activate(&mut self, part: Part, version: u32) -> Result<(), ()> {
            self.live[part as usize] = Some(version);
            Ok(())
        }
    }

    /// A simulated ESP32-S3 ROM loader on the board's UART.
    struct FakeRom {
        slip: Slip<8192>,
        baud: u32,
        flash: Vec<u8>,
        attached: bool,
        writing: Option<(u32, u32, u32)>,
        out: Vec<u8>,
        ended: bool,
        /// A flash cell that does not take its write
        bad_bit_at: Option<usize>,
        /// The RTC watchdog's registers are unlocked; a reset is armed; the chip booted from flash after one
        wdt_unlocked: bool,
        wdt_reset: bool,
        booted: bool,
        /// Any `FLASH_BEGIN` seen
        erased: bool,
    }

    impl FakeRom {
        fn feed(&mut self, bytes: &[u8]) {
            for &b in bytes {
                let Some(frame) = self.slip.feed(b) else {
                    continue;
                };
                let frame = frame.to_vec();
                let Some((op, sum, data)) = esp_rom::parse_command(&frame) else {
                    continue;
                };
                let word =
                    |i: usize| u32::from_le_bytes(data[4 * i..4 * i + 4].try_into().unwrap());
                let mut ok = true;
                let mut after_baud = None;
                match op {
                    esp_rom::op::SYNC => {
                        // The ROM answers a sync eight times
                        for _ in 0..7 {
                            esp_rom::response(op, 0, 0, 0, &mut |b| self.out.push(b));
                        }
                    }
                    esp_rom::op::CHANGE_BAUDRATE => after_baud = Some(word(0)),
                    esp_rom::op::SPI_ATTACH => self.attached = true,
                    esp_rom::op::SPI_SET_PARAMS => ok = word(1) == 128 << 20,
                    esp_rom::op::FLASH_BEGIN => {
                        ok = self.attached && data.len() == 20;
                        self.erased = true;
                        let (size, offset) = (word(0), word(3));
                        let end = (offset + size).div_ceil(esp_rom::SECTOR) * esp_rom::SECTOR;
                        self.flash[offset as usize..end as usize].fill(0xFF);
                        self.writing = Some((offset, 0, word(1)));
                    }
                    esp_rom::op::FLASH_DATA => {
                        let payload = &data[16..];
                        match self.writing.as_mut() {
                            Some((offset, seq, _))
                                if *seq == word(1) && sum == esp_rom::checksum(payload) =>
                            {
                                let at = (*offset + *seq * esp_rom::FLASH_BLOCK as u32) as usize;
                                self.flash[at..at + payload.len()].copy_from_slice(payload);
                                if let Some(bad) = self.bad_bit_at
                                    && (at..at + payload.len()).contains(&bad)
                                {
                                    self.flash[bad] ^= 0x04;
                                }
                                *seq += 1;
                            }
                            _ => ok = false,
                        }
                    }
                    // Like the real ROM: refused once an MD5 check ended the write
                    esp_rom::op::FLASH_END => {
                        ok = self.writing.is_some();
                        self.ended = true;
                    }
                    esp_rom::op::WRITE_REG => {
                        ok = data.len() == 16;
                        let (addr, value) = (word(0), word(1));
                        if addr == esp_rom::RTC_WDT_WPROTECT {
                            self.wdt_unlocked = value == esp_rom::RTC_WDT_KEY;
                        } else if addr == esp_rom::RTC_WDT_CONFIG0
                            && self.wdt_unlocked
                            && value & (1 << 31) != 0
                        {
                            self.wdt_reset = true;
                        }
                    }
                    esp_rom::op::SPI_FLASH_MD5 => {
                        let (at, n) = (word(0) as usize, word(1) as usize);
                        let digest: [u8; 16] = md5::Md5::digest(&self.flash[at..at + n]).into();
                        esp_rom::md5_response(&digest, &mut |b| self.out.push(b));
                        self.writing = None;
                        continue;
                    }
                    _ => ok = false,
                }
                esp_rom::response(op, 0, u8::from(!ok), u8::from(!ok) * 5, &mut |b| {
                    self.out.push(b);
                });
                if let Some(baud) = after_baud {
                    self.baud = baud;
                }
                // The chip resets after the answer and boots from flash: what it prints comes raw
                if std::mem::take(&mut self.wdt_reset) {
                    self.out.extend_from_slice(
                        b"ESP-ROM:esp32s3-20210327\r\nrst:0x10 (RTCWDT_RTC_RST),boot:0x8 (SPI_FAST_FLASH_BOOT)\r\n\
                          I (40) boot: ESP-IDF 2nd stage bootloader\r\nsteno-brain 0.1.0\r\n",
                    );
                    self.booted = true;
                }
            }
        }
    }

    const DICT_JSON: &str = r#"{"KAT": "cat", "TKOG": "dog"}"#;

    /// A small packed dictionary for the brain's engine.
    fn dict_image() -> &'static [u8] {
        let (entries, bad) =
            steno_engine::dict::json::read(DICT_JSON, &steno_engine::layout::Layout::lyk())
                .unwrap();
        assert_eq!(bad, 0);
        let mut b = steno_engine::dict::Builder::new();
        b.add_table(entries);
        Box::leak(b.finish(1).into_boxed_slice())
    }

    /// The board (tag-team handler and link state) and the brain, both on the host.
    struct Sim {
        tt: RefCell<TagTeam>,
        hands: RefCell<HandsLink>,
        session: RefCell<Session>,
        brain: RefCell<Brain<'static>>,
        flash: RefCell<Mem>,
        rom: RefCell<FakeRom>,
        /// The board's UART rate (bytes arrive garbled if it is not the ROM's)
        uart_baud: RefCell<u32>,
        in_rom: RefCell<bool>,
        now: RefCell<u32>,
        rng: RefCell<u64>,
        corrupt_every: u64,
        frames: RefCell<u32>,
        /// The brain does not answer before this time (restarting, or held up by a flash operation)
        off_until: Cell<u32>,
        /// Microseconds of flash time not yet charged to the clock
        carry_us: Cell<u64>,
        reboots: Cell<u32>,
        /// When the brain last started: its clock (uptime) counts from there
        boot_at: Cell<u32>,
        /// Restart the brain the moment a data partition goes live, before its ack can leave (a lost ack)
        reboot_early: Cell<bool>,
        /// What the F723 typed for the brain's answers
        typed: RefCell<String>,
        /// What the brain says about itself
        caps: Cell<u32>,
        /// Other programs on the vendor interface (keymux, the web page): their requests every few milliseconds,
        /// their answers going to every reader as the board sends them
        others: Cell<bool>,
        /// The F723's brain task gets no turn from `.0` to `.1` ms (a busy executor, a flash stall): no transfer,
        /// only the vendor task's `poll`
        starved: Cell<(u32, u32)>,
        /// The tool's requests reach the board while its link task clocks a frame, as on the board: the vendor
        /// task takes them with the clock a millisecond on, the link task handles the frame with its earlier
        /// reading
        mid_frame: Cell<bool>,
        asked: RefCell<Option<[u8; REPORT_LEN]>>,
        /// Whether it was taken in that millisecond, and the answer it had at once, if any
        taken: Cell<bool>,
        answered: RefCell<Option<[u8; REPORT_LEN]>>,
    }

    impl Sim {
        fn new(fitted: bool, corrupt_every: u64) -> Self {
            let mut mem = Mem::new();
            let overlay = steno_brain_core::overlay::Overlay::open(
                &mut steno_brain_core::overlay::Via(&mut mem),
            );
            Self {
                tt: RefCell::new(TagTeam::new(fitted)),
                hands: RefCell::new(HandsLink::new(b"test", 0)),
                session: RefCell::new(Session::new()),
                brain: RefCell::new(Brain::with_overlay(
                    steno_engine::dict::PackedDict::open(dict_image(), true).unwrap(),
                    overlay,
                    Solver::new(None),
                )),
                flash: RefCell::new(mem),
                rom: RefCell::new(FakeRom {
                    slip: Slip::new(),
                    baud: ROM_BAUD,
                    flash: vec![0; 1 << 20],
                    attached: false,
                    writing: None,
                    out: Vec::new(),
                    ended: false,
                    bad_bit_at: None,
                    wdt_unlocked: false,
                    wdt_reset: false,
                    booted: false,
                    erased: false,
                }),
                uart_baud: RefCell::new(0),
                in_rom: RefCell::new(false),
                now: RefCell::new(0),
                rng: RefCell::new(0x1234_5678 ^ corrupt_every),
                corrupt_every,
                frames: RefCell::new(0),
                off_until: Cell::new(0),
                carry_us: Cell::new(0),
                reboots: Cell::new(0),
                boot_at: Cell::new(0),
                reboot_early: Cell::new(false),
                typed: RefCell::new(String::new()),
                caps: Cell::new(
                    steno_brain_core::caps(true, true)
                        | steno_protocol::link::caps::LEXICON_UPDATE
                        | steno_protocol::link::caps::DICT_OVERLAY,
                ),
                others: Cell::new(false),
                starved: Cell::new((0, 0)),
                mid_frame: Cell::new(false),
                asked: RefCell::new(None),
                taken: Cell::new(false),
                answered: RefCell::new(None),
            }
        }

        /// The brain restarts: its link and update state are gone, the flash stays; it is silent for a while.
        fn reboot(&self, now: u32) {
            self.reboots.set(self.reboots.get() + 1);
            *self.session.borrow_mut() = Session::new();
            self.brain.borrow_mut().reset();
            self.off_until.set(now + 1200);
            self.boot_at.set(now + 1200);
        }

        /// Charge the flash time the brain's last work took to the clock: it answers nothing meanwhile.
        fn charge(&self, now: u32) {
            let us = self.flash.borrow().blocked.replace(0) + self.carry_us.get();
            self.carry_us.set(us % 1000);
            if us >= 1000 {
                self.off_until
                    .set(self.off_until.get().max(now) + (us / 1000) as u32);
            }
        }

        fn coin(&self) -> bool {
            let mut r = self.rng.borrow_mut();
            *r ^= *r << 13;
            *r ^= *r >> 7;
            *r ^= *r << 17;
            self.corrupt_every > 0 && r.is_multiple_of(self.corrupt_every)
        }

        /// One millisecond of the board's link task and the brain's loop.
        fn step(&self) {
            let now = {
                let mut n = self.now.borrow_mut();
                *n += 1;
                *n
            };
            let mut tt = self.tt.borrow_mut();
            let mut hands = self.hands.borrow_mut();
            while let Some(c) = tt.take_rom_cmd() {
                match c {
                    RomCmd::Enter { baud } => {
                        *self.in_rom.borrow_mut() = true;
                        *self.uart_baud.borrow_mut() = baud;
                        let mut rom = self.rom.borrow_mut();
                        rom.baud = ROM_BAUD;
                        rom.out.extend_from_slice(b"ESP-ROM:esp32s3-20210327\r\n");
                    }
                    RomCmd::Baud { baud } => *self.uart_baud.borrow_mut() = baud,
                    RomCmd::Exit => *self.in_rom.borrow_mut() = false,
                }
            }
            if *self.in_rom.borrow() {
                let mut buf = [0u8; 256];
                let n = tt.rom_tx.pop(&mut buf);
                let mut rom = self.rom.borrow_mut();
                let same = *self.uart_baud.borrow() == rom.baud;
                let bytes: Vec<u8> = buf[..n]
                    .iter()
                    .map(|&b| if same { b } else { b ^ 0x5A })
                    .collect();
                rom.feed(&bytes);
                let out: Vec<u8> = std::mem::take(&mut rom.out);
                let pushed = tt.rom_rx_push(&out);
                assert_eq!(pushed, out.len(), "the board's ROM buffer overflowed");
                return;
            }
            let (from, to) = self.starved.get();
            if (from..to).contains(&now) {
                tt.poll(&mut hands, now);
                return;
            }
            let (mut btx, mut htx) = ([0u8; FRAME_LEN], [0u8; FRAME_LEN]);
            let brain_on = now >= self.off_until.get();
            let mut session = self.session.borrow_mut();
            // The brain's own clock: ms since it started
            let up = now.wrapping_sub(self.boot_at.get());
            if brain_on {
                session.link.next_frame(up, &mut btx);
            }
            hands.next_frame(now, &mut htx);
            // The vendor task's turn while the frame is clocked: the tool's request, a millisecond later by the
            // clock (`vendor_request` in the app: the request, then a poll)
            if let Some(r) = self.asked.borrow_mut().take() {
                let a = tt.request(&mut hands, &r, b"board-test", 0, now + 1);
                tt.poll(&mut hands, now + 1);
                self.taken.set(true);
                *self.answered.borrow_mut() = a;
            }
            *self.frames.borrow_mut() += 1;
            if self.coin() {
                btx[40] ^= 0x10;
            }
            if self.coin() {
                htx[30] ^= 0x10;
            }
            if brain_on {
                let mut flash = self.flash.borrow_mut();
                // What it reports after a restart: the slot and versions it was last given
                let id = Identity {
                    caps: self.caps.get(),
                    slot: u8::from(flash.live[Part::Image as usize].is_some()),
                    blob_id: u64::from(flash.live[Part::Lexicon as usize].unwrap_or(7)),
                    dict_version: flash.live[Part::Dict as usize].unwrap_or(3),
                    fw: "brain-sim",
                    have_dict: true,
                };
                session.on_frame(&mut self.brain.borrow_mut(), &mut *flash, &id, up, &htx);
                session.service(&mut *flash, &id, up);
                let early = self.reboot_early.get()
                    && flash.live.iter().any(Option::is_some)
                    && self.reboots.get() == 0;
                drop(flash);
                self.charge(now);
                if early || session.reboot_due(up) {
                    drop(session);
                    self.reboot(now);
                    session = self.session.borrow_mut();
                }
            }
            drop(session);
            let ev = hands.on_frame(now, &btx);
            if let Event::Output { text, .. } = ev {
                self.typed.borrow_mut().push_str(text);
            }
            tt.on_event(&mut hands, &ev, now);
            tt.poll(&mut hands, now);
            if self.others.get() {
                Self::others_ask(&mut tt, &mut hands, now);
            }
        }

        /// What keymux's lykboard session and the web page ask, at their pace: keymux's heartbeat, hello and brain
        /// status, the overlay's status (a brain request), the board's brain status for the page. Their answers are
        /// not this tool's: the immediate ones go to them, the later ones wait in the outbox for every reader.
        fn others_ask(tt: &mut TagTeam, hands: &mut HandsLink, now: u32) {
            tt.host_seen(now);
            let mut asks: Vec<[u8; REPORT_LEN]> = Vec::new();
            if now.is_multiple_of(1000) {
                asks.push(
                    tagteam::Hello {
                        version: tagteam::TAGTEAM_VERSION,
                        caps: tagteam::caps::STENO_ON_BOARD
                            | tagteam::caps::STROKE_HANDOFF
                            | tagteam::caps::DICT_OVERLAY
                            | tagteam::caps::BOARD_KEYMAP
                            | tagteam::caps::SETTINGS_SYNC
                            | tagteam::caps::STROKE_ECHO
                            | tagteam::caps::KEYS_MIRROR,
                        blob_id: 0,
                        dict_version: 0,
                        board_fw: b"keymux 2.0",
                        brain_fw: &[],
                    }
                    .encode(),
                );
            }
            if now.is_multiple_of(7) {
                let mut r = [0u8; REPORT_LEN];
                r[0] = cmd::BRAIN_STATUS;
                asks.push(r);
            }
            if now.is_multiple_of(97) {
                asks.push(
                    steno_protocol::dict::Request::Status {
                        id: (now / 97) as u8,
                        time: now,
                    }
                    .encode()
                    .unwrap(),
                );
            }
            for r in asks {
                let _ = tt.request(hands, &r, b"board-test", 0, now);
            }
        }

        /// After a restart: until the brain answers again.
        fn run_until_up_again(&self) {
            self.settle(1500);
            assert!(
                self.hands.borrow().alive(*self.now.borrow()),
                "the brain never came back"
            );
        }

        fn run_until_up(&self) {
            for _ in 0..2000 {
                self.step();
                if self.hands.borrow().alive(*self.now.borrow()) {
                    return;
                }
            }
            panic!("the brain never came up");
        }
    }

    impl Wire for Sim {
        fn exchange(
            &self,
            body: &[u8; REPORT_LEN],
            timeout: Duration,
        ) -> Result<[u8; REPORT_LEN], String> {
            // The host's own pace: a millisecond of the board between reports
            if self.mid_frame.get() {
                *self.asked.borrow_mut() = Some(*body);
            }
            self.step();
            let now = *self.now.borrow();
            // Not taken in that millisecond (no frame was clocked: the link task starved): taken after it
            *self.asked.borrow_mut() = None;
            let answer = if self.taken.replace(false) {
                self.answered.borrow_mut().take()
            } else {
                let mut tt = self.tt.borrow_mut();
                let mut hands = self.hands.borrow_mut();
                tt.request(&mut hands, body, b"board-test", 0, now)
            };
            if let Some(a) = answer {
                return Ok(a);
            }
            let steps = timeout.as_millis().min(300_000) as u32;
            for _ in 0..steps {
                self.step();
                let mut tt = self.tt.borrow_mut();
                while let Some(r) = tt.take_report() {
                    if r[0] == body[0] {
                        return Ok(r);
                    }
                }
            }
            Err("no answer".into())
        }
    }

    fn image(n: usize, seed: u32) -> Vec<u8> {
        (0..n as u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) ^ seed) as u8)
            .collect()
    }

    #[test]
    fn a_dictionary_push_is_written_checked_and_made_live() {
        for corrupt in [0, 5] {
            let sim = Sim::new(true, corrupt);
            sim.run_until_up();
            let data = image(50_000, 9);
            let mut last = 0;
            push(&sim, Part::Dict, &data, 42, &mut |n| last = n).unwrap();
            assert_eq!(last, data.len());
            let flash = sim.flash.borrow();
            assert_eq!(&flash.parts[Part::Dict as usize][..data.len()], &data[..]);
            assert_eq!(flash.live[Part::Dict as usize], Some(42));
            // About one link frame per four chunks (gathered), plus a few
            let chunks = data.len().div_ceil(UPDATE_DATA);
            assert!(*sim.frames.borrow() > (chunks / 4) as u32);
        }
    }

    /// The app image (1.78 MB) pushed while keymux and the web page poll the vendor interface; `stall` sets up a
    /// stall (the brain's or the F723's) before the push. The push, its progress and what went live.
    fn flash_with_others(stall: impl FnOnce(&Sim)) -> Result<(), String> {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        sim.others.set(true);
        sim.settle(1500);
        stall(&sim);
        let img = image(1_788_336, 9);
        let mut last = 0;
        push(&sim, Part::Image, &img, 2, &mut |at| last = at)?;
        assert_eq!(last, img.len());
        assert_eq!(sim.flash.borrow().live[Part::Image as usize], Some(2));
        assert_eq!(
            &sim.flash.borrow().parts[Part::Image as usize][..img.len()],
            &img[..]
        );
        Ok(())
    }

    #[test]
    fn an_image_flash_completes_when_a_flash_erase_holds_the_brain_up_for_seconds() {
        // A 64 KB block erase at the W25Q01JV's worst (2 s), and then some: 4 s
        flash_with_others(|sim| sim.flash.borrow_mut().erase_ms = 250).unwrap();
    }

    #[test]
    fn an_image_flash_completes_when_the_f723_cannot_clock_the_brain_for_seconds() {
        // The F723's brain task gets no turn for 4 s in the middle of the push (a store erase, a busy executor)
        flash_with_others(|sim| {
            let now = *sim.now.borrow();
            sim.starved.set((now + 3_000, now + 7_000));
        })
        .unwrap();
    }

    /// The lexicon as it is (27.6 MB, 493,000 requests, 115,000 link chunks: more than the link's 65,535 frame
    /// numbers) through the board to the brain, with what the board does to a push: every request taken while the
    /// link task clocks a frame (the clocks a millisecond apart), keymux and the web page polling, a frame in 300
    /// corrupted either way, the brain's flash holding its loop up (10 ms a sector, every 160th erase 2 s: a block at
    /// the chip's worst), and the F723's link task starved for 4 s twice.
    #[test]
    fn a_whole_lexicon_goes_through_a_link_with_stalls_on_both_chips() {
        let sim = Sim::new(true, 300);
        sim.run_until_up();
        sim.others.set(true);
        sim.settle(1500);
        sim.mid_frame.set(true);
        {
            let mut flash = sim.flash.borrow_mut();
            flash.parts[Part::Lexicon as usize] = vec![0; 28 << 20];
            flash.erase_ms = 10;
            flash.slow_erase = (160, 2_000);
        }
        let img = image(27_596_456, 3);
        let now = *sim.now.borrow();
        sim.starved.set((now + 20_000, now + 24_000));
        let mut last = 0;
        let mut starved_again = false;
        push(&sim, Part::Lexicon, &img, 0x011d_0f02, &mut |at| {
            last = at;
            if !starved_again && at > 20 << 20 {
                starved_again = true;
                let now = *sim.now.borrow();
                sim.starved.set((now + 100, now + 4_100));
            }
        })
        .unwrap();
        assert_eq!(last, img.len());
        sim.settle(1500);
        assert_eq!(sim.reboots.get(), 1, "one restart, into the new lexicon");
        let flash = sim.flash.borrow();
        assert_eq!(flash.live[Part::Lexicon as usize], Some(0x011d_0f02));
        assert!(flash.parts[Part::Lexicon as usize][..img.len()] == img[..]);
    }

    /// A brain without a lexicon (none pushed yet, or one of another format: its solver reads nothing): a stroke no
    /// dictionary has is typed as its outline, as keymux writes an untranslated stroke, never handed elsewhere or
    /// left to the keys as plain letters; the board stays in steno and the brain up.
    #[test]
    fn without_a_lexicon_an_unknown_stroke_is_typed_as_its_outline() {
        let sim = Sim::new(true, 0);
        sim.caps.set(steno_brain_core::caps(true, false));
        sim.run_until_up();
        assert_eq!(sim.type_stroke("T-EFT"), "T-EFT");
        assert_eq!(sim.type_stroke("KAT"), " cat");
        assert_eq!(sim.type_stroke("PHRUP"), " PHR-UP");
        assert_eq!(sim.type_stroke("T-EFT"), " T-EFT");
        let now = *sim.now.borrow();
        assert!(sim.hands.borrow().alive(now) && sim.hands.borrow().takes_strokes(now));
        assert!(!sim.hands.borrow().diverting(), "no stroke left to keymux");
        assert!(sim.tt.borrow_mut().take_report().is_none());
        assert_eq!(sim.reboots.get(), 0);
    }

    /// A step taken while a frame is clocked, the brain's flash slow: the same for the app image and a dictionary.
    #[test]
    fn pushes_complete_with_requests_taken_while_a_frame_is_clocked() {
        for part in [Part::Image, Part::Dict] {
            let sim = Sim::new(true, 0);
            sim.run_until_up();
            sim.others.set(true);
            sim.settle(1500);
            sim.mid_frame.set(true);
            sim.flash.borrow_mut().erase_ms = 45;
            let img = image(700_000, 5);
            push(&sim, part, &img, 2, &mut |_| {}).unwrap();
            assert_eq!(sim.flash.borrow().live[part as usize], Some(2));
            assert!(sim.flash.borrow().parts[part as usize][..img.len()] == img[..]);
        }
    }

    #[test]
    fn an_image_flash_completes_with_keymux_and_the_web_page_polling() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        sim.others.set(true);
        sim.settle(1500);
        // The brain's flash as it is: a sector erase about 45 ms
        sim.flash.borrow_mut().erase_ms = 45;
        // The size of the brain's app image
        let img = image(1_788_336, 9);
        let mut last = 0;
        push(&sim, Part::Image, &img, 2, &mut |at| last = at).unwrap();
        assert_eq!(last, img.len());
        assert_eq!(sim.flash.borrow().live[Part::Image as usize], Some(2));
        assert_eq!(
            &sim.flash.borrow().parts[Part::Image as usize][..img.len()],
            &img[..]
        );
    }

    #[test]
    fn an_image_too_big_or_corrupted_is_refused_and_not_made_live() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        let big = vec![1u8; (1 << 20) + 1];
        let e = push(&sim, Part::Lexicon, &big, 1, &mut |_| {}).unwrap_err();
        assert!(e.contains("does not fit"), "{e}");
        // A chunk lost on the way (simulated: the host skips one): the board refuses it out of order
        let data = image(5000, 1);
        let mut r = [0u8; REPORT_LEN];
        let mut head = [0u8; 8];
        head[..4].copy_from_slice(&steno_protocol::crc::crc32(&data).to_le_bytes());
        let begin = BrainUpdate {
            target: Part::Dict,
            op: UpdateOp::Begin,
            offset: 5000,
            data: &head,
        };
        r.copy_from_slice(&begin.encode().unwrap());
        let a = UpdateReply::decode(&sim.exchange(&r, Duration::from_secs(5)).unwrap()).unwrap();
        assert_eq!(a.status, status::OK);
        let skip = BrainUpdate {
            target: Part::Dict,
            op: UpdateOp::Chunk,
            offset: 56,
            data: &data[56..112],
        };
        let a = UpdateReply::decode(
            &sim.exchange(&skip.encode().unwrap(), Duration::from_secs(5))
                .unwrap(),
        )
        .unwrap();
        assert_eq!((a.status, a.taken), (status::WRONG_PHASE, 0));
        // The tool gives its update up (the board keeps it for its tool until then: another begin would wait)
        let give_up = BrainUpdate {
            target: Part::Dict,
            op: UpdateOp::Abort,
            offset: 0,
            data: &[],
        };
        sim.exchange(&give_up.encode().unwrap(), Duration::from_secs(5))
            .unwrap();
        // A CRC that does not match: the brain says so at commit, nothing goes live
        let mut wrong = data.clone();
        let crc = steno_protocol::crc::crc32(&data);
        wrong[100] ^= 1;
        let mut head = [0u8; 8];
        head[..4].copy_from_slice(&crc.to_le_bytes());
        let send = |op, offset: u32, d: &[u8]| {
            let rep = BrainUpdate {
                target: Part::Dict,
                op,
                offset,
                data: d,
            }
            .encode()
            .unwrap();
            UpdateReply::decode(&sim.exchange(&rep, Duration::from_secs(60)).unwrap()).unwrap()
        };
        assert_eq!(send(UpdateOp::Begin, 5000, &head).status, status::OK);
        for (i, c) in wrong.chunks(UPDATE_DATA).enumerate() {
            assert_eq!(
                send(UpdateOp::Chunk, (i * UPDATE_DATA) as u32, c).status,
                status::OK
            );
        }
        let a = send(UpdateOp::Commit, 5000, &[]);
        assert_eq!((a.status, a.code), (status::BRAIN, ack::BAD_CRC));
        assert_eq!(sim.flash.borrow().live[Part::Dict as usize], None);
    }

    #[test]
    fn without_a_brain_the_board_says_so_and_still_shakes_hands() {
        let sim = Sim::new(false, 0);
        let e = push(&sim, Part::Dict, &[1, 2, 3], 1, &mut |_| {}).unwrap_err();
        assert!(e.contains("no brain"), "{e}");
        let text = status_text(&sim).unwrap();
        assert!(text.contains("not fitted"), "{text}");
        let hello = tagteam::Hello {
            version: tagteam::TAGTEAM_VERSION,
            caps: tagteam::caps::UNICODE | tagteam::caps::BRAIN_UPDATE,
            blob_id: 0,
            dict_version: 0,
            board_fw: b"keymux 1.0",
            brain_fw: &[],
        };
        let a = sim
            .exchange(&hello.encode(), Duration::from_secs(1))
            .unwrap();
        let back = tagteam::Hello::decode(&a).unwrap();
        assert_eq!(back.board_fw, b"board-test");
        assert_eq!(back.caps & tagteam::caps::BRAIN_UPDATE, 0);
        assert_ne!(back.caps & tagteam::caps::UNICODE, 0);
        let e = recover(&sim, &[0xE9; 10], 0, ROM_BAUD, false, 128, &mut |_, _| {}).unwrap_err();
        assert!(e.contains("no brain"), "{e}");
    }

    #[test]
    fn status_shows_the_brain() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        let text = status_text(&sim).unwrap();
        assert!(text.contains("brain: up"), "{text}");
        assert!(text.contains("brain-sim"), "{text}");
        assert!(text.contains("dictionary version 3"), "{text}");
    }

    #[test]
    fn recovery_writes_the_image_through_the_rom_loader_at_any_baud() {
        for baud in [ROM_BAUD, 921_600] {
            let sim = Sim::new(true, 0);
            sim.run_until_up();
            sim.rom.borrow_mut().flash[OTADATA.0 as usize..(OTADATA.0 + OTADATA.1) as usize]
                .fill(0x12);
            let img = image(70_000, 3);
            let mut seen = 0;
            recover(&sim, &img, 0x2_0000, baud, false, 128, &mut |_, n| {
                seen = seen.max(n);
            })
            .unwrap();
            let rom = sim.rom.borrow();
            assert_eq!(&rom.flash[0x2_0000..0x2_0000 + img.len()], &img[..]);
            // The rest of the last block is padding (0xFF), otadata erased
            assert!(
                rom.flash[0x2_0000 + img.len()..0x2_0000 + img.len().next_multiple_of(1024)]
                    .iter()
                    .all(|&b| b == 0xFF)
            );
            assert!(
                rom.flash[OTADATA.0 as usize..(OTADATA.0 + OTADATA.1) as usize]
                    .iter()
                    .all(|&b| b == 0xFF)
            );
            assert!(!rom.ended);
            assert_eq!(rom.baud, baud);
            assert!(!sim.tt.borrow().rom_active());
        }
    }

    #[test]
    fn a_silent_brain_shows_what_the_board_clocked_in() {
        let sim = Sim::new(true, 0);
        sim.off_until.set(u32::MAX);
        sim.settle(1000);
        let text = status_text(&sim).unwrap();
        assert!(text.contains("not answering"), "{text}");
        assert!(text.contains("link errors 0"), "{text}");
        assert!(
            text.contains("transfers with no frame") && text.contains("began 00 00 00 00"),
            "{text}"
        );
    }

    #[test]
    fn the_boot_log_comes_through_without_touching_the_flash() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        let before = sim.rom.borrow().flash.clone();
        let mut log = Vec::new();
        boot_log(&sim, 1, &mut |b| log.extend_from_slice(b)).unwrap();
        let text = String::from_utf8_lossy(&log);
        assert!(text.contains("SPI_FAST_FLASH_BOOT"), "{text}");
        assert!(text.contains("steno-brain 0.1.0"), "{text}");
        assert!(
            !log.contains(&esp_rom::END),
            "the loader's answers are left out"
        );
        let rom = sim.rom.borrow();
        assert!(rom.booted);
        assert!(!rom.erased && !rom.ended, "no flash command");
        assert!(rom.flash == before);
        drop(rom);
        assert!(!sim.tt.borrow().rom_active(), "the brain is let go");
    }

    #[test]
    fn commands_parse() {
        let a = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(parse("brain", &a("status")), Ok(Cmd::Status));
        assert_eq!(
            parse(
                "brain",
                &a("recover img.bin --offset 0x10000 --keep-otadata")
            ),
            Ok(Cmd::Recover {
                image: "img.bin".into(),
                offset: 0x1_0000,
                baud: 921_600,
                keep_otadata: true,
                flash_mb: 128
            })
        );
        assert_eq!(
            parse("dict", &a("push d.bin --version 7")),
            Ok(Cmd::DictPush {
                file: "d.bin".into(),
                version: Some(7)
            })
        );
        assert!(parse("lexicon", &a("push")).is_err());
        assert_eq!(
            parse("brain", &a("bootlog --seconds 9")),
            Ok(Cmd::BootLog { seconds: 9 })
        );
        assert_eq!(
            parse("brain", &a("bootlog")),
            Ok(Cmd::BootLog { seconds: 5 })
        );
        assert!(check_app(&[0xE9, 0]).is_ok());
        assert!(check_app(&[0x7F, b'E']).is_err());
    }

    #[test]
    fn a_merged_image_is_not_an_app_image() {
        let mut merged = vec![0xFFu8; 0x2_0000];
        merged[0] = 0xE9; // the bootloader's header
        merged[0x8000..0x8003].copy_from_slice(&[0xAA, 0x50, 0x01]);
        merged[0x8020..0x8023].copy_from_slice(&[0xAA, 0x50, 0x00]);
        let e = check_app(&merged).unwrap_err();
        assert!(e.contains("merged") && e.contains("brain recover"), "{e}");
        let mut app = vec![0x11u8; 0x2_0000];
        app[0] = 0xE9;
        assert!(check_app(&app).is_ok());
    }

    #[test]
    fn recovery_fails_when_the_flash_does_not_hold_what_was_written() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        sim.rom.borrow_mut().bad_bit_at = Some(0x2_0000 + 1234);
        let e = recover(
            &sim,
            &image(5000, 3),
            0x2_0000,
            ROM_BAUD,
            true,
            128,
            &mut |_, _| {},
        )
        .unwrap_err();
        assert!(e.contains("MD5"), "{e}");
        assert!(!sim.tt.borrow().rom_active(), "the brain is let go anyway");
    }

    impl Sim {
        /// Run `ms` milliseconds of nothing.
        fn settle(&self, ms: u32) {
            for _ in 0..ms {
                self.step();
            }
        }

        /// Press one stroke on the F723 and run until the brain's answer was typed; what was typed.
        fn type_stroke(&self, stroke: &str) -> String {
            let bits = steno_engine::layout::Layout::lyk()
                .parse_stroke(stroke)
                .unwrap();
            let before = self.typed.borrow().len();
            assert!(self.hands.borrow_mut().stroke(bits, 0, *self.now.borrow()));
            for _ in 0..3000 {
                self.step();
                if self.hands.borrow().pending() == 0 && self.typed.borrow().len() > before {
                    break;
                }
            }
            self.typed.borrow()[before..].to_string()
        }
    }

    #[test]
    fn a_live_edit_from_the_host_tool_is_typed_on_the_next_stroke() {
        use crate::dictsync::{self, Cmd};
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        let ks = |o: &str| {
            steno_engine::layout::Layout::lyk()
                .parse_strokes(o)
                .unwrap()
        };
        assert_eq!(sim.type_stroke("KAT"), "cat");
        let t0 = *sim.now.borrow();
        let out = dictsync::run(
            &sim,
            &Cmd::Put {
                outline: ks("KAT"),
                text: "kitten".into(),
                board: false,
            },
        )
        .unwrap();
        assert!(out.contains("seq 1"), "{out}");
        // The whole round trip (USB report, link frame there, the brain's flash append, the answer back), in the
        // simulation's milliseconds
        let took = *sim.now.borrow() - t0;
        println!("overlay put round trip: {took} ms (simulated)");
        assert!(took < 20, "{took} ms");
        assert_eq!(sim.type_stroke("KAT"), " kitten");
        // A multi-stroke outline longer than any in the packed dictionary, and a delete
        dictsync::write(
            &sim,
            &[
                dictsync::Change {
                    op: steno_protocol::dict::op::PUT,
                    origin: steno_protocol::dict::origin::HOST,
                    outline: &ks("TKOG/TKOG/TKOG"),
                    text: "pack",
                },
                dictsync::Change {
                    op: steno_protocol::dict::op::DELETE,
                    origin: steno_protocol::dict::origin::BOARD,
                    outline: &ks("TKOG"),
                    text: "",
                },
            ],
        )
        .unwrap();
        let out = dictsync::run(
            &sim,
            &Cmd::Get {
                outline: ks("TKOG"),
            },
        )
        .unwrap();
        assert!(out.contains("deleted (overlay, board"), "{out}");
        let out = dictsync::run(
            &sim,
            &Cmd::Get {
                outline: ks("KAT/HROG"),
            },
        )
        .unwrap();
        assert!(out.contains("no translation"), "{out}");
        let listed = dictsync::list(&sim, 0, steno_protocol::dict::filter::ALL).unwrap();
        assert_eq!(
            listed.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        let board = dictsync::list(&sim, 0, steno_protocol::dict::filter::BOARD).unwrap();
        assert_eq!(board.len(), 1);
        let st = dictsync::status(&sim).unwrap();
        assert_eq!((st.seq, st.puts, st.deletes, st.board_high), (3, 2, 1, 3));
        assert_eq!(st.main_crc, sim.brain.borrow().main_dict().crc());
        let out = dictsync::run(&sim, &Cmd::Status).unwrap();
        assert!(out.contains("2 puts, 1 deletes, seq 3"), "{out}");
        // Clear: only from the seq it was told
        let e = dictsync::clear(&sim, 2).unwrap_err();
        assert!(e.contains("changed meanwhile"), "{e}");
        assert_eq!(dictsync::clear(&sim, 3).unwrap(), 4);
        assert_eq!(sim.type_stroke("KAT"), " cat");
        // The overlay outlives a brain restart (it is read back from its flash)
        dictsync::run(
            &sim,
            &Cmd::Put {
                outline: ks("TKOG"),
                text: "doggo".into(),
                board: false,
            },
        )
        .unwrap();
        let reopened = steno_brain_core::overlay::Overlay::open(
            &mut steno_brain_core::overlay::Via(&mut *sim.flash.borrow_mut()),
        );
        assert_eq!(reopened.seq(), 5);
        assert_eq!(reopened.len(), 1);
    }

    #[test]
    fn a_compaction_stalls_the_brain_without_losing_the_link() {
        use crate::dictsync;
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        // 45 ms a sector erase: a compaction holds the brain up for about 315 ms, past the link's normal patience
        sim.flash.borrow_mut().erase_ms = 45;
        let ks = |o: &str| {
            steno_engine::layout::Layout::lyk()
                .parse_strokes(o)
                .unwrap()
        };
        let long = "z".repeat(900);
        let first_generation = sim.brain.borrow().overlay().generation();
        for i in 0..40 {
            let o = if i % 2 == 0 { "KAT" } else { "TKOG" };
            dictsync::write(
                &sim,
                &[dictsync::Change {
                    op: steno_protocol::dict::op::PUT,
                    origin: steno_protocol::dict::origin::HOST,
                    outline: &ks(o),
                    text: &long,
                }],
            )
            .unwrap_or_else(|e| panic!("write {i}: {e}"));
        }
        assert!(
            sim.brain.borrow().overlay().generation() > first_generation,
            "compacted"
        );
        assert_eq!(sim.reboots.get(), 0);
        assert!(sim.type_stroke("KAT").ends_with('z'));
    }

    #[test]
    fn overlay_requests_say_why_when_the_brain_cannot_answer_them() {
        use crate::dictsync;
        // A brain firmware from before the overlay: refused on the board, nothing sent over the link
        let sim = Sim::new(true, 0);
        sim.caps.set(steno_brain_core::caps(true, true));
        sim.run_until_up();
        let e = dictsync::status(&sim).unwrap_err();
        assert!(e.contains("no dictionary overlay"), "{e}");
        // No brain fitted
        let sim = Sim::new(false, 0);
        let e = dictsync::status(&sim).unwrap_err();
        assert!(e.contains("no brain"), "{e}");
        // The settings fingerprint is the board's own (the app keeps it current)
        let sim = Sim::new(false, 0);
        sim.tt.borrow_mut().settings = steno_protocol::dict::Fingerprint {
            crc: 0x1234,
            image_seq: 9,
            stored: true,
        };
        let f = dictsync::fingerprint(&sim).unwrap();
        assert_eq!((f.crc, f.image_seq, f.stored), (0x1234, 9, true));
    }

    #[test]
    fn during_a_dictionary_push_strokes_go_to_keymux_when_it_takes_them() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        let hello = |caps: u32| {
            let h = tagteam::Hello {
                version: tagteam::TAGTEAM_VERSION,
                caps,
                blob_id: 0,
                dict_version: 0,
                board_fw: b"keymux 2.0",
                brain_fw: &[],
            };
            tagteam::Hello::decode(&sim.exchange(&h.encode(), Duration::from_secs(1)).unwrap())
                .unwrap()
                .caps
        };
        let all = tagteam::caps::STENO_ON_BOARD
            | tagteam::caps::STROKE_HANDOFF
            | tagteam::caps::DICT_OVERLAY
            | tagteam::caps::BOARD_KEYMAP
            | tagteam::caps::SETTINGS_SYNC;
        let board = hello(all);
        assert_eq!(board & all, all, "{board:#x}");
        let begin = BrainUpdate {
            target: Part::Dict,
            op: UpdateOp::Begin,
            offset: 5000,
            data: &[0; 8],
        }
        .encode()
        .unwrap();
        let r =
            UpdateReply::decode(&sim.exchange(&begin, Duration::from_secs(5)).unwrap()).unwrap();
        assert_eq!(r.status, status::OK);
        assert!(sim.tt.borrow().dict_updating());
        // Steno is not on the board while its dictionary is rewritten
        assert_eq!(
            sim.tt.borrow().agreed(true, *sim.now.borrow()) & tagteam::caps::STENO_ON_BOARD,
            0
        );
        let bits = steno_engine::layout::Layout::lyk()
            .parse_stroke("KAT")
            .unwrap();
        let before = sim.typed.borrow().len();
        sim.settle(2);
        assert!(sim.hands.borrow_mut().stroke(bits, 0, *sim.now.borrow()));
        let mut handed = None;
        for _ in 0..50 {
            sim.step();
            while let Some(r) = sim.tt.borrow_mut().take_report() {
                if r[0] == tagteam::cmd::HANDOFF_STROKE {
                    handed = Some(steno_protocol::dict::HandoffStroke::decode(&r).unwrap());
                }
            }
        }
        assert_eq!(handed.map(|h| h.bits), Some(bits));
        assert_eq!(
            sim.typed.borrow().len(),
            before,
            "the board typed nothing itself"
        );
        // Aborted: strokes go to the brain again
        let abort = BrainUpdate {
            target: Part::Dict,
            op: UpdateOp::Abort,
            offset: 0,
            data: &[],
        }
        .encode()
        .unwrap();
        sim.exchange(&abort, Duration::from_secs(5)).unwrap();
        sim.settle(5);
        assert_eq!(sim.type_stroke("TKOG"), "dog");
    }

    /// keymux's hello with `caps`; the board's caps in answer.
    fn keymux_hello(sim: &Sim, caps: u32) -> u32 {
        let h = tagteam::Hello {
            version: tagteam::TAGTEAM_VERSION,
            caps,
            blob_id: 0,
            dict_version: 0,
            board_fw: b"keymux 2.0",
            brain_fw: &[],
        };
        tagteam::Hello::decode(&sim.exchange(&h.encode(), Duration::from_secs(1)).unwrap())
            .unwrap()
            .caps
    }

    /// The board for `ms` with keymux's heartbeat going, and what it sent unasked.
    fn reports_for(sim: &Sim, ms: u32) -> Vec<[u8; REPORT_LEN]> {
        let mut seen = Vec::new();
        for _ in 0..ms {
            sim.step();
            let now = *sim.now.borrow();
            sim.tt.borrow_mut().host_seen(now);
            while let Some(r) = sim.tt.borrow_mut().take_report() {
                seen.push(r);
            }
        }
        seen
    }

    fn handed(reports: &[[u8; REPORT_LEN]]) -> Vec<u32> {
        reports
            .iter()
            .filter_map(|r| steno_protocol::dict::HandoffStroke::decode(r).ok())
            .map(|h| h.bits)
            .collect()
    }

    fn lyk(stroke: &str) -> u32 {
        steno_engine::layout::Layout::lyk()
            .parse_stroke(stroke)
            .unwrap()
    }

    #[test]
    fn a_brain_that_is_not_up_hands_strokes_to_keymux_and_takes_them_back_when_it_is() {
        let caps = tagteam::caps::STENO_ON_BOARD
            | tagteam::caps::STROKE_HANDOFF
            | tagteam::caps::BOARD_KEYMAP;
        // The board just booted: keymux's hello comes before the brain's
        let sim = Sim::new(true, 0);
        sim.off_until.set(500);
        assert_eq!(keymux_hello(&sim, caps) & tagteam::caps::STENO_ON_BOARD, 0);
        assert_eq!(reports_for(&sim, 5), Vec::<[u8; REPORT_LEN]>::new());
        assert!(
            sim.hands.borrow().diverting(),
            "steno keys still make strokes"
        );
        assert!(sim.hands.borrow_mut().stroke(lyk("KAT"), 0, 6));
        assert_eq!(handed(&reports_for(&sim, 50)), [lyk("KAT")]);
        // The brain comes up: the same hello now says steno is on the board, and it translates
        sim.run_until_up();
        assert_eq!(reports_for(&sim, 50), Vec::<[u8; REPORT_LEN]>::new());
        assert!(!sim.hands.borrow().diverting());
        assert_ne!(keymux_hello(&sim, caps) & tagteam::caps::STENO_ON_BOARD, 0);
        assert_eq!(sim.type_stroke("TKOG"), "dog");
        // The brain resets under a running keymux: a stroke it never answered is not lost
        let now = *sim.now.borrow();
        sim.off_until.set(now + 6000);
        assert!(sim.hands.borrow_mut().stroke(lyk("KAT"), 0, now));
        assert_eq!(handed(&reports_for(&sim, 4000)), [lyk("KAT")]);
        assert!(sim.hands.borrow().diverting());
        assert_eq!(keymux_hello(&sim, caps) & tagteam::caps::STENO_ON_BOARD, 0);
    }

    #[test]
    fn without_keymux_a_brain_that_is_not_up_takes_no_strokes_elsewhere() {
        let sim = Sim::new(true, 0);
        sim.off_until.set(u32::MAX);
        sim.settle(100);
        assert!(!sim.hands.borrow().diverting(), "plain keys, as before");
    }

    #[test]
    fn what_a_stroke_typed_on_the_board_is_echoed_for_keymux_when_it_asks() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        let without = tagteam::caps::STENO_ON_BOARD | tagteam::caps::STROKE_HANDOFF;
        let echoes = |sim: &Sim, stroke: &str| {
            let now = *sim.now.borrow();
            assert!(sim.hands.borrow_mut().stroke(lyk(stroke), 0, now));
            reports_for(sim, 100)
                .into_iter()
                .filter(|r| r[0] == tagteam::cmd::STROKE_ECHO)
                .collect::<Vec<_>>()
        };
        keymux_hello(&sim, without);
        assert!(echoes(&sim, "KAT").is_empty(), "an older keymux gets none");
        keymux_hello(&sim, without | tagteam::caps::STROKE_ECHO);
        let got = echoes(&sim, "TKOG");
        assert_eq!(got.len(), 1);
        let want = tagteam::StrokeEcho {
            more: false,
            combo: false,
            before_esc: false,
            bits: lyk("TKOG"),
            backspaces: 0,
            text: b" dog",
        };
        assert_eq!(got[0], want.encode());
        // An undo: the characters it takes back
        let got = echoes(&sim, "*");
        assert_eq!(got.len(), 1);
        assert_eq!(&got[0][2..6], &lyk("*").to_le_bytes());
        assert_eq!(u16::from_le_bytes([got[0][6], got[0][7]]), 4);
    }

    #[test]
    fn a_failed_chunk_ends_the_job_and_steno_goes_on() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        sim.flash.borrow_mut().fail_write_from = Some(8192);
        let e = push(&sim, Part::Dict, &image(50_000, 9), 1, &mut |_| {}).unwrap_err();
        assert!(e.contains("flash"), "{e}");
        sim.settle(300);
        assert!(
            !sim.session.borrow().updater.busy(),
            "the failed job is gone"
        );
        assert_eq!(
            sim.type_stroke("KAT"),
            "cat",
            "strokes are typed, not dropped"
        );
    }

    #[test]
    fn strokes_are_typed_while_an_update_runs() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        let rep = |op, offset: u32, d: &[u8]| {
            let r = BrainUpdate {
                target: Part::Image,
                op,
                offset,
                data: d,
            }
            .encode()
            .unwrap();
            UpdateReply::decode(&sim.exchange(&r, Duration::from_secs(5)).unwrap()).unwrap()
        };
        let data = image(5000, 2);
        let mut head = [0u8; 8];
        head[..4].copy_from_slice(&steno_protocol::crc::crc32(&data).to_le_bytes());
        assert_eq!(rep(UpdateOp::Begin, 5000, &head).status, status::OK);
        assert!(sim.session.borrow().updater.busy());
        // An image is not what the engine reads: the stroke is answered as ever
        assert_eq!(sim.type_stroke("TKOG"), "dog");
        assert_eq!(rep(UpdateOp::Abort, 0, &[]).status, status::OK);
    }

    #[test]
    fn a_long_verification_does_not_make_the_link_look_lost() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        // 300 KB at 2 ms per KB: 600 ms of reading, far more than the link's patience if done in one go
        sim.flash.borrow_mut().read_ms_per_kb = 2;
        let data = image(300_000, 5);
        push(&sim, Part::Dict, &data, 9, &mut |_| {}).unwrap();
        assert_eq!(sim.flash.borrow().live[Part::Dict as usize], Some(9));
        assert_eq!(
            sim.hands.borrow().errors,
            0,
            "the brain was never taken for lost"
        );
    }

    #[test]
    fn a_slow_erase_does_not_make_the_link_look_lost() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        sim.flash.borrow_mut().erase_ms = 400;
        let data = image(30_000, 6);
        push(&sim, Part::Dict, &data, 8, &mut |_| {}).unwrap();
        assert_eq!(
            &sim.flash.borrow().parts[Part::Dict as usize][..data.len()],
            &data[..]
        );
        assert_eq!(
            sim.hands.borrow().errors,
            0,
            "the brain was never taken for lost"
        );
    }

    #[test]
    fn the_commit_is_acknowledged_before_the_brain_restarts() {
        for corrupt in [0, 7] {
            let sim = Sim::new(true, corrupt);
            sim.run_until_up();
            push(&sim, Part::Dict, &image(20_000, 4), 3, &mut |_| {}).unwrap();
            sim.settle(3000);
            assert_eq!(sim.reboots.get(), 1, "restarted once, after the ack");
            assert!(sim.hands.borrow().alive(*sim.now.borrow()), "and came back");
            assert_eq!(sim.type_stroke("KAT"), "cat");
        }
    }

    #[test]
    fn a_lost_commit_ack_is_no_failure_when_the_brain_comes_back_with_the_new_version() {
        for (part, version) in [(Part::Dict, 11u32), (Part::Image, 1), (Part::Lexicon, 12)] {
            let sim = Sim::new(true, 0);
            sim.run_until_up();
            sim.reboot_early.set(true);
            let data = image(20_000, 4);
            push(&sim, part, &data, version, &mut |_| {})
                .unwrap_or_else(|e| panic!("{part:?}: {e}"));
            assert_eq!(sim.reboots.get(), 1, "{part:?}");
        }
    }

    #[test]
    fn lexicon_push_is_refused_before_anything_is_sent_without_4_byte_writes() {
        let sim = Sim::new(true, 0);
        sim.caps.set(steno_brain_core::caps(true, true));
        sim.run_until_up();
        let e = require_lexicon_update(&sim).unwrap_err();
        assert!(e.contains("4-byte"), "{e}");
        // Asked anyway, the board refuses at the begin
        let e = push(&sim, Part::Lexicon, &[1; 100], 1, &mut |_| {}).unwrap_err();
        assert!(e.contains("not supported"), "{e}");
        assert!(!sim.session.borrow().updater.busy());
        // A brain that says it can
        sim.caps
            .set(steno_brain_core::caps(true, true) | steno_protocol::link::caps::LEXICON_UPDATE);
        sim.reboot(*sim.now.borrow());
        sim.run_until_up_again();
        assert!(require_lexicon_update(&sim).is_ok());
        // ... but whose flash will not take it: its own refusal says so
        sim.flash.borrow_mut().lexicon_writable = false;
        let e = push(&sim, Part::Lexicon, &[1; 100], 1, &mut |_| {}).unwrap_err();
        assert!(e.contains("not supported"), "{e}");
    }

    #[test]
    fn the_status_says_why_there_is_no_lexicon_or_which_one_is_in_use() {
        use steno_protocol::dict::solver_flags as f;
        assert!(lexicon_note(0).contains("None has been pushed"));
        let cut = lexicon_note(f::LEXICON_CUT);
        assert!(
            cut.contains("NO LEXICON") && cut.contains("did not finish"),
            "{cut}"
        );
        let other = lexicon_note(f::LEXICON_UNREADABLE);
        assert!(
            other.contains("NO LEXICON") && other.contains("format"),
            "{other}"
        );
        assert_eq!(lexicon_note(f::LEXICON | f::TRIE_IN_RAM), "");
        let older = lexicon_note(f::LEXICON | f::LEXICON_OLDER | f::LEXICON_SPARE);
        assert!(
            older.contains("OLDER") && older.contains("bank 0"),
            "{older}"
        );
        assert!(lexicon_note(f::LEXICON | f::LEXICON_SPARE | f::LEXICON_BANK1).contains("bank 1"));
    }

    #[test]
    fn a_second_tool_waits_for_the_first_ones_update_lock() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let path = std::env::temp_dir().join(format!(
            "lykboard-calib-update-test-{}.lock",
            std::process::id()
        ));
        let first = update_lock(&path, &mut || panic!("nobody holds it yet")).unwrap();
        let released = AtomicBool::new(false);
        std::thread::scope(|s| {
            let second = s.spawn(|| {
                let mut waited = false;
                let lock = update_lock(&path, &mut || waited = true);
                // Only once the first let go
                assert!(lock.is_some() && waited);
                assert!(released.load(Ordering::SeqCst));
            });
            std::thread::sleep(Duration::from_millis(100));
            released.store(true, Ordering::SeqCst);
            drop(first);
            second.join().unwrap();
        });
        // Free again: taken at once
        assert!(update_lock(&path, &mut || panic!("still held")).is_some());
        let _ = std::fs::remove_file(&path);
    }

    /// One step of another program's update on the same vendor interface (a second lykboard-calib, the web page):
    /// the board's answer to it.
    fn rival(sim: &Sim, target: Part, op: UpdateOp, offset: u32, data: &[u8]) -> UpdateReply {
        let report = BrainUpdate {
            target,
            op,
            offset,
            data,
        }
        .encode()
        .unwrap();
        let a = sim.exchange(&report, Duration::from_secs(2)).unwrap();
        UpdateReply::decode(&a).unwrap()
    }

    /// Two tools updated the brain at once on the board (2026-12-30: a lexicon push and a brain flash): each one's
    /// begin dropped the other's update and each one's abort after its failure dropped it again ("Chunk at 168: out
    /// of order (the board took 0 bytes)"), and the lexicon, erased in place by then, was gone. The update that runs
    /// is the board's only one until it ends: another begin is told to wait, another target's abort ends nothing.
    #[test]
    fn another_programs_update_does_not_end_the_one_in_progress() {
        for aborts_only in [false, true] {
            let sim = Sim::new(true, 0);
            sim.run_until_up();
            sim.others.set(true);
            sim.settle(1500);
            let img = image(300_000, 9);
            let (mut came, mut begin) = (false, None);
            push(&sim, Part::Image, &img, 2, &mut |at| {
                if at >= 100_000 && !came {
                    came = true;
                    if !aborts_only {
                        begin = Some(rival(&sim, Part::Lexicon, UpdateOp::Begin, 5000, &[0; 8]));
                    }
                    // Its tool gives up and tidies up after itself
                    rival(&sim, Part::Lexicon, UpdateOp::Abort, 0, &[]);
                }
            })
            .unwrap_or_else(|e| {
                panic!("the push in progress failed (aborts only: {aborts_only}): {e}")
            });
            assert!(came);
            if let Some(r) = begin {
                assert_eq!(r.status, status::BUSY, "the second begin is told to wait");
                assert!(r.taken >= 100_000, "... and how far the running update is");
            }
            let flash = sim.flash.borrow();
            assert_eq!(flash.live[Part::Image as usize], Some(2));
            assert_eq!(&flash.parts[Part::Image as usize][..img.len()], &img[..]);
            assert_eq!(flash.live[Part::Lexicon as usize], None);
        }
    }

    /// The brain restarts under a push (another update's commit, a panic): the board says so (not "out of order"),
    /// and the push starts over once the brain is back, by itself.
    #[test]
    fn a_push_whose_brain_restarted_under_it_starts_over_and_completes() {
        // The tool's next step comes at once, or only when the brain is long back up
        for pause in [0, 2500] {
            let sim = Sim::new(true, 0);
            sim.run_until_up();
            sim.others.set(true);
            let data = image(120_000, 5);
            let mut restarted = false;
            push(&sim, Part::Dict, &data, 42, &mut |at| {
                if at >= 60_000 && !restarted {
                    restarted = true;
                    sim.reboot(*sim.now.borrow());
                    sim.settle(pause);
                }
            })
            .unwrap_or_else(|e| panic!("pause {pause}: {e}"));
            assert!(restarted);
            let flash = sim.flash.borrow();
            assert_eq!(flash.live[Part::Dict as usize], Some(42));
            assert_eq!(&flash.parts[Part::Dict as usize][..data.len()], &data[..]);
        }
    }

    /// A push started the moment another one's commit is answered: the brain is about to restart into what was
    /// written. The begin waits for it to be back instead of dying with the old session.
    #[test]
    fn a_push_right_after_another_waits_for_the_brain_to_be_back() {
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        sim.others.set(true);
        let (dict, img) = (image(30_000, 4), image(90_000, 6));
        push(&sim, Part::Dict, &dict, 42, &mut |_| {}).unwrap();
        push(&sim, Part::Image, &img, 2, &mut |_| {}).unwrap();
        let flash = sim.flash.borrow();
        assert_eq!(flash.live[Part::Dict as usize], Some(42));
        assert_eq!(flash.live[Part::Image as usize], Some(2));
        assert_eq!(&flash.parts[Part::Image as usize][..img.len()], &img[..]);
    }

    /// A tool killed half way leaves its update on the board. Nothing else may begin while it may still be driven
    /// ([`steno_hands::tagteam::UPDATE_OWNED_MS`] since its last step); after that the next begin takes over, and one
    /// nobody drives for [`steno_hands::tagteam::UPDATE_IDLE_MS`] is dropped on both chips (the status said
    /// "update in progress" for ever).
    #[test]
    fn an_update_nobody_drives_any_more_gives_way_and_is_dropped() {
        use steno_hands::tagteam::{UPDATE_IDLE_MS, UPDATE_OWNED_MS};
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        let begun = rival(&sim, Part::Dict, UpdateOp::Begin, 10_000, &[0; 8]);
        assert_eq!(begun.status, status::OK);
        assert_eq!(
            rival(&sim, Part::Dict, UpdateOp::Chunk, 0, &[7; 56]).status,
            status::OK
        );
        // Its tool is gone. At once, another's begin waits
        assert_eq!(
            rival(&sim, Part::Image, UpdateOp::Begin, 5000, &[0; 8]).status,
            status::BUSY
        );
        sim.settle(UPDATE_OWNED_MS + 10);
        let img = image(60_000, 6);
        push(&sim, Part::Image, &img, 2, &mut |_| {}).unwrap();
        assert_eq!(sim.flash.borrow().live[Part::Image as usize], Some(2));

        // Nobody else comes: the board and the brain drop it by themselves
        let sim = Sim::new(true, 0);
        sim.run_until_up();
        assert_eq!(
            rival(&sim, Part::Dict, UpdateOp::Begin, 10_000, &[0; 8]).status,
            status::OK
        );
        sim.settle(300);
        assert!(sim.tt.borrow().busy() && sim.session.borrow().updater.busy());
        sim.settle(UPDATE_IDLE_MS + 500);
        assert!(
            !sim.tt.borrow().busy(),
            "the board still says update in progress"
        );
        assert!(
            !sim.session.borrow().updater.busy(),
            "the brain still says Updating"
        );
        // The tool, had it only slept: told its update is over, not "out of order"
        let late = rival(&sim, Part::Dict, UpdateOp::Chunk, 0, &[7; 56]);
        assert_eq!(late.status, status::TIMEOUT);
    }
}
