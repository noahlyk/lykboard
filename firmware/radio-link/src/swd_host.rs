//! The PC side of the SWD service (`lykboard-calib radio swd-flash | swd-recover`), without the USB.
//!
//! It talks to a [`Link`] (one 64-byte report out, one back) and is tested against the F723's `swd_service::Service`
//! and the nRF52840 model through a link that loses reports.
//!
//! Streaming: an image goes out in [`CHUNK`]-byte writes, [`WINDOW_CHUNKS`] of them back to back, and the answer
//! to the last of a window says where the chip's next byte goes (`Answer::next`): the window is acknowledged when
//! that is the end of the window. A report that is lost (no answer) is sent again; the service ignores a chunk it
//! already has, so a lost answer costs one report, not a second write of a flash word. An answer that says the
//! service stands somewhere else (`BAD_OFFSET`) moves the sender there: a dropped window is resumed, not restarted.

use crate::swd_nrf::{APPROTECT_HW_DISABLED, addr::UICR_APPROTECT, needs_hw_disable};
use crate::swd_service::{Answer, CHUNK, Mode, Request, SERVICE_VERSION, WireInfo, code, op};
use crate::vendor::result;

/// Chunks sent before the position is checked.
pub const WINDOW_CHUNKS: usize = 4;
/// Sends of one report before the link counts as lost.
pub const CALL_TRIES: u8 = 6;
/// Polls of the erase (20 ms apart): 400 is 8 s, the chip needs about 0.3 s.
pub const ERASE_POLLS: u32 = 400;
/// Tries at `Enter` while it waits for the hand (500 ms apart).
pub const HAND_TRIES: u32 = 60;
/// Resynchronisations of one segment before giving up.
pub const RESYNC_TRIES: u32 = 40;

/// No answer to a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lost;

pub trait Link {
    /// Sends the report and waits for its answer.
    fn call(&mut self, r: &Request) -> Result<Answer, Lost>;
    /// Wait this long (the tool sleeps; a test advances its clock).
    fn pause(&mut self, ms: u32);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostError {
    /// No answer, `CALL_TRIES` times.
    Lost,
    /// The firmware has no SWD service (an older build, or a wired one).
    NotSupported,
    /// The firmware's service speaks another version.
    Version(u8),
    /// Nobody held `Fn+Space` for 30 s.
    NoHand,
    /// The module or the chip refused or failed.
    Refused { op: u8, code: u8, detail: u32 },
    /// Read-back differs.
    Mismatch { addr: u32, want: u32, got: u32 },
    /// The sender could not get the chip to take a segment (too many resyncs).
    Stuck { addr: u32 },
    /// An image the service could not take (not whole words, outside flash and UICR).
    BadImage,
}

/// One block of the plan.
#[derive(Clone, Copy, Debug)]
pub struct Segment<'a> {
    pub addr: u32,
    pub data: &'a [u8],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Progress {
    Entered { khz: u16 },
    Connected(WireInfo),
    Erasing { polls: u32 },
    Writing { done: u32, total: u32 },
    Verifying { done: u32, total: u32 },
    Running,
    Exited,
}

/// What a run did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub info: Option<WireInfo>,
    pub bytes: u32,
    /// Reports sent again after a lost answer, and windows that had to be resynchronised.
    pub resends: u32,
    pub resyncs: u32,
    /// SWCLK cycles the F723 spent (low 32 bits of the service's own count).
    pub clocks: u32,
}

/// What to do for `swd-flash`.
#[derive(Clone, Copy, Debug)]
pub struct Plan<'a> {
    pub khz: u16,
    /// Flash segments in ascending order, then UICR words.
    pub segments: &'a [Segment<'a>],
    /// 0 AIRCR, 1 CTRL-AP, 2 nRESET pin.
    pub run_how: u8,
}

/// Plain words for the codes the tool shows. The advice is what to check first.
pub const fn explain(c: u8) -> &'static str {
    match c {
        code::NOT_IN_SERVICE => {
            "the service is not running (it ended by itself, or Enter was never accepted)"
        }
        code::NOT_ARMED => "this session is read-only (--dry-run); start a normal one",
        code::BAD_ARGUMENT => "bad argument",
        code::NO_TARGET => {
            "no answer from the module on SWD: is the keyboard powered (USB cable or cell + switch), is U800 soldered, are the SWD nets (PD3, PD4) intact? The module's 3V3 is the same rail as the F723's"
        }
        code::LINE => {
            "errors on the SWD line (noise, a bad joint on SWDIO or SWCLK, or a clock rate too high: try --khz 250)"
        }
        code::NOT_NRF => "the debug port is not an nRF52840's: wrong chip or wrong wiring",
        code::LOCKED => {
            "the chip is locked (APPROTECT); `swd-flash` and `swd-recover` erase it first"
        }
        code::STILL_LOCKED => {
            "still locked after the full erase: power-cycle the keyboard and run swd-recover again"
        }
        code::WRONG_PART => "FICR says it is not an nRF52840",
        code::FLASH_SIZE => "FICR flash size is not 1024 KB",
        code::NVMC => "the flash controller did not finish a write",
        code::ERASE_TIMEOUT => "the full erase did not finish in time",
        code::NEEDS_ERASE => "a flash word needs an erase before it can take this value",
        code::RANGE => "address outside flash, UICR or FICR",
        code::BAD_OFFSET => "the chip is not at the byte the sender expected",
        code::NOT_ERASED => "write before an erase in this session",
        code::TIMED_OUT => "the session ended after 60 s without a request; run the command again",
        code::NO_SEGMENT => "write before a segment was set",
        code::NO_CTRL_AP => "no nRF CTRL-AP on AP 1: is this an nRF52840?",
        code::VERIFY => "the chip's own check failed",
        _ => "unknown code",
    }
}

const fn sanity(a: &Answer, r: &Request) -> bool {
    a.op == r.op()
}

/// One report, sent again when it gets no answer (or one for another op). Maps the answers that mean "not here".
pub fn call<L: Link>(l: &mut L, r: &Request, rep: &mut Report) -> Result<Answer, HostError> {
    for attempt in 0..CALL_TRIES {
        if attempt > 0 {
            rep.resends += 1;
        }
        let Ok(a) = l.call(r) else { continue };
        // an older wireless build answers BAD_ARGUMENT (1), a wired one the protocol's UnknownCommand (also 1): in
        // both the other bytes are not ours, so this is looked at first
        if a.result == result::BAD_ARGUMENT {
            return Err(HostError::NotSupported);
        }
        if !sanity(&a, r) {
            continue;
        }
        if a.result == result::NEEDS_HAND {
            return Ok(a);
        }
        if a.code != code::OK {
            return Err(HostError::Refused {
                op: a.op,
                code: a.code,
                detail: a.detail,
            });
        }
        return Ok(a);
    }
    Err(HostError::Lost)
}

fn exit_quietly<L: Link>(l: &mut L) {
    let mut rep = Report::default();
    let _ = call(l, &Request::Exit, &mut rep);
}

/// Starts a session, waiting for the hand (`wait` is called once per second-ish while it is not there).
pub fn enter<L: Link>(
    l: &mut L,
    armed: bool,
    khz: u16,
    rep: &mut Report,
    wait: &mut dyn FnMut(),
) -> Result<Answer, HostError> {
    let mut asked = false;
    for _ in 0..HAND_TRIES {
        let a = call(l, &Request::Enter { armed, khz }, rep)?;
        if a.result != result::NEEDS_HAND {
            if a.body[8] != SERVICE_VERSION {
                return Err(HostError::Version(a.body[8]));
            }
            return Ok(a);
        }
        if !asked {
            asked = true;
        }
        wait();
        l.pause(500);
    }
    Err(HostError::NoHand)
}

/// Connects and reads: the first thing to run on a real board. Ends the session.
pub fn dry_run<L: Link>(
    l: &mut L,
    khz: u16,
    say: &mut dyn FnMut(Progress),
    wait: &mut dyn FnMut(),
) -> Result<(WireInfo, [u32; 2], Report), HostError> {
    let mut rep = Report::default();
    let r = (|| {
        enter(l, false, khz, &mut rep, wait)?;
        say(Progress::Entered { khz });
        let info = call(l, &Request::Connect, &mut rep)?.info();
        say(Progress::Connected(info));
        // UICR.PSELRESET[0..1] (what the first flash is meant to set), only when the chip is open
        let uicr = if info.locked {
            [0xFFFF_FFFF; 2]
        } else {
            let a = call(
                l,
                &Request::Read {
                    addr: crate::swd_nrf::addr::UICR_PSELRESET0,
                    words: 2,
                },
                &mut rep,
            )?;
            let d = a.data(2);
            [
                u32::from_le_bytes([d[0], d[1], d[2], d[3]]),
                u32::from_le_bytes([d[4], d[5], d[6], d[7]]),
            ]
        };
        let st = call(l, &Request::Status, &mut rep)?;
        rep.clocks = st.clocks();
        rep.info = Some(info);
        Ok((info, uicr))
    })();
    exit_quietly(l);
    say(Progress::Exited);
    r.map(|(i, u)| (i, u, rep))
}

fn erase<L: Link>(
    l: &mut L,
    rep: &mut Report,
    say: &mut dyn FnMut(Progress),
) -> Result<WireInfo, HostError> {
    call(l, &Request::EraseStart, rep)?;
    for polls in 0..ERASE_POLLS {
        let i = call(l, &Request::ErasePoll, rep)?.info();
        if !i.busy {
            return Ok(i);
        }
        say(Progress::Erasing { polls });
        l.pause(20);
    }
    Err(HostError::Refused {
        op: op::ERASE_POLL,
        code: code::ERASE_TIMEOUT,
        detail: 0,
    })
}

/// `swd-recover`: the full erase of a locked or unknown chip, nothing written. Ends the session.
pub fn recover<L: Link>(
    l: &mut L,
    khz: u16,
    say: &mut dyn FnMut(Progress),
    wait: &mut dyn FnMut(),
) -> Result<(WireInfo, Report), HostError> {
    let mut rep = Report::default();
    let r = (|| {
        enter(l, true, khz, &mut rep, wait)?;
        say(Progress::Entered { khz });
        let before = call(l, &Request::Connect, &mut rep)?.info();
        say(Progress::Connected(before));
        let after = erase(l, &mut rep, say)?;
        rep.info = Some(after);
        Ok(after)
    })();
    exit_quietly(l);
    say(Progress::Exited);
    r.map(|i| (i, rep))
}

fn write_segment<L: Link>(
    l: &mut L,
    seg: &Segment<'_>,
    done_before: u32,
    total: u32,
    rep: &mut Report,
    say: &mut dyn FnMut(Progress),
) -> Result<(), HostError> {
    let len = seg.data.len();
    if len == 0 || !len.is_multiple_of(4) || !seg.addr.is_multiple_of(4) {
        return Err(HostError::BadImage);
    }
    call(l, &Request::Segment { addr: seg.addr }, rep)?;
    let mut pos = 0usize;
    let mut resyncs = 0;
    while pos < len {
        let mut sent = pos;
        let mut anomaly = false;
        for _ in 0..WINDOW_CHUNKS {
            if sent >= len {
                break;
            }
            let n = CHUNK.min(len - sent);
            let req = Request::write(seg.addr + sent as u32, &seg.data[sent..sent + n])
                .ok_or(HostError::BadImage)?;
            match call(l, &req, rep) {
                Ok(a) if a.next() == seg.addr + (sent + n) as u32 => sent += n,
                Ok(_) | Err(HostError::Lost) => {
                    anomaly = true;
                    break;
                }
                Err(HostError::Refused {
                    code: code::BAD_OFFSET,
                    ..
                }) => {
                    anomaly = true;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        if anomaly {
            // where is the chip? (a lost window, a restarted service, a stale answer)
            rep.resyncs += 1;
            resyncs += 1;
            if resyncs > RESYNC_TRIES {
                return Err(HostError::Stuck {
                    addr: seg.addr + pos as u32,
                });
            }
            let st = match call(l, &Request::Status, rep) {
                Ok(st) => st,
                Err(HostError::Lost) => {
                    l.pause(50);
                    continue;
                }
                Err(e) => return Err(e),
            };
            let next = st.next();
            if next < seg.addr || next > seg.addr + len as u32 || !next.is_multiple_of(4) {
                // the service forgot the segment: start it again from the byte it has
                call(
                    l,
                    &Request::Segment {
                        addr: seg.addr + pos as u32,
                    },
                    rep,
                )?;
            } else {
                pos = (next - seg.addr) as usize;
            }
            continue;
        }
        pos = sent;
        say(Progress::Writing {
            done: done_before + pos as u32,
            total,
        });
    }
    rep.bytes += len as u32;
    Ok(())
}

fn verify_segment<L: Link>(
    l: &mut L,
    seg: &Segment<'_>,
    done_before: u32,
    total: u32,
    rep: &mut Report,
    say: &mut dyn FnMut(Progress),
) -> Result<(), HostError> {
    let mut pos = 0usize;
    while pos < seg.data.len() {
        let n = CHUNK.min(seg.data.len() - pos);
        let a = call(
            l,
            &Request::Read {
                addr: seg.addr + pos as u32,
                words: (n / 4) as u8,
            },
            rep,
        )?;
        let got = a.data((n / 4) as u8);
        for (i, (w, g)) in seg.data[pos..pos + n]
            .chunks(4)
            .zip(got.chunks(4))
            .enumerate()
        {
            if w != g {
                return Err(HostError::Mismatch {
                    addr: seg.addr + (pos + 4 * i) as u32,
                    want: u32::from_le_bytes([w[0], w[1], w[2], w[3]]),
                    got: u32::from_le_bytes([g[0], g[1], g[2], g[3]]),
                });
            }
        }
        pos += n;
        say(Progress::Verifying {
            done: done_before + pos as u32,
            total,
        });
    }
    Ok(())
}

/// `swd-flash`: enter (armed), connect, full erase, write every segment, read every byte back, reset the module so
/// that it runs, leave. Any error ends the session first.
pub fn flash<L: Link>(
    l: &mut L,
    plan: &Plan<'_>,
    say: &mut dyn FnMut(Progress),
    wait: &mut dyn FnMut(),
) -> Result<Report, HostError> {
    let mut rep = Report::default();
    let r = (|| {
        let total: u32 = plan.segments.iter().map(|s| s.data.len() as u32).sum();
        enter(l, true, plan.khz, &mut rep, wait)?;
        say(Progress::Entered { khz: plan.khz });
        let before = call(l, &Request::Connect, &mut rep)?.info();
        say(Progress::Connected(before));
        let after = erase(l, &mut rep, say)?;
        rep.info = Some(after);
        // newer silicon: keep the access port open across resets (written like any other UICR word)
        let hw_disable = APPROTECT_HW_DISABLED.to_le_bytes();
        let extra = Segment {
            addr: UICR_APPROTECT,
            data: &hw_disable,
        };
        let needs = needs_hw_disable(after.variant)
            && !plan
                .segments
                .iter()
                .any(|s| s.addr <= UICR_APPROTECT && UICR_APPROTECT < s.addr + s.data.len() as u32);
        let total = total + if needs { 4 } else { 0 };
        let mut done = 0;
        for s in plan.segments.iter().chain(needs.then_some(&extra)) {
            write_segment(l, s, done, total, &mut rep, say)?;
            done += s.data.len() as u32;
        }
        let mut done = 0;
        for s in plan.segments.iter().chain(needs.then_some(&extra)) {
            verify_segment(l, s, done, total, &mut rep, say)?;
            done += s.data.len() as u32;
        }
        say(Progress::Running);
        call(l, &Request::Run { how: plan.run_how }, &mut rep)?;
        let st = call(l, &Request::Status, &mut rep)?;
        rep.clocks = st.clocks();
        Ok(())
    })();
    exit_quietly(l);
    say(Progress::Exited);
    r.map(|()| rep)
}

/// The mode a session is in, from an answer (for the tool's messages).
pub const fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::Off => "off",
        Mode::ReadOnly => "read-only",
        Mode::Armed => "armed",
    }
}
