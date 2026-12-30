//! What the brain's last panic was, kept across the restart that follows it: the glue's panic handler writes a
//! [`Record`] into memory a reset does not clear (the ESP32-S3's RTC fast RAM), and the next start reads it back
//! for the log and the status (`steno_protocol::dict::detail::start`, `lykboard-calib brain status`). Before this the
//! brain that panicked sat silent until the F723 reset it, and what had happened was gone with the reset.
//!
//! No allocation anywhere here: a panic may be the allocator's own (no room left).

use steno_protocol::dict::{Detail, detail::start as at};

/// The bytes kept.
pub const LEN: usize = 128;
/// Program counters of the panic's backtrace kept.
pub const PCS: usize = 4;
/// Bytes of text kept: `file.rs:line message`, cut.
pub const TEXT: usize = 80;
/// Panics this soon after the start count as early ones ([`Record::early`]).
pub const EARLY_MS: u32 = 10_000;
/// After this many early panics in a row the brain stays down instead of starting again (the F723 then finds no
/// brain, as it did before, rather than one that restarts for ever).
pub const EARLY_LIMIT: u8 = 3;

const MAGIC: [u8; 4] = *b"LYKC";

/// The last panic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    /// Panics since the memory was last cleared (a power-up clears it)
    pub count: u32,
    /// The brain's uptime when it panicked, ms
    pub uptime_ms: u32,
    pub line: u32,
    /// Panics in a row within [`EARLY_MS`] of their start
    pub early: u8,
    /// No start has read it yet ([`Record::seen`]): the start that reads it is the one that followed it
    pub fresh: bool,
    pub pcs: [u32; PCS],
    pub text: [u8; TEXT],
}

fn sum(bytes: &[u8]) -> u16 {
    bytes.iter().fold(0x5A5Au16, |s, &b| {
        s.rotate_left(1).wrapping_add(u16::from(b))
    })
}

/// Text written into a fixed buffer, cut where it ends.
struct Cut<'b> {
    out: &'b mut [u8],
    at: usize,
}

impl core::fmt::Write for Cut<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &b in s.as_bytes() {
            let Some(slot) = self.out.get_mut(self.at) else {
                break;
            };
            // One line of plain text
            *slot = if b.is_ascii_graphic() || b == b' ' {
                b
            } else {
                b'?'
            };
            self.at += 1;
        }
        Ok(())
    }
}

impl Record {
    /// What `kept` holds, if it holds a record (anything else: no panic since the power came up).
    pub fn read(kept: &[u8; LEN]) -> Option<Self> {
        if kept[..4] != MAGIC
            || u16::from_le_bytes([kept[LEN - 2], kept[LEN - 1]]) != sum(&kept[..LEN - 2])
        {
            return None;
        }
        let word =
            |at: usize| u32::from_le_bytes([kept[at], kept[at + 1], kept[at + 2], kept[at + 3]]);
        let mut pcs = [0; PCS];
        for (i, pc) in pcs.iter_mut().enumerate() {
            *pc = word(20 + 4 * i);
        }
        let mut text = [0; TEXT];
        text.copy_from_slice(&kept[36..36 + TEXT]);
        Some(Self {
            count: word(4),
            uptime_ms: word(8),
            line: word(12),
            early: kept[16],
            fresh: kept[17] != 0,
            pcs,
            text,
        })
    }

    /// A panic at `file:line` saying `message`, `uptime_ms` after the start, into `kept` (which may hold the one
    /// before: the count goes on). Returns the record written.
    pub fn write(
        kept: &mut [u8; LEN],
        uptime_ms: u32,
        file: &str,
        line: u32,
        message: &dyn core::fmt::Display,
        pcs: &[u32],
    ) -> Self {
        use core::fmt::Write as _;
        let before = Self::read(kept);
        let mut text = [0u8; TEXT];
        let mut cut = Cut {
            out: &mut text,
            at: 0,
        };
        // The file's own name: the path before it says nothing a line number does not
        let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
        let _ = write!(cut, "{name}:{line} {message}");
        let mut kept_pcs = [0; PCS];
        for (slot, &pc) in kept_pcs.iter_mut().zip(pcs) {
            *slot = pc;
        }
        let record = Self {
            count: before.map_or(0, |b| b.count).saturating_add(1),
            uptime_ms,
            line,
            early: if uptime_ms < EARLY_MS {
                before.map_or(0, |b| b.early).saturating_add(1)
            } else {
                0
            },
            fresh: true,
            pcs: kept_pcs,
            text,
        };
        kept[..4].copy_from_slice(&MAGIC);
        kept[4..8].copy_from_slice(&record.count.to_le_bytes());
        kept[8..12].copy_from_slice(&record.uptime_ms.to_le_bytes());
        kept[12..16].copy_from_slice(&record.line.to_le_bytes());
        kept[16] = record.early;
        kept[17] = 1;
        kept[18..20].fill(0);
        for (i, pc) in record.pcs.iter().enumerate() {
            kept[20 + 4 * i..24 + 4 * i].copy_from_slice(&pc.to_le_bytes());
        }
        kept[36..36 + TEXT].copy_from_slice(&record.text);
        kept[36 + TEXT..LEN - 2].fill(0);
        let check = sum(&kept[..LEN - 2]);
        kept[LEN - 2..].copy_from_slice(&check.to_le_bytes());
        record
    }

    /// A start has read the record in `kept`: the next start is not the one that followed it.
    pub fn seen(kept: &mut [u8; LEN]) {
        if Self::read(kept).is_some() {
            kept[17] = 0;
            let check = sum(&kept[..LEN - 2]);
            kept[LEN - 2..].copy_from_slice(&check.to_le_bytes());
        }
    }

    /// Whether the brain should stay down after this panic: too many right after a start, one after another.
    pub const fn stay_down(&self) -> bool {
        self.early >= EARLY_LIMIT
    }

    /// The text as far as it goes.
    pub fn text(&self) -> &str {
        let end = self.text.iter().position(|&b| b == 0).unwrap_or(TEXT);
        core::str::from_utf8(&self.text[..end]).unwrap_or("")
    }
}

/// The status page: why the brain last started (`reason`: the chip's reset reason as a number, 0 unknown) and the
/// last panic, if one is kept.
pub fn page(reason: u16, last: Option<&Record>) -> Detail {
    let mut d = Detail::new(at::PAGE);
    d.set(at::RESET_REASON, u64::from(reason));
    if let Some(r) = last {
        d.set(at::PANICS, u64::from(r.count));
        d.set(at::PANIC_UPTIME_S, u64::from(r.uptime_ms / 1000));
        d.set(at::FOLLOWED, u64::from(r.fresh));
        d.set(at::PANIC_PC, u64::from(r.pcs[0] & 0xFFFF));
        d.set(at::PANIC_PC + 1, u64::from(r.pcs[0] >> 16));
        d.set(at::PANIC_PC + 2, u64::from(r.pcs[1] & 0xFFFF));
        d.set(at::PANIC_PC + 3, u64::from(r.pcs[1] >> 16));
        for (i, pair) in r.text.chunks(2).take(at::TEXT_VALUES).enumerate() {
            d.set(
                at::TEXT + i,
                u64::from(u16::from_le_bytes([
                    pair[0],
                    pair.get(1).copied().unwrap_or(0),
                ])),
            );
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::{EARLY_LIMIT, LEN, Record, page};
    use steno_protocol::dict::{Detail, detail};

    #[test]
    fn a_panic_is_kept_counted_and_read_back_and_garbage_is_no_record() {
        let mut kept = [0u8; LEN];
        assert_eq!(Record::read(&kept), None, "cleared memory");
        kept.fill(0xA7);
        assert_eq!(Record::read(&kept), None, "whatever the RAM held");
        let first = Record::write(
            &mut kept,
            9_000_000,
            "/home/x/firmware/brain-core/src/steno.rs",
            1234,
            &"memory allocation of 2216512 bytes failed",
            &[0x4200_1234, 0x4200_5678, 3, 4, 5],
        );
        assert_eq!(Record::read(&kept), Some(first));
        assert!(first.fresh);
        // The start after it reads it, once
        let mut read = kept;
        Record::seen(&mut read);
        assert_eq!(
            Record::read(&read),
            Some(Record {
                fresh: false,
                ..first
            })
        );
        assert_eq!(
            first.text(),
            "steno.rs:1234 memory allocation of 2216512 bytes failed"
        );
        assert_eq!((first.count, first.early), (1, 0));
        assert_eq!(first.pcs, [0x4200_1234, 0x4200_5678, 3, 4]);
        // A bit flipped: not believed
        let mut torn = kept;
        torn[40] ^= 1;
        assert_eq!(Record::read(&torn), None);
        // The next one counts on; a long message is cut, not written past its room
        let long = "x".repeat(400);
        let second = Record::write(&mut kept, 20_000, "main.rs", 7, &long.as_str(), &[]);
        assert_eq!((second.count, second.text().len()), (2, super::TEXT));
        assert!(second.text().starts_with("main.rs:7 xxx"));
    }

    #[test]
    fn panics_right_after_the_start_stop_the_restarts_and_a_late_one_starts_the_count_again() {
        let mut kept = [0u8; LEN];
        for n in 1..=EARLY_LIMIT {
            let r = Record::write(&mut kept, 500, "main.rs", 1, &"at the start", &[]);
            assert_eq!(r.stay_down(), n == EARLY_LIMIT, "panic {n}");
        }
        let late = Record::write(&mut kept, 60_000, "steno.rs", 2, &"later", &[]);
        assert!(!late.stay_down());
        assert_eq!((late.early, late.count), (0, u32::from(EARLY_LIMIT) + 1));
    }

    #[test]
    fn the_start_page_says_why_the_brain_started_and_what_its_last_panic_was() {
        let mut kept = [0u8; LEN];
        let r = Record::write(
            &mut kept,
            3_723_000,
            "src/steno.rs",
            88,
            &"index out of bounds",
            &[0x4201_ABCD, 0x4202_0010],
        );
        let d = page(3, Some(&r));
        assert_eq!(Detail::read(&d.encode(1)), Some(d));
        let mut text = alloc::string::String::new();
        detail::write_start(&d, &mut text).expect("written");
        assert!(text.contains("software"), "{text}");
        assert!(text.contains("1 panic"), "{text}");
        assert!(text.contains("this start followed it"), "{text}");
        assert!(text.contains("steno.rs:88 index out of bounds"), "{text}");
        assert!(text.contains("0x4201abcd 0x42020010"), "{text}");
        assert!(text.contains("3723 s"), "{text}");
        // None kept
        let mut text = alloc::string::String::new();
        detail::write_start(&page(1, None), &mut text).expect("written");
        assert!(text.contains("power-on"), "{text}");
        assert!(text.contains("no panic kept"), "{text}");
    }
}
