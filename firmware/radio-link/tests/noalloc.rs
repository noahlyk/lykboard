//! The no_std logic never allocates: a counting global allocator sees zero allocations while the keyboard, the dongle,
//! the queue and the UART codec run (the crate has no `alloc` at all; this proves it for what is linked in, including
//! the crypto crates).

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use radio_link::air::{Dongle, Keyboard};
use radio_link::queue::ReportQueue;
use radio_link::report::{Held, Report};
use radio_link::uart::{self, Decoder, Inbox, MAX_FRAME, Numbered, Outgoing, ToRadio};
use steno_common::hid::NkroReport;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
}

struct Counting;

// SAFETY: forwards to the system allocator, only counting.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = COUNTING.try_with(|c| {
            if c.get() {
                let _ = ALLOCS.try_with(|a| a.set(a.get() + 1));
            }
        });
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn report(i: u32) -> Report {
    let mut r = NkroReport::default();
    if !i.is_multiple_of(3) {
        r.set(0x04 + (i % 20) as u8);
    }
    Report::Keyboard(r)
}

#[test]
fn the_whole_logic_runs_without_one_allocation() {
    // everything is built before counting starts: construction may use the stack only too, but a test harness
    // allocates around it
    let mut kb = Keyboard::new([7; 32]);
    let mut d = Dongle::new([7; 32]);
    let mut q = ReportQueue::new();
    let mut dec = Decoder::new();
    let mut inbox = Inbox::default();
    let mut held = Held::default();
    let mut frame = [0u8; MAX_FRAME];
    let mut seed = 1u32;
    let rnd = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        [seed as u8; 16]
    };
    ALLOCS.with(|a| a.set(0));
    COUNTING.with(|c| c.set(true));
    let mut sink = 0usize;
    for i in 0..20_000u32 {
        let now = 1000 + i;
        kb.push(report(i), now);
        q.push(report(i), now);
        let _ = q.pop(now);
        if let Some(p) = kb.poll(now, 100, rnd) {
            let r = d.on_packet(p.bytes(), now, rnd);
            match r.answer {
                Some(a) if i % 11 != 0 => kb.on_answer(a.bytes(), now),
                _ => kb.on_no_answer(),
            }
            sink += r.events.iter().flatten().count();
        }
        sink += d.tick(now).count();
        // the UART codec both ways
        let mut o = Outgoing::new((i % 250) as u8, ToRadio::Report(report(i)));
        if let Some(b) = o.attempt() {
            for &x in b {
                if let Some(Numbered(s, m)) = dec.push::<Numbered>(x) {
                    if inbox.accept(s)
                        && let ToRadio::Report(r) = m
                    {
                        held.note(&r);
                    }
                    sink += 1;
                }
            }
        }
        let n = uart::encode(&Numbered(1, ToRadio::GetStatus), &mut frame);
        sink += n;
        if i % 1000 == 0 {
            kb.expire(now);
        }
    }
    COUNTING.with(|c| c.set(false));
    assert!(sink > 20_000);
    assert_eq!(ALLOCS.with(Cell::get), 0, "the protocol logic allocated");
}
