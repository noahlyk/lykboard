//! The standard scenarios: data, not code paths. `radio-sim list` shows them, `radio-sim run <name>` runs one.

use radio_link::uart::{Power, TxPower};

use crate::airmodel::{Fade, Interferer};
use crate::metrics::{Outcome, analyze};
use crate::sim::{Action, Config, UartConfig, World};
use crate::usb::UsbConfig;
use crate::workload::Workload;

/// Pass / fail limits. `None`: not checked.
#[derive(Clone, Copy, Debug)]
pub struct Budget {
    pub p50_ms: Option<f64>,
    pub p99_ms: Option<f64>,
    pub max_ms: Option<f64>,
    pub max_loss: f64,
    pub max_stuck_ms: f64,
    pub max_avg_ma: Option<f64>,
}

impl Budget {
    /// Clean air: the design's "1 to 2 ms" (docs/wireless.md section 2) as the median, with room above it for the
    /// 1 kHz USB poll and one retry; everything must arrive; keys never stuck longer than the release timer.
    pub const CLEAN: Self = Self {
        p50_ms: Some(2.0),
        p99_ms: Some(5.0),
        max_ms: Some(8.0),
        max_loss: 0.0,
        max_stuck_ms: 10.0,
        max_avg_ma: Some(2.5),
    };
    /// Hostile air: nothing may stay stuck, the typed text must arrive in order, a tail of tens of ms is allowed.
    pub const HOSTILE: Self = Self {
        p50_ms: Some(5.0),
        p99_ms: None,
        max_ms: None,
        max_loss: 0.02,
        max_stuck_ms: 200.0,
        max_avg_ma: Some(6.0),
    };
}

#[derive(Clone, Debug)]
pub struct Scenario {
    pub name: &'static str,
    pub about: &'static str,
    pub seconds: u64,
    pub cfg: Config,
    pub workload: Workload,
    pub script: Vec<(u64, Action)>,
    pub budget: Budget,
    /// A budget this design is known to miss, and why: reported as `FAIL (known)` and not counted as a failure.
    pub known: Option<&'static str>,
}

pub struct Run {
    pub outcome: Outcome,
    pub world: World,
    pub failures: Vec<String>,
}

impl Scenario {
    pub fn run(&self, seed: Option<u64>) -> Run {
        let mut cfg = self.cfg.clone();
        if let Some(s) = seed {
            cfg.seed = s;
        }
        let mut rng = crate::rng::Rng::new(cfg.seed ^ 0xABCD);
        let work = self.workload.generate(self.seconds * 1000, &mut rng);
        let mut w = World::new(cfg, work, self.script.clone());
        // a second of quiet at the end lets the last release and the keepalives finish
        w.run_until(self.seconds * 1_000_000);
        let outcome = analyze(&w);
        let failures = check(&self.budget, &outcome);
        Run {
            outcome,
            world: w,
            failures,
        }
    }
}

pub fn check(b: &Budget, o: &Outcome) -> Vec<String> {
    let mut f = Vec::new();
    let mut over = |name: &str, got: f64, lim: Option<f64>| {
        if let Some(l) = lim
            && got > l
        {
            f.push(format!("{name} {got:.2} > {l:.2}"));
        }
    };
    over("p50 ms", o.latency.p50, b.p50_ms);
    over("p99 ms", o.latency.p99, b.p99_ms);
    over("max ms", o.latency.max, b.max_ms);
    over("avg radio mA", o.avg_ma, b.max_avg_ma);
    if o.loss > b.max_loss {
        f.push(format!("loss {:.4} > {:.4}", o.loss, b.max_loss));
    }
    if o.max_stuck_ms > b.max_stuck_ms {
        f.push(format!(
            "stuck {:.1} ms > {:.1}",
            o.max_stuck_ms, b.max_stuck_ms
        ));
    }
    if !o.final_consistent {
        f.push("host ended with a different keyboard state".into());
    }
    f
}

fn base(seed: u64) -> Config {
    Config::new(seed)
}

const S: u64 = 1_000_000;

fn steno() -> Workload {
    Workload::Chords {
        rate_hz: 5.0,
        stagger_ms: 18,
        hold_ms: (30, 90),
        release_ms: 8,
    }
}

pub fn all() -> Vec<Scenario> {
    let mut v = Vec::new();
    let mut add = |name, about, seconds, cfg, workload, script, budget| {
        v.push(Scenario {
            name,
            about,
            seconds,
            cfg,
            workload,
            script,
            budget,
            known: None,
        });
    };
    add(
        "clean-steno",
        "1 m, no interference, steno chords 5/s (3 to 7 keys within 18 ms)",
        60,
        base(1),
        steno(),
        vec![],
        Budget::CLEAN,
    );
    add(
        "clean-roll",
        "1 m, no interference, QWERTY rolls 14 keys/s with overlapping holds",
        60,
        base(2),
        Workload::Roll {
            rate_hz: 14.0,
            hold_ms: (60, 140),
        },
        vec![],
        Budget::CLEAN,
    );
    add(
        "clean-gaming",
        "1 m, W and shift held, A/D taps",
        60,
        base(3),
        Workload::Gaming { tap_hz: 4.0 },
        vec![],
        Budget::CLEAN,
    );
    let mut c = base(4);
    c.air.interferers = vec![
        Interferer::wifi("wifi-ch1", 12, 0.35),
        Interferer::wifi("wifi-ch11", 62, 0.20),
    ];
    add(
        "wifi-busy",
        "two Wi-Fi networks (channels 1 and 11, 35 % and 20 % airtime): RF channels 5 (where the dongle starts) and 55 are covered",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(5);
    c.air.interferers = vec![
        Interferer::wifi("wifi-ch1", 12, 0.5),
        Interferer::wifi("wifi-ch6", 37, 0.5),
        Interferer::wifi("wifi-ch11", 62, 0.5),
    ];
    add(
        "wifi-saturated",
        "Wi-Fi on 1, 6 and 11 at 50 % airtime: only RF channel 79 is clear",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(6);
    c.air.interferers = vec![Interferer::ble(0.25)];
    add(
        "ble-overlap",
        "a Bluetooth link next to the keyboard (25 % duty, hopping over 37 channels)",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(7);
    c.air.burst_enter = 0.01;
    c.air.burst_exit = 0.05;
    c.air.burst_loss = 0.9;
    c.air.loss = 0.01;
    add(
        "burst-loss",
        "1 % random loss plus bursts (1 % to enter, 5 % to leave, 90 % lost inside)",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(8);
    c.air.distance_m = 4.0;
    c.air.fades = (0..10)
        .map(|i| Fade {
            from_us: (3 + i * 6) * S,
            to_us: (4 + i * 6) * S,
            db: 40.0,
        })
        .collect();
    add(
        "hand-shadow",
        "a hand or body over the module: 40 dB for 1 s out of every 6",
        60,
        c,
        steno(),
        vec![],
        // what is typed while the link is blacked out is lost (a fade of 1 s in 6 is 17 % of the time)
        Budget {
            max_loss: 0.13,
            p99_ms: Some(1000.0),
            ..Budget::HOSTILE
        },
    );
    let mut c = base(9);
    c.air.distance_m = 12.0;
    c.air.shadow_db = 14.0;
    add(
        "range-12m-wall",
        "12 m and a wall (14 dB) between keyboard and dongle: the edge of the link margin",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(10);
    c.air.loss = 0.05;
    c.air.dup = 0.05;
    c.air.late_copy = 0.05;
    c.air.jitter_us = 400;
    add(
        "dup-reorder",
        "5 % loss, 5 % duplicated, 5 % delivered again up to 20 ms late, 0.4 ms jitter",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(11);
    c.air.bit_error_rate = 1e-4;
    c.air.crc_escape = 0.05;
    add(
        "bit-errors",
        "BER 1e-4 and a CRC that lets 5 % of damaged packets through (the AEAD must catch them)",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(12);
    c.uart = UartConfig {
        byte_error: 2e-3,
        byte_drop: 1e-3,
    };
    add(
        "uart-noise",
        "the F723 to radio UART flips a bit in 0.2 % of bytes and loses 0.1 %",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    add(
        "dongle-unplug",
        "dongle pulled at 20 s, back at 26 s, typing all along",
        60,
        base(13),
        steno(),
        vec![(20 * S, Action::DongleUnplug), (26 * S, Action::DonglePlug)],
        Budget {
            max_loss: 0.15,
            ..Budget::HOSTILE
        },
    );
    add(
        "keyboard-reboot",
        "the keyboard radio resets at 15 s and 35 s",
        60,
        base(14),
        steno(),
        vec![
            (15 * S, Action::KeyboardReboot),
            (35 * S, Action::KeyboardReboot),
        ],
        Budget {
            max_loss: 0.05,
            ..Budget::HOSTILE
        },
    );
    let mut c = base(15);
    c.usb = UsbConfig::default();
    add(
        "host-suspend",
        "the PC suspends at 20 s and 40 s for 5 s each; typing wakes it (20 ms resume)",
        60,
        c,
        steno(),
        vec![
            (20 * S, Action::Suspend(true)),
            (40 * S, Action::Suspend(true)),
        ],
        Budget {
            max_loss: 0.25,
            max_stuck_ms: 400.0,
            p99_ms: None,
            max_ms: None,
            ..Budget::HOSTILE
        },
    );
    let mut c = base(16);
    c.dongle_present = false;
    add(
        "no-dongle",
        "no dongle in reach, a key typed now and then: how much the keyboard transmits to nobody (docs say about 1.5 %)",
        120,
        c,
        Workload::Held {
            at_ms: 1000,
            hold_ms: 100,
        },
        vec![],
        Budget {
            max_loss: 1.0,
            max_stuck_ms: 1e9,
            max_avg_ma: Some(0.5),
            ..Budget::HOSTILE
        },
    );
    let mut c = base(17);
    c.power = Power::Idle;
    add(
        "idle-tier",
        "connected, untouched, Idle tier (keepalive 200 ms) for 10 minutes",
        600,
        c,
        Workload::Idle,
        vec![],
        Budget {
            max_avg_ma: Some(0.1),
            ..Budget::HOSTILE
        },
    );
    let mut c = base(18);
    c.tx_power = TxPower::Plus8;
    add(
        "clean-plus8dbm",
        "as clean-steno at +8 dBm: what the higher power costs",
        60,
        c,
        steno(),
        vec![],
        Budget {
            max_avg_ma: Some(4.0),
            ..Budget::CLEAN
        },
    );
    add(
        "replay-flood",
        "an attacker replays recorded packets (300/s) and floods random bytes (300/s) while typing",
        60,
        base(19),
        steno(),
        (0..18_000u64)
            .map(|i| {
                (
                    5 * S + i * 3333,
                    if i % 2 == 0 {
                        Action::ReplayCaptured
                    } else {
                        Action::InjectRandom
                    },
                )
            })
            .collect(),
        Budget::CLEAN,
    );
    // ---- Wi-Fi, microwave and Bluetooth neighbours (channel adaptation) ------------------------------------------
    let wifi_cases: [(&'static str, u8, [f64; 3], u64); 3] = [
        ("wifi1", 1, [0.3, 0.6, 0.9], 30),
        ("wifi6", 6, [0.3, 0.6, 0.9], 40),
        ("wifi11", 11, [0.3, 0.6, 0.9], 50),
    ];
    for (name, ch, duties, seed0) in wifi_cases {
        for (i, duty) in duties.into_iter().enumerate() {
            let mut c = base(seed0 + i as u64);
            c.air.interferers = vec![Interferer::wifi_channel(name, ch, duty)];
            let label: &'static str =
                Box::leak(format!("{name}-{}", (duty * 100.0) as u32).into_boxed_str());
            let about: &'static str = Box::leak(
                format!(
                    "one Wi-Fi network on channel {ch} at {} % airtime, steno chords",
                    (duty * 100.0) as u32
                )
                .into_boxed_str(),
            );
            add(label, about, 60, c, steno(), vec![], Budget::HOSTILE);
        }
    }
    let mut c = base(60);
    c.air.interferers = vec![
        Interferer::wifi_channel("wifi-a", 1, 0.6),
        Interferer::wifi_channel("wifi-b", 11, 0.6),
    ];
    add(
        "wifi-two-1-11",
        "two networks, channels 1 and 11, 60 % airtime each",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(61);
    c.air.interferers = vec![
        Interferer::wifi_channel("wifi-a", 6, 0.6),
        Interferer::wifi_channel("wifi-b", 11, 0.6),
    ];
    add(
        "wifi-two-6-11",
        "two networks, channels 6 and 11, 60 % airtime each",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(62);
    c.air.interferers = vec![
        Interferer::wifi_channel("wifi-a", 1, 0.9),
        Interferer::wifi_channel("wifi-b", 6, 0.9),
        Interferer::wifi_channel("wifi-c", 11, 0.9),
    ];
    add(
        "wifi-three-90",
        "Wi-Fi on 1, 6 and 11 at 90 % airtime: only RF channels 75 to 80 are clear",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(63);
    c.air.interferers = vec![Interferer::microwave(0.5)];
    add(
        "microwave",
        "a microwave oven (2440 to 2470 MHz, on for 10 ms of every 20 ms) running the whole time",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(64);
    c.air.interferers = vec![
        Interferer::ble_link(0.25, 1),
        Interferer::ble_link(0.25, 2),
        Interferer::ble_link(0.15, 3),
    ];
    add(
        "ble-three",
        "three Bluetooth links around the desk (25, 25 and 15 % duty, each hopping over 37 channels)",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(65);
    c.air.distance_m = 15.0;
    c.air.shadow_db = 17.0;
    c.dongle_tx_dbm = 8.0;
    add(
        "range-edge",
        "15 m and walls (17 dB): the keyboard's 0 dBm packets are at the edge of the margin, the dongle's +8 dBm answers are not",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(65);
    c.air.distance_m = 15.0;
    c.air.shadow_db = 17.0;
    c.dongle_tx_dbm = 8.0;
    c.tx_auto = true;
    add(
        "range-edge-auto",
        "range-edge with the keyboard's automatic transmit power on (`radio_link::txauto`, off in the firmware by default)",
        60,
        c,
        steno(),
        vec![],
        Budget::HOSTILE,
    );
    let mut c = base(8);
    c.air.distance_m = 4.0;
    c.air.fades = (0..10)
        .map(|i| Fade {
            from_us: (3 + i * 6) * S,
            to_us: (4 + i * 6) * S,
            db: 40.0,
        })
        .collect();
    c.tx_auto = true;
    add(
        "hand-shadow-auto",
        "hand-shadow with the automatic transmit power on: part of what the fade lets through arrives late instead of never",
        60,
        c,
        steno(),
        vec![],
        Budget {
            max_loss: 0.13,
            p99_ms: Some(1000.0),
            max_stuck_ms: 600.0,
            ..Budget::HOSTILE
        },
    );
    let mut c = base(66);
    c.air.interferers = vec![];
    add(
        "wifi13-arrives",
        "clean air, then at 10 s a Wi-Fi network on channel 13 (70 % airtime) covers the dongle's channel 78 and stays: the link must move",
        60,
        c,
        steno(),
        vec![(
            10 * S,
            Action::SetInterferers(vec![Interferer::wifi_channel("wifi13", 13, 0.7)]),
        )],
        Budget::HOSTILE,
    );
    let mut c = base(67);
    c.air.interferers = vec![];
    add(
        "wifi-comes-and-goes",
        "networks come and go: channel 13 at 60 % from 10 s, gone at 25 s, channels 1 and 11 at 60 % from 30 s, a microwave oven from 45 s",
        75,
        c,
        steno(),
        vec![
            (
                10 * S,
                Action::SetInterferers(vec![Interferer::wifi_channel("wifi13", 13, 0.6)]),
            ),
            (25 * S, Action::SetInterferers(vec![])),
            (
                30 * S,
                Action::SetInterferers(vec![
                    Interferer::wifi_channel("wifi-a", 1, 0.6),
                    Interferer::wifi_channel("wifi-b", 11, 0.6),
                ]),
            ),
            (
                45 * S,
                Action::SetInterferers(vec![
                    Interferer::wifi_channel("wifi-a", 1, 0.6),
                    Interferer::wifi_channel("wifi-b", 11, 0.6),
                    Interferer::microwave(0.5),
                ]),
            ),
        ],
        Budget::HOSTILE,
    );
    v
}

pub fn get(name: &str) -> Option<Scenario> {
    all().into_iter().find(|s| s.name == name)
}
