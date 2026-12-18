//! Which RF channels the 2.4 GHz link uses, and how the dongle moves it away from interference.
//!
//! Pure logic (no radio, no clock of its own): the radio firmware measures energy and calls in, the simulation does the
//! same with its air model.
//!
//! # Why not channel 5 any more
//!
//! The ESB signal is 2 MHz wide, one RF channel is 1 MHz (`MHz above 2400`). Wi-Fi channels 1, 6 and 11 (centres
//! 12, 37, 62) each cover about 22 MHz. What is left when all three are in use is above Wi-Fi 11, RF channels 75 to
//! 80 (the band ends at 83.5 MHz; 80 is also BLE's top channel), and the narrow gaps 23 to 26 and 48 to 51 where
//! Wi-Fi's skirts are weak but not nothing. The candidates are every second channel from 2 to 80 (`CANDIDATES`, 40
//! of them, 2 MHz apart so two never overlap); the default map is one in the top band and one in each gap.
//!
//! # What runs where
//!
//! - **Dongle start** (`Scan`): about 66 ms listening 1.5 ms on each candidate, then about 50 ms more on the 8 best-looking
//!   ones, then `Adaptive::apply_scan` picks the 4 quietest (ties go to `DEFAULT_MAP`'s order, so in quiet air both ends
//!   already agree and nothing has to be learnt).
//! - **Idle** (`Adaptive::probe_request`): when nothing has been typed for 1.5 s, one candidate is measured for 3 ms
//!   right after answering a keepalive (the keyboard's next packet is at least 100 ms away), at most every 400 ms, every
//!   fourth time the channel in use. Costs are averaged (3/4 old, 1/4 new).
//! - **Typing** (`Adaptive::note_data`): the keyboard says in each data packet how many attempts the previous one needed;
//!   the dongle adds its own count of repeats it saw. 8 or more of those in 16 packets (a 30 % failed-exchange rate) makes
//!   the dongle suspicious, not busy: loss that is not interference (a fade, a long distance, a burst) is the same on every
//!   channel, and moving would only cost time. It measures the channel in use and then the best other slot (two probes,
//!   in the next two gaps after an answer), and moves only if the channel in use is busy and the other is clearly
//!   better (at most every 2 s).
//! - **Hysteresis**: the idle probes move the link only after the channel in use has been bad (cost 64 or more) and a
//!   map slot at least 32 better three times running; a map slot is replaced by an outside candidate only when that one is
//!   32 better.
//! - **Agreement**: every acknowledgement carries `(epoch, slot, channel, home)` of one map slot, cycling, so the keyboard
//!   has the whole map after four acknowledgements and follows `home`. Nothing depends on it: a keyboard that missed an
//!   update walks its map and then sweeps every candidate until the dongle answers (`air::Keyboard::channel`).

/// Number of channels the link can use.
pub const CANDIDATES: usize = 40;
/// The channels in a map.
pub const MAP_LEN: usize = 4;
/// Where both ends start, and what the dongle picks in quiet air: the top band, the two gaps between Wi-Fi 1, 6 and
/// 11, and one under Wi-Fi 11 (the last to be chosen when the others are free).
pub const DEFAULT_MAP: [u8; MAP_LEN] = [78, 50, 26, 66];

/// RF channel number of candidate `i`.
pub const fn candidate(i: usize) -> u8 {
    2 + 2 * i as u8
}

/// The index of a channel that is one of the candidates.
pub const fn candidate_index(ch: u8) -> Option<usize> {
    if ch >= 2 && ch <= 80 && ch.is_multiple_of(2) {
        Some((ch as usize - 2) / 2)
    } else {
        None
    }
}

/// Listening time per candidate in the first pass, in the second, and per idle probe (microseconds).
///
/// A Wi-Fi frame exchange repeats every few milliseconds, so the first pass is rough on purpose; the second is two
/// periods.
pub const COARSE_US: u32 = 1500;
pub const FINE_US: u32 = 6000;
pub const PROBE_US: u32 = 3000;
/// Candidates measured again in the second pass.
pub const REFINE: usize = 8;

/// Nothing typed for this long: idle probing may start.
pub const QUIET_MS: u32 = 1500;
/// Time between two idle probes.
pub const PROBE_GAP_MS: u32 = 400;
/// An unlinked dongle that has not scanned for this long scans again.
pub const RESCAN_MS: u32 = 60_000;
/// Shortest time between two moves of the link.
pub const HOLD_MS: u32 = 2000;

const WINDOW: u8 = 16;
const BAD_IN_WINDOW: u8 = 8;
const HOME_BAD: u8 = 64;
const HYSTERESIS: u8 = 32;
const STRIKES: u8 = 3;
/// Shortest time between the probes of a suspicious link.
const SUSPECT_GAP_MS: u32 = 20;
/// Costs differing by less than this are a tie (noise), broken by `DEFAULT_MAP` order.
const QUANT: u8 = 16;

/// One channel's energy over a listening time.
///
/// The share of samples above the busy threshold (about -75 dBm, a signal that would damage ours) and the strongest
/// sample as a positive number of dBm below zero (the RSSI register's value).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    pub busy_pct: u8,
    pub peak_neg_dbm: u8,
}

impl Reading {
    /// Nothing heard.
    pub const QUIET: Self = Self {
        busy_pct: 0,
        peak_neg_dbm: 100,
    };

    /// From counts: `busy` of `total` samples were above the threshold.
    pub const fn from_counts(busy: u32, total: u32, peak_neg_dbm: u8) -> Self {
        Self {
            busy_pct: match (busy * 100).checked_div(total) {
                Some(p) => p as u8,
                None => 0,
            },
            peak_neg_dbm,
        }
    }

    /// 0 (silent) to 255 (always busy and strong).
    pub const fn cost(self) -> u8 {
        let busy = if self.busy_pct > 100 {
            100
        } else {
            self.busy_pct as u16
        } * 2;
        let level = match self.peak_neg_dbm {
            0..=59 => 55,
            60..=74 => 30,
            75..=89 => 10,
            _ => 0,
        };
        let c = busy + level;
        if c > 255 { 255 } else { c as u8 }
    }
}

/// The order of preference among equals: `DEFAULT_MAP` first, then low to high.
const fn rank(ch: u8) -> u8 {
    let mut i = 0;
    while i < MAP_LEN {
        if DEFAULT_MAP[i] == ch {
            return i as u8;
        }
        i += 1;
    }
    MAP_LEN as u8 + ch / 2
}

/// The 4 best channels of `costs` (indexed like `CANDIDATES`): lowest cost in steps of `QUANT`, then `rank`.
pub fn pick_map(costs: &[u8; CANDIDATES]) -> [u8; MAP_LEN] {
    let order = pick_order(costs);
    let mut map = [0u8; MAP_LEN];
    for (m, &o) in map.iter_mut().zip(order.iter()) {
        *m = candidate(o as usize);
    }
    map
}

/// A scan in progress: which channel to listen on next, and for how long. Two passes: every candidate roughly, then
/// the `REFINE` best of them properly.
#[derive(Clone)]
pub struct Scan {
    costs: [u8; CANDIDATES],
    /// 0: first pass, 1: second pass, 2: done.
    pass: u8,
    i: u8,
    refine: [u8; REFINE],
}

impl Default for Scan {
    fn default() -> Self {
        Self::new()
    }
}

impl Scan {
    pub const fn new() -> Self {
        Self {
            costs: [0; CANDIDATES],
            pass: 0,
            i: 0,
            refine: [0; REFINE],
        }
    }

    /// The channel and time (microseconds) to measure now; `None` when the scan is over.
    pub const fn next(&self) -> Option<(u8, u32)> {
        match self.pass {
            0 => Some((candidate(self.i as usize), COARSE_US)),
            1 => Some((candidate(self.refine[self.i as usize] as usize), FINE_US)),
            _ => None,
        }
    }

    /// The result of what `next` asked for.
    pub fn record(&mut self, r: Reading) {
        match self.pass {
            0 => {
                self.costs[self.i as usize] = r.cost();
                self.i += 1;
                if self.i as usize == CANDIDATES {
                    // the best looking, ties in preference order
                    let order = pick_order(&self.costs);
                    self.refine.copy_from_slice(&order[..REFINE]);
                    self.pass = 1;
                    self.i = 0;
                }
            }
            1 => {
                let k = self.refine[self.i as usize] as usize;
                // the long look counts three times as much as the short one
                self.costs[k] = ((u16::from(self.costs[k]) + 3 * u16::from(r.cost())) / 4) as u8;
                self.i += 1;
                if self.i as usize == REFINE {
                    self.pass = 2;
                }
            }
            _ => {}
        }
    }

    pub const fn done(&self) -> bool {
        self.pass >= 2
    }

    pub const fn costs(&self) -> &[u8; CANDIDATES] {
        &self.costs
    }

    /// Time the whole scan takes, microseconds of listening (without the radio's ramp-up per channel).
    pub const fn listening_us() -> u32 {
        CANDIDATES as u32 * COARSE_US + REFINE as u32 * FINE_US
    }
}

fn pick_order(costs: &[u8; CANDIDATES]) -> [u8; CANDIDATES] {
    let mut order = [0u8; CANDIDATES];
    for (i, o) in order.iter_mut().enumerate() {
        *o = i as u8;
    }
    let key = |i: u8| (costs[i as usize] / QUANT, rank(candidate(i as usize)));
    for i in 1..CANDIDATES {
        let mut j = i;
        while j > 0 && key(order[j]) < key(order[j - 1]) {
            order.swap(j, j - 1);
            j -= 1;
        }
    }
    order
}

/// The dongle's view of the channels: its map, where in it the link is, what each candidate cost when last measured,
/// and the quality of the link in use.
#[derive(Clone)]
pub struct Adaptive {
    map: [u8; MAP_LEN],
    epoch: u8,
    home: u8,
    costs: [u8; CANDIDATES],
    scanned: bool,
    scanned_at: u32,
    probe_at: u32,
    probe_next: u8,
    probes: u8,
    strikes: u8,
    window: u8,
    bad: u8,
    switched_at: u32,
    /// The link has been losing packets: 0 no, 1 measure the channel in use next, 2 measure the best other slot next.
    suspect: u8,
}

impl Default for Adaptive {
    fn default() -> Self {
        Self::new()
    }
}

impl Adaptive {
    pub fn new() -> Self {
        let mut costs = [24u8; CANDIDATES];
        for ch in DEFAULT_MAP {
            if let Some(i) = candidate_index(ch) {
                costs[i] = 0;
            }
        }
        Self {
            map: DEFAULT_MAP,
            epoch: 0,
            home: 0,
            costs,
            scanned: false,
            scanned_at: 0,
            probe_at: 0,
            probe_next: 0,
            probes: 0,
            strikes: 0,
            window: 0,
            bad: 0,
            switched_at: 0,
            suspect: 0,
        }
    }

    /// The channel to listen on.
    pub const fn channel(&self) -> u8 {
        self.map[self.home as usize]
    }

    pub const fn map(&self) -> &[u8; MAP_LEN] {
        &self.map
    }

    pub const fn epoch(&self) -> u8 {
        self.epoch
    }

    pub const fn home(&self) -> u8 {
        self.home
    }

    pub fn cost_of(&self, ch: u8) -> Option<u8> {
        candidate_index(ch).map(|i| self.costs[i])
    }

    /// The dongle has not scanned yet (or has been alone for long and should look again).
    pub const fn wants_scan(&self, now: u32, linked: bool) -> bool {
        !self.scanned || (!linked && now.wrapping_sub(self.scanned_at) >= RESCAN_MS)
    }

    /// Takes the result of a `Scan`.
    pub fn apply_scan(&mut self, costs: &[u8; CANDIDATES], now: u32) {
        self.costs = *costs;
        let map = pick_map(costs);
        if map != self.map {
            self.map = map;
            self.epoch = self.epoch.wrapping_add(1);
        }
        self.home = 0;
        self.scanned = true;
        self.scanned_at = now;
        self.probe_at = now;
        self.switched_at = now;
        self.strikes = 0;
        self.window = 0;
        self.bad = 0;
        self.suspect = 0;
    }

    /// What one acknowledgement says about the map: `(epoch, slot << 4 | home, channel of that slot)`. `n` counts
    /// acknowledgements, so that four in a row cover the map.
    pub const fn carousel(&self, n: u32) -> [u8; 3] {
        let slot = (n % MAP_LEN as u32) as u8;
        [self.epoch, slot << 4 | self.home, self.map[slot as usize]]
    }

    /// One data packet taken: `fresh` (a counter not seen before) or a repeat of one, and for a fresh one how many
    /// attempts the keyboard says its previous packet needed. May move the link.
    pub const fn note_data(&mut self, fresh: bool, retries: u8, now: u32) {
        if !fresh {
            // our answer was lost: one more failed exchange
            self.bad = self.bad.saturating_add(1);
            return;
        }
        self.bad = self.bad.saturating_add(retries);
        self.window += 1;
        if self.window >= WINDOW {
            let bad = self.bad >= BAD_IN_WINDOW;
            self.window = 0;
            self.bad = 0;
            if bad && self.suspect == 0 && now.wrapping_sub(self.switched_at) >= HOLD_MS {
                self.suspect = 1;
            }
        }
    }

    fn cand_cost(&self, ch: u8) -> u8 {
        candidate_index(ch).map_or(255, |i| self.costs[i])
    }

    /// Moves the link to the cheapest other slot.
    fn switch_away(&mut self, now: u32) {
        if let Some(b) = self.best_other() {
            self.home = b as u8;
            self.switched_at = now;
            self.strikes = 0;
            self.window = 0;
            self.bad = 0;
        }
    }

    /// The cheapest slot other than the one in use.
    fn best_other(&self) -> Option<usize> {
        let mut best = None;
        for j in 0..MAP_LEN {
            if j != self.home as usize
                && best.is_none_or(|b: usize| {
                    self.cand_cost(self.map[j]) < self.cand_cost(self.map[b])
                })
            {
                best = Some(j);
            }
        }
        best
    }

    /// Whether to measure a channel now, and which one. `quiet`: nothing has been typed for `QUIET_MS`. Call right after
    /// an answer was sent.
    pub fn probe_request(&mut self, now: u32, quiet: bool) -> Option<u8> {
        if self.suspect != 0 && self.scanned && now.wrapping_sub(self.probe_at) >= SUSPECT_GAP_MS {
            self.probe_at = now;
            return match self.suspect {
                1 => Some(self.channel()),
                _ => self.best_other().map(|j| self.map[j]),
            };
        }
        if !quiet || !self.scanned || now.wrapping_sub(self.probe_at) < PROBE_GAP_MS {
            return None;
        }
        self.probe_at = now;
        self.probes = self.probes.wrapping_add(1);
        if self.probes.is_multiple_of(4) {
            return Some(self.channel());
        }
        self.probe_next = (self.probe_next + 1) % CANDIDATES as u8;
        Some(candidate(self.probe_next as usize))
    }

    /// The result of a probe.
    pub fn probe_done(&mut self, ch: u8, r: Reading, now: u32) {
        let Some(i) = candidate_index(ch) else {
            return;
        };
        if self.suspect != 0 {
            // a measurement made because of trouble replaces what was known
            self.costs[i] = r.cost();
            if self.suspect == 1 {
                // not busy: the loss is not the channel's, and moving would only cost time
                self.suspect = if r.cost() >= HOME_BAD { 2 } else { 0 };
            } else {
                self.suspect = 0;
                let here = self.cand_cost(self.map[self.home as usize]);
                if r.cost().saturating_add(HYSTERESIS) <= here {
                    self.switch_away(now);
                }
            }
            return;
        }
        self.costs[i] = ((3 * u16::from(self.costs[i]) + u16::from(r.cost())) / 4) as u8;
        self.evaluate(now);
    }

    fn evaluate(&mut self, now: u32) {
        let here = self.cand_cost(self.map[self.home as usize]);
        let alt = (0..MAP_LEN)
            .filter(|&j| j != self.home as usize)
            .map(|j| self.cand_cost(self.map[j]))
            .min()
            .unwrap_or(255);
        if here >= HOME_BAD && alt.saturating_add(HYSTERESIS) <= here {
            self.strikes += 1;
            if self.strikes >= STRIKES && now.wrapping_sub(self.switched_at) >= HOLD_MS {
                self.switch_away(now);
            }
        } else {
            self.strikes = 0;
        }
        // a slot nobody uses goes to a candidate that is clearly better
        let mut worst = None;
        for j in 0..MAP_LEN {
            if j != self.home as usize
                && worst.is_none_or(|w: usize| {
                    self.cand_cost(self.map[j]) > self.cand_cost(self.map[w])
                })
            {
                worst = Some(j);
            }
        }
        if let Some(w) = worst {
            let wc = self.cand_cost(self.map[w]);
            let mut best: Option<(u8, u8)> = None;
            for i in 0..CANDIDATES {
                let ch = candidate(i);
                if self.map.contains(&ch) {
                    continue;
                }
                let c = self.costs[i];
                if best.is_none_or(|(_, bc)| c < bc) {
                    best = Some((ch, c));
                }
            }
            if let Some((ch, c)) = best
                && c.saturating_add(HYSTERESIS) <= wc
            {
                self.map[w] = ch;
                self.epoch = self.epoch.wrapping_add(1);
            }
        }
    }
}
