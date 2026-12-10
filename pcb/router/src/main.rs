// Grid maths: mm <-> cell index casts are deliberate and bounded by the grid size.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::suboptimal_flops,
    clippy::use_self,
    clippy::must_use_candidate,
    clippy::missing_const_for_fn,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::implicit_hasher
)]
use std::process::ExitCode;
use steno_router::model::{BoardJson, ResultJson};
use steno_router::{Settings, complete};

const USAGE: &str = "usage: steno-router route --in board.json --out result.json [--nets A,B] [--rip-up] [--second-pass] [--threads N]
                    [--relaxed-width MM] [--relaxed-clr MM] [--explain NET[,NET]]
                    [--width MM] [--clr MM] [--via-cost CELLS] [--rip-cost CELLS] [--bcu-extra CELLS] [--connect-limit N] [--expand-cap N] [--hole-margin MM] [--allow-pad-vias]
                    [--improve PASSES] [--negotiate STEPS] [--negotiate-secs S] [--max-rip N] [--pair-tries N] [--keepout-margin MM] [--no-keepouts] [--quiet]
       steno-router --version";

fn num<T: std::str::FromStr>(
    name: &str,
    args: &mut std::iter::Skip<std::env::Args>,
) -> Result<T, String>
where
    T::Err: std::fmt::Display,
{
    text(name, args)?
        .parse()
        .map_err(|e| format!("{name}: {e}"))
}
fn text(name: &str, args: &mut std::iter::Skip<std::env::Args>) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{name} needs a value\n{USAGE}"))
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("route") => {}
        Some("--version" | "-V") => {
            println!("steno-router {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => return Err(USAGE.into()),
    }
    let mut s = Settings::default();
    let (mut inp, mut out, mut threads) = (None::<String>, None::<String>, 0usize);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--in" => inp = Some(text(&a, &mut args)?),
            "--out" => out = Some(text(&a, &mut args)?),
            "--nets" => {
                let list = text(&a, &mut args)?;
                s.nets = list
                    .split(',')
                    .filter(|x| !x.is_empty())
                    .map(String::from)
                    .collect();
            }
            "--rip-up" => s.rip_up = true,
            "--second-pass" => s.second_pass = true,
            "--relaxed-width" => s.relaxed_width = num(&a, &mut args)?,
            "--relaxed-clr" => s.relaxed_clr = num(&a, &mut args)?,
            "--explain" => {
                let list = text(&a, &mut args)?;
                s.explain = list
                    .split(',')
                    .filter(|x| !x.is_empty())
                    .map(String::from)
                    .collect();
            }
            "--allow-pad-vias" => s.allow_pad_vias = true,
            "--no-keepouts" => s.keepouts = false,
            "--keepout-margin" => s.keepout_margin = Some(num(&a, &mut args)?),
            "--quiet" => s.verbose = false,
            "--threads" => threads = num(&a, &mut args)?,
            "--width" => s.width = num(&a, &mut args)?,
            "--clr" => s.clearance = num(&a, &mut args)?,
            "--via-cost" => s.via_cost = num(&a, &mut args)?,
            "--rip-cost" => s.rip_cost = num(&a, &mut args)?,
            "--bcu-extra" => s.bcu_extra = num(&a, &mut args)?,
            "--connect-limit" => s.connect_limit = num(&a, &mut args)?,
            "--hole-margin" => s.hole_margin = num(&a, &mut args)?,
            "--expand-cap" => s.expand_cap = num(&a, &mut args)?,
            "--max-rip" => s.max_rip_nets = num(&a, &mut args)?,
            "--negotiate" => s.negotiate = num(&a, &mut args)?,
            "--improve" => s.improve = num(&a, &mut args)?,
            "--negotiate-secs" => s.negotiate_secs = num(&a, &mut args)?,
            "--pair-tries" => s.pair_tries = num(&a, &mut args)?,
            _ => return Err(format!("unknown argument {a}\n{USAGE}")),
        }
    }
    let (inp, out) = (inp.ok_or(USAGE)?, out.ok_or(USAGE)?);
    s.validate()?;
    if threads > 0 {
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build_global()
            .map_err(|e| e.to_string())?;
    }
    let t0 = std::time::Instant::now();
    let text = std::fs::read_to_string(&inp).map_err(|e| format!("{inp}: {e}"))?;
    let board: BoardJson = serde_json::from_str(&text).map_err(|e| format!("{inp}: {e}"))?;
    let (res, _log): (ResultJson, _) = complete(&board, s);
    for l in &res.explain {
        println!("{l}");
    }
    let json = serde_json::to_string(&res).map_err(|e| e.to_string())?;
    std::fs::write(&out, json).map_err(|e| format!("{out}: {e}"))?;
    eprintln!(
        "saved {out} | {} tracks, {} vias, {} removed | failed nets: {} | {:.2} s (routing {:.2} s)",
        res.tracks.len(),
        res.vias.len(),
        res.removed.len(),
        if res.failed.is_empty() {
            "none".to_string()
        } else {
            res.failed.join(",")
        },
        t0.elapsed().as_secs_f64(),
        res.stats.seconds
    );
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
