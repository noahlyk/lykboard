//! Control transfers the host abandons, and the other-speed configuration descriptor.
//!
//! **Abandoned transfers.** embassy-usb 0.6 runs a control transfer to its end before it looks at the bus again
//! (`UsbDevice::handle_control`), and the Synopsys OTG driver 0.3.3 waits for each stage with nothing that ends the
//! wait: `data_in` waits for the status packet, a write waits for the host to collect the previous packet. A host
//! that gives up on a transfer sends a new SETUP or resets the bus instead (a timeout, a driver unloading, Windows
//! resetting the port after its first 64-byte device descriptor read). The stage then waits for ever: the new SETUP is
//! never answered, the reset never handled, and the device is dead until it is unplugged.
//!
//! So [`Control`] races every stage against [`ControlEvents`], which the USB interrupt bumps on each SETUP and each
//! bus reset or suspend. A stage still waiting when one of them arrived is abandoned: the endpoint is stopped
//! ([`Ep0::abort`]), the stage returns `EndpointError::Disabled` (embassy-usb drops the transfer) and the stack goes
//! back to the bus and the next SETUP. The stage is polled first, so one that completed (the status packet and the
//! next SETUP back to back) still counts as done. embassy-usb-synopsys-otg 0.5 fixes the same in the driver
//! (changelog: "the device becoming unresponsive until power was removed when a bus reset or a new SETUP arrived
//! during a control transfer", #7442, #7739), but it needs embassy-usb 0.7 and embassy-usb-driver 0.3.
//!
//! **Other-speed configuration.** A high-speed device must answer GET_DESCRIPTOR(OTHER_SPEED_CONFIGURATION) (USB 2.0
//! 9.6.4: the configuration it would have at the other speed). embassy-usb 0.6 stalls it. [`Control`] asks the stack
//! for the configuration descriptor instead and sends it with type 7, clamped to full speed when the bus runs at high
//! speed (`usbfs::FsClamp`, as the configuration itself is at full speed). The full-speed rewrite of the configuration
//! descriptor lives here too.
//!
//! The board's USB driver wraps its control pipe in this (`board/src/usb.rs`); `tests/winusb.rs` drives it on the
//! host with a scripted driver.

use core::future::{Future, poll_fn};
use core::pin::pin;
use core::sync::atomic::{AtomicU32, Ordering};
use core::task::Poll;

use embassy_sync::waitqueue::AtomicWaker;
use embassy_usb::driver::{ControlPipe, EndpointError};

use crate::usbfs::{FS_MAX_PACKET, FsClamp};

/// bDescriptorType values (USB 2.0 table 9-5).
const CONFIGURATION: u8 = 2;
const OTHER_SPEED_CONFIGURATION: u8 = 7;
const GET_DESCRIPTOR: u8 = 6;
/// bmRequestType of a standard device-to-host request to the device.
const STANDARD_DEVICE_IN: u8 = 0x80;

/// What the USB interrupt saw that ends a control transfer in progress.
pub struct ControlEvents {
    seq: AtomicU32,
    aborts: AtomicU32,
    waker: AtomicWaker,
}

impl Default for ControlEvents {
    fn default() -> Self {
        Self::new()
    }
}

impl ControlEvents {
    pub const fn new() -> Self {
        Self {
            seq: AtomicU32::new(0),
            aborts: AtomicU32::new(0),
            waker: AtomicWaker::new(),
        }
    }

    /// A SETUP packet arrived (from the interrupt, before the driver hands it out).
    pub fn setup(&self) {
        self.bump();
    }

    /// A bus reset or suspend started (from the interrupt).
    pub fn bus(&self) {
        self.bump();
    }

    fn bump(&self) {
        self.seq.fetch_add(1, Ordering::AcqRel);
        self.waker.wake();
    }

    /// Events so far (wraps).
    pub fn seq(&self) -> u32 {
        self.seq.load(Ordering::Acquire)
    }

    /// Control stages abandoned since power-up.
    pub fn aborts(&self) -> u32 {
        self.aborts.load(Ordering::Relaxed)
    }
}

/// Runs `stage` to its end, or returns `None` once `events` moved past `seen` while it was still waiting.
///
/// The stage is polled first: one that can complete does, even if an event came in meanwhile. A stage that has not
/// started when the event came is not started.
pub async fn unless_abandoned<F: Future>(
    events: &ControlEvents,
    seen: u32,
    stage: F,
) -> Option<F::Output> {
    if events.seq() != seen {
        return None;
    }
    let mut stage = pin!(stage);
    poll_fn(|cx| {
        if let Poll::Ready(v) = stage.as_mut().poll(cx) {
            return Poll::Ready(Some(v));
        }
        // registered before the check, so an event between the two still wakes this task
        events.waker.register(cx.waker());
        if events.seq() == seen {
            Poll::Pending
        } else {
            Poll::Ready(None)
        }
    })
    .await
}

/// The hardware side of endpoint 0.
pub trait Ep0 {
    /// The bus enumerated at full speed.
    fn full_speed(&self) -> bool;
    /// A stage was abandoned: stop endpoint 0 IN and drop what is in its FIFO, so that the next stage starts clean.
    fn abort(&mut self);
    /// Sees every SETUP packet before the stack does (the app guesses the host OS from them).
    fn observe(&mut self, _setup: [u8; 8]) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Answer {
    Other,
    /// GET_DESCRIPTOR(configuration).
    Configuration,
    /// GET_DESCRIPTOR(other-speed configuration), asked of the stack as the configuration.
    OtherSpeed,
}

/// The control pipe `inner` with abandoned stages ended, the other-speed configuration answered and the
/// configuration descriptor clamped at full speed (module docs).
pub struct Control<'d, C, E> {
    inner: C,
    ep0: E,
    events: &'d ControlEvents,
    /// `events.seq()` when the current transfer's SETUP was taken.
    seen: u32,
    answer: Answer,
    clamp: FsClamp,
    /// Bit n: IN endpoint n is larger than a full-speed packet.
    big_in: u16,
}

impl<'d, C: ControlPipe, E: Ep0> Control<'d, C, E> {
    pub fn new(inner: C, ep0: E, events: &'d ControlEvents, big_in: u16) -> Self {
        Self {
            inner,
            ep0,
            events,
            seen: events.seq(),
            answer: Answer::Other,
            clamp: FsClamp::new(big_in),
            big_in,
        }
    }

    fn abandoned(&mut self) {
        self.events.aborts.fetch_add(1, Ordering::Relaxed);
        self.ep0.abort();
    }
}

impl<C: ControlPipe, E: Ep0> ControlPipe for Control<'_, C, E> {
    fn max_packet_size(&self) -> usize {
        self.inner.max_packet_size()
    }

    async fn setup(&mut self) -> [u8; 8] {
        let mut s = self.inner.setup().await;
        // after the driver handed it out: this SETUP's own interrupt is counted, a later one is not
        self.seen = self.events.seq();
        self.ep0.observe(s);
        self.answer = match (s[0], s[1], s[3]) {
            (STANDARD_DEVICE_IN, GET_DESCRIPTOR, CONFIGURATION) => Answer::Configuration,
            (STANDARD_DEVICE_IN, GET_DESCRIPTOR, OTHER_SPEED_CONFIGURATION) => {
                s[3] = CONFIGURATION;
                Answer::OtherSpeed
            }
            _ => Answer::Other,
        };
        s
    }

    async fn data_out(
        &mut self,
        buf: &mut [u8],
        first: bool,
        last: bool,
    ) -> Result<usize, EndpointError> {
        let (events, seen) = (self.events, self.seen);
        if let Some(r) = unless_abandoned(events, seen, self.inner.data_out(buf, first, last)).await
        {
            return r;
        }
        self.abandoned();
        Err(EndpointError::Disabled)
    }

    async fn data_in(&mut self, data: &[u8], first: bool, last: bool) -> Result<(), EndpointError> {
        if first {
            self.clamp = FsClamp::new(self.big_in);
        }
        let full_speed = self.ep0.full_speed();
        // the descriptor of the speed that is not the bus's own, or the configuration at full speed: clamped
        let clamp = match self.answer {
            Answer::Configuration => full_speed,
            Answer::OtherSpeed => !full_speed,
            Answer::Other => false,
        };
        let retype = first && self.answer == Answer::OtherSpeed;
        let mut piece = [0u8; FS_MAX_PACKET as usize];
        let data = if clamp || retype {
            // endpoint 0 packets are at most 64 bytes, and embassy-usb hands them over one at a time
            debug_assert!(data.len() <= piece.len());
            let n = data.len().min(piece.len());
            piece[..n].copy_from_slice(&data[..n]);
            if clamp {
                self.clamp.feed(&mut piece[..n]);
            }
            if retype && n > 1 {
                piece[1] = OTHER_SPEED_CONFIGURATION;
            }
            &piece[..n]
        } else {
            data
        };
        let (events, seen) = (self.events, self.seen);
        if let Some(r) = unless_abandoned(events, seen, self.inner.data_in(data, first, last)).await
        {
            return r;
        }
        self.abandoned();
        Err(EndpointError::Disabled)
    }

    async fn accept(&mut self) {
        let (events, seen) = (self.events, self.seen);
        if unless_abandoned(events, seen, self.inner.accept())
            .await
            .is_none()
        {
            self.abandoned();
        }
    }

    async fn reject(&mut self) {
        self.inner.reject().await;
    }

    async fn accept_set_address(&mut self, addr: u8) {
        let (events, seen) = (self.events, self.seen);
        if unless_abandoned(events, seen, self.inner.accept_set_address(addr))
            .await
            .is_none()
        {
            self.abandoned();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;
    use core::task::{Context, Waker};

    fn poll_once<F: Future>(f: core::pin::Pin<&mut F>) -> Poll<F::Output> {
        f.poll(&mut Context::from_waker(Waker::noop()))
    }

    #[test]
    fn a_stage_not_started_before_an_event_is_not_started() {
        let events = ControlEvents::new();
        let seen = events.seq();
        events.setup();
        let mut f = pin!(unless_abandoned(&events, seen, async { 1 }));
        assert_eq!(poll_once(f.as_mut()), Poll::Ready(None));
    }

    #[test]
    fn a_stage_that_can_complete_wins_over_an_event() {
        let events = ControlEvents::new();
        let ready = Cell::new(false);
        let seen = events.seq();
        let mut f = pin!(unless_abandoned(
            &events,
            seen,
            poll_fn(|_| if ready.get() {
                Poll::Ready(2)
            } else {
                Poll::Pending
            })
        ));
        assert_eq!(poll_once(f.as_mut()), Poll::Pending);
        // the status packet and the next SETUP back to back
        ready.set(true);
        events.setup();
        assert_eq!(poll_once(f.as_mut()), Poll::Ready(Some(2)));
    }

    #[test]
    fn a_waiting_stage_ends_on_an_event() {
        let events = ControlEvents::new();
        let seen = events.seq();
        let mut f = pin!(unless_abandoned(
            &events,
            seen,
            core::future::pending::<()>()
        ));
        assert_eq!(poll_once(f.as_mut()), Poll::Pending);
        assert_eq!(poll_once(f.as_mut()), Poll::Pending);
        events.bus();
        assert_eq!(poll_once(f.as_mut()), Poll::Ready(None));
    }
}
