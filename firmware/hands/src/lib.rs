//! The STM32F723's ("hands") side of the two-chip steno (ARCHITECTURE.md 5): everything that needs no hardware, so
//! it is tested on the host.
//!
//! - [`capture`]: which keys are steno keys, and the stroke a chord of them makes (keymux's `ChordState`, [`chord`]).
//! - [`link`]: the SPI link's state: hello, heartbeat, strokes in flight and resent, the brain alive or lost.
//! - [`typing`]: the brain's text as US QWERTY keyboard reports and backspaces; [`combo`]: Plover's key
//!   combinations.
//! - [`unicode`]: how each character reaches the screen on Linux, Windows and macOS, and which of them the host is.
//! - [`tagteam`]: the vendor HID reports 0x80-0x86 (protocol 6): keymux's handshake, brain updates relayed over the
//!   link, the brain's status, the ROM loader's byte streams, Unicode / offload / engine command reports.
//! - [`depthstroke`]: judging the steno keys by depth and speed (brush rejection, grouping, early commit), a profile
//!   setting that is off by default.
//! - [`lights`]: the steno keys for the steno LED look.
//! - [`mode`]: steno on the board, or plain keys (keymux does steno) when the brain is absent: switched only with
//!   every key up.
//! - [`scankeys`]: one scan's keys through steno and the calibration mute.
//! - [`watch`]: when to reset a brain that stopped answering.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(
    clippy::cast_possible_truncation,
    clippy::doc_markdown,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::too_many_lines,
    clippy::items_after_statements
)]

pub mod capture;
pub mod chord;
pub mod combo;
pub mod crack;
pub mod depthstroke;
pub mod lights;
pub mod link;
pub mod mode;
pub mod release;
pub mod scankeys;
pub mod tagteam;
pub mod typing;
pub mod typist;
pub mod unicode;
pub mod watch;
pub mod window;
