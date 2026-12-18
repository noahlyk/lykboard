//! `radio-sim list` and `radio-sim run <scenario|all> [--seed N] [--seconds N] [--markdown]`.

// A host-only tool: see lib.rs.
#![allow(clippy::pedantic, clippy::nursery)]

use std::process::ExitCode;

use radio_sim::scenarios::{self, Run, Scenario};

fn verdict(s: &Scenario, r: &Run) -> String {
    match (r.failures.is_empty(), s.known) {
        (true, _) => "pass".to_string(),
        (false, Some(why)) => format!("FAIL (known: {why}): {}", r.failures.join("; ")),
        (false, None) => format!("FAIL: {}", r.failures.join("; ")),
    }
}

fn row(s: &Scenario, r: &Run, seed: u64) -> String {
    let o = &r.outcome;
    format!(
        "| {} | {} | {:.2} | {:.2} | {:.2} | {:.2} | {}/{} ({:.3} %) | {:.1} % | {:.2} | {:.3} | {:.2} | {:.0} | {} |",
        s.name,
        seed,
        o.latency.p50,
        o.latency.p99,
        o.latency.p999,
        o.latency.max,
        o.undelivered,
        o.sent,
        100.0 * o.loss,
        o.retransmit_pct,
        o.max_stuck_ms,
        100.0 * o.duty,
        o.avg_ma,
        o.stats.uart_retries,
        verdict(s, r),
    )
}

const HEADER: &str = "| scenario | seed | p50 ms | p99 ms | p99.9 ms | max ms | states lost | air retransmits | max stuck ms | radio duty % | radio mA (avg) | UART resends | result |\n|---|---|---|---|---|---|---|---|---|---|---|---|---|";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut seed = None;
    let mut seconds = None;
    let mut markdown = false;
    let mut rest = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--seed" => {
                seed = args.get(i + 1).and_then(|s| s.parse::<u64>().ok());
                i += 1;
            }
            "--seconds" => {
                seconds = args.get(i + 1).and_then(|s| s.parse::<u64>().ok());
                i += 1;
            }
            "--markdown" => markdown = true,
            a => rest.push(a.to_string()),
        }
        i += 1;
    }
    match rest.first().map(String::as_str) {
        Some("list") => {
            for s in scenarios::all() {
                println!("{:16} {:>4} s  {}", s.name, s.seconds, s.about);
            }
            ExitCode::SUCCESS
        }
        Some("run") => {
            let want = rest.get(1).map_or("all", String::as_str);
            let list: Vec<Scenario> = if want == "all" {
                scenarios::all()
            } else if let Some(s) = scenarios::get(want) {
                vec![s]
            } else {
                eprintln!("no scenario {want}; try `radio-sim list`");
                return ExitCode::from(2);
            };
            let mut failed = 0;
            println!("{HEADER}");
            for mut s in list {
                if let Some(n) = seconds {
                    s.seconds = n;
                }
                let r = s.run(seed);
                let used = seed.unwrap_or(s.cfg.seed);
                println!("{}", row(&s, &r, used));
                if !r.failures.is_empty() && s.known.is_none() {
                    failed += 1;
                }
                if !markdown && want != "all" {
                    let o = &r.outcome;
                    println!(
                        "\n{}\nair: {} packets, {} answered, {} HELLOs; connected {:.1} % of the run; USB drops {}; \
                         injected {} (accepted {}); radio TX {:.0} ms, RX {:.0} ms in {:.0} s",
                        s.about,
                        o.stats.air_tx,
                        o.stats.air_answered,
                        o.stats.hellos,
                        o.connected_pct,
                        o.usb_dropped,
                        o.stats.injected,
                        o.stats.injected_accepted,
                        o.stats.kb_tx_us as f64 / 1000.0,
                        o.stats.kb_rx_us as f64 / 1000.0,
                        o.seconds,
                    );
                }
            }
            if failed > 0 {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        _ => {
            eprintln!(
                "usage: radio-sim list | run <scenario|all> [--seed N] [--seconds N] [--markdown]"
            );
            ExitCode::from(2)
        }
    }
}
