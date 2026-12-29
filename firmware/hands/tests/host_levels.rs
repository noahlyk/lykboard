//! The PC's levels for the knob meters (tag-team 0x91 `HOST_LEVELS`): offered always, brain or not; decoded, kept
//! with the time they came, taken once by the LEDs; a malformed one refused.

use steno_hands::link::HandsLink;
use steno_hands::tagteam::TagTeam;
use steno_protocol::tagteam::{HostLevels, REPORT_LEN, caps, cmd, status};

fn ask(
    team: &mut TagTeam,
    link: &mut HandsLink,
    r: &[u8; REPORT_LEN],
    now: u32,
) -> [u8; REPORT_LEN] {
    team.request(link, r, b"test", 0, now).expect("an answer")
}

#[test]
fn the_wire_layout_round_trips() {
    let l = HostLevels {
        levels: [Some((790, true)), None, Some((1000, false))],
    };
    let r = l.encode();
    assert_eq!(
        &r[..9],
        &[cmd::HOST_LEVELS, 0b101, 0b001, 0x16, 0x03, 0, 0, 0xE8, 0x03]
    );
    assert!(r[9..].iter().all(|&b| b == 0));
    assert_eq!(HostLevels::decode(&r), Some(l));
    let mut bad = r;
    bad[1] |= 1 << 3;
    assert_eq!(HostLevels::decode(&bad), None);
    assert_eq!(caps::HOST_LEVELS, 1 << 14);
}

#[test]
fn the_board_keeps_them_for_the_leds_with_or_without_a_brain() {
    for fitted in [false, true] {
        let mut link = HandsLink::new(b"test", 0);
        let mut team = TagTeam::new(fitted);
        assert_ne!(
            team.board_caps(false) & caps::HOST_LEVELS,
            0,
            "offered (fitted {fitted})"
        );
        assert_eq!(team.take_host_levels(), None);
        let l = HostLevels {
            levels: [Some((420, false)), Some((1000, true)), None],
        };
        let a = ask(&mut team, &mut link, &l.encode(), 1234);
        assert_eq!(&a[..2], &[cmd::HOST_LEVELS, status::OK]);
        assert_eq!(team.take_host_levels(), Some((l, 1234)));
        assert_eq!(team.take_host_levels(), None, "taken once");
        let mut bad = l.encode();
        bad[1] = 0xFF;
        let a = ask(&mut team, &mut link, &bad, 1300);
        assert_eq!(&a[..2], &[cmd::HOST_LEVELS, status::BAD_ARGUMENT]);
        assert_eq!(team.take_host_levels(), None);
    }
}
