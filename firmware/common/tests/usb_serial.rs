//! The USB serial number: one per board, the same across firmware versions, safe as a file name part for keymux.

use steno_common::usb_ids::{SERIAL_LEN, SERIAL_PREFIX, serial, serial_str};

const UID: [u8; 12] = [
    0x2C, 0x00, 0x41, 0x00, 0x12, 0x51, 0x33, 0x34, 0x31, 0x38, 0x37, 0x39,
];

#[test]
fn lyk_and_the_unique_id_in_hex() {
    let s = serial(UID);
    assert_eq!(serial_str(&s), "LYK-2C0041001251333431383739");
    assert_eq!(SERIAL_LEN, 28);
    assert_eq!(&s[..4], SERIAL_PREFIX);
    assert_eq!(serial_str(&serial([0; 12])), "LYK-000000000000000000000000");
    assert_eq!(
        serial_str(&serial([0xFF; 12])),
        "LYK-FFFFFFFFFFFFFFFFFFFFFFFF"
    );
}

#[test]
fn every_bit_of_the_id_changes_the_serial() {
    let base = serial(UID);
    for byte in 0..12 {
        for bit in 0..8 {
            let mut uid = UID;
            uid[byte] ^= 1 << bit;
            assert_ne!(serial(uid), base, "byte {byte} bit {bit}");
        }
    }
}

#[test]
fn only_characters_keymux_keeps_in_a_file_name() {
    // keymux's state files use the serial as a name part and replace anything but ASCII letters, digits, '.', '-'
    for uid in [UID, [0; 12], [0xA5; 12]] {
        let s = serial(uid);
        assert!(s.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-'));
    }
}

// It fits a USB string descriptor: bLength is one byte, 2 + 2 per UTF-16 unit.
const _: () = assert!(2 + 2 * SERIAL_LEN <= 255);
