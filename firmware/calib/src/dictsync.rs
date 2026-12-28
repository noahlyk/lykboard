//! `lykboard-calib dict put|del|revert|get|list|overlay ...` and `settings fingerprint`: the board-sync reports of
//! tag-team version 3 (`steno_protocol::dict`, `docs/board-sync.md`), to try the brain's dictionary overlay and the
//! settings fingerprint before keymux speaks them. Outlines are written in keymux's notation for lyk's layout
//! (`KAT/HROG`), as the dictionary files spell them.

use crate::brain::Wire;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use steno_engine::layout::Layout;
use steno_protocol::dict::{
    self as wire, Fingerprint, GetReply, Item, ListEntry, Outline, Request, Status, WriteReply,
    code, filter, op, origin, place, write_flags,
};
use steno_protocol::tagteam::{REPORT_LEN, status};

pub const USAGE: &str = "\
dictionary overlay (the brain, live edits over the packed dictionary; docs/board-sync.md):
  dict put OUTLINE TEXT [--board]    OUTLINE (KAT/HROG) types TEXT from the next stroke on
  dict del OUTLINE [--board]         hide OUTLINE (also the packed dictionary's)
  dict revert OUTLINE                drop the overlay's entry: the packed dictionary's shows again
  dict get OUTLINE                   what OUTLINE types now, and from where
  dict list [--after SEQ] [--board|--host]
                                     the overlay's entries in the order they were made
  dict overlay status                entries, bytes used and free, seq, the packed dictionary's identity
  dict overlay clear [--if-seq SEQ]  drop every entry
settings:
  settings fingerprint               the stored settings' fingerprint (keymux's settings sync)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Put {
        outline: Vec<u32>,
        text: String,
        board: bool,
    },
    Delete {
        outline: Vec<u32>,
        board: bool,
    },
    Revert {
        outline: Vec<u32>,
    },
    Get {
        outline: Vec<u32>,
    },
    List {
        after: u32,
        filter: u8,
    },
    Status,
    Clear {
        if_seq: u32,
    },
    Fingerprint,
}

/// Whether `dict WORD` is one of these (else `dict push`, `brain.rs`).
pub fn handles(group: &str, first: Option<&str>) -> bool {
    match group {
        "settings" => true,
        "dict" => matches!(
            first,
            Some("put" | "del" | "delete" | "revert" | "get" | "list" | "overlay")
        ),
        _ => false,
    }
}

fn outline(text: Option<&String>) -> Result<Vec<u32>, String> {
    let text = text.ok_or_else(|| format!("an outline is needed\n\n{USAGE}"))?;
    let strokes = Layout::lyk()
        .parse_strokes(text)
        .ok_or_else(|| format!("not an outline in lyk's layout: {text}"))?;
    let o = Outline::new(&strokes).map_err(|_| {
        format!(
            "{text}: the overlay takes outlines of 1 to {} strokes",
            wire::MAX_STROKES
        )
    })?;
    if !o.valid() {
        return Err(format!("{text}: not a stroke"));
    }
    Ok(strokes)
}

fn number_after(args: &[String], name: &str) -> Result<u32, String> {
    args.iter().position(|a| a == name).map_or(Ok(0), |i| {
        args.get(i + 1)
            .ok_or_else(|| format!("{name} needs a number"))?
            .parse()
            .map_err(|_| format!("{name} needs a number"))
    })
}

pub fn parse(group: &str, args: &[String]) -> Result<Cmd, String> {
    let words: Vec<&String> = args.iter().filter(|a| !a.starts_with("--")).collect();
    let board = args.iter().any(|a| a == "--board");
    let first = words.first().map(|s| s.as_str());
    Ok(match (group, first) {
        ("settings", Some("fingerprint")) => Cmd::Fingerprint,
        ("dict", Some("put")) => {
            let text = words
                .get(2)
                .ok_or_else(|| format!("dict put needs a text\n\n{USAGE}"))?;
            if text.len() > wire::MAX_TEXT {
                return Err(format!(
                    "the overlay takes texts of up to {} bytes",
                    wire::MAX_TEXT
                ));
            }
            Cmd::Put {
                outline: outline(words.get(1).copied())?,
                text: (*text).clone(),
                board,
            }
        }
        ("dict", Some("del" | "delete")) => Cmd::Delete {
            outline: outline(words.get(1).copied())?,
            board,
        },
        ("dict", Some("revert")) => Cmd::Revert {
            outline: outline(words.get(1).copied())?,
        },
        ("dict", Some("get")) => Cmd::Get {
            outline: outline(words.get(1).copied())?,
        },
        ("dict", Some("list")) => Cmd::List {
            after: number_after(args, "--after")?,
            filter: if board {
                filter::BOARD
            } else if args.iter().any(|a| a == "--host") {
                filter::HOST
            } else {
                filter::ALL
            },
        },
        ("dict", Some("overlay")) => match words.get(1).map(|s| s.as_str()) {
            Some("status") | None => Cmd::Status,
            Some("clear") => Cmd::Clear {
                if_seq: number_after(args, "--if-seq")?,
            },
            Some(other) => return Err(format!("unknown: dict overlay {other}\n\n{USAGE}")),
        },
        _ => {
            return Err(format!(
                "unknown command: {group} {}\n\n{USAGE}",
                args.join(" ")
            ));
        }
    })
}

static NEXT_ID: AtomicU8 = AtomicU8::new(1);

const fn status_name(st: u8) -> &'static str {
    match st {
        status::BAD_ARGUMENT => "bad argument",
        status::NO_BRAIN => "no brain (not fitted, or not answering)",
        status::BUSY => "busy",
        status::TIMEOUT => "the brain did not answer in time",
        status::UNSUPPORTED => {
            "this brain firmware has no dictionary overlay (update it: lykboard-calib brain flash)"
        }
        status::UNKNOWN_COMMAND => "unknown command (board firmware older than tag-team version 3)",
        _ => "error",
    }
}

pub const fn code_name(c: u8) -> &'static str {
    match c {
        code::BAD_REQUEST => "bad request",
        code::FULL => "the overlay is full: push the whole dictionary (dict push) and clear it",
        code::FLASH => "flash error",
        code::CONFLICT => "the overlay changed meanwhile (seq differs)",
        code::NO_REGION => "the brain's flash has no overlay region",
        code::BATCH => "write pieces out of order",
        code::TOO_LONG => "too long",
        _ => "refused",
    }
}

/// One request, its answer (busy: sent again for up to 2 s). An answer that is not OK is an error.
pub fn exchange(w: &dyn Wire, req: &Request<'_>) -> Result<[u8; REPORT_LEN], String> {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let report = with_id(req, id).encode().map_err(|e| format!("{e:?}"))?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let a = w.exchange(&report, Duration::from_secs(5))?;
        let (st, c, _) = wire::head(&a);
        match st {
            status::OK => return Ok(a),
            status::BUSY if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(2));
            }
            status::BRAIN => return Err(format!("the brain refused: {}", code_name(c))),
            st => return Err(format!("board: {}", status_name(st))),
        }
    }
}

const fn with_id<'a>(req: &Request<'a>, id: u8) -> Request<'a> {
    match *req {
        Request::Status { time, .. } => Request::Status { id, time },
        Request::Write { flags, piece, .. } => Request::Write { id, flags, piece },
        Request::Get {
            offset, outline, ..
        } => Request::Get {
            id,
            offset,
            outline,
        },
        Request::List { after, filter, .. } => Request::List { id, after, filter },
        Request::Clear { if_seq, .. } => Request::Clear { id, if_seq },
    }
}

fn unix_now() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as u32)
}

pub fn status(w: &dyn Wire) -> Result<Status, String> {
    let a = exchange(
        w,
        &Request::Status {
            id: 0,
            time: unix_now(),
        },
    )?;
    Status::decode(&a).map_err(|e| format!("bad answer: {e:?}"))
}

/// One change for [`write`].
pub struct Change<'a> {
    pub op: u8,
    pub origin: u8,
    pub outline: &'a [u32],
    pub text: &'a str,
}

/// Send `changes` as one batch (applied all or nothing): the new seq and how many changed something.
pub fn write(w: &dyn Wire, changes: &[Change<'_>]) -> Result<WriteReply, String> {
    let mut batch = unix_now().to_le_bytes().to_vec();
    for c in changes {
        let item = Item {
            op: c.op,
            origin: c.origin,
            outline: Outline::new(c.outline).map_err(|e| format!("{e:?}"))?,
            text: c.text.as_bytes(),
        };
        let mut buf = vec![0u8; item.len()];
        item.encode(&mut buf).map_err(|e| format!("{e:?}"))?;
        batch.extend_from_slice(&buf);
    }
    if batch.len() > wire::MAX_BATCH {
        return Err(format!(
            "{} bytes: one batch takes {} (send fewer changes at once)",
            batch.len(),
            wire::MAX_BATCH
        ));
    }
    let pieces: Vec<&[u8]> = batch.chunks(wire::WRITE_PIECE).collect();
    let mut last = None;
    for (i, piece) in pieces.iter().enumerate() {
        let mut flags = 0;
        if i == 0 {
            flags |= write_flags::FIRST;
        }
        if i + 1 == pieces.len() {
            flags |= write_flags::LAST;
        }
        let a = exchange(
            w,
            &Request::Write {
                id: 0,
                flags,
                piece,
            },
        )?;
        last = Some(WriteReply::decode(&a).map_err(|e| format!("bad answer: {e:?}"))?);
    }
    last.ok_or_else(|| "nothing to send".to_string())
}

/// What `outline` types now: where from, origin, the overlay record's seq, the text.
pub fn get(w: &dyn Wire, outline: &[u32]) -> Result<(u8, u8, u32, String), String> {
    let o = Outline::new(outline).map_err(|e| format!("{e:?}"))?;
    let mut text = Vec::new();
    loop {
        let a = exchange(
            w,
            &Request::Get {
                id: 0,
                offset: text.len() as u16,
                outline: o,
            },
        )?;
        let g = GetReply::decode(&a).map_err(|e| format!("bad answer: {e:?}"))?;
        text.extend_from_slice(g.piece);
        if text.len() >= g.total as usize || g.piece.is_empty() {
            let text = String::from_utf8(text).map_err(|_| "bad UTF-8".to_string())?;
            return Ok((g.place, g.origin, g.seq, text));
        }
    }
}

/// A listed entry, its whole text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub op: u8,
    pub origin: u8,
    pub seq: u32,
    pub time: u32,
    pub outline: Vec<u32>,
    pub text: String,
}

/// The overlay's live entries with a seq above `after`, in seq order.
pub fn list(w: &dyn Wire, after: u32, which: u8) -> Result<Vec<Listed>, String> {
    let mut out = Vec::new();
    let mut at = after;
    loop {
        let a = exchange(
            w,
            &Request::List {
                id: 0,
                after: at,
                filter: which,
            },
        )?;
        let Some(e) = ListEntry::decode(&a).map_err(|e| format!("bad answer: {e:?}"))? else {
            return Ok(out);
        };
        let strokes = e.outline.strokes().to_vec();
        let text = if e.text.len() < e.total as usize {
            get(w, &strokes)?.3
        } else {
            String::from_utf8_lossy(e.text).into_owned()
        };
        at = e.seq;
        out.push(Listed {
            op: e.op,
            origin: e.origin,
            seq: e.seq,
            time: e.time,
            outline: strokes,
            text,
        });
    }
}

pub fn clear(w: &dyn Wire, if_seq: u32) -> Result<u32, String> {
    let a = exchange(w, &Request::Clear { id: 0, if_seq })?;
    Ok(wire::clear_seq(&a))
}

pub fn fingerprint(w: &dyn Wire) -> Result<Fingerprint, String> {
    let r = Fingerprint::request(NEXT_ID.fetch_add(1, Ordering::Relaxed));
    let a = w.exchange(&r, Duration::from_secs(2))?;
    if a[1] != status::OK {
        return Err(format!("board: {}", status_name(a[1])));
    }
    Fingerprint::decode(&a).map_err(|e| format!("bad answer: {e:?}"))
}

const fn origin_name(o: u8) -> &'static str {
    if o == origin::BOARD { "board" } else { "host" }
}

/// Run a command; what to print.
pub fn run(w: &dyn Wire, cmd: &Cmd) -> Result<String, String> {
    let layout = Layout::lyk();
    let one = |o: u8, origin: u8, outline: &[u32], text: &str| -> Result<String, String> {
        let start = Instant::now();
        let r = write(
            w,
            &[Change {
                op: o,
                origin,
                outline,
                text,
            }],
        )?;
        Ok(format!(
            "{} {}: seq {} ({} changed, {} bytes free, {:.1} ms)\n",
            match o {
                op::PUT => "put",
                op::DELETE => "deleted",
                _ => "reverted",
            },
            layout.render_strokes(outline),
            r.seq,
            r.applied,
            r.free,
            start.elapsed().as_secs_f64() * 1000.0
        ))
    };
    let from = |b: bool| if b { origin::BOARD } else { origin::HOST };
    match cmd {
        Cmd::Put {
            outline,
            text,
            board,
        } => one(op::PUT, from(*board), outline, text),
        Cmd::Delete { outline, board } => one(op::DELETE, from(*board), outline, ""),
        Cmd::Revert { outline } => one(op::REVERT, origin::HOST, outline, ""),
        Cmd::Get { outline } => {
            let (p, o, seq, text) = get(w, outline)?;
            let name = layout.render_strokes(outline);
            Ok(match p {
                place::OVERLAY_PUT => {
                    format!(
                        "{name}: {text:?} (overlay, {}, seq {seq})\n",
                        origin_name(o)
                    )
                }
                place::OVERLAY_DELETE => {
                    format!("{name}: deleted (overlay, {}, seq {seq})\n", origin_name(o))
                }
                place::MAIN => format!("{name}: {text:?} (packed dictionary)\n"),
                _ => format!("{name}: no translation\n"),
            })
        }
        Cmd::List { after, filter } => {
            let entries = list(w, *after, *filter)?;
            let mut s = String::new();
            for e in &entries {
                let what = if e.op == op::PUT {
                    format!("{:?}", e.text)
                } else {
                    "(deleted)".to_string()
                };
                let _ = writeln!(
                    s,
                    "{:>6}  {:<5}  {:<20} {what}",
                    e.seq,
                    origin_name(e.origin),
                    layout.render_strokes(&e.outline)
                );
            }
            let _ = writeln!(s, "{} entries", entries.len());
            Ok(s)
        }
        Cmd::Status => {
            let s = status(w)?;
            if s.flags & wire::status_flags::REGION == 0 {
                return Ok("overlay: none (the brain's flash has no overlay region)\n".into());
            }
            Ok(format!(
                "overlay: {} puts, {} deletes, seq {}, generation {}, {} bytes used, {} free{}\n\
                 board-origin newest: seq {}\n\
                 packed dictionary: version {}, CRC {:#010x}, {} bytes, {} entries{}\n",
                s.puts,
                s.deletes,
                s.seq,
                s.generation,
                s.used,
                s.free,
                if s.flags & wire::status_flags::REPAIRED != 0 {
                    " (a torn write was repaired at boot)"
                } else {
                    ""
                },
                s.board_high,
                s.main_version,
                s.main_crc,
                s.main_len,
                s.main_entries,
                if s.flags & wire::status_flags::MAIN_LOADED == 0 {
                    " (none loaded)"
                } else {
                    ""
                }
            ))
        }
        Cmd::Clear { if_seq } => Ok(format!("overlay cleared: seq {}\n", clear(w, *if_seq)?)),
        Cmd::Fingerprint => {
            let f = fingerprint(w)?;
            Ok(if f.stored {
                format!(
                    "settings fingerprint {:#010x} (stored image {})\n",
                    f.crc, f.image_seq
                )
            } else {
                "settings: nothing stored (defaults)\n".into()
            })
        }
    }
}
