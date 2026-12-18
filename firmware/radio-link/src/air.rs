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
//!   session is replaced long before it could wrap: both ends end it at `REKEY_AT`). The dongle takes a counter once:
//!   replays and old packets are dropped. Answers are sealed the same way, so an acknowledgement cannot be forged.
//! - **Freshness**: every data packet carries the keyboard's time since the session began (12 bits of milliseconds)
//!   inside the sealed part. The dongle keeps its own idea of when that clock read zero and refuses a counter it has not
//!   seen that arrives more than `MAX_AGE_MS` later than it was made: an attacker who withholds a packet cannot deliver it
//!   after that. A legitimate repeat of a packet is the same bytes, so it is judged by the counter alone. A run of
//!   `STALE_LIMIT` refusals ends the session, so a wrong idea of the clock repairs itself with a handshake.
//! - **Handshake cost**: a HELLO costs the dongle HMACs, so verifying one takes a token (`TOKENS_MAX` of them, one new
//!   every `TOKEN_REFILL_MS`); a HELLO whose nonce already started a session is refused without any work; two sessions
//!   can be pending at once, so a single replayed HELLO cannot push out the real one. NO_SESSION is authenticated.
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
//! | 4 ACK | counter 4, sealed 8 (data counter 4, LEDs 1, map `epoch`, `slot << 4 \| home`, channel), tag 16 | dongle |
//! | 5 NO_SESSION | mac 16 over the refused packet's counter and tag (so it answers that one packet only) | dongle |
//!
//! The data packet's 32 sealed bytes: the report (at most 30), then 2 bytes: the session time (12 bits) and how many
//! attempts the previous packet needed (4 bits).

use chacha20poly1305::aead::AeadInPlace;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce, Tag};
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::channels::{
    Adaptive, CANDIDATES, DEFAULT_MAP, MAP_LEN, QUIET_MS, Reading, candidate, candidate_index,
};
use crate::queue::ReportQueue;
use steno_common::hid::NkroReport;

use crate::report::{Held, MAX_REPORT, Report};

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
const NO_SESSION_LEN: usize = 1 + MAC_LEN;

/// The RF channels both ends start on, MHz above 2400 (`channels::DEFAULT_MAP`). The dongle measures the air at start
/// and moves to the quietest ones (`channels`); the keyboard learns where from the answers.
pub const CHANNELS: [u8; MAP_LEN] = DEFAULT_MAP;
/// Failed sends on the channel the dongle was last heard on before the keyboard looks elsewhere: once it has learnt the
/// map (the dongle moves only by saying so, or after 250 ms of silence) staying put is the better bet; and before.
const STAY_TRIES_LEARNED: u16 = 5;
const STAY_TRIES_UNKNOWN: u16 = 2;
/// Failed sends per map slot while it walks the map.
const TRIES_PER_SLOT: u16 = 2;
/// Silence after which the dongle counts the keyboard as gone (`linked`).
///
/// It stays on its channel: a keyboard that has lost it sweeps every candidate (`Keyboard::channel`), and a dongle that
/// hops about meets a sweeping keyboard only by luck.
pub const SCAN_AFTER_MS: u32 = 250;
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
/// A counter this high starts a new session (both the keyboard's data counter and the dongle's answer counter).
pub const REKEY_AT: u32 = 1 << 31;
/// A data packet that arrives later than this after it was made is refused (the longest a legitimate one is repeated:
/// the keyboard gives up on a packet after about 64 failed tries, 130 to 250 ms).
pub const MAX_AGE_MS: i32 = 400;
/// Earlier than the dongle's clock model by more than this is not believable either.
const EARLY_MAX_MS: i32 = 50;
/// Consecutive refusals for age that end the session.
pub const STALE_LIMIT: u8 = 4;
/// The dongle moves its model of the keyboard clock this far (1 ms) each time, to follow a slower keyboard crystal.
const DRIFT_STEP_MS: u32 = 16_000;
/// Handshake work the dongle does for strangers: a burst of this many, then one per `TOKEN_REFILL_MS`.
pub const TOKENS_MAX: u8 = 16;
pub const TOKEN_REFILL_MS: u32 = 5;
/// Sessions the dongle remembers having started (their HELLO is refused if it comes again).
const USED_RING: usize = 8;
/// HELLOs the dongle has an answer for at once.
const PENDING_SLOTS: usize = 2;
/// Where the time and the retry count sit in the data plaintext.
const META_AT: usize = DATA_PLAIN - 2;

const _: () = assert!(IDLE_KEEPALIVE_MS + 25 < SCAN_AFTER_MS);
const _: () = assert!(MAX_REPORT <= META_AT);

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
    /// Where the dongle last answered (or said it would be).
    chan: u8,
    /// The dongle's map as learnt from its answers, and whether all of it has been (`known`).
    map: [u8; MAP_LEN],
    epoch: u8,
    known: bool,
    stage: [u8; MAP_LEN],
    stage_mask: u8,
    stage_epoch: u8,
    /// Packets unanswered since the last answer or key change.
    fails: u16,
    /// Attempts the last acknowledged packet needed, said in the next data packet.
    last_retries: u8,
    /// The millisecond the session began (its packets say how long ago).
    session_start: u32,
    /// The pause between bursts, and whether it is running.
    pause_ms: u32,
    resting: bool,
    last_sent: u32,
    /// The dongle's host keyboard LEDs.
    leds: u8,
    /// A first packet is due on a new session, whether or not there is a report.
    sync: bool,
    rekey_at: u32,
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
            chan: DEFAULT_MAP[0],
            map: DEFAULT_MAP,
            epoch: 0,
            known: false,
            stage: [0; MAP_LEN],
            stage_mask: 0,
            stage_epoch: 0,
            fails: 0,
            last_retries: 0,
            session_start: 0,
            pause_ms: 0,
            resting: false,
            last_sent: 0,
            leds: 0,
            sync: false,
            rekey_at: REKEY_AT,
        }
    }

    /// For tests: a session ends at this counter instead of `REKEY_AT` (which takes 25 days of packets to reach).
    #[doc(hidden)]
    #[must_use]
    pub const fn with_rekey_at(mut self, n: u32) -> Self {
        self.rekey_at = n;
        self
    }

    /// A session is up and the dongle has answered on it.
    pub const fn connected(&self) -> bool {
        matches!(self.state, State::Up { answered, .. } if answered > 0) && self.fails < 8
    }

    pub const fn leds(&self) -> u8 {
        self.leds
    }

    /// The data counter of the running session (0 when none).
    #[doc(hidden)]
    pub const fn counter(&self) -> u32 {
        match self.state {
            State::Up { counter, .. } => counter,
            _ => 0,
        }
    }

    /// The map learnt from the dongle: the epoch and the channels, once all of them have been heard.
    pub const fn learnt_map(&self) -> Option<(u8, [u8; MAP_LEN])> {
        if self.known {
            Some((self.epoch, self.map))
        } else {
            None
        }
    }

    /// The channel to send on. Where the dongle last answered for a few tries (more once the map is known: the dongle
    /// only moves by saying so), then the map's channels two tries each, then every candidate in turn, with the last channel and the map between.
    pub const fn channel(&self) -> u8 {
        self.channel_for(self.fails)
    }

    const fn channel_for(&self, fails: u16) -> u8 {
        let stay = if self.known {
            STAY_TRIES_LEARNED
        } else {
            STAY_TRIES_UNKNOWN
        };
        if fails < stay {
            return self.chan;
        }
        let k = fails - stay;
        let walk = TRIES_PER_SLOT * MAP_LEN as u16;
        if k < walk {
            return self.map[(k / TRIES_PER_SLOT) as usize];
        }
        // Then every candidate in turn, with the last channel and the map between. A keyboard that knows the dongle
        // (a fade, a jam, an unplug: it is usually still where it was) goes back to those often, half of the tries
        // sweep; one that has never heard it sweeps three tries in four.
        let j = k - walk;
        let (period, map_at) = if self.known { (4, 2) } else { (8, 4) };
        let r = j % period;
        if r == 0 {
            return self.chan;
        }
        if r == map_at {
            return self.map[((j / period) as usize) % MAP_LEN];
        }
        // the index among the sweeping tries
        let special = if r > map_at { 2 } else { 1 };
        let w = (j / period) * (period - 2) + (r - special);
        let start = match candidate_index(self.chan) {
            Some(i) => i + 1,
            None => 0,
        };
        candidate((start + w as usize) % CANDIDATES)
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
                let age = (now.wrapping_sub(self.session_start) & 0xFFF) as u16;
                let meta = age | u16::from(self.last_retries.min(15)) << 12;
                self.last_retries = 0;
                plain[META_AT..].copy_from_slice(&meta.to_le_bytes());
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
        let rekey_at = self.rekey_at;
        let used = self.channel();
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
                    self.session_start = now;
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
                    if *counter >= rekey_at || n >= rekey_at {
                        self.state = State::Down;
                    }
                    self.chan = used;
                    self.learn(plain[5], plain[6], plain[7]);
                    true
                }
                _ => false,
            },
            (State::Up { .. }, Some(&NO_SESSION)) => {
                // Only the dongle can say this about the packet in the air (a mac over its counter and tag).
                let genuine = b.len() == NO_SESSION_LEN
                    && self.inflight.is_some_and(|p| {
                        let d = p.bytes();
                        d.len() == DATA_LEN
                            && mac_ok(
                                &self.key,
                                &[b"lyk nosession", &d[1..5], &d[DATA_LEN - 8..]],
                                &b[1..],
                            )
                    });
                if !genuine {
                    self.on_no_answer();
                    return;
                }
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
            self.chan = used;
            self.last_retries = self.fails.min(15) as u8;
            self.inflight = None;
            self.carried = None;
            self.hurry();
        } else {
            self.on_no_answer();
        }
    }

    /// One slot of the dongle's map and where it is: adopt the map once all four slots of one epoch have been heard,
    /// and follow the dongle when it moves.
    const fn learn(&mut self, epoch: u8, slot_home: u8, ch: u8) {
        let (slot, home) = ((slot_home >> 4) as usize, (slot_home & 0xF) as usize);
        if slot >= MAP_LEN || home >= MAP_LEN || candidate_index(ch).is_none() {
            // an old dongle (zeros), or nonsense
            return;
        }
        if self.known && epoch == self.epoch {
            if self.map[slot] == ch {
                self.chan = self.map[home];
            }
            return;
        }
        if self.stage_mask == 0 || self.stage_epoch != epoch {
            self.stage_epoch = epoch;
            self.stage_mask = 0;
        }
        self.stage[slot] = ch;
        self.stage_mask |= 1 << slot;
        if slot == home {
            self.chan = ch;
        }
        if self.stage_mask == (1 << MAP_LEN) - 1 {
            self.map = self.stage;
            self.epoch = epoch;
            self.known = true;
            self.stage_mask = 0;
            self.chan = self.map[home];
        }
    }

    pub const fn on_no_answer(&mut self) {
        self.fails = self.fails.saturating_add(1);
        if self.fails == u16::MAX {
            self.fails = EAGER_TRIES;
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
    /// When the CHALLENGE went out: the keyboard's session clock reads about zero then.
    at: u32,
}

struct Live {
    session: Session,
    seen: u32,
    answers: u32,
    /// When the keyboard's session clock read zero, as far as this end can tell.
    base: u32,
    nudged: u32,
    /// Counters refused for age in a row.
    stale: u8,
}

/// The age of a data packet against the dongle's model of the keyboard clock: milliseconds, positive when it is late.
/// `None`: not believable (the packet was made too long ago or too far ahead). Moves the model when the packet is
/// early (the keyboard's clock runs faster) and nudges it the other way now and then.
fn age_ok(live: &mut Live, meta: u16, now: u32) -> bool {
    let ts = i32::from(meta & 0xFFF);
    let el = now.wrapping_sub(live.base);
    let age = (((el & 0xFFF) as i32 - ts + 2048) & 0xFFF) - 2048;
    if !(-EARLY_MAX_MS..=MAX_AGE_MS).contains(&age) {
        return false;
    }
    if age < 0 {
        live.base = live.base.wrapping_add(age as u32);
    } else if now.wrapping_sub(live.nudged) >= DRIFT_STEP_MS {
        live.base = live.base.wrapping_add(1);
        live.nudged = now;
    }
    true
}

/// The dongle's end.
pub struct Dongle {
    key: PairKey,
    live: Option<Live>,
    pending: [Option<Pending>; PENDING_SLOTS],
    next_pending: usize,
    /// First four bytes of the nonce of each of the last sessions started.
    used: [u32; USED_RING],
    used_at: usize,
    tokens: u8,
    refilled: u32,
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
    /// The last time something was typed (a report that is not a repeat).
    active: u32,
    channels: Adaptive,
    rekey_at: u32,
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
            pending: [const { None }; PENDING_SLOTS],
            next_pending: 0,
            used: [0; USED_RING],
            used_at: 0,
            tokens: TOKENS_MAX,
            refilled: 0,
            held: Held::default(),
            host_kb: NkroReport::default(),
            leds: 0,
            heard: 0,
            news: 0,
            active: 0,
            channels: Adaptive::new(),
            rekey_at: REKEY_AT,
        }
    }

    /// For tests: a session ends when the dongle's answer counter reaches this instead of `REKEY_AT`.
    #[doc(hidden)]
    #[must_use]
    pub const fn with_rekey_at(mut self, n: u32) -> Self {
        self.rekey_at = n;
        self
    }

    pub const fn set_leds(&mut self, leds: u8) {
        self.leds = leds;
    }

    /// The channel to listen on now.
    pub const fn channel(&self) -> u8 {
        self.channels.channel()
    }

    /// The dongle's map of channels (`channels::Adaptive`).
    pub const fn channels(&self) -> &Adaptive {
        &self.channels
    }

    /// The keyboard has been heard lately.
    pub const fn linked(&self, now: u32) -> bool {
        self.live.is_some() && now.wrapping_sub(self.heard) < SCAN_AFTER_MS
    }

    /// The dongle has not measured the air yet, or has been alone for long: the caller runs a `channels::Scan`, hands
    /// the result to `apply_scan`, and goes back to listening.
    pub const fn wants_scan(&self, now: u32) -> bool {
        self.channels.wants_scan(now, self.linked(now))
    }

    pub fn apply_scan(&mut self, costs: &[u8; CANDIDATES], now: u32) {
        self.channels.apply_scan(costs, now);
        // the time spent deaf is not silence of the keyboard's making
        self.heard = now;
    }

    /// Call right after an answer was sent: a channel to measure for `channels::PROBE_US`, if nothing has been typed for
    /// a while (the keyboard's next packet is then at least a keepalive away). Give the result to `probe_done`.
    pub fn probe_request(&mut self, now: u32) -> Option<u8> {
        let quiet = self.linked(now) && now.wrapping_sub(self.active) >= QUIET_MS;
        self.channels.probe_request(now, quiet)
    }

    pub fn probe_done(&mut self, ch: u8, r: Reading, now: u32) {
        self.channels.probe_done(ch, r, now);
    }

    /// One unit of the work a stranger can ask of the dongle.
    fn take_token(&mut self, now: u32) -> bool {
        let steps = now.wrapping_sub(self.refilled) / TOKEN_REFILL_MS;
        if steps > 0 {
            self.tokens = self
                .tokens
                .saturating_add(steps.min(u32::from(TOKENS_MAX)) as u8)
                .min(TOKENS_MAX);
            self.refilled = self.refilled.wrapping_add(steps * TOKEN_REFILL_MS);
        }
        if self.tokens == 0 {
            false
        } else {
            self.tokens -= 1;
            true
        }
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
            Some(&HELLO) if b.len() == HANDSHAKE_LEN => self.hello(b, now, fresh, &mut reply),
            Some(&DATA) if b.len() == DATA_LEN => self.data(b, now, &mut reply),
            _ => {}
        }
        reply
    }

    fn hello(
        &mut self,
        b: &[u8],
        now: u32,
        fresh: impl FnOnce() -> [u8; NONCE_LEN],
        reply: &mut Reply,
    ) {
        let mut kn = [0; NONCE_LEN];
        kn.copy_from_slice(&b[1..1 + NONCE_LEN]);
        let print = u32::from_le_bytes([kn[0], kn[1], kn[2], kn[3]]);
        // a nonce that already started a session is never a new HELLO: no work at all
        if print != 0 && self.used.contains(&print) {
            return;
        }
        // strangers get silence, and cost a token
        if !self.take_token(now) || !mac_ok(&self.key, &[b"lyk hello", &kn], &b[1 + NONCE_LEN..]) {
            return;
        }
        // a repeated HELLO gets the same challenge
        let dn = if let Some(p) = self.pending.iter_mut().flatten().find(|p| p.kn == kn) {
            p.at = now;
            p.dn
        } else {
            let dn = fresh();
            self.pending[self.next_pending] = Some(Pending {
                kn,
                dn,
                session: Session::new(&self.key, &kn, &dn),
                at: now,
            });
            self.next_pending = (self.next_pending + 1) % PENDING_SLOTS;
            dn
        };
        self.heard = now;
        let tag = mac(&self.key, &[b"lyk challenge", &kn, &dn]);
        reply.answer = Some(handshake(CHALLENGE, &dn, &tag));
    }

    /// The authenticated answer to a data packet that belongs to no session of ours.
    fn deny(&mut self, b: &[u8], now: u32, reply: &mut Reply) {
        if self.take_token(now) {
            let tag = mac(&self.key, &[b"lyk nosession", &b[1..5], &b[DATA_LEN - 8..]]);
            let mut buf = [0; MAX_PACKET];
            buf[0] = NO_SESSION;
            buf[1..NO_SESSION_LEN].copy_from_slice(&tag[..MAC_LEN]);
            reply.answer = Some(Packet {
                buf,
                len: NO_SESSION_LEN as u8,
            });
        }
    }

    fn data(&mut self, b: &[u8], now: u32, reply: &mut Reply) {
        let mut found = self
            .live
            .as_ref()
            .and_then(|l| open::<DATA_PLAIN>(&l.session.k2d, b));
        let mut slot = 0;
        if found.is_none() {
            let mut promoted = None;
            for (k, p) in self.pending.iter().enumerate() {
                if let Some(p) = p
                    && let Some(f) = open::<DATA_PLAIN>(&p.session.k2d, b)
                {
                    promoted = Some((f, k));
                    break;
                }
            }
            if let Some((f, k)) = promoted
                && let Some(p) = self.pending[k].take()
            {
                self.pending = [const { None }; PENDING_SLOTS];
                let print = u32::from_le_bytes([p.kn[0], p.kn[1], p.kn[2], p.kn[3]]);
                self.used[self.used_at] = print;
                self.used_at = (self.used_at + 1) % USED_RING;
                self.live = Some(Live {
                    session: p.session,
                    seen: 0,
                    answers: 0,
                    base: p.at,
                    nudged: now,
                    stale: 0,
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
            self.deny(b, now, reply);
            return;
        };
        // a session whose answers are about to run out of nonces ends here (the keyboard starts another)
        if live.answers >= self.rekey_at {
            self.live = None;
            self.deny(b, now, reply);
            return;
        }
        let meta = u16::from_le_bytes([plain[META_AT], plain[META_AT + 1]]);
        let mut fresh_counter = false;
        match counter.cmp(&live.seen) {
            core::cmp::Ordering::Greater => {
                if !age_ok(live, meta, now) {
                    live.stale += 1;
                    if live.stale >= STALE_LIMIT {
                        self.live = None;
                        self.deny(b, now, reply);
                    }
                    return;
                }
                live.stale = 0;
                fresh_counter = true;
                live.seen = counter;
                self.news = now;
                if let Some(r) = Report::decode(&plain) {
                    self.held.note(&r);
                    let repeat = match r {
                        Report::Keyboard(k) => core::mem::replace(&mut self.host_kb, k) == k,
                        _ => false,
                    };
                    if !repeat {
                        self.active = now;
                        reply.events[slot] = Some(Event::Report(r));
                    }
                }
            }
            // the same packet again (our answer was lost): answer, do not apply
            core::cmp::Ordering::Equal => {}
            // older: a replay
            core::cmp::Ordering::Less => return,
        }
        self.channels
            .note_data(fresh_counter, (meta >> 12) as u8, now);
        live.answers += 1;
        let mut ack = [0; ACK_PLAIN];
        ack[..4].copy_from_slice(&counter.to_le_bytes());
        ack[4] = self.leds;
        ack[5..8].copy_from_slice(&self.channels.carousel(live.answers));
        reply.answer = Some(seal(&live.session.d2k, ACK, live.answers, &ack));
        self.heard = now;
    }

    /// Call every few milliseconds: returns the reports that release whatever is still held after `RELEASE_AFTER_MS`
    /// without news.
    pub fn tick(&mut self, now: u32) -> impl Iterator<Item = Report> + use<> {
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
