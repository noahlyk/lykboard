//! Behind a full-speed hub no endpoint may claim more than 64 bytes: the configuration descriptor is rewritten on
//! its way out, whatever way the control pipe cuts it into packets.

use steno_common::usbfs::{FS_MAX_PACKET, FsClamp};

/// Configuration, interface, two IN endpoints (1: 64 bytes, 6: 256 bytes), an OUT endpoint with the same number.
const DESC: &[u8] = &[
    9, 2, 39, 0, 1, 1, 0, 0xA0, 250, //
    9, 4, 0, 0, 3, 3, 0, 0, 0, //
    7, 5, 0x81, 3, 64, 0, 1, //
    7, 5, 0x86, 3, 0, 1, 1, //
    7, 5, 0x06, 3, 64, 0, 1,
];

fn wire(chunk: usize, big: u16) -> Vec<u8> {
    let mut clamp = FsClamp::new(big);
    let mut out = DESC.to_vec();
    for c in out.chunks_mut(chunk) {
        clamp.feed(c);
    }
    out
}

#[test]
fn only_the_oversize_endpoint_changes_however_the_packets_fall() {
    let mut want = DESC.to_vec();
    let at = 9 + 9 + 7 + 4;
    assert_eq!(&want[at..at + 2], [0, 1], "256 as declared");
    want[at] = u8::try_from(FS_MAX_PACKET).unwrap();
    want[at + 1] = 0;
    for chunk in 1..=DESC.len() {
        assert_eq!(wire(chunk, 1 << 6), want, "chunks of {chunk}");
    }
}

#[test]
fn nothing_oversize_nothing_changed() {
    assert_eq!(wire(8, 0), DESC);
}
