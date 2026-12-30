//! The answer to a first-up question on the wire: with the entry's rule for an F723 that reads it, and as it was
//! (five bytes) for one that does not.

use steno_protocol::link::{FRAME_LEN, FirstUp, Header, Message, decode};

fn frame(message: &Message<'_>) -> [u8; FRAME_LEN] {
    let mut frame = [0u8; FRAME_LEN];
    message
        .encode(
            Header {
                seq: 3,
                ack: 2,
                flags: 0,
            },
            &mut frame,
        )
        .unwrap();
    frame
}

#[test]
fn the_rule_goes_with_the_answer_and_comes_back() {
    for rule in [
        FirstUp::Unknown,
        FirstUp::No,
        FirstUp::Except(0),
        FirstUp::Except(0x000F_F000),
    ] {
        for send in [false, true] {
            let message = Message::SendEarly {
                stroke: 0x0012_3456,
                send,
                rule,
            };
            assert_eq!(decode(&frame(&message)).unwrap().1, message);
        }
    }
}

#[test]
fn an_answer_without_a_rule_is_the_message_of_before() {
    // Stroke and answer, nothing after: what an F723 from before takes (it refuses a longer one)
    let message = Message::SendEarly {
        stroke: 7,
        send: true,
        rule: FirstUp::Unknown,
    };
    let frame = frame(&message);
    assert_eq!(u16::from_le_bytes([frame[8], frame[9]]), 5);
}
