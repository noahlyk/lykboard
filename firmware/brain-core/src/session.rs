//! What the brain does with each frame the F723 clocks in: the loop of `brain/src/main.rs` without the chip, so the
//! host tests (and the board simulation in `lykboard-calib`) run the same code the brain does.
//!
//! The glue owns the hardware and the engine's data; each pass of its loop is
//! `session.link.next_frame(..)` (the frame to arm), the transfer (with [`Session::service`] called while it
//! waits), then [`Session::on_frame`] with what came in, and a restart when [`Session::reboot_due`].
//!
//! - **Strokes are never dropped while an update runs.** An image update does not touch what the engine reads: strokes
//!   are answered as ever. A lexicon update pauses the solver (the dictionary still answers) while it runs. It
//!   writes the bank not in use (`crate::partitions::Home`): cut off half way, the old lexicon is whole and the solver
//!   reads it again. Only one too long for a bank is written in place, and then the solver stays paused from its
//!   first chunk until the restart (an erased lexicon lies under the mapping). A dictionary update
//!   leaves nothing to translate with: the stroke is typed as its keys, like a brain without a dictionary.
//! - **An update never outlives its use**: a failed chunk, an abort, a new hello and a F723 that went silent
//!   ([`LINK_SILENT_MS`]) all end it.
//! - **The commit's CRC pass is done in pieces** ([`VERIFY_BYTES`] per [`Session::service`]), so the link goes on
//!   (heartbeats, the F723's resends acknowledged) while up to 37.7 MB are read back. Its ack comes when the pass
//!   ends.
//! - **A stroke the solver needs long for is answered after its ack.** Its first reading has
//!   [`crate::steno::SOLVER_BUDGET_US`]; one that runs out is taken back untyped ([`Brain::reading_slow`]), every frame
//!   says the brain is busy (`flags::BUSY`: the F723 waits patiently) and the glue reads it on in slices of
//!   [`crate::steno::SOLVER_SLICE_US`] in [`Session::work`], between transfers: the link is served after every slice.
//! - **Dictionary overlay requests** (tag-team 0x88-0x8C, relayed whole) are answered at once from the overlay
//!   ([`crate::overlay`]); a change is read by the next stroke. They work during an update too (other flash).
//! - **The restart after a committed update waits** until that ack (and everything else queued) has been delivered,
//!   or [`REBOOT_GRACE_MS`] has passed ([`Session::reboot_due`]).

use crate::link::{BrainLink, In, Out};
use crate::overlay::Via;
use crate::phases::Holds;
use crate::steno::Brain;
use crate::update::{Flash, Updater, Verify};
use steno_protocol::link::{BrainState, FRAME_LEN, Part, ack};

/// The F723 not heard for this long: an update in progress is dropped (it sends a heartbeat every 100 ms).
pub const LINK_SILENT_MS: u32 = 3_000;
/// After a successful commit the brain restarts once everything queued is delivered, or after this long.
pub const REBOOT_GRACE_MS: u32 = 1_000;
/// Bytes of a commit's CRC pass read per [`Session::service`] call (about a millisecond of flash).
pub const VERIFY_BYTES: u32 = 16 << 10;
/// A new longest hold-up of the brain's loop from this many ms on is reported in a status at once
/// ([`Session::held_up`]).
pub const HELD_UP_REPORT_MS: u32 = 100;

/// The least time between two sectors of the overlay's spare bank erased in the background ([`Session::tidy`]).
pub const TIDY_EVERY_MS: u32 = 500;

/// What the brain knows about itself, for its hello reply.
#[derive(Clone, Copy, Debug)]
pub struct Identity<'a> {
    pub caps: u32,
    pub slot: u8,
    pub blob_id: u64,
    pub dict_version: u32,
    pub fw: &'a str,
    /// A dictionary is loaded (else the state is `NoDictionary`)
    pub have_dict: bool,
}

/// The brain's link and update state.
#[derive(Default)]
pub struct Session {
    pub link: BrainLink,
    pub updater: Updater,
    /// The commit whose CRC pass is running: the frame to acknowledge when it ends
    commit_seq: Option<u16>,
    /// A commit went through: restart once its ack is out (since when)
    reboot_since: Option<u32>,
    /// A lexicon update wrote (or erased) the lexicon in use (in place: `Flash::in_place`): the solver stays paused
    /// until the restart opens what is there, even when the update failed or was given up. One that goes to the
    /// other bank pauses the solver only while it runs
    lexicon_rewritten: bool,
    /// The longest the glue's loop was held up since the start, in ms (the status's `detail`)
    longest_ms: u32,
    /// The same by what held it ([`Holds`]), and what the last frame's handling was mostly ([`Self::frame_cause`])
    holds: Holds,
    frame_cause: u8,
    /// When the overlay's spare bank last had a sector erased ([`Self::tidy`])
    tidied_ms: u32,
    /// The last strokes read, (bits, the F723's time): one the F723 sends again after it lost the brain is not read
    /// twice
    recent: [(u32, u32); RECENT],
    recent_at: usize,
    /// The F723 reads a first-up answer's rule (`link::hello::FIRST_UP_RULE` in its Hello)
    first_up_rule: bool,
}

/// Strokes remembered against a replay ([`Session::on_frame`]): more than the F723 can have in flight and queued
/// behind a lost brain that it had sent already (one).
const RECENT: usize = 8;

/// What handling `message` is as a cause of a hold-up of the loop ([`Holds`]); `owed`: a go at a stroke that was
/// owed came first.
const fn cause_of(message: &In<'_>, owed: bool) -> u8 {
    match message {
        In::Stroke { .. } | In::KeyUp { .. } | In::RaceAnswer { .. } => Holds::STROKE,
        In::DictRequest { .. } => Holds::OVERLAY,
        In::PartBegin { .. }
        | In::PartChunk { .. }
        | In::PartCommit { .. }
        | In::PartAbort { .. } => Holds::UPDATE,
        _ if owed => Holds::WORK,
        In::Hello { .. } => Holds::HELLO,
        In::Keys { .. } => Holds::KEYS,
        In::ResetContext | In::Host { .. } | In::Options { .. } => Holds::SETUP,
        In::None | In::OffloadAnswer { .. } => Holds::IDLE,
    }
}

/// Whether a frame brings something that must be read after what is still owed (a stroke, keys typed by hand, a
/// setting): not a first-up question, whose answer is one entry of the dictionary whatever is still being read, nor
/// a frame with nothing in it.
fn brings(frame: &[u8; FRAME_LEN]) -> bool {
    use steno_protocol::link::Message;
    !matches!(
        steno_protocol::link::decode(frame),
        Ok((
            _,
            Message::KeyUp { .. } | Message::Heartbeat { .. } | Message::Idle
        ))
    )
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    /// The lexicon's partition has been written since the start: the solver is paused until the restart.
    pub const fn lexicon_rewritten(&self) -> bool {
        self.lexicon_rewritten
    }

    /// A committed update waits for its ack to go out, then a restart.
    pub const fn rebooting(&self) -> bool {
        self.reboot_since.is_some()
    }

    /// Whether the brain restarts now: its last ack is delivered, or the grace time is over.
    pub fn reboot_due(&self, now: u32) -> bool {
        self.reboot_since
            .is_some_and(|t| self.link.pending() == 0 || now.wrapping_sub(t) >= REBOOT_GRACE_MS)
    }

    const fn state(&self, id: &Identity<'_>) -> BrainState {
        if self.updater.busy() {
            BrainState::Updating
        } else if id.have_dict {
            BrainState::Ready
        } else {
            BrainState::NoDictionary
        }
    }

    fn status(&mut self, id: &Identity<'_>, now: u32) {
        let state = self.state(id);
        self.link.send(Out::Status {
            state,
            slot: id.slot,
            detail: u16::try_from(self.longest_ms).unwrap_or(u16::MAX),
            uptime_ms: now,
        });
    }

    /// What the last frame's handling ([`Self::on_frame`]) was, as a cause of a hold-up ([`Holds::STROKE`] ...).
    pub const fn frame_cause(&self) -> u8 {
        self.frame_cause
    }

    /// The longest hold-ups by cause.
    pub const fn holds(&self) -> &Holds {
        &self.holds
    }

    /// The glue's loop could not serve the link for `ms` because of `cause` ([`Holds::STROKE`] ...: a go at a
    /// stroke, a flash erase): kept when it is the longest yet, and reported at once from [`HELD_UP_REPORT_MS`].
    pub fn held_up(&mut self, ms: u32, cause: u8, id: &Identity<'_>, now: u32) {
        self.holds.record(cause, ms, now);
        if ms > self.longest_ms {
            self.longest_ms = ms;
            if ms >= HELD_UP_REPORT_MS {
                self.status(id, now);
            }
        }
    }

    /// The longest hold-up of the glue's loop since the start, in ms.
    pub const fn longest_held_up(&self) -> u32 {
        self.longest_ms
    }

    /// Between transfers (the glue calls it while it waits for the F723 to clock): the next piece of a commit's CRC
    /// pass, and a F723 gone silent ends an update.
    pub fn service<F: Flash>(&mut self, flash: &mut F, id: &Identity<'_>, now: u32) {
        if self.updater.busy() && now.wrapping_sub(self.link.last_heard_ms) >= LINK_SILENT_MS {
            self.updater.reset();
            self.commit_seq = None;
            self.status(id, now);
            return;
        }
        if !self.updater.verifying() {
            return;
        }
        if let Verify::Done(code) = self.updater.verify_step(flash, VERIFY_BYTES) {
            if let Some(seq) = self.commit_seq.take() {
                self.link.send(Out::Ack { of_seq: seq, code });
                // A new dictionary or lexicon is opened at the next boot (the partition was rewritten under the
                // running engine) and an image is the next boot slot: restart, once the ack is out
                if code == ack::OK {
                    self.reboot_since = Some(now);
                }
            }
            self.status(id, now);
        }
    }

    /// Between transfers, with nothing else to do: one sector of the dictionary overlay's spare bank erased, at
    /// most one every [`TIDY_EVERY_MS`] (an erase is some 50 ms in which nothing serves the link). True when a
    /// sector was erased.
    pub fn tidy<F: Flash>(&mut self, brain: &mut Brain<'_>, flash: &mut F, now: u32) -> bool {
        if self.updater.busy() || now.wrapping_sub(self.tidied_ms) < TIDY_EVERY_MS {
            return false;
        }
        if !brain.tidy_overlay(&mut Via(flash)) {
            return false;
        }
        self.tidied_ms = now;
        true
    }

    /// A stroke the solver needs long for ([`Brain::reading_slow`]): read it now. The glue calls this once the next frame
    /// (with the stroke's ack and `flags::BUSY`) is armed, so the F723 has the ack while the brain reads; [`Self::on_frame`]
    /// calls it first too, so nothing is ever read out of order.
    pub fn work(&mut self, brain: &mut Brain<'_>, now: u32) {
        brain.read_slow(&mut self.link, now);
        self.link.set_busy(brain.busy());
        self.link.set_text_entry(brain.text_entry());
        self.link.set_window(brain.prompt().is_some());
    }

    /// A first-up question: the answer (and the entry's rule, for an F723 that reads it), and the chord is read ahead
    /// when it is not sent now.
    fn key_up(&mut self, brain: &mut Brain<'_>, stroke: u32, released: u32) {
        let reads = self.updater.part() != Some(Part::Dict);
        let send = reads && brain.sends_early(released, stroke);
        let rule = if reads && self.first_up_rule {
            brain.first_up(stroke)
        } else {
            steno_protocol::link::FirstUp::Unknown
        };
        self.link.send(Out::SendEarly { stroke, send, rule });
        // The chord's keys are coming up: read it on the time until the last one is (unless it is sent now)
        if reads && !send {
            brain.set_solver_paused(
                self.updater.part() == Some(Part::Lexicon) || self.lexicon_rewritten,
            );
            brain.read_ahead(stroke);
            brain.chord_ends(&mut self.link);
        }
    }

    /// The F723's Hello: a new session. An update of the old one is over (its host is gone or starting again).
    fn hello(&mut self, brain: &mut Brain<'_>, id: &Identity<'_>, caps: u32, now: u32) {
        self.first_up_rule = caps & steno_protocol::link::hello::FIRST_UP_RULE != 0;
        self.updater.reset();
        self.commit_seq = None;
        let reply = Out::HelloReply {
            caps: id.caps,
            slot: id.slot,
            blob_id: id.blob_id,
            dict_version: id.dict_version,
            fw: id.fw.into(),
        };
        if caps & steno_protocol::link::hello::RESUME != 0 {
            // The F723 lost the brain, not its text: the text and modes stay, as keymux's would through a keyboard's
            // hiccup, and what never reached it goes after the reply (the Hello's ack took off what did). Strokes held
            // or being read slowly are answered as ever
            self.link.reply_first(reply);
        } else {
            // The F723 started: a fresh start
            self.link.clear();
            brain.restart();
            self.link.send(reply);
        }
        self.status(id, now);
    }

    /// A stroke from the F723, read once.
    fn stroke(
        &mut self,
        brain: &mut Brain<'_>,
        seq: u16,
        bits: u32,
        repeat: u8,
        time_ms: u32,
        now: u32,
    ) {
        self.recent[self.recent_at] = (bits, time_ms);
        self.recent_at = (self.recent_at + 1) % RECENT;
        match self.updater.part() {
            // The dictionary's partition is being rewritten: it is not read
            Some(Part::Dict) => brain.stroke_unavailable(&mut self.link, seq, bits),
            part => {
                brain.set_solver_paused(part == Some(Part::Lexicon) || self.lexicon_rewritten);
                brain.stroke(&mut self.link, seq, bits, repeat, now);
            }
        }
    }

    /// An entry the board's own add window made (`crate::prompt`) goes into the overlay.
    fn save<F: Flash>(&mut self, brain: &mut Brain<'_>, flash: &mut F, now: u32) {
        let Some((strokes, text)) = brain.take_save() else {
            return;
        };
        self.frame_cause = Holds::OVERLAY;
        if brain
            .board_put(&mut Via(flash), &strokes, Some(&text), now)
            .is_err()
        {
            brain.save_failed(&mut self.link);
        }
    }

    /// A frame clocked in from the F723 at `now` ms.
    pub fn on_frame<F: Flash>(
        &mut self,
        brain: &mut Brain<'_>,
        flash: &mut F,
        id: &Identity<'_>,
        now: u32,
        frame: &[u8; FRAME_LEN],
    ) {
        // For the status's pages
        brain.longest_loop_ms = self.longest_ms;
        brain.holds = self.holds;
        // What this frame's handling is, should it hold the loop up: a go at a stroke that was owed comes first
        let owed = brain.busy();
        // A stroke waiting to be read again comes before what this frame brings. Only an answer that is owed: a
        // stroke read ahead is the wait loop's work, between transfers. A go at it here and then the stroke itself,
        // which this frame may well bring, were two goes with the link not served between them (174 ms seen on the
        // board, the longest single go 92 ms)
        // Not while keymux's race answer may come any moment: a slice here is read with no frame armed, and the
        // answer the F723 clocks meanwhile would be lost (sent again only after the F723's patient 100 ms). The wait
        // loop reads the slice instead, armed
        // Nor before a first-up question: its answer is one entry of the dictionary, whatever is still being read,
        // and the keys of the F723's chord wait for it. Nor before a frame that brings nothing (a heartbeat, the
        // ack of the answer): there is nothing to keep in order, and the F723 may be asking for its next frame (the
        // stroke that answer sent) while the slice ran. The wait loop reads the slice, armed
        if brain.busy() && !brain.awaits_keymux(now) && brings(frame) {
            self.work(brain, now);
        }
        // Race questions keymux did not answer in time are counted (nothing waits for them)
        brain.poll(&mut self.link, now);
        let busy = self.updater.busy();
        let message = self.link.on_frame(now, frame);
        self.frame_cause = cause_of(&message, owed);
        match message {
            // The hold-and-wait offload's answer (no brain asks for it any more) is nothing to do either
            In::None | In::OffloadAnswer { .. } => {}
            In::Hello { caps, .. } => self.hello(brain, id, caps, now),
            // Sent again after a Hello though the brain had read it (its ack was lost): read once
            In::Stroke { time_ms, bits, .. }
                if time_ms != 0 && self.recent.contains(&(bits, time_ms)) => {}
            In::Stroke {
                seq,
                bits,
                repeat,
                time_ms,
            } => self.stroke(brain, seq, bits, repeat, time_ms, now),
            In::Keys { text } => {
                brain.keys(&mut self.link, core::str::from_utf8(text).unwrap_or(""));
            }
            In::KeyUp { stroke, released } => self.key_up(brain, stroke, released),
            In::ResetContext => brain.reset(),
            // What keymux agreed to: the solver's questions are raced while it reads them too
            In::Host { caps } => brain.set_host(&mut self.link, caps, now),
            In::Options {
                spaces_after,
                start_attached,
                start_capitalized,
            } => brain.set_options(spaces_after, start_attached, start_capitalized),
            In::PartBegin {
                seq,
                part,
                size,
                crc,
                version,
            } => {
                self.commit_seq = None;
                let code = self.updater.begin(flash, part, size, crc, version);
                if code == ack::OK && part == Part::Dict {
                    // Nothing held for keymux may be translated from the old dictionary any more
                    brain.reset();
                }
                self.link.send(Out::Ack { of_seq: seq, code });
            }
            In::PartChunk {
                seq,
                part,
                offset,
                data,
            } => {
                // Written over the lexicon in use (one too long for a bank): gone from the first erase on. In
                // the other bank, the one in use stays whole whatever becomes of the update
                if part == Part::Lexicon
                    && self.updater.part() == Some(Part::Lexicon)
                    && flash.in_place(Part::Lexicon)
                {
                    self.lexicon_rewritten = true;
                }
                let code = self.updater.chunk(flash, part, offset, data);
                self.link.send(Out::Ack { of_seq: seq, code });
            }
            In::PartCommit { seq, part } => match self.updater.commit_begin(part) {
                // Refused: the ack says so now
                Some(code) => self.link.send(Out::Ack { of_seq: seq, code }),
                // The CRC pass runs between transfers (`service`); its ack comes at the end
                None => self.commit_seq = Some(seq),
            },
            In::PartAbort { seq, part } => {
                let code = self.updater.abort(part);
                if !self.updater.busy() {
                    self.commit_seq = None;
                }
                self.link.send(Out::Ack { of_seq: seq, code });
            }
            In::RaceAnswer {
                id,
                blob_id,
                reading,
            } => brain.race_answer(&mut self.link, id, blob_id, reading, now),
            In::DictRequest { report } => {
                let report = brain.dict_request(&mut Via(flash), report, now);
                self.link.send(Out::DictReply { report });
            }
        }
        self.save(brain, flash, now);
        if busy != self.updater.busy() {
            self.status(id, now);
        }
        self.link.set_busy(brain.busy());
        self.link.set_text_entry(brain.text_entry());
        self.link.set_window(brain.prompt().is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::{Holds, In, cause_of};

    #[test]
    fn every_frame_has_a_cause_of_its_own_for_a_hold_up() {
        let hello = In::Hello { caps: 0, fw: &[] };
        let keys = In::Keys { text: b"a" };
        let stroke = In::Stroke {
            seq: 1,
            bits: 2,
            repeat: 0,
            time_ms: 3,
        };
        // What the engine page called "anything else", told apart
        assert_eq!(cause_of(&hello, false), Holds::HELLO);
        assert_eq!(cause_of(&keys, false), Holds::KEYS);
        assert_eq!(cause_of(&In::ResetContext, false), Holds::SETUP);
        assert_eq!(cause_of(&In::Host { caps: 0 }, false), Holds::SETUP);
        assert_eq!(cause_of(&In::None, false), Holds::IDLE);
        // A go at a stroke that was owed came first: that is the work
        assert_eq!(cause_of(&hello, true), Holds::WORK);
        assert_eq!(cause_of(&In::None, true), Holds::WORK);
        assert_eq!(cause_of(&stroke, true), Holds::STROKE);
        assert_eq!(cause_of(&stroke, false), Holds::STROKE);
    }
}
