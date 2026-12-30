//! Every HID report descriptor of the board, through a strict parser in the manner of Windows' hidparse.sys.
//!
//! Windows reads each HID interface's report descriptor when it binds the inbox HID driver (`HidUsb`, then
//! `hidclass`'s parser builds the top-level collections). A descriptor the parser rejects fails that interface's
//! device with a Code 10. So the rules here are hidparse's errors (HID 1.11 sections 6.2.2.4 to 6.2.2.8, and what the
//! Windows parser is known to refuse), and stricter where Windows only warns: a check failing here does not prove
//! Windows refuses it, a pass is the point.
//!
//! The descriptors: the app's seven HID interfaces (keyboard, consumer, vendor, gamepad, depth stream, mouse, Plover
//! HID) and the one-key PoC image's boot keyboard.

// Same pedantic opt-outs as common/src/lib.rs: integer casts (item data is raw bytes), documentation shape, a
// parser that is one long match.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::many_single_char_names,
    clippy::too_many_lines
)]

use std::collections::BTreeMap;

use steno_common::{gamepad, hid, mouse, plover, stream};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Input,
    Output,
    Feature,
}

#[derive(Clone, Default)]
struct Globals {
    usage_page: Option<u32>,
    logical_min: Option<i64>,
    logical_max: Option<i64>,
    size: Option<u32>,
    count: Option<u32>,
    id: Option<u8>,
}

#[derive(Default)]
struct Locals {
    usages: usize,
    min: Option<u32>,
    max: Option<u32>,
}

#[derive(Debug, Default)]
struct Parsed {
    /// Top-level collections: (collection type, usage page, usage).
    top: Vec<(u8, u32, u32)>,
    /// Bits per (report ID or 0, kind).
    reports: BTreeMap<(u8, Kind), u32>,
    /// What hidparse takes without complaint but a careful descriptor would not do.
    notes: Vec<String>,
}

impl Parsed {
    /// Bytes of a report as it goes over the wire: the ID byte, if any, and the fields.
    fn len(&self, id: u8, kind: Kind) -> Option<usize> {
        self.reports
            .get(&(id, kind))
            .map(|bits| *bits as usize / 8 + usize::from(id != 0))
    }
}

/// Bits a field needs for `min..=max`: two's complement when `min` is negative.
fn bits_needed(min: i64, max: i64) -> u32 {
    if min < 0 {
        let m = max.max(-min - 1);
        1 + (64 - (m as u64).leading_zeros())
    } else {
        64 - (max as u64).leading_zeros()
    }
}

fn parse(d: &[u8]) -> Result<Parsed, String> {
    let ids_used = {
        // hidparse needs every report of a device interface to have an ID once any has one
        let mut used = false;
        let mut p = 0;
        while p < d.len() {
            let n = [0, 1, 2, 4][usize::from(d[p] & 3)];
            used |= d[p] & 0xFC == 0x84;
            p += 1 + n;
        }
        used
    };
    let mut out = Parsed::default();
    let mut g = Globals::default();
    let mut stack: Vec<Globals> = Vec::new();
    let mut l = Locals::default();
    let mut depth = 0usize;
    let mut top_usage: Option<u32> = None;
    let mut p = 0;
    while p < d.len() {
        let prefix = d[p];
        if prefix == 0xFE {
            return Err(format!("long item at {p}"));
        }
        let n = [0, 1, 2, 4][usize::from(prefix & 3)];
        let Some(bytes) = d.get(p + 1..p + 1 + n) else {
            return Err(format!("item at {p} runs past the end"));
        };
        let mut raw = [0u8; 4];
        raw[..n].copy_from_slice(bytes);
        let value = u32::from_le_bytes(raw);
        let signed = match n {
            0 => 0,
            1 => i64::from(bytes[0] as i8),
            2 => i64::from(i16::from_le_bytes([bytes[0], bytes[1]])),
            _ => i64::from(value as i32),
        };
        let (kind, tag) = ((prefix >> 2) & 3, prefix >> 4);
        match kind {
            // main
            0 => {
                match tag {
                    0x8 | 0x9 | 0xB => {
                        let k = match tag {
                            0x8 => Kind::Input,
                            0x9 => Kind::Output,
                            _ => Kind::Feature,
                        };
                        if depth == 0 {
                            return Err(format!("main item at {p} outside any collection"));
                        }
                        let size = g.size.ok_or_else(|| format!("no Report Size before {p}"))?;
                        let count = g
                            .count
                            .ok_or_else(|| format!("no Report Count before {p}"))?;
                        if size == 0 || count == 0 {
                            return Err(format!("empty field at {p}"));
                        }
                        if ids_used && g.id.is_none() {
                            return Err(format!(
                                "report without an ID at {p} in a descriptor that uses IDs"
                            ));
                        }
                        let constant = value & 1 != 0;
                        if !constant {
                            let min = g.logical_min.unwrap_or_else(|| {
                                out.notes.push(format!(
                                    "no Logical Minimum before {p} (hidparse takes 0)"
                                ));
                                0
                            });
                            let max = g.logical_max.unwrap_or_else(|| {
                                out.notes.push(format!(
                                    "no Logical Maximum before {p} (hidparse takes 0)"
                                ));
                                0
                            });
                            if min > max {
                                return Err(format!(
                                    "Logical Minimum {min} above Logical Maximum {max} at {p}"
                                ));
                            }
                            if bits_needed(min, max) > size {
                                return Err(format!(
                                    "{min}..={max} does not fit {size} bits at {p}"
                                ));
                            }
                            if l.usages == 0 && l.min.is_none() {
                                return Err(format!("data item without a usage at {p}"));
                            }
                            if g.usage_page.is_none() {
                                return Err(format!("no Usage Page before {p}"));
                            }
                        }
                        match (l.min, l.max) {
                            (Some(a), Some(b)) if a > b => {
                                return Err(format!("Usage Minimum above Usage Maximum at {p}"));
                            }
                            (Some(_), None) | (None, Some(_)) => {
                                return Err(format!("half a usage range at {p}"));
                            }
                            _ => {}
                        }
                        *out.reports.entry((g.id.unwrap_or(0), k)).or_default() += size * count;
                    }
                    0xA => {
                        if n > 1 {
                            return Err(format!("collection type wider than a byte at {p}"));
                        }
                        let ty = value as u8;
                        if (0x07..0x80).contains(&ty) {
                            return Err(format!("reserved collection type {ty} at {p}"));
                        }
                        if depth == 0 {
                            let page = g.usage_page.ok_or_else(|| {
                                format!("top-level collection at {p} without a Usage Page")
                            })?;
                            let usage = top_usage.ok_or_else(|| {
                                format!("top-level collection at {p} without a Usage")
                            })?;
                            out.top.push((ty, page, usage));
                            if ty != 1 {
                                out.notes.push(format!(
                                    "top-level collection at {p} is type {ty}, not Application"
                                ));
                            }
                        }
                        depth += 1;
                    }
                    0xC => {
                        if n != 0 {
                            return Err(format!("End Collection with data at {p}"));
                        }
                        if depth == 0 {
                            return Err(format!("End Collection at {p} with none open"));
                        }
                        depth -= 1;
                    }
                    _ => return Err(format!("reserved main item {prefix:#04x} at {p}")),
                }
                l = Locals::default();
                top_usage = None;
            }
            // global
            1 => match tag {
                0x0 => g.usage_page = Some(value),
                0x1 => g.logical_min = Some(signed),
                0x2 => g.logical_max = Some(signed),
                0x3..=0x6 => {}
                0x7 => g.size = Some(value),
                0x8 => {
                    if value == 0 || value > 0xFF {
                        return Err(format!("Report ID {value} at {p}"));
                    }
                    g.id = Some(value as u8);
                }
                0x9 => g.count = Some(value),
                0xA => stack.push(g.clone()),
                0xB => {
                    g = stack
                        .pop()
                        .ok_or_else(|| format!("Pop at {p} without Push"))?;
                }
                _ => return Err(format!("reserved global item {prefix:#04x} at {p}")),
            },
            // local
            2 => match tag {
                0x0 => {
                    l.usages += 1;
                    top_usage = Some(value);
                }
                0x1 => l.min = Some(value),
                0x2 => l.max = Some(value),
                0x3..=0x5 | 0x7..=0x9 => {}
                0xA => return Err(format!("delimiter at {p} (no use for one here)")),
                _ => return Err(format!("reserved local item {prefix:#04x} at {p}")),
            },
            _ => return Err(format!("reserved item type at {p}")),
        }
        p += 1 + n;
    }
    if depth != 0 {
        return Err(format!("{depth} collection(s) left open"));
    }
    if !stack.is_empty() {
        return Err("Push without Pop".into());
    }
    for (&(id, kind), &bits) in &out.reports {
        if bits % 8 != 0 {
            return Err(format!(
                "report {id} {kind:?} is {bits} bits, not whole bytes"
            ));
        }
    }
    if out.top.is_empty() {
        return Err("no top-level collection".into());
    }
    Ok(out)
}

/// The one-key PoC image's boot keyboard descriptor, read from its source (a binary crate, not importable).
fn poc_boot_keyboard() -> Vec<u8> {
    let src = include_str!("../../app/src/poc/main.rs");
    let start = src
        .find("const BOOT_KEYBOARD_REPORT_DESCRIPTOR: &[u8] = &[")
        .expect("PoC boot keyboard descriptor");
    let body = &src[start..];
    let body = &body[body.find('\n').unwrap()..body.find("\n];").unwrap()];
    body.lines()
        .flat_map(|line| {
            let code = line.split("//").next().unwrap_or("");
            code.split(',')
                .filter_map(|t| t.trim().strip_prefix("0x"))
                .map(|h| u8::from_str_radix(h, 16).expect("hex byte"))
                .collect::<Vec<_>>()
        })
        .collect()
}

struct Expect {
    name: &'static str,
    descriptor: Vec<u8>,
    /// Usage page and usage of the one top-level collection.
    top: (u32, u32),
    /// (report ID, input bytes, output bytes or 0).
    reports: (u8, usize, usize),
    /// wMaxPacketSize of the IN endpoint (high speed).
    max_packet: usize,
}

fn board() -> Vec<Expect> {
    vec![
        Expect {
            name: "keyboard",
            descriptor: hid::NKRO_REPORT_DESCRIPTOR.to_vec(),
            top: (0x01, 0x06),
            reports: (0, hid::NKRO_REPORT_LEN, 1),
            max_packet: 64,
        },
        Expect {
            name: "consumer",
            descriptor: hid::CONSUMER_REPORT_DESCRIPTOR.to_vec(),
            top: (0x0C, 0x01),
            reports: (0, hid::CONSUMER_REPORT_LEN, 0),
            max_packet: 8,
        },
        Expect {
            name: "vendor",
            descriptor: hid::VENDOR_REPORT_DESCRIPTOR.to_vec(),
            top: (0xFF00, 0x01),
            reports: (0, hid::VENDOR_REPORT_LEN, hid::VENDOR_REPORT_LEN),
            max_packet: 64,
        },
        Expect {
            name: "gamepad",
            descriptor: gamepad::GAMEPAD_REPORT_DESCRIPTOR.to_vec(),
            top: (0x01, 0x05),
            reports: (0, gamepad::GAMEPAD_REPORT_LEN, 0),
            max_packet: 16,
        },
        Expect {
            name: "depth stream",
            descriptor: stream::STREAM_REPORT_DESCRIPTOR.to_vec(),
            top: (0xFF01, 0x01),
            reports: (0, stream::STREAM_REPORT_LEN, 0),
            max_packet: 256,
        },
        Expect {
            name: "mouse",
            descriptor: mouse::MOUSE_REPORT_DESCRIPTOR.to_vec(),
            top: (0x01, 0x02),
            reports: (0, mouse::MOUSE_REPORT_LEN, 0),
            max_packet: 8,
        },
        Expect {
            name: "Plover HID",
            descriptor: plover::REPORT_DESCRIPTOR.to_vec(),
            top: (0xFF50, 0x4C56),
            reports: (0x50, plover::REPORT_LEN, 0),
            max_packet: 16,
        },
        Expect {
            name: "PoC boot keyboard",
            descriptor: poc_boot_keyboard(),
            top: (0x01, 0x06),
            reports: (0, hid::BOOT_REPORT_LEN, 1),
            max_packet: 8,
        },
    ]
}

#[test]
fn every_report_descriptor_parses_strictly() {
    for e in board() {
        let parsed = parse(&e.descriptor).unwrap_or_else(|err| panic!("{}: {err}", e.name));
        assert_eq!(parsed.top.len(), 1, "{}: one top-level collection", e.name);
        let (_, page, usage) = parsed.top[0];
        assert_eq!((page, usage), e.top, "{}: top-level usage", e.name);
        let (id, input, output) = e.reports;
        assert_eq!(
            parsed.len(id, Kind::Input),
            Some(input),
            "{}: input report bytes",
            e.name
        );
        assert_eq!(
            parsed.len(id, Kind::Output).unwrap_or(0),
            output,
            "{}: output report bytes",
            e.name
        );
        assert_eq!(
            parsed.len(id, Kind::Feature),
            None,
            "{}: no feature report",
            e.name
        );
        assert_eq!(
            parsed.reports.len(),
            1 + usize::from(output != 0),
            "{}: one report ID",
            e.name
        );
        assert!(
            input <= e.max_packet,
            "{}: an input report fits one high-speed packet",
            e.name
        );
    }
}

/// Only Plover HID is not textbook: it is Plover's own descriptor (the Plover HID protocol, the same bytes as other
/// Plover HID keyboards), a Logical top-level collection and no Logical Minimum. Both are taken by hidparse: a
/// top-level collection of any type becomes a HID collection device, and a missing global is 0.
#[test]
fn only_plover_hid_has_notes_and_they_are_the_known_two() {
    for e in board() {
        let parsed = parse(&e.descriptor).unwrap();
        if e.name == "Plover HID" {
            assert_eq!(parsed.notes.len(), 2, "{:?}", parsed.notes);
            assert!(parsed.notes[0].contains("type 2, not Application"));
            assert!(parsed.notes[1].contains("no Logical Minimum"));
            assert_eq!(parsed.top[0].0, 2, "Logical");
        } else {
            assert!(parsed.notes.is_empty(), "{}: {:?}", e.name, parsed.notes);
            assert_eq!(parsed.top[0].0, 1, "{}: Application", e.name);
        }
    }
}

/// The parser refuses what it should (so the pass above means something).
#[test]
fn the_parser_refuses_broken_descriptors() {
    let ok: &[u8] = &[
        0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25,
        0x01, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0xC0,
    ];
    assert!(parse(ok).is_ok());
    let broken: &[(&str, &[u8])] = &[
        ("collection left open", &ok[..ok.len() - 1]),
        ("end without a collection", &[0xC0]),
        (
            "main item outside a collection",
            &[0x05, 0x01, 0x09, 0x06, 0x75, 0x08, 0x95, 0x01, 0x81, 0x01],
        ),
        (
            "minimum above maximum",
            &[
                0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x09, 0x30, 0x15, 0x05, 0x25, 0x01, 0x75, 0x08,
                0x95, 0x01, 0x81, 0x02, 0xC0,
            ],
        ),
        (
            "1 byte logical maximum 0xFF is -1",
            &[
                0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x09, 0x30, 0x15, 0x00, 0x25, 0xFF, 0x75, 0x08,
                0x95, 0x01, 0x81, 0x02, 0xC0,
            ],
        ),
        (
            "field too narrow",
            &[
                0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x09, 0x30, 0x15, 0x00, 0x26, 0xFF, 0x01, 0x75,
                0x08, 0x95, 0x01, 0x81, 0x02, 0xC0,
            ],
        ),
        (
            "IDs on some reports only",
            &[
                0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x09, 0x30, 0x75, 0x08, 0x95, 0x01, 0x81, 0x01,
                0x85, 0x01, 0x81, 0x01, 0xC0,
            ],
        ),
        (
            "not whole bytes",
            &[
                0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x75, 0x03, 0x95, 0x01, 0x81, 0x01, 0xC0,
            ],
        ),
        (
            "no report size",
            &[
                0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x95, 0x01, 0x81, 0x01, 0xC0,
            ],
        ),
        (
            "top-level collection without a usage",
            &[0x05, 0x01, 0xA1, 0x01, 0xC0],
        ),
        (
            "data without a usage",
            &[
                0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x15, 0x00, 0x25, 0x01, 0x75, 0x08, 0x95, 0x01,
                0x81, 0x02, 0xC0,
            ],
        ),
        ("runs past the end", &[0x05]),
        ("Report ID 0", &[0x85, 0x00]),
        ("pop without push", &[0xB4]),
    ];
    for (what, d) in broken {
        assert!(parse(d).is_err(), "{what} was accepted");
    }
}

/// The gamepad's axes in report order, each with its logical range: Linux `hid-generic` maps Generic Desktop X, Y,
/// Rx, Ry, Z, Rz to `ABS_X`, `ABS_Y`, `ABS_RX`, `ABS_RY`, `ABS_Z`, `ABS_RZ`, and SDL's mapping of an unknown pad
/// (with RX/RY present) takes `ABS_Z`/`ABS_RZ` as the left/right trigger. Windows DirectInput: Z axis, Z rotation.
#[test]
fn gamepad_is_two_sticks_and_two_triggers_in_the_xbox_places() {
    let d = gamepad::GAMEPAD_REPORT_DESCRIPTOR;
    let (mut i, mut page, mut min, mut max) = (0, 0u32, 0i64, 0i64);
    let mut pending: Vec<u32> = Vec::new();
    let mut axes: Vec<(u32, i64, i64)> = Vec::new();
    while i < d.len() {
        let p = d[i];
        let n = [0, 1, 2, 4][(p & 3) as usize];
        let data = &d[i + 1..i + 1 + n];
        let u = data.iter().rev().fold(0u32, |a, &b| a << 8 | u32::from(b));
        let s = match n {
            1 => i64::from(data[0] as i8),
            2 => i64::from(i16::from_le_bytes([data[0], data[1]])),
            _ => i64::from(u),
        };
        match p & 0xFC {
            0x04 => page = u,
            0x14 => min = s,
            0x24 => max = s,
            0x08 if page == 0x01 => pending.push(u),
            0x80 => {
                if page == 0x01 {
                    axes.extend(pending.iter().map(|&u| (u, min, max)));
                }
                pending.clear();
            }
            0xA0 => pending.clear(), // the collection's own usage (Game Pad)
            _ => {}
        }
        i += 1 + n;
    }
    assert_eq!(
        axes,
        vec![
            (0x30, -32767, 32767), // X: left stick
            (0x31, -32767, 32767), // Y
            (0x33, -32767, 32767), // Rx: right stick
            (0x34, -32767, 32767), // Ry
            (0x32, 0, 32767),      // Z: left trigger, released at 0
            (0x35, 0, 32767),      // Rz: right trigger
        ]
    );
    assert_eq!(gamepad::TRIGGER_MAX as i64, 32767);
    assert_eq!(gamepad::AXIS_MAX as i64, 32767);
}

#[test]
fn bits_for_a_range() {
    assert_eq!(bits_needed(0, 1), 1);
    assert_eq!(bits_needed(0, 255), 8);
    assert_eq!(bits_needed(0, 0x3FF), 10);
    assert_eq!(bits_needed(-127, 127), 8);
    assert_eq!(bits_needed(-128, 127), 8);
    assert_eq!(bits_needed(-129, 127), 9);
    assert_eq!(bits_needed(-32767, 32767), 16);
}
