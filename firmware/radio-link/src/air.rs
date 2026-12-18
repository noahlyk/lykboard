//! The 2.4 GHz link between the keyboard (transmits) and the dongle (answers every packet).
//!
//! # Security
//!
//! Both ends share a 32-byte pair key, made on the PC and written to each over its own USB / UART wire
//! (`lykboard-calib radio pair`); it never goes over the air.
//!
//! - **Session**: the keyboard sends a random `kn` (HELLO), the dongle answers with a random `dn` (CHALLENGE); both
//!   are authenticated with HMAC-SHA256 under the pair key. Each direction's key is
//!   `HMAC(pair, direction || kn || dn)`. The dongle takes a new session into use only with the first data packet
//!   sealed under it, so a replayed HELLO changes nothing, and a replayed CHALLENGE does not carry the keyboard's `kn`.
//! - **Data** is ChaCha20-Poly1305; the nonce is a 32-bit packet counter that only goes up within a session (a
//!   session is replaced long before it could wrap). The dongle takes a counter once: replays and old packets are
//!   dropped. Answers are sealed the same way, so an acknowledgement cannot be forged.
//! - Only a data counter not seen before keeps keys down: `RELEASE_AFTER_MS` after the last one they go up.
//! - Every data packet has the same length, whatever it carries.
//! - A keyboard report equal to the one the host already has (the keepalive) keeps keys down but is not passed on.
//! - **Not hidden**: when packets are sent (key press timing), and an attacker who jams can stop the link; the dongle
//!   then releases every key.
//!
//! # Packets (first byte is the kind)
//!
//! | kind | bytes after it | direction |
//! |---|---|---|
//! | 1 HELLO | kn 16, mac 16 | keyboard |
//! | 2 CHALLENGE | dn 16, mac 16 | dongle |
//! | 3 DATA | counter 4, sealed 32, tag 16 | keyboard |
//! | 4 ACK | counter 4, sealed 8, tag 16 | dongle |
//! | 5 NO_SESSION | none (unauthenticated: costs an attacker nothing a jammer would not) | dongle |

use chacha20poly1305::aead::AeadInPlace;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, Tag};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::queue::ReportQueue;
use steno_common::hid::NkroReport;

use crate::report::{Held, Report};

pub const KEY_LEN: usize = 32;
pub const NONCE_LEN: usize = 16;
const MAC_LEN: usize = 16;
const TAG_LEN: usize = 16;
/// Plaintext of a data packet: kind and report, zero padded.
pub const DATA_PLAIN: usize = 32;
const ACK_PLAIN: usize = 8;
const HANDSHAKE_LEN: usize = 1 + NONCE_LEN + MAC_LEN;
pub const DATA_LEN: usize = 1 + 4 + DATA_PLAIN + TAG_LEN;
/// The longest packet on air.
pub const MAX_PACKET: usize = DATA_LEN;

const HELLO: u8 = 1;
const CHALLENGE: u8 = 2;
const DATA: u8 = 3;
const ACK: u8 = 4;
const NO_SESSION: u8 = 5;

/// RF channels, MHz above 2400. Spread over the band so one busy Wi-Fi channel cannot take all four.
pub const CHANNELS: [u8; 4] = [5, 31, 55, 79];
/// Failed sends on one channel before the keyboard moves on.
const TRIES_PER_CHANNEL: u8 = 2;
/// Silence after which the dongle starts looking for the keyboard on the other channels.
pub const SCAN_AFTER_MS: u32 = 250;
/// Its dwell on each while looking.
pub const DWELL_MS: u32 = 12;
/// How often the dongle hears from an idle keyboard in the Active power tier ...
pub const ACTIVE_KEEPALIVE_MS: u32 = 100;
/// ... and in the Idle tier.
///
/// It has to stay well under `SCAN_AFTER_MS`: a longer one makes the dongle start looking for the keyboard on the
/// other channels between two keepalives, and each keepalive then needs about six tries (about 6 times the radio
/// energy).
pub const IDLE_KEEPALIVE_MS: u32 = 200;
/// While anything is held down the keyboard repeats its state this often ...
pub const KEEPALIVE_HELD_MS: u32 = 20;
/// ... and the dongle releases everything after this much silence.
pub const RELEASE_AFTER_MS: u32 = 150;
/// Unanswered packets sent back to back after the last answer or key change: more than the dongle needs to go
/// round its channels.
const EAGER_TRIES: u16 = 64;
/// After those, bursts of this many (every channel twice) ...
const BURST: u16 = 16;
/// ... with a pause between them that doubles from the first to the second.
const PAUSE_MIN_MS: u32 = 100;
const PAUSE_MAX_MS: u32 = 2000;
/// A counter this high starts a new session.
const REKEY_AT: u32 = 1 << 31;

const _: () = assert!(IDLE_KEEPALIVE_MS + 25 < SCAN_AFTER_MS);

pub type PairKey = [u8; KEY_LEN];

/// A packet in a fixed buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet {
    buf: [u8; MAX_PACKET],
    len: u8,
}

impl Packet {
    pub fn from_slice(b: &[u8]) -> Option<Self> {
        let mut buf = [0; MAX_PACKET];
        buf.get_mut(..b.len())?.copy_from_slice(b);
        Some(Self {
            buf,
            len: b.len() as u8,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len as usize]
    }
}

fn mac(key: &PairKey, parts: &[&[u8]]) -> [u8; 32] {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    for p in parts {
        m.update(p);
    }
    m.finalize().into_bytes().into()
}

fn mac_ok(key: &PairKey, parts: &[&[u8]], got: &[u8]) -> bool {
    let mut m = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("HMAC takes any key length");
    for p in parts {
        m.update(p);
    }
    m.verify_truncated_left(got).is_ok()
}

/// A short public name for a pair key, for the host tool to see that both ends hold the same one.
pub fn fingerprint(key: &PairKey) -> [u8; 4] {
    let h = mac(key, &[b"lyk fingerprint"]);
    [h[0], h[1], h[2], h[3]]
}

/// The radio address (base and prefix) both ends listen on.
///
/// Derived from the key so that two lykboards on one desk do not collide. Not a secret. Bytes with long runs are avoided (they are easy to mistake for a preamble).
pub fn radio_address(key: &PairKey) -> [u8; 5] {
    let h: [u8; 32] = Sha256::digest(mac(key, &[b"lyk address"])).into();
    let mut a = [h[0], h[1], h[2], h[3], h[4]];
    for b in &mut a {
        if matches!(*b, 0x00 | 0xFF | 0x55 | 0xAA) {
            *b ^= 0x3C;
        }
    }
    a
}

/// One direction of a session.
fn cipher(key: &PairKey, direction: &[u8], kn: &[u8], dn: &[u8]) -> ChaCha20Poly1305 {
    ChaCha20Poly1305::new(&mac(key, &[direction, kn, dn]).into())
}

#[derive(Clone)]
struct Session {
    k2d: ChaCha20Poly1305,
    d2k: ChaCha20Poly1305,
}

impl Session {
    fn new(key: &PairKey, kn: &[u8], dn: &[u8]) -> Self {
        Self {
            k2d: cipher(key, b"lyk k2d", kn, dn),
            d2k: cipher(key, b"lyk d2k", kn, dn),
        }
    }
}

fn nonce(counter: u32) -> Nonce {
    let mut n = [0u8; 12];
    n[..4].copy_from_slice(&counter.to_le_bytes());
    n.into()
}

fn seal<const N: usize>(c: &ChaCha20Poly1305, kind: u8, counter: u32, plain: &[u8; N]) -> Packet {
    let mut buf = [0; MAX_PACKET];
    buf[0] = kind;
    buf[1..5].copy_from_slice(&counter.to_le_bytes());
    buf[5..5 + N].copy_from_slice(plain);
    let tag = c
        .encrypt_in_place_detached(&nonce(counter), &[kind], &mut buf[5..5 + N])
        .expect("a fixed short plaintext");
    buf[5 + N..5 + N + TAG_LEN].copy_from_slice(&tag);
    Packet {
        buf,
        len: (5 + N + TAG_LEN) as u8,
    }
}

fn open<const N: usize>(c: &ChaCha20Poly1305, b: &[u8]) -> Option<(u32, [u8; N])> {
    if b.len() != 5 + N + TAG_LEN {
        return None;
    }
    let counter = u32::from_le_bytes([b[1], b[2], b[3], b[4]]);
    let mut plain = [0; N];
    plain.copy_from_slice(&b[5..5 + N]);
    c.decrypt_in_place_detached(
        &nonce(counter),
        &[b[0]],
        &mut plain,
        Tag::from_slice(&b[5 + N..]),
    )
    .ok()?;
    Some((counter, plain))
}

fn handshake(kind: u8, n: &[u8; NONCE_LEN], tag: &[u8; 32]) -> Packet {
    let mut buf = [0; MAX_PACKET];
    buf[0] = kind;
    buf[1..1 + NONCE_LEN].copy_from_slice(n);
    buf[1 + NONCE_LEN..HANDSHAKE_LEN].copy_from_slice(&tag[..MAC_LEN]);
    Packet {
        buf,
        len: HANDSHAKE_LEN as u8,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Keyboard

enum State {
    /// No session: a HELLO goes out next.
    Down,
    /// HELLO sent with this nonce.
    Hello([u8; NONCE_LEN]),
    Up {
        session: Session,
        counter: u32,
        /// Highest answer counter taken.
        answered: u32,
    },
}

/// The keyboard's end. The caller sends what `poll` gives, then reports `on_answer` or `on_no_answer`.
pub struct Keyboard {
    key: PairKey,
    state: State,
    pub queue: ReportQueue,
    held: Held,
    /// The packet in the air, repeated until it is answered.
    inflight: Option<Packet>,
    /// The queued report in that packet, to say again if its session is gone.
    carried: Option<Report>,
    channel: usize,
    /// Packets unanswered since the last answer or key change.
    fails: u16,
    /// The pause between bursts, and whether it is running.
    pause_ms: u32,
    resting: bool,
    last_sent: u32,
    /// The dongle's host keyboard LEDs.
    leds: u8,
    /// A first packet is due on a new session, whether or not there is a report.
    sync: bool,
}

impl Keyboard {
    pub fn new(key: PairKey) -> Self {
        Self {
            key,
            state: State::Down,
            queue: ReportQueue::new(),
            held: Held::default(),
            inflight: None,
            carried: None,
            channel: 0,
            fails: 0,
            pause_ms: 0,
            resting: false,
            last_sent: 0,
            leds: 0,
            sync: false,
        }
    }

    /// A session is up and the dongle has answered on it.
    pub const fn connected(&self) -> bool {
        matches!(self.state, State::Up { answered, .. } if answered > 0) && self.fails < 8
    }

    pub const fn leds(&self) -> u8 {
        self.leds
    }

    /// The channel (`CHANNELS` value) to send on.
    pub const fn channel(&self) -> u8 {
        CHANNELS[self.channel]
    }

    pub fn push(&mut self, r: Report, now: u32) {
        // somebody pressed something: look for the dongle at full rate again. A held state said again is not that.
        if self.queue.is_news(&r) {
            self.hurry();
        }
        self.held.note(&r);
        self.queue.push(r, now);
    }

    const fn hurry(&mut self) {
        self.fails = 0;
        self.pause_ms = 0;
        self.resting = false;
    }

    /// The packet to send now, if any. `fresh` gives a random nonce (only called to start a session);
    /// `idle_keepalive_ms` is how often to say hello with nothing to report (0: never).
    pub fn poll(
        &mut self,
        now: u32,
        idle_keepalive_ms: u32,
        fresh: impl FnOnce() -> [u8; NONCE_LEN],
    ) -> Option<Packet> {
        if self.resting {
            if now.wrapping_sub(self.last_sent) < self.pause_ms {
                return None;
            }
            self.resting = false;
        }
        if let Some(p) = self.inflight {
            self.last_sent = now;
            return Some(p);
        }
        let since = now.wrapping_sub(self.last_sent);
        let packet = match &mut self.state {
            State::Down => {
                // something to say, or the idle keepalive's turn
                let due = !self.queue.is_empty()
                    || self.held.any()
                    || (idle_keepalive_ms != 0 && since >= idle_keepalive_ms);
                if !due {
                    return None;
                }
                let kn = fresh();
                let tag = mac(&self.key, &[b"lyk hello", &kn]);
                self.state = State::Hello(kn);
                handshake(HELLO, &kn, &tag)
            }
            State::Hello(kn) => {
                let tag = mac(&self.key, &[b"lyk hello", kn]);
                handshake(HELLO, kn, &tag)
            }
            State::Up {
                session, counter, ..
            } => {
                let report = self.queue.pop(now);
                let keepalive = (self.held.any() && since >= KEEPALIVE_HELD_MS)
                    || (idle_keepalive_ms != 0 && since >= idle_keepalive_ms);
                if report.is_none() && !keepalive && !self.sync {
                    return None;
                }
                self.sync = false;
                self.carried = report;
                let mut plain = [0; DATA_PLAIN];
                report
                    .unwrap_or_else(|| Report::Keyboard(self.queue.keyboard()))
                    .encode(&mut plain);
                *counter += 1;
                seal(&session.k2d, DATA, *counter, &plain)
            }
        };
        self.inflight = Some(packet);
        self.last_sent = now;
        Some(packet)
    }

    /// Whatever came back for the last packet. Anything that does not check out counts as no answer.
    pub fn on_answer(&mut self, b: &[u8], now: u32) {
        let taken = match (&mut self.state, b.first()) {
            (State::Hello(kn), Some(&CHALLENGE)) if b.len() == HANDSHAKE_LEN => {
                let dn = &b[1..1 + NONCE_LEN];
                if mac_ok(&self.key, &[b"lyk challenge", kn, dn], &b[1 + NONCE_LEN..]) {
                    let session = Session::new(&self.key, kn, dn);
                    self.state = State::Up {
                        session,
                        counter: 0,
                        answered: 0,
                    };
                    self.queue.reconnect(now);
                    self.sync = true;
                    true
                } else {
                    false
                }
            }
            (
                State::Up {
                    session,
                    counter,
                    answered,
                },
                Some(&ACK),
            ) => match open::<ACK_PLAIN>(&session.d2k, b) {
                Some((n, plain))
                    if n > *answered
                        && u32::from_le_bytes([plain[0], plain[1], plain[2], plain[3]])
                            == *counter =>
                {
                    *answered = n;
                    self.leds = plain[4];
                    if *counter >= REKEY_AT {
                        self.state = State::Down;
                    }
                    true
                }
                _ => false,
            },
            (State::Up { .. }, Some(&NO_SESSION)) => {
                // The dongle restarted: start over, keeping what still has to be said
                self.state = State::Down;
                self.inflight = None;
                if let Some(r) = self.carried.take() {
                    self.queue.requeue(r, now);
                }
                self.queue.reconnect(now);
                return;
            }
            _ => false,
        };
        if taken {
            self.inflight = None;
            self.carried = None;
            self.hurry();
        } else {
            self.on_no_answer();
        }
    }

    pub const fn on_no_answer(&mut self) {
        self.fails = self.fails.saturating_add(1);
        if self.fails == u16::MAX {
            self.fails = EAGER_TRIES;
        }
        if self.fails.is_multiple_of(TRIES_PER_CHANNEL as u16) {
            self.channel = (self.channel + 1) % CHANNELS.len();
        }
        // nobody there: most of the time the radio is off
        if self.fails >= EAGER_TRIES && (self.fails - EAGER_TRIES).is_multiple_of(BURST) {
            self.pause_ms = match self.pause_ms {
                0 => PAUSE_MIN_MS,
                p if p < PAUSE_MAX_MS / 2 => p * 2,
                _ => PAUSE_MAX_MS,
            };
            self.resting = true;
        }
    }

    /// Gives up on the data in the air when the link has been silent for long, so that stale keys are not sent
    /// when the dongle comes back. Call now and then.
    pub fn expire(&mut self, now: u32) {
        if self.fails >= EAGER_TRIES
            && self.inflight.is_some()
            && matches!(self.state, State::Up { .. })
        {
            self.inflight = None;
            self.carried = None;
            self.state = State::Down;
            self.queue.resync(now);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Dongle

/// What the dongle does with a packet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// For the host.
    Report(Report),
    /// A new session: release everything first.
    Connected,
}

struct Pending {
    kn: [u8; NONCE_LEN],
    dn: [u8; NONCE_LEN],
    session: Session,
}

struct Live {
    session: Session,
    seen: u32,
    answers: u32,
}

/// The dongle's end.
pub struct Dongle {
    key: PairKey,
    live: Option<Live>,
    pending: Option<Pending>,
    held: Held,
    /// The keyboard state the host was last given. A keyboard report that says the same is a keepalive: it keeps
    /// keys down (`news`) but is not handed on, so an untouched keyboard never wakes a sleeping PC.
    host_kb: NkroReport,
    leds: u8,
    /// The keyboard was last heard (any good packet): stay on this channel.
    heard: u32,
    /// The last data not seen before: the only thing that keeps keys down. A HELLO or a packet sent again (by a
    /// keyboard that cannot hear us, or a replay) says nothing about the keys now.
    news: u32,
    channel: usize,
    hopped: u32,
}

/// What `Dongle::on_packet` answers and hands on.
#[derive(Default)]
pub struct Reply {
    /// To transmit back at once.
    pub answer: Option<Packet>,
    pub events: [Option<Event>; 2],
}

impl Dongle {
    pub fn new(key: PairKey) -> Self {
        Self {
            key,
            live: None,
            pending: None,
            held: Held::default(),
            host_kb: NkroReport::default(),
            leds: 0,
            heard: 0,
            news: 0,
            channel: 0,
            hopped: 0,
        }
    }

    pub const fn set_leds(&mut self, leds: u8) {
        self.leds = leds;
    }

    /// The channel to listen on now.
    pub const fn channel(&self) -> u8 {
        CHANNELS[self.channel]
    }

    /// The keyboard has been heard lately.
    pub const fn linked(&self, now: u32) -> bool {
        self.live.is_some() && now.wrapping_sub(self.heard) < SCAN_AFTER_MS
    }

    /// A received packet (CRC already checked by the radio). `fresh` gives a random nonce.
    pub fn on_packet(
        &mut self,
        b: &[u8],
        now: u32,
        fresh: impl FnOnce() -> [u8; NONCE_LEN],
    ) -> Reply {
        let mut reply = Reply::default();
        match b.first() {
            Some(&HELLO) if b.len() == HANDSHAKE_LEN => {
                let mut kn = [0; NONCE_LEN];
                kn.copy_from_slice(&b[1..1 + NONCE_LEN]);
                // strangers get silence
                if !mac_ok(&self.key, &[b"lyk hello", &kn], &b[1 + NONCE_LEN..]) {
                    return reply;
                }
                // a repeated HELLO gets the same challenge
                let dn = match &self.pending {
                    Some(p) if p.kn == kn => p.dn,
                    _ => {
                        let dn = fresh();
                        self.pending = Some(Pending {
                            kn,
                            dn,
                            session: Session::new(&self.key, &kn, &dn),
                        });
                        dn
                    }
                };
                self.heard = now;
                let tag = mac(&self.key, &[b"lyk challenge", &kn, &dn]);
                reply.answer = Some(handshake(CHALLENGE, &dn, &tag));
            }
            Some(&DATA) if b.len() == DATA_LEN => self.data(b, now, &mut reply),
            _ => {}
        }
        reply
    }

    fn data(&mut self, b: &[u8], now: u32, reply: &mut Reply) {
        let mut found = self
            .live
            .as_ref()
            .and_then(|l| open::<DATA_PLAIN>(&l.session.k2d, b));
        let mut slot = 0;
        if found.is_none() {
            let promoted = self
                .pending
                .as_ref()
                .and_then(|p| open::<DATA_PLAIN>(&p.session.k2d, b));
            if let (Some(f), Some(p)) = (promoted, self.pending.take_if(|_| promoted.is_some())) {
                self.live = Some(Live {
                    session: p.session,
                    seen: 0,
                    answers: 0,
                });
                reply.events[slot] = Some(Event::Connected);
                slot += 1;
                self.held = Held::default();
                // the receiver lets everything go on a new session
                self.host_kb = NkroReport::default();
                found = Some(f);
            }
        }
        let (Some((counter, plain)), Some(live)) = (found, self.live.as_mut()) else {
            reply.answer = Packet::from_slice(&[NO_SESSION]);
            return;
        };
        match counter.cmp(&live.seen) {
            core::cmp::Ordering::Greater => {
                live.seen = counter;
                self.news = now;
                if let Some(r) = Report::decode(&plain) {
                    self.held.note(&r);
                    let repeat = match r {
                        Report::Keyboard(k) => core::mem::replace(&mut self.host_kb, k) == k,
                        _ => false,
                    };
                    if !repeat {
                        reply.events[slot] = Some(Event::Report(r));
                    }
                }
            }
            // the same packet again (our answer was lost): answer, do not apply
            core::cmp::Ordering::Equal => {}
            // older: a replay
            core::cmp::Ordering::Less => return,
        }
        live.answers += 1;
        let mut ack = [0; ACK_PLAIN];
        ack[..4].copy_from_slice(&counter.to_le_bytes());
        ack[4] = self.leds;
        reply.answer = Some(seal(&live.session.d2k, ACK, live.answers, &ack));
        self.heard = now;
    }

    /// Call every few milliseconds: moves the channel while the keyboard is silent, and returns the reports that
    /// release whatever is still held after `RELEASE_AFTER_MS` without news.
    pub fn tick(&mut self, now: u32) -> impl Iterator<Item = Report> + use<> {
        let silent = now.wrapping_sub(self.heard);
        if silent >= SCAN_AFTER_MS && now.wrapping_sub(self.hopped) >= DWELL_MS {
            self.hopped = now;
            self.channel = (self.channel + 1) % CHANNELS.len();
        }
        let mut held = if now.wrapping_sub(self.news) >= RELEASE_AFTER_MS {
            // what is released is up at the host: the next state, even the same one, is news again
            self.host_kb = NkroReport::default();
            core::mem::take(&mut self.held)
        } else {
            Held::default()
        };
        held.release()
    }
}
