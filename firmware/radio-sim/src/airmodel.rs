//! The 2.4 GHz air: what happens to a packet between two antennas. Every figure here is an assumption of the
//! simulation (see `docs/wireless-sim-report.md`, "Assumptions"), not a measurement.

use radio_link::channels::Reading;

use crate::rng::{Rng, mix};

/// 2 Mbit/s: 1 preamble + 5 address + 1 length + payload + 2 CRC bytes, 4 us each.
pub const fn airtime_us(payload: usize) -> u64 {
    (payload as u64 + 9) * 4
}

#[derive(Clone, Debug)]
pub struct Interferer {
    pub name: &'static str,
    /// MHz above 2400.
    pub center_mhz: u8,
    pub width_mhz: u8,
    /// Fraction of the time it transmits.
    pub duty: f64,
    /// Its on/off period: a Wi-Fi frame exchange is a few ms, a BLE connection event 7.5 ms.
    pub period_us: u64,
    /// A Bluetooth link hops: a new centre every period.
    pub hops: bool,
    /// Mixed into a hopping link's sequence and phase, so that two links do not hop in step (0: the first one).
    pub salt: u64,
}

impl Interferer {
    /// Wi-Fi channel 6 (2437 MHz, 20 MHz wide, so about 2427 to 2447 and its skirts).
    pub const fn wifi(name: &'static str, center_mhz: u8, duty: f64) -> Self {
        Self {
            name,
            center_mhz,
            width_mhz: 22,
            duty,
            period_us: 3000,
            hops: false,
            salt: 0,
        }
    }

    /// A Wi-Fi network by its channel number (1 to 13: centre 2407 + 5 n MHz).
    pub const fn wifi_channel(name: &'static str, n: u8, duty: f64) -> Self {
        Self::wifi(name, 7 + 5 * n, duty)
    }

    /// A microwave oven: broadband around 2450 MHz (the magnetron sweeps about 2440 to 2470), on for half of each
    /// mains cycle (50 Hz: 20 ms period, 10 ms on).
    pub const fn microwave(duty: f64) -> Self {
        Self {
            name: "microwave",
            center_mhz: 55,
            width_mhz: 40,
            duty,
            period_us: 20_000,
            hops: false,
            salt: 0,
        }
    }

    /// A Bluetooth connection (headphones, mouse) on 37 hopping data channels.
    pub const fn ble(duty: f64) -> Self {
        Self {
            name: "ble",
            center_mhz: 40,
            width_mhz: 2,
            duty,
            period_us: 7500,
            hops: true,
            salt: 0,
        }
    }

    /// Another Bluetooth link: its own hop sequence and phase.
    pub const fn ble_link(duty: f64, salt: u64) -> Self {
        Self {
            salt,
            ..Self::ble(duty)
        }
    }
}

/// Extra loss in dB (a hand over the module, the body between keyboard and dongle) for a stretch of time.
#[derive(Clone, Debug)]
pub struct Fade {
    pub from_us: u64,
    pub to_us: u64,
    pub db: f64,
}

#[derive(Clone, Debug)]
pub struct AirConfig {
    /// Independent loss of each packet (and each answer).
    pub loss: f64,
    /// Gilbert-Elliott bursts: chance per packet of entering and leaving the bad state, and the loss inside it.
    pub burst_enter: f64,
    pub burst_exit: f64,
    pub burst_loss: f64,
    /// Per bit. A corrupted packet is dropped by the radio's CRC except for `crc_escape` of them.
    pub bit_error_rate: f64,
    /// The share of corrupted packets the 16-bit CRC lets through: 2^-16 for random damage.
    pub crc_escape: f64,
    /// A delivered packet is delivered again straight away.
    pub dup: f64,
    /// A delivered packet turns up again later (a reflection path, a repeater): reordering and replay.
    pub late_copy: f64,
    pub late_max_us: u64,
    /// Extra time on a delivery: radio scheduling, interrupt latency.
    pub jitter_us: u32,
    pub interferers: Vec<Interferer>,
    /// Probability that a packet overlapping an active interferer on its channel is lost.
    pub collision_loss: f64,
    pub fades: Vec<Fade>,
    pub distance_m: f64,
    /// Walls, a body: dB.
    pub shadow_db: f64,
    /// Path loss at 1 m (free space at 2.44 GHz is 40 dB) and exponent (2 free space, 2.5 to 3.5 indoors).
    pub pl1m_db: f64,
    pub path_exp: f64,
    /// Receiver sensitivity at 2 Mbit/s (nRF52840 data sheet: about -92 dBm; -90 here, a margin).
    pub sensitivity_dbm: f64,
}

impl AirConfig {
    /// Nothing wrong: 1 m, no interferers.
    pub fn clean() -> Self {
        Self {
            loss: 0.0,
            burst_enter: 0.0,
            burst_exit: 1.0,
            burst_loss: 0.0,
            bit_error_rate: 0.0,
            crc_escape: 1.0 / 65536.0,
            dup: 0.0,
            late_copy: 0.0,
            late_max_us: 20_000,
            jitter_us: 0,
            interferers: Vec::new(),
            collision_loss: 0.9,
            fades: Vec::new(),
            distance_m: 1.0,
            shadow_db: 0.0,
            pl1m_db: 40.0,
            path_exp: 2.5,
            sensitivity_dbm: -90.0,
        }
    }
}

pub enum Delivery {
    Lost,
    Ok(Vec<u8>),
}

pub struct AirModel {
    pub cfg: AirConfig,
    rng: Rng,
    bad: bool,
    seed: u64,
    pub lost_margin: u64,
    pub lost_interference: u64,
    pub lost_random: u64,
    pub lost_crc: u64,
    pub escaped_crc: u64,
}

impl AirModel {
    pub fn new(cfg: AirConfig, rng: Rng, seed: u64) -> Self {
        Self {
            cfg,
            rng,
            bad: false,
            seed,
            lost_margin: 0,
            lost_interference: 0,
            lost_random: 0,
            lost_crc: 0,
            escaped_crc: 0,
        }
    }

    pub fn rng(&mut self) -> &mut Rng {
        &mut self.rng
    }

    fn fade_db(&self, t: u64) -> f64 {
        self.cfg
            .fades
            .iter()
            .filter(|f| (f.from_us..f.to_us).contains(&t))
            .map(|f| f.db)
            .sum()
    }

    /// Link margin in dB at `t`.
    pub fn margin_db(&self, t: u64, tx_dbm: f64) -> f64 {
        let pl = self.cfg.pl1m_db + 10.0 * self.cfg.path_exp * self.cfg.distance_m.max(0.1).log10();
        tx_dbm - pl - self.cfg.shadow_db - self.fade_db(t) - self.cfg.sensitivity_dbm
    }

    fn interfered(&self, t: u64, ch: u8, air: u64) -> bool {
        self.cfg.interferers.iter().any(|i| {
            let n = t / i.period_us;
            let center = if i.hops {
                (mix(self.seed ^ i.salt, n) % 79) as i64
            } else {
                i64::from(i.center_mhz)
            };
            // our 2 MHz signal against its width
            let overlap = (i64::from(ch) - center).abs() <= i64::from(i.width_mhz) / 2 + 1;
            if !overlap {
                return false;
            }
            // on at the start or the end of our packet
            let on = |x: u64| {
                // a per-interferer phase from the name's length and the seed keeps two of them apart
                let ph = mix(
                    self.seed ^ i.salt,
                    i.name.len() as u64 + u64::from(i.center_mhz),
                ) % i.period_us;
                ((x + ph) % i.period_us) as f64 / (i.period_us as f64) < i.duty
            };
            on(t) || on(t + air)
        })
    }

    /// What the radio's energy detector reads on `ch` over `dwell_us` from `t`: the share of 40 samples at which an
    /// interferer is on (strong, about -50 dBm: it would damage our packet), and the peak.
    pub fn energy(&self, t: u64, ch: u8, dwell_us: u32) -> Reading {
        const SAMPLES: u32 = 40;
        let mut busy = 0;
        for k in 0..SAMPLES {
            let at = t + u64::from(dwell_us) * u64::from(k) / u64::from(SAMPLES);
            if self.interfered(at, ch, 0) {
                busy += 1;
            }
        }
        Reading::from_counts(busy, SAMPLES, if busy > 0 { 50 } else { 100 })
    }

    /// One packet over the air at `t` on `ch` (MHz above 2400) sent at `tx_dbm`: what arrives, if anything.
    pub fn pass(&mut self, t: u64, ch: u8, tx_dbm: f64, bytes: &[u8]) -> Delivery {
        let air = airtime_us(bytes.len());
        // margin: a logistic around the sensitivity
        let m = self.margin_db(t, tx_dbm);
        if self.rng.chance(1.0 / (1.0 + (m / 2.0).exp())) {
            self.lost_margin += 1;
            return Delivery::Lost;
        }
        // bursts
        if self.bad {
            if self.rng.chance(self.cfg.burst_exit) {
                self.bad = false;
            }
        } else if self.rng.chance(self.cfg.burst_enter) {
            self.bad = true;
        }
        if self.bad && self.rng.chance(self.cfg.burst_loss) {
            self.lost_random += 1;
            return Delivery::Lost;
        }
        if self.rng.chance(self.cfg.loss) {
            self.lost_random += 1;
            return Delivery::Lost;
        }
        if self.interfered(t, ch, air) && self.rng.chance(self.cfg.collision_loss) {
            self.lost_interference += 1;
            return Delivery::Lost;
        }
        let mut out = bytes.to_vec();
        if self.cfg.bit_error_rate > 0.0 {
            let bits = (out.len() * 8) as f64;
            let p_any = 1.0 - (1.0 - self.cfg.bit_error_rate).powf(bits);
            if self.rng.chance(p_any) {
                if !self.rng.chance(self.cfg.crc_escape) {
                    self.lost_crc += 1;
                    return Delivery::Lost;
                }
                self.escaped_crc += 1;
                let flips = 1 + self.rng.range(0, 3);
                for _ in 0..flips {
                    let i = self.rng.range(0, out.len() as u64 - 1) as usize;
                    out[i] ^= 1 << self.rng.range(0, 7);
                }
            }
        }
        Delivery::Ok(out)
    }
}
