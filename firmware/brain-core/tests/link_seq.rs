//! Sequence numbers on the SPI link (`steno_hands::link`, `steno_brain_core::link`): a frame is acknowledged only by
//! an ack of exactly its own `seq`, and a stroke is never taken for a resend of the last one, however long the link
//! sat idle (heartbeats used to use up sequence numbers: after 32k of them an old ack "covered" a new frame, and
//! after 65535 a new stroke carried the number of the last one and was dropped as a duplicate).

use steno_brain_core::link::{BrainLink, In, Out};
use steno_hands::link::{Event, HandsLink};
use steno_protocol::link::FRAME_LEN;

struct Pair {
    hands: HandsLink,
    brain: BrainLink,
    now: u32,
    /// Strokes the brain took, in order
    got: Vec<u32>,
    /// Corrupt the next frame the F723 clocks out
    corrupt_hands: bool,
    /// When the brain last started (its clock is its uptime) and how many hellos it has answered since it did
    boot_at: u32,
    hellos: u32,
}

impl Pair {
    fn new() -> Self {
        let mut p = Self {
            hands: HandsLink::new(b"test", 0),
            brain: BrainLink::new(),
            now: 1,
            got: Vec::new(),
            corrupt_hands: false,
            boot_at: 0,
            hellos: 0,
        };
        for _ in 0..50 {
            p.step(1);
            if p.hands.alive(p.now) {
                return p;
            }
        }
        panic!("the brain never came up");
    }

    /// One transfer, `ms` after the last.
    fn step(&mut self, ms: u32) {
        self.now = self.now.wrapping_add(ms);
        let (mut btx, mut htx) = ([0u8; FRAME_LEN], [0u8; FRAME_LEN]);
        // The brain's own clock: ms since it started
        let up = self.now.wrapping_sub(self.boot_at);
        self.brain.next_frame(up, &mut btx);
        self.hands.next_frame(self.now, &mut htx);
        if std::mem::take(&mut self.corrupt_hands) {
            htx[30] ^= 0x10;
        }
        match self.brain.on_frame(up, &htx) {
            In::Hello { .. } => {
                self.hellos += 1;
                self.brain.send(Out::HelloReply {
                    caps: 0,
                    slot: 0,
                    blob_id: 0,
                    dict_version: 0,
                    fw: "brain".into(),
                });
            }
            In::Stroke { bits, .. } => self.got.push(bits),
            _ => {}
        }
        let _: Event<'_> = self.hands.on_frame(self.now, &btx);
    }

    /// Send a stroke and run until the F723 has nothing in flight; `lose_first`: its first transmission is
    /// corrupted.
    fn send(&mut self, bits: u32, lose_first: bool) {
        assert!(self.hands.stroke(bits, 0, self.now));
        self.corrupt_hands = lose_first;
        for _ in 0..500 {
            self.step(10);
            if self.hands.pending() == 0 {
                break;
            }
        }
        assert_eq!(
            self.hands.pending(),
            0,
            "stroke {bits:#x} never acknowledged"
        );
        // Let a resend, if one is due, arrive too: it must not be taken twice
        for _ in 0..20 {
            self.step(10);
        }
    }

    fn idle(&mut self, frames: u32) {
        for _ in 0..frames {
            self.step(100);
        }
    }
}

#[test]
fn an_old_ack_never_covers_a_new_stroke() {
    for idle in [10, 32_000, 33_000, 40_000, 65_534] {
        let mut p = Pair::new();
        p.send(0x11, false);
        p.idle(idle);
        // The first transmission of the next stroke is lost: only a resend can deliver it
        p.send(0x22, true);
        assert_eq!(p.got, [0x11, 0x22], "after {idle} idle frames");
    }
}

#[test]
fn a_new_stroke_is_never_dropped_as_a_resend_of_the_last() {
    // Where exactly the numbers meet depends on how many frames the first stroke's exchange used: sweep it
    for idle in 65_505..65_535 {
        let mut p = Pair::new();
        p.send(0x11, false);
        p.idle(idle);
        p.send(0x22, false);
        p.send(0x33, true);
        assert_eq!(p.got, [0x11, 0x22, 0x33], "after {idle} idle frames");
    }
}

#[test]
fn a_resend_is_still_taken_once() {
    let mut p = Pair::new();
    for bits in 1..=40u32 {
        p.send(bits, bits % 3 == 0);
    }
    assert_eq!(p.got, (1..=40).collect::<Vec<_>>());
}

#[test]
fn a_brain_that_restarts_within_the_timeout_is_greeted_again() {
    let mut p = Pair::new();
    p.idle(30);
    p.send(0x11, false);
    let greeted = p.hellos;
    // The brain restarts (a committed update, a crash) and is back in 300 ms, before the F723 would call it lost:
    // its clock starts over, which is how the F723 knows
    p.brain = BrainLink::new();
    p.boot_at = p.now;
    for _ in 0..30 {
        p.step(10);
    }
    assert!(p.hellos > greeted, "the new brain heard a hello");
    p.send(0x22, false);
    assert_eq!(p.got, [0x11, 0x22]);
}

#[test]
fn a_busy_brain_asks_for_one_transfer_then_lets_its_line_go() {
    // Held low for as long as the brain read a slow stroke, the line had the F723 clock thousands of transfers a
    // second into a slave that was not armed: every one a transfer with no frame
    let mut p = Pair::new();
    for _ in 0..5 {
        p.step(1);
    }
    assert!(!p.brain.wants_irq(), "nothing waits");
    p.brain.set_busy(true);
    assert!(p.brain.wants_irq(), "busy: the F723 is to hear of it");
    // One transfer with a frame that says so, and the line is let go though the brain is still busy
    p.step(1);
    assert!(p.brain.busy() && p.hands.brain_busy());
    assert!(
        !p.brain.wants_irq(),
        "the F723 knows: nothing more to ask for"
    );
    for _ in 0..300 {
        p.step(1);
        assert!(!p.brain.wants_irq());
        assert!(
            p.hands.alive(p.now),
            "a busy brain stays up: the F723 still hears it"
        );
    }
    // An answer to send pulls it again; once that is acknowledged and the brain no longer busy it is let go
    p.brain.send(Out::Status {
        state: steno_protocol::link::BrainState::Ready,
        slot: 0,
        detail: 0,
        uptime_ms: p.now,
    });
    assert!(p.brain.wants_irq());
    p.brain.set_busy(false);
    for _ in 0..3 {
        p.step(1);
    }
    assert!(!p.brain.wants_irq() && !p.hands.brain_busy());
    // Busy again: asked again
    p.brain.set_busy(true);
    assert!(p.brain.wants_irq());
}
