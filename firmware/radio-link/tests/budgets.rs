//! Memory budgets: the sizes of the main structs and the stack the hot paths need, against what the chips have.
//!
//! The firmware numbers (`firmware/BUILD-STATUS.md`): the keyboard radio uses 23,520 B of static RAM and the dongle
//! 4,332 B of the nRF52840's 256 KB (SoftDevice Controller memory included for the keyboard). These tests keep this
//! crate's own state small enough that neither number can grow past a budget by accident. The limits are the current
//! size plus about 25 %; raising one is a decision, not a side effect.

// A host-only test harness: the pedantic and nursery groups (set globally on this machine) are not worth the noise here.
#![allow(clippy::pedantic, clippy::nursery)]

use std::mem::size_of;

use radio_link::air::{Dongle, Keyboard, MAX_PACKET, Packet, Reply};
use radio_link::gesture::Confirm;
use radio_link::hostkeys::HostKeys;
use radio_link::hosts::{Hosts, HostsView, Router, VIEW_LEN};
use radio_link::queue::{DEPTH, ReportQueue};
use radio_link::report::{Held, Report};
use radio_link::settings::{LEN, Settings};
use radio_link::uart::{Decoder, Inbox, MAX_FRAME, Outgoing};

#[test]
fn state_sizes_stay_under_their_budgets() {
    let sizes = [
        ("Keyboard", size_of::<Keyboard>(), 1800),
        ("Dongle", size_of::<Dongle>(), 560),
        ("ReportQueue", size_of::<ReportQueue>(), 1540),
        ("Packet", size_of::<Packet>(), 56),
        ("Reply", size_of::<Reply>(), 150),
        ("Report", size_of::<Report>(), 38),
        ("Held", size_of::<Held>(), 8),
        ("Decoder", size_of::<Decoder>(), 90),
        ("Outgoing", size_of::<Outgoing>(), 90),
        ("Inbox", size_of::<Inbox>(), 4),
        // three bonds of 42 B each in place of one
        ("Settings", size_of::<Settings>(), 230),
        ("Hosts", size_of::<Hosts>(), 200),
        ("Router", size_of::<Router>(), 1700),
        ("HostKeys", size_of::<HostKeys>(), 32),
        ("HostsView", size_of::<HostsView>(), 24),
        ("Confirm", size_of::<Confirm>(), 24),
    ];
    for (name, got, limit) in sizes {
        println!("{name:12} {got:5} B (budget {limit})");
        assert!(got <= limit, "{name} is {got} B, budget {limit} B");
    }
    // what the budgets add up to, against the two firmwares (static RAM from BUILD-STATUS.md)
    let keyboard_state = size_of::<Keyboard>() + size_of::<Decoder>() + size_of::<Outgoing>() + LEN;
    // the BLE path: the router replaces the report queue it had, the slot machine is new
    let ble_state = size_of::<Router>() + size_of::<Hosts>() + size_of::<Settings>() + LEN;
    println!(
        "BLE slot logic state {ble_state} B of 24,688 B static RAM (+ SoftDevice Controller memory)"
    );
    assert!(ble_state < 2400);
    let dongle_state = size_of::<Dongle>() + MAX_PACKET + LEN;
    println!("keyboard radio logic state {keyboard_state} B of 23,520 B static RAM");
    println!("dongle logic state {dongle_state} B of 4,332 B static RAM");
    assert!(keyboard_state < 2200);
    // (was 700: the settings record grew from 96 to 224 B for the three Bluetooth slots, and the dongle's buffer for it
    // with it; the dongle never uses the slots)
    assert!(
        dongle_state < 800,
        "the dongle's whole static RAM is about 4.7 KB"
    );
}

#[test]
fn queue_depth_is_what_a_tap_needs() {
    // a chord of 7 keys changes the state 14 times (7 down, 7 up); the queue holds 32 ordered states: two chords
    // typed while the link is busy still arrive in order. Worst case in wire time: the radio sends one state per
    // exchange (about 0.55 ms), so 32 states drain in under 20 ms, far under STALE_MS.
    assert_eq!(DEPTH, 32);
    const { assert!(DEPTH >= 2 * 14) };
    let drain_ms = DEPTH as f64 * 0.6;
    assert!(drain_ms < radio_link::queue::STALE_MS as f64 / 10.0);
}

#[test]
fn frames_and_packets_fit_their_buffers() {
    const {
        assert!(
            MAX_PACKET <= 64,
            "a nRF52840 packet buffer here is 1 + MAX_PACKET bytes"
        )
    };
    const {
        assert!(
            MAX_FRAME < 254,
            "COBS with a single code chain needs frames under 254 bytes"
        )
    };
    const {
        assert!(
            radio_link::uart::KB_RX_RING
                >= (radio_link::update::WINDOW_BYTES as usize / radio_link::update::CHUNK_MAX + 1)
                    * MAX_FRAME
                    + 32,
            "the keyboard radio's UART receive ring must hold a whole update window plus slack (a page erase stalls it ~85 ms)"
        )
    };
    const {
        assert!(
            radio_link::uart::KB_TX_RING >= 2 * MAX_FRAME,
            "the keyboard radio's UART transmit ring holds at least two frames"
        )
    };
}

#[test]
fn the_host_messages_fit_the_uart_and_the_page() {
    // a Hosts frame is a status-sized reply: the transmit ring holds the Status and the Hosts frames of one answer
    const {
        assert!(VIEW_LEN + 5 < MAX_FRAME);
        assert!(2 * (MAX_FRAME) <= radio_link::uart::KB_TX_RING);
        assert!(LEN <= 4096 && LEN.is_multiple_of(4));
        // the nRF52840 writes a word at a time: the record is a whole number of them, and a page holds it
        assert!(LEN >= 96);
    }
    // the answer to Status is two frames (Status 10 B, Hosts VIEW_LEN B): both fit in the ring at once
    let status_frame = 1 + 10 + 2 + 2;
    let hosts_frame = 1 + VIEW_LEN + 2 + 2;
    println!(
        "Status frame {status_frame} B, Hosts frame {hosts_frame} B, tx ring {} B",
        radio_link::uart::KB_TX_RING
    );
    assert!(status_frame + hosts_frame <= radio_link::uart::KB_TX_RING);
    // at 1 Mbaud (10 bits a byte) the two take well under a millisecond
    let us = (status_frame + hosts_frame) * 10;
    assert!(us < 1000);
}

const PAINT: usize = 400 * 1024;

#[inline(never)]
fn paint() {
    let mut a = [0xA5u8; PAINT];
    // keep the writes
    for i in (0..PAINT).step_by(4096) {
        unsafe { std::ptr::write_volatile(&mut a[i], 0xA5) };
    }
    std::hint::black_box(&a);
}

/// Bytes of stack the closure touched, measured by painting the stack below the caller and finding how far the
/// paint was overwritten. Debug builds use more stack than the Thumb release build (larger frames, little inlining),
/// so the figure is a conservative bound for the chip. This is a host x86_64 measurement, not a target one.
#[inline(never)]
fn stack_used(f: impl FnOnce()) -> usize {
    paint();
    f();
    #[inline(never)]
    fn scan() -> usize {
        let a = std::mem::MaybeUninit::<[u8; PAINT]>::uninit();
        let p = a.as_ptr().cast::<u8>();
        // from the far (deep) end towards the caller: the first byte that is not paint
        // the two frames are laid out alike but not identically, and a few stray bytes are not paint: the deepest
        // 256-byte window in which a quarter of the bytes were overwritten marks how far the stack went
        let mut i = 512;
        while i + 256 <= PAINT {
            let changed = (i..i + 256)
                .filter(|&k| unsafe { std::ptr::read_volatile(p.add(k)) } != 0xA5)
                .count();
            if changed >= 64 {
                break;
            }
            i += 256;
        }
        PAINT - i
    }
    scan()
}

fn workload() {
    let mut kb = Keyboard::new([7; 32]);
    let mut d = Dongle::new([7; 32]);
    let mut n = 0u8;
    let mut rnd = || {
        n = n.wrapping_add(1);
        [n; 16]
    };
    let mut r = radio_link::report::all_up()[0];
    let mut dec = Decoder::new();
    for i in 0..300u32 {
        if let Report::Keyboard(k) = &mut r {
            k.set(0x04 + (i % 20) as u8);
        }
        kb.push(r, i);
        let mut x = 0u8;
        if let Some(p) = kb.poll(i, 100, || {
            x = x.wrapping_add(1);
            [x; 16]
        }) {
            let reply = d.on_packet(p.bytes(), i, &mut rnd);
            if let Some(a) = reply.answer {
                kb.on_answer(a.bytes(), i);
            }
        }
        let _ = d.tick(i).count();
        let mut o = Outgoing::new(1, radio_link::uart::ToRadio::Report(r));
        if let Some(b) = o.attempt() {
            for &c in b {
                let _ = dec.push::<radio_link::uart::Numbered>(c);
            }
        }
    }
    assert!(kb.connected());
}

#[test]
fn the_hot_paths_fit_a_small_stack() {
    let used = std::thread::Builder::new()
        .stack_size(1024 * 1024)
        .spawn(|| stack_used(workload))
        .expect("spawn")
        .join()
        .expect("ran");
    println!(
        "stack touched by handshake, data, ack, tick and the UART codec: {used} B (host build)"
    );
    // the nRF52840 has 256 KB of RAM; the radio firmwares keep their stacks in the tens of KB. 12 KB is the budget
    assert!(used < 12 * 1024, "{used} B of stack");
}
