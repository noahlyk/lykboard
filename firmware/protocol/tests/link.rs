//! Round trips and fuzz-style checks of the SPI frames and the tag-team reports.

#![allow(clippy::cast_possible_truncation, clippy::too_many_lines)]

use steno_protocol::link::{
    BrainState, CommandKind, Error, FRAME_LEN, Header, MAX_CHUNK, MAX_PAYLOAD, MAX_TEXT, Message,
    Part, Seq, decode, text_pieces,
};
use steno_protocol::tagteam::{
    self, BrainStatus, BrainUpdate, Hello, Offload, REPORT_LEN, RomLoader, RomOp, RomReply,
    StenoCommand, UnicodeRequest, UpdateOp, UpdateReply,
};

/// xorshift64*, enough for property-style tests without a crate.
struct Rng(u64);
impl Rng {
    const fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
    /// Random UTF-8 of at most `max` bytes, multi-byte characters included.
    fn text(&mut self, max: usize) -> String {
        let mut s = String::new();
        loop {
            let c = match self.below(4) {
                0 => char::from_u32(0x20 + self.below(0x5F) as u32).unwrap(),
                1 => char::from_u32(0xA0 + self.below(0x500) as u32).unwrap_or('x'),
                2 => char::from_u32(0x4E00 + self.below(0x100) as u32).unwrap(),
                _ => char::from_u32(0x1F600 + self.below(0x40) as u32).unwrap(),
            };
            if s.len() + c.len_utf8() > max {
                return s;
            }
            s.push(c);
        }
    }
}

fn round_trip(m: &Message<'_>, h: Header) {
    let mut frame = [0u8; FRAME_LEN];
    m.encode(h, &mut frame).unwrap();
    let (h2, m2) = decode(&frame).unwrap();
    assert_eq!(h2, h);
    assert_eq!(&m2, m);
}

#[test]
fn every_message_round_trips() {
    let h = Header {
        seq: 7,
        ack: 6,
        flags: 0,
    };
    let text = "Hello, wörld ✓";
    let data = [1u8, 2, 3, 4, 5];
    for m in [
        Message::Idle,
        Message::Heartbeat { uptime_ms: 123_456 },
        Message::Ack {
            of_seq: 99,
            code: 3,
        },
        Message::Hello {
            caps: 0xDEAD_BEEF,
            fw: b"0.1.0+45.g79dba2e.dirty",
        },
        Message::Stroke {
            bits: 0x7F_FFFF,
            repeat: 2,
            time_ms: 42,
        },
        Message::Stroke {
            bits: 1,
            repeat: 0,
            time_ms: u32::MAX,
        },
        Message::ResetContext,
        Message::Options {
            spaces_after: true,
            start_attached: false,
            start_capitalized: true,
        },
        Message::PartBegin {
            part: Part::Lexicon,
            size: 28_253_768,
            crc: 0x1234_5678,
            version: 12,
        },
        Message::PartChunk {
            part: Part::Image,
            offset: 4096,
            data: &data,
        },
        Message::PartCommit { part: Part::Dict },
        Message::PartAbort { part: Part::Image },
        Message::OffloadAnswer {
            for_seq: 5,
            text: b"computer",
        },
        Message::RaceAnswer {
            id: 9,
            blob_id: 0x28e9_88aa_5b57_e14a,
            reading: Some("café".as_bytes()),
        },
        Message::RaceAnswer {
            id: 10,
            blob_id: 7,
            reading: None,
        },
        Message::RaceAnswer {
            id: 11,
            blob_id: 7,
            reading: Some(b""),
        },
        Message::DictRequest {
            report: &[0x89; tagteam::REPORT_LEN],
        },
        Message::DictReply {
            report: &[0x8B; tagteam::REPORT_LEN],
        },
        Message::HelloReply {
            caps: 3,
            slot: 1,
            blob_id: 0x28e9_88aa_5b57_e14a,
            dict_version: 9,
            fw: b"brain 0.1.0",
        },
        Message::Output {
            stroke_seq: 12,
            backspaces: 3,
            text: text.as_bytes(),
        },
        Message::Command {
            stroke_seq: 12,
            kind: CommandKind::KeyCombo,
            text: b"Control_L(BackSpace)",
        },
        Message::Status {
            state: BrainState::Updating,
            slot: 0,
            detail: 7,
            uptime_ms: 1,
        },
        Message::Host {
            caps: tagteam::caps::SOLVER_OFFLOAD,
        },
        Message::SolverOffload {
            stroke_seq: 3,
            lane: true,
            outline: b"KOPL/+PU/+TER",
            context: b"the ",
        },
    ] {
        round_trip(&m, h);
    }
}

#[test]
fn the_largest_payloads_fit_and_one_more_byte_does_not() {
    let h = Header {
        seq: 1,
        ack: 0,
        flags: 0,
    };
    let text = "a".repeat(MAX_TEXT);
    round_trip(
        &Message::Output {
            stroke_seq: 1,
            backspaces: 0,
            text: text.as_bytes(),
        },
        h,
    );
    let data = vec![0xAB; MAX_CHUNK];
    round_trip(
        &Message::PartChunk {
            part: Part::Dict,
            offset: 0,
            data: &data,
        },
        h,
    );
    let mut frame = [0u8; FRAME_LEN];
    let long = "a".repeat(MAX_TEXT + 1);
    assert_eq!(
        Message::Output {
            stroke_seq: 1,
            backspaces: 0,
            text: long.as_bytes()
        }
        .encode(h, &mut frame),
        Err(Error::TooLong)
    );
    let data = vec![0; MAX_CHUNK + 1];
    assert_eq!(
        Message::PartChunk {
            part: Part::Dict,
            offset: 0,
            data: &data
        }
        .encode(h, &mut frame),
        Err(Error::TooLong)
    );
}

#[test]
fn an_idle_bus_and_a_corrupted_frame_read_as_nothing() {
    assert_eq!(decode(&[0u8; FRAME_LEN]).unwrap_err(), Error::NoFrame);
    assert_eq!(decode(&[0xFF; FRAME_LEN]).unwrap_err(), Error::NoFrame);
    let mut frame = [0u8; FRAME_LEN];
    Message::Stroke {
        bits: 0x1234,
        repeat: 0,
        time_ms: 9,
    }
    .encode(
        Header {
            seq: 3,
            ack: 2,
            flags: 0,
        },
        &mut frame,
    )
    .unwrap();
    // Every single-bit flip is caught (magic, version or CRC)
    for byte in 0..FRAME_LEN {
        for bit in 0..8 {
            let mut bad = frame;
            bad[byte] ^= 1 << bit;
            assert!(
                decode(&bad).is_err(),
                "flip at byte {byte} bit {bit} accepted"
            );
        }
    }
}

#[test]
fn another_link_version_is_refused() {
    let mut frame = [0u8; FRAME_LEN];
    Message::Idle
        .encode(
            Header {
                seq: 1,
                ack: 0,
                flags: 0,
            },
            &mut frame,
        )
        .unwrap();
    frame[1] = 1;
    assert_eq!(decode(&frame).unwrap_err(), Error::Version(1));
}

/// Random bytes with a valid magic, version and CRC: decoding never panics and anything accepted re-encodes to the
/// same frame.
#[test]
fn random_frames_never_panic_and_accepted_ones_re_encode_identically() {
    let mut rng = Rng(0x5EED_1234);
    let mut accepted = 0;
    for _ in 0..200_000 {
        let mut frame = [0u8; FRAME_LEN];
        // Mostly short payloads of small bytes, so well-formed ones turn up often
        let len = if rng.below(2) == 0 {
            rng.below(16)
        } else {
            rng.below(MAX_PAYLOAD as u64 + 20)
        } as usize;
        frame[0] = 0xB7;
        frame[1] = steno_protocol::link::LINK_VERSION;
        frame[2] = [
            0x00, 0x01, 0x02, 0x10, 0x11, 0x12, 0x13, 0x14, 0x20, 0x21, 0x22, 0x23, 0x24, 0x90,
            0x91, 0x92, 0x93, 0x94, 0x55,
        ][rng.below(19) as usize];
        frame[3] = rng.below(4) as u8;
        frame[4..8].copy_from_slice(&rng.bytes(4));
        frame[8..10].copy_from_slice(&(len as u16).to_le_bytes());
        let small = rng.below(2) == 0;
        let payload: Vec<u8> = rng
            .bytes(len.min(MAX_PAYLOAD))
            .into_iter()
            .map(|b| if small { b % 3 } else { b })
            .collect();
        frame[10..10 + payload.len()].copy_from_slice(&payload);
        let crc = steno_protocol::crc::crc32(&frame[..FRAME_LEN - 4]);
        frame[FRAME_LEN - 4..].copy_from_slice(&crc.to_le_bytes());
        if let Ok((h, m)) = decode(&frame) {
            accepted += 1;
            let mut again = [0u8; FRAME_LEN];
            m.encode(h, &mut again).unwrap();
            assert_eq!(again[..], frame[..], "{m:?}");
        }
    }
    assert!(
        accepted > 1000,
        "only {accepted} random frames were well formed"
    );
}

#[test]
fn random_messages_round_trip() {
    let mut rng = Rng(77);
    for _ in 0..20_000 {
        let text = rng.text(MAX_TEXT);
        let n = rng.below(MAX_CHUNK as u64 + 1) as usize;
        let data = rng.bytes(n);
        let outline = rng.text(60);
        let context = rng.text(MAX_PAYLOAD - 4 - outline.len());
        let m = match rng.below(6) {
            0 => Message::Output {
                stroke_seq: rng.next() as u16,
                backspaces: rng.next() as u16,
                text: text.as_bytes(),
            },
            1 => Message::PartChunk {
                part: Part::Lexicon,
                offset: rng.next() as u32,
                data: &data,
            },
            2 => Message::Stroke {
                bits: rng.next() as u32,
                repeat: rng.below(3) as u8,
                time_ms: rng.next() as u32,
            },
            3 => Message::Command {
                stroke_seq: 1,
                kind: CommandKind::Engine,
                text: text.as_bytes(),
            },
            4 => Message::SolverOffload {
                stroke_seq: 2,
                lane: rng.below(2) == 1,
                outline: outline.as_bytes(),
                context: context.as_bytes(),
            },
            _ => Message::HelloReply {
                caps: rng.next() as u32,
                slot: 1,
                blob_id: rng.next(),
                dict_version: 3,
                fw: b"x",
            },
        };
        round_trip(
            &m,
            Header {
                seq: rng.next() as u16,
                ack: rng.next() as u16,
                flags: rng.below(4) as u8,
            },
        );
    }
}

#[test]
fn text_is_cut_on_character_boundaries_and_joins_back() {
    let mut rng = Rng(3);
    for _ in 0..2000 {
        let text = rng.text(1000);
        let max = 4 + rng.below(300) as usize;
        let pieces: Vec<&str> = text_pieces(&text, max).collect();
        assert!(pieces.iter().all(|p| !p.is_empty() && p.len() <= max));
        assert_eq!(pieces.concat(), text);
    }
}

#[test]
fn sequence_numbers_skip_zero() {
    let mut seq = Seq::new();
    assert_eq!(seq.next(), 1);
    for _ in 0..65_533 {
        seq.next();
    }
    assert_eq!(seq.last(), 65_534);
    assert_eq!(seq.next(), 65_535);
    assert_eq!(seq.next(), 1);
}

#[test]
fn tag_team_reports_round_trip() {
    let hello = Hello {
        version: tagteam::TAGTEAM_VERSION,
        caps: tagteam::caps::UNICODE | tagteam::caps::STENO_ON_BOARD,
        blob_id: 0x28e9_88aa_5b57_e14a,
        dict_version: 268_857,
        board_fw: b"0.1.0+148.g1b624d9",
        brain_fw: b"0.1.0+148.g1b624d9.dirty",
    };
    let r = hello.encode();
    let back = Hello::decode(&r).unwrap();
    assert_eq!(back.caps, hello.caps);
    assert_eq!(back.board_fw, hello.board_fw);
    // A version longer than 22 bytes is cut, on a character boundary
    assert_eq!(back.brain_fw, &hello.brain_fw[..22]);
    let long = Hello {
        brain_fw: "0.1.0+ééééééééé".as_bytes(),
        ..hello
    };
    let r = long.encode();
    assert!(std::str::from_utf8(Hello::decode(&r).unwrap().brain_fw).is_ok());

    let c = StenoCommand {
        more: false,
        kind: 0,
        text: b"run:browser",
    };
    assert_eq!(StenoCommand::decode(&c.encode().unwrap()).unwrap(), c);
    let u = UnicodeRequest {
        id: 9,
        more: false,
        text: "naïve “quotes”".as_bytes(),
    };
    assert_eq!(UnicodeRequest::decode(&u.encode().unwrap()).unwrap(), u);
    let up = BrainUpdate {
        target: Part::Dict,
        op: UpdateOp::Chunk,
        offset: 1 << 20,
        data: &[9; 56],
    };
    assert_eq!(BrainUpdate::decode(&up.encode().unwrap()).unwrap(), up);
    let rom = RomLoader {
        op: RomOp::Enter,
        baud: 115_200,
        data: &[],
    };
    assert_eq!(RomLoader::decode(&rom.encode().unwrap()).unwrap(), rom);
    let off = Offload::Answer {
        id: 4,
        text: b"computer",
    };
    assert_eq!(Offload::decode(&off.encode().unwrap()).unwrap(), off);
    // A question keeps the outline whole and the end of the context, cut on a character boundary
    let context = "é".repeat(40);
    let q = Offload::question(7, true, b"KOPL/+PU/+TER", context.as_bytes()).unwrap();
    let qr = q.encode().unwrap();
    let Offload::Question {
        id,
        lane,
        outline,
        context: kept,
    } = Offload::decode(&qr).unwrap()
    else {
        panic!("a question")
    };
    assert_eq!((id, lane, outline), (7, true, &b"KOPL/+PU/+TER"[..]));
    assert!(kept.len() <= tagteam::OFFLOAD_QUESTION - outline.len());
    assert!(context.ends_with(std::str::from_utf8(kept).unwrap()));
    assert!(Offload::question(1, false, &[b'S'; 58], b"").is_err());
    // A verified answer (the race) carries the blob id, and tells no reading from an empty one
    for reading in [Some("café".as_bytes()), Some(&b""[..]), None] {
        let verified = Offload::Verified {
            id: 0xBEEF,
            blob_id: 0x28e9_88aa_5b57_e14a,
            reading,
        };
        assert_eq!(
            Offload::decode(&verified.encode().unwrap()).unwrap(),
            verified
        );
    }
    let long = [b'a'; tagteam::OFFLOAD_VERIFIED_TEXT + 1];
    assert!(
        Offload::Verified {
            id: 1,
            blob_id: 1,
            reading: Some(&long),
        }
        .encode()
        .is_err()
    );
    // No reading with text, or a flag other than 0 or 1: malformed
    let mut bad = Offload::Verified {
        id: 1,
        blob_id: 1,
        reading: None,
    }
    .encode()
    .unwrap();
    bad[5] = 1;
    assert!(Offload::decode(&bad).is_err());
    bad[5] = 0;
    bad[4] = 2;
    assert!(Offload::decode(&bad).is_err());
    // What a question keeps of the context is what `offload_context` says
    assert_eq!(
        kept,
        tagteam::offload_context(outline.len(), context.as_bytes())
    );
    let reply = UpdateReply {
        status: tagteam::status::BRAIN,
        code: steno_protocol::link::ack::BAD_CRC,
        target: Part::Lexicon,
        op: UpdateOp::Commit,
        taken: 37_700_000,
    };
    assert_eq!(UpdateReply::decode(&reply.encode()).unwrap(), reply);
    let st = BrainStatus {
        flags: tagteam::status_flags::FITTED | tagteam::status_flags::UP,
        state: 1,
        slot: 1,
        detail: 0,
        caps: 0x1F,
        blob_id: 0x28e9_88aa_5b57_e14a,
        dict_version: 3,
        errors: 2,
        dropped: 0,
        agreed: tagteam::caps::UNICODE,
        fw: b"0.1.0+3.g0123456",
        no_frames: 513,
        no_frame_head: [0x5B, 0x81, 0xFF, 0x00],
    };
    assert_eq!(BrainStatus::decode(&st.encode()).unwrap(), st);
    let rr = RomReply {
        status: 0,
        op: RomOp::Read,
        data: &[0xC0; 60],
    };
    assert_eq!(RomReply::decode(&rr.encode().unwrap()).unwrap(), rr);
    assert_eq!(
        RomLoader::decode(
            &RomLoader {
                op: RomOp::Baud,
                baud: 921_600,
                data: &[]
            }
            .encode()
            .unwrap()
        )
        .unwrap()
        .op,
        RomOp::Baud
    );
}

#[test]
fn random_tag_team_reports_never_panic() {
    let mut rng = Rng(11);
    for _ in 0..100_000 {
        let mut r = [0u8; REPORT_LEN];
        r.copy_from_slice(&rng.bytes(REPORT_LEN));
        r[0] = 0x80 + rng.below(8) as u8;
        let _ = Hello::decode(&r);
        let _ = StenoCommand::decode(&r);
        let _ = UnicodeRequest::decode(&r);
        let _ = BrainUpdate::decode(&r);
        let _ = RomLoader::decode(&r);
        let _ = Offload::decode(&r);
        let _ = UpdateReply::decode(&r);
        let _ = BrainStatus::decode(&r);
        let _ = RomReply::decode(&r);
    }
}

#[test]
fn a_job_runs_only_when_both_sides_have_it() {
    use tagteam::caps::{CMD_KEYS, SOLVER_OFFLOAD, UNICODE};
    const { assert!(tagteam::cmd::FIRST >= 0x80 && tagteam::cmd::STENO_COMMAND <= tagteam::cmd::LAST) };
    assert_eq!(
        tagteam::agreed(CMD_KEYS | UNICODE, UNICODE | SOLVER_OFFLOAD),
        UNICODE
    );
}

/// The ROM loader's framing: SLIP round trips with every byte that needs escaping, a banner before the first
/// frame is ignored, packets come out as `esptool` writes them.
#[test]
fn esp_rom_packets_frame_and_parse() {
    use steno_protocol::esp_rom::{self, Response, Slip, op};
    let mut out = Vec::new();
    esp_rom::sync(&mut |b| out.push(b));
    assert_eq!(out.first(), Some(&0xC0));
    assert_eq!(out.last(), Some(&0xC0));
    let mut slip = Slip::<4096>::new();
    let mut banner: Vec<u8> = b"ESP-ROM:esp32s3-20210327\r\nwaiting for download\r\n".to_vec();
    banner.extend_from_slice(&out);
    let frames: Vec<Vec<u8>> = banner
        .iter()
        .filter_map(|&b| slip.feed(b).map(<[u8]>::to_vec))
        .collect();
    assert_eq!(frames.len(), 1);
    let (code, sum, data) = esp_rom::parse_command(&frames[0]).unwrap();
    assert_eq!((code, sum, data.len()), (op::SYNC, 0, 36));
    assert_eq!(&data[..4], &[0x07, 0x07, 0x12, 0x20]);
    // A data block full of bytes that need escaping
    let block: Vec<u8> = (0..esp_rom::FLASH_BLOCK)
        .map(|i| [0xC0, 0xDB, 7][i % 3])
        .collect();
    let mut out = Vec::new();
    esp_rom::flash_data(3, &block, &mut |b| out.push(b));
    assert!(out[1..out.len() - 1].iter().all(|&b| b != 0xC0));
    let frame = out
        .iter()
        .find_map(|&b| slip.feed(b).map(<[u8]>::to_vec))
        .unwrap();
    let (code, sum, data) = esp_rom::parse_command(&frame).unwrap();
    assert_eq!(code, op::FLASH_DATA);
    assert_eq!(sum, esp_rom::checksum(&data[16..]));
    assert_eq!(u32::from_le_bytes(data[4..8].try_into().unwrap()), 3);
    assert_eq!(&data[16..], &block[..]);
    // A short last block is padded with 0xFF
    let mut out = Vec::new();
    esp_rom::flash_data(0, &[1, 2, 3], &mut |b| out.push(b));
    let frame = out
        .iter()
        .find_map(|&b| slip.feed(b).map(<[u8]>::to_vec))
        .unwrap();
    let (_, _, data) = esp_rom::parse_command(&frame).unwrap();
    assert_eq!(data.len(), 16 + esp_rom::FLASH_BLOCK);
    assert!(data[19..].iter().all(|&b| b == 0xFF));
    // FLASH_BEGIN: five words on the S3 ROM
    let mut out = Vec::new();
    esp_rom::flash_begin(5000, 0x2_0000, &mut |b| out.push(b));
    let frame = out
        .iter()
        .find_map(|&b| slip.feed(b).map(<[u8]>::to_vec))
        .unwrap();
    let (code, _, data) = esp_rom::parse_command(&frame).unwrap();
    assert_eq!((code, data.len()), (op::FLASH_BEGIN, 20));
    assert_eq!(u32::from_le_bytes(data[4..8].try_into().unwrap()), 5);
    // Responses, two status bytes (S3) or four (ESP32): status and error read the same
    let mut out = Vec::new();
    esp_rom::response(op::FLASH_END, 0, 1, 0x05, &mut |b| out.push(b));
    let frame = out
        .iter()
        .find_map(|&b| slip.feed(b).map(<[u8]>::to_vec))
        .unwrap();
    let r = Response::parse(&frame).unwrap();
    assert_eq!((r.op, r.ok(), r.error), (op::FLASH_END, false, 5));
    let four = [1, op::SYNC, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    assert!(Response::parse(&four).unwrap().ok());
    assert!(Response::parse(&[1, 8, 0, 0]).is_none());
    // SPI_FLASH_MD5: the digits before the status (two or four status bytes); a refusal has the status alone
    for status_len in [2u8, 4] {
        let mut f = vec![1, op::SPI_FLASH_MD5, 32 + status_len, 0, 0, 0, 0, 0];
        f.extend_from_slice(&[b'a'; 32]);
        f.extend(vec![0; usize::from(status_len)]);
        let r = Response::parse(&f).unwrap();
        assert!(r.ok());
        assert_eq!(r.md5, Some([b'a'; 32]));
    }
    let refused = [1, op::SPI_FLASH_MD5, 2, 0, 0, 0, 0, 0, 1, 5];
    let r = Response::parse(&refused).unwrap();
    assert_eq!((r.ok(), r.error, r.md5), (false, 5, None));
    assert_eq!(esp_rom::checksum(&[]), 0xEF);
}

#[test]
fn dictionary_reports_travel_whole_or_not_at_all() {
    let mut frame = [0u8; FRAME_LEN];
    let short = Message::DictRequest { report: &[1; 10] };
    assert!(
        short
            .encode(
                Header {
                    seq: 1,
                    ack: 0,
                    flags: 0
                },
                &mut frame
            )
            .is_err()
    );
    let r = [7u8; tagteam::REPORT_LEN];
    Message::DictReply { report: &r }
        .encode(
            Header {
                seq: 2,
                ack: 1,
                flags: 0,
            },
            &mut frame,
        )
        .unwrap();
    // A length that is not a report's is refused (the CRC fixed up after the change)
    frame[8] = 63;
    let crc = steno_protocol::crc::crc32(&frame[..FRAME_LEN - 4]);
    frame[FRAME_LEN - 4..].copy_from_slice(&crc.to_le_bytes());
    assert!(decode(&frame).is_err());
}
