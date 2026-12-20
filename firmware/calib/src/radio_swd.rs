//! `lykboard-calib radio swd-flash | swd-recover`: the first flash (and the recovery) of the keyboard's radio module
//! over SWD, from the F723 (`radio_link::swd_service`, design in `firmware/docs/swd-flash.md`), so that no debug probe
//! is needed. **Never run against a chip.**
//!
//! ```text
//! radio swd-flash --dry-run                     connect, print DPIDR, part, flash size, lock state, UICR; change nothing
//! radio swd-flash --bootloader B --app A        erase all, write, read every byte back, reset into the image
//! radio swd-recover                             erase all (a locked chip too), write nothing
//! ```
//!
//! Each of these needs `Fn+Space` held 2 s on the keyboard when asked: nothing else can start the service.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use radio_link::image::{ImageMeta, Kind};
use radio_link::layout::{ACTIVE_LEN, ACTIVE_START, BOOT_LEN, BOOT_START};
use radio_link::swd_host::{self, HostError, Link, Lost, Plan, Progress, Report, Segment};
use radio_link::swd_nrf::PSELRESET_P0_18;
use radio_link::swd_nrf::addr::{UICR_PSELRESET0, UICR_PSELRESET1};
use radio_link::swd_service::{Answer, DEFAULT_KHZ, MAX_KHZ, MIN_KHZ, Request, WireInfo};
use radio_link::vendor::Request as Vendor;

use crate::radio::Device;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flash {
    pub dry_run: bool,
    pub bootloader: Option<PathBuf>,
    pub app: Option<PathBuf>,
    /// Write `UICR.PSELRESET[0..1]` = 18 (the RST pad and the F723's reset line then work).
    pub uicr_reset: bool,
    pub kind: Kind,
    pub khz: u16,
    /// 0 AIRCR, 1 CTRL-AP, 2 nRESET pin.
    pub reset: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Flash(Flash),
    Recover { khz: u16 },
}

fn flag(rest: &[&str], name: &str) -> Option<String> {
    rest.iter()
        .position(|w| *w == name)
        .and_then(|i| rest.get(i + 1))
        .map(|s| (*s).to_owned())
}

fn khz_of(rest: &[&str]) -> Result<u16, String> {
    flag(rest, "--khz").map_or(Ok(DEFAULT_KHZ), |s| match s.parse::<u16>() {
        Ok(k) if (MIN_KHZ..=MAX_KHZ).contains(&k) => Ok(k),
        _ => Err(format!("--khz: {MIN_KHZ} to {MAX_KHZ}, not {s:?}")),
    })
}

pub fn is_swd(words: &[&str]) -> bool {
    matches!(words.first(), Some(&("swd-flash" | "swd-recover")))
}

pub fn parse(words: &[&str]) -> Result<Cmd, String> {
    let bad = |why: &str| format!("radio: {why}\n{}", crate::radio::USAGE);
    match words {
        ["swd-recover", rest @ ..] => Ok(Cmd::Recover { khz: khz_of(rest)? }),
        ["swd-flash", rest @ ..] => {
            let dry_run = rest.contains(&"--dry-run");
            let bootloader = flag(rest, "--bootloader").map(PathBuf::from);
            let app = flag(rest, "--app").map(PathBuf::from);
            if dry_run && (bootloader.is_some() || app.is_some()) {
                return Err(bad("--dry-run changes nothing: leave out the images"));
            }
            if !dry_run && (bootloader.is_none() || app.is_none()) {
                return Err(bad("swd-flash needs --bootloader and --app (or --dry-run)"));
            }
            let kind = match flag(rest, "--kind").as_deref() {
                None | Some("keyboard") => Kind::Keyboard,
                Some("dongle") => Kind::Dongle,
                Some(k) => return Err(bad(&format!("--kind: keyboard or dongle, not {k:?}"))),
            };
            let reset = match flag(rest, "--reset").as_deref() {
                None | Some("aircr") => 0,
                Some("ctrl-ap") => 1,
                Some("pin") => 2,
                Some(r) => return Err(bad(&format!("--reset: aircr, ctrl-ap or pin, not {r:?}"))),
            };
            Ok(Cmd::Flash(Flash {
                dry_run,
                bootloader,
                app,
                uicr_reset: !rest.contains(&"--no-uicr"),
                kind,
                khz: khz_of(rest)?,
                reset,
            }))
        }
        _ => Err(bad("unknown command")),
    }
}

// ---- images -------------------------------------------------------------------------------------------

/// A block of the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub addr: u32,
    pub data: Vec<u8>,
}

fn pad4(mut v: Vec<u8>) -> Vec<u8> {
    while !v.len().is_multiple_of(4) {
        v.push(0xFF);
    }
    v
}

/// The loadable segments of an ELF32 little-endian file, by physical address, merged where the gap is small (the gap is
/// filled with 0xFF, which the programmer skips).
pub fn elf_blocks(elf: &[u8]) -> Result<Vec<Block>, String> {
    let u16_at = |o: usize| -> Result<u16, String> {
        elf.get(o..o + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .ok_or_else(|| "truncated ELF".to_owned())
    };
    let u32_at = |o: usize| -> Result<u32, String> {
        elf.get(o..o + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .ok_or_else(|| "truncated ELF".to_owned())
    };
    if elf.get(..4) != Some(b"\x7FELF") || elf.get(4) != Some(&1) || elf.get(5) != Some(&1) {
        return Err("not a 32-bit little-endian ELF".into());
    }
    let phoff = u32_at(0x1C)? as usize;
    let phentsize = usize::from(u16_at(0x2A)?);
    let phnum = usize::from(u16_at(0x2C)?);
    let mut segs: Vec<Block> = Vec::new();
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        if u32_at(ph)? != 1 {
            continue; // not PT_LOAD
        }
        let (off, paddr, filesz) = (
            u32_at(ph + 4)? as usize,
            u32_at(ph + 12)?,
            u32_at(ph + 16)? as usize,
        );
        if filesz == 0 {
            continue;
        }
        let data = elf
            .get(off..off + filesz)
            .ok_or("ELF segment outside the file")?;
        segs.push(Block {
            addr: paddr,
            data: data.to_vec(),
        });
    }
    segs.sort_by_key(|s| s.addr);
    let mut out: Vec<Block> = Vec::new();
    for s in segs {
        // word align the start
        let lead = (s.addr % 4) as usize;
        let mut data = vec![0xFF; lead];
        data.extend_from_slice(&s.data);
        let s = Block {
            addr: s.addr - lead as u32,
            data: pad4(data),
        };
        match out.last_mut() {
            Some(last) if s.addr < last.addr + last.data.len() as u32 => {
                return Err(format!("ELF segments overlap at {:#x}", s.addr));
            }
            Some(last) if s.addr - (last.addr + last.data.len() as u32) <= 64 => {
                let gap = (s.addr - (last.addr + last.data.len() as u32)) as usize;
                last.data.extend(std::iter::repeat_n(0xFF, gap));
                last.data.extend_from_slice(&s.data);
            }
            _ => out.push(s),
        }
    }
    if out.is_empty() {
        return Err("no loadable segment in the ELF".into());
    }
    Ok(out)
}

/// What a file holds: an ELF carries its addresses, anything else is a raw binary for `base`.
pub fn load(path: &Path, base: u32) -> Result<Vec<Block>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    blocks_of(&bytes, base).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn blocks_of(bytes: &[u8], base: u32) -> Result<Vec<Block>, String> {
    if bytes.starts_with(b"\x7FELF") {
        elf_blocks(bytes)
    } else if bytes.is_empty() {
        Err("empty file".into())
    } else {
        Ok(vec![Block {
            addr: base,
            data: pad4(bytes.to_vec()),
        }])
    }
}

/// Checks the plan against the flash map: the bootloader inside its 24 KB, the app inside the active slot, the app header
/// naming `kind`, nothing in the state page or the staging area or the settings.
pub fn check_plan(boot: &[Block], app: &[Block], kind: Kind) -> Result<(), String> {
    for b in boot {
        if b.addr + b.data.len() as u32 > BOOT_START + BOOT_LEN {
            return Err(format!(
                "bootloader {:#x}..{:#x} is outside its 24 KB at 0",
                b.addr,
                b.addr + b.data.len() as u32
            ));
        }
    }
    for b in app {
        if b.addr < ACTIVE_START || b.addr + b.data.len() as u32 > ACTIVE_START + ACTIVE_LEN {
            return Err(format!(
                "app {:#x}..{:#x} is outside the active slot ({:#x}..{:#x}); a .bin goes to {ACTIVE_START:#x}, an ELF must be linked there",
                b.addr,
                b.addr + b.data.len() as u32,
                ACTIVE_START,
                ACTIVE_START + ACTIVE_LEN
            ));
        }
    }
    // the header sits at 0x7100 in the image: look in the first block that holds it
    let head = app
        .iter()
        .find(|b| {
            b.addr <= ACTIVE_START + 0x100 && b.addr + b.data.len() as u32 > ACTIVE_START + 0x110
        })
        .ok_or("the app has no image header (LYKMETA1 at 0x7100): is this the firmware?")?;
    let meta = ImageMeta::find(&head.data)
        .ok_or("the app has no image header (LYKMETA1 at 0x7100): is this the firmware?")?;
    if meta.kind != kind {
        return Err(format!(
            "the app says it is for the {:?}; flashing the {kind:?} (--kind)",
            meta.kind
        ));
    }
    Ok(())
}

/// What the plan writes, in address order: bootloader, app, UICR.
pub fn plan_blocks(boot: Vec<Block>, app: Vec<Block>, uicr_reset: bool) -> Vec<Block> {
    let mut v: Vec<Block> = boot.into_iter().chain(app).collect();
    v.sort_by_key(|b| b.addr);
    if uicr_reset {
        // consecutive words: PSELRESET[0] and [1]
        debug_assert_eq!(UICR_PSELRESET1, UICR_PSELRESET0 + 4);
        let mut d = PSELRESET_P0_18.to_le_bytes().to_vec();
        d.extend_from_slice(&PSELRESET_P0_18.to_le_bytes());
        v.push(Block {
            addr: UICR_PSELRESET0,
            data: d,
        });
    }
    v
}

// ---- the link -----------------------------------------------------------------------------------------

/// The vendor HID of the keyboard as a `swd_host::Link`.
pub struct HidLink<'a> {
    pub dev: &'a dyn Device,
    /// Really wait in `pause` (off in tests).
    pub sleep: bool,
}

impl Link for HidLink<'_> {
    fn call(&mut self, r: &Request) -> Result<Answer, Lost> {
        self.dev
            .exchange(&Vendor::Swd(*r).encode())
            .map_or(Err(Lost), |b| Ok(Answer::decode(&b)))
    }

    fn pause(&mut self, ms: u32) {
        if self.sleep {
            std::thread::sleep(Duration::from_millis(u64::from(ms)));
        }
    }
}

fn hex(v: u32) -> String {
    format!("{v:#010x}")
}

/// A host error as a sentence with what to check.
pub fn describe(e: &HostError) -> String {
    match e {
        HostError::Lost => "the keyboard stopped answering on USB (cable? the service ends by itself after 60 s idle)".into(),
        HostError::NotSupported => "this firmware has no SWD service: it is a wired build or a wireless build from before this feature. Update the F723 over USB first (`cargo fw-flash --features wireless`)".into(),
        HostError::Version(v) => format!("the firmware speaks SWD service version {v}, this tool another: use the matching `lykboard-calib`"),
        HostError::NoHand => "nobody held Fn+Space for 2 s within 30 s".into(),
        HostError::Refused { op, code, detail } => format!(
            "{} (op {op}, code {code}, detail {})",
            swd_host::explain(*code),
            hex(*detail)
        ),
        HostError::Mismatch { addr, want, got } => format!(
            "read-back differs at {}: wrote {}, read {}. The chip is not good: run it again (a bad solder joint on a flash-side pin shows like this); do not run the module",
            hex(*addr),
            hex(*want),
            hex(*got)
        ),
        HostError::Stuck { addr } => format!("the chip stopped taking data at {}", hex(*addr)),
        HostError::BadImage => "the image is not whole words or does not fit".into(),
    }
}

fn info_text(i: &WireInfo, uicr: Option<[u32; 2]>) -> String {
    let mut s = format!(
        "  debug port ID   {} ({})\n",
        hex(i.dpidr),
        if i.dpidr == radio_link::swd_nrf::DPIDR {
            "nRF52840 as expected"
        } else {
            "NOT 0x2BA01477"
        }
    );
    if i.locked {
        s.push_str("  protection      LOCKED (APPROTECT): `swd-flash` / `swd-recover` erase it\n");
    } else {
        s.push_str("  protection      open\n");
        let _ = write!(
            s,
            "  FICR part       {:#x} ({}), variant {:#x}\n  flash / RAM     {} KB / {} KB\n",
            i.part,
            if i.part == 0x52840 {
                "nRF52840"
            } else {
                "NOT an nRF52840"
            },
            i.variant,
            i.flash_kb,
            i.ram_kb
        );
    }
    if let Some(u) = uicr {
        let _ = writeln!(
            s,
            "  UICR.PSELRESET  {} {} ({})",
            hex(u[0]),
            hex(u[1]),
            if u == [PSELRESET_P0_18; 2] {
                "set: the reset pin works"
            } else if u == [0xFFFF_FFFF; 2] {
                "blank: the reset pin does nothing yet, the first flash writes it"
            } else {
                "something else"
            }
        );
    }
    s
}

/// Seconds the write and the read-back take: a fit to the model's runs (`firmware/docs/swd-flash.md`), not a measurement.
pub fn estimate_s(bytes: usize, khz: u16) -> f64 {
    let words = bytes as f64 / 4.0;
    words * (120.5 * 1000.0 / f64::from(khz) + 42.7) / 1e6 + 0.3
}

pub fn run(cmd: Cmd, keyboard: Result<&dyn Device, String>) -> Result<String, String> {
    run_with(cmd, keyboard, true)
}

/// `run`; `sleep` false skips the waits (tests).
pub fn run_with(
    cmd: Cmd,
    keyboard: Result<&dyn Device, String>,
    sleep: bool,
) -> Result<String, String> {
    let dev = keyboard
        .map_err(|e| format!("{e} (the SWD service is the keyboard's: plug it in by USB)"))?;
    let mut link = HidLink { dev, sleep };
    let mut asked = false;
    let mut wait = || {
        if !asked {
            asked = true;
            println!("On the keyboard, hold Fn+Space for 2 s ... (30 s)");
        }
    };
    let start = Instant::now();
    match cmd {
        Cmd::Flash(f) if f.dry_run => {
            let (info, uicr, rep) = swd_host::dry_run(&mut link, f.khz, &mut |_| {}, &mut wait)
                .map_err(|e| describe(&e))?;
            Ok(format!(
                "SWD dry run ({} kHz, {:.1} s, {} SWCLK cycles on the F723): nothing was changed.\n{}\
                 Pass: debug port ID 0x2ba01477, part 0x52840, flash 1024 KB, RAM 256 KB, protection open (or LOCKED, then run `swd-recover`).\n",
                f.khz,
                start.elapsed().as_secs_f64(),
                rep.clocks,
                info_text(&info, (!info.locked).then_some(uicr)),
            ))
        }
        Cmd::Flash(f) => {
            let boot = load(f.bootloader.as_ref().expect("checked"), BOOT_START)?;
            let app = load(f.app.as_ref().expect("checked"), ACTIVE_START)?;
            flash_blocks(&mut link, &f, boot, app, &mut wait, start)
        }
        Cmd::Recover { khz } => {
            let (info, rep) = swd_host::recover(&mut link, khz, &mut |_| {}, &mut wait)
                .map_err(|e| describe(&e))?;
            Ok(format!(
                "Full erase done in {:.1} s; the chip is open and blank.\n{}Next: `radio swd-flash --bootloader ... --app ...`.\n",
                start.elapsed().as_secs_f64(),
                info_text(&info, None),
            ) + &format!("({} reports resent)\n", rep.resends))
        }
    }
}

/// The flash of `run`, with the images already loaded.
pub fn flash_blocks(
    link: &mut dyn LinkDyn,
    f: &Flash,
    boot: Vec<Block>,
    app: Vec<Block>,
    wait: &mut dyn FnMut(),
    start: Instant,
) -> Result<String, String> {
    check_plan(&boot, &app, f.kind)?;
    let blocks = plan_blocks(boot, app, f.uicr_reset);
    let segs: Vec<Segment<'_>> = blocks
        .iter()
        .map(|b| Segment {
            addr: b.addr,
            data: &b.data,
        })
        .collect();
    let total: usize = blocks.iter().map(|b| b.data.len()).sum();
    println!(
        "{} bytes in {} block(s); about {:.0} s at {} kHz (estimate, never measured on a chip)",
        total,
        blocks.len(),
        estimate_s(total, f.khz),
        f.khz
    );
    let mut shown = 0;
    let mut say = |p: Progress| match p {
        Progress::Connected(i) => print!("{}", info_text(&i, None)),
        Progress::Erasing { polls: 0 } => println!("erasing everything ..."),
        Progress::Writing { done, total } | Progress::Verifying { done, total } => {
            let pct = done * 100 / total.max(1);
            let phase = matches!(p, Progress::Verifying { .. });
            let key = pct / 10 + if phase { 100 } else { 0 };
            if key != shown {
                shown = key;
                println!(
                    "{} {} / {} bytes ({pct} %)",
                    if phase { "read back" } else { "written" },
                    done,
                    total
                );
            }
        }
        Progress::Running => println!("resetting the module so that it runs ..."),
        _ => {}
    };
    let plan = Plan {
        khz: f.khz,
        segments: &segs,
        run_how: f.reset,
    };
    let rep =
        swd_host::flash(&mut DynLink(link), &plan, &mut say, wait).map_err(|e| describe(&e))?;
    Ok(done_text(&rep, start.elapsed()))
}

/// `Link` as a trait object.
pub trait LinkDyn {
    fn call(&mut self, r: &Request) -> Result<Answer, Lost>;
    fn pause(&mut self, ms: u32);
}

impl<T: Link> LinkDyn for T {
    fn call(&mut self, r: &Request) -> Result<Answer, Lost> {
        Link::call(self, r)
    }
    fn pause(&mut self, ms: u32) {
        Link::pause(self, ms);
    }
}

struct DynLink<'a>(&'a mut dyn LinkDyn);

impl Link for DynLink<'_> {
    fn call(&mut self, r: &Request) -> Result<Answer, Lost> {
        self.0.call(r)
    }
    fn pause(&mut self, ms: u32) {
        self.0.pause(ms);
    }
}

fn done_text(rep: &Report, took: Duration) -> String {
    format!(
        "Flashed and verified {} bytes in {:.1} s ({} SWCLK cycles on the F723, {} reports resent, {} windows resumed).\n\
         The module was reset into the new image: unplug and replug the keyboard, then `lykboard-calib radio status`\n\
         (the first boot writes the UICR it needs and resets once). First-time checks: `firmware/tools/first-flash-checklist.md` 3.\n",
        rep.bytes,
        took.as_secs_f64(),
        rep.clocks,
        rep.resends,
        rep.resyncs
    )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use radio_link::image::META_LEN;
    use radio_link::swd::SwdPort;
    use radio_link::swd_service::{Hooks, Service};
    use radio_link::vendor::{REPORT_LEN, result};
    use radio_sim::nrf_swd::SimNrf;

    use super::*;

    struct NoHooks;
    impl Hooks for NoHooks {
        fn enter(&mut self) {}
        fn leave(&mut self) {}
    }

    /// The keyboard: the F723's service in front of the model chip.
    struct Fake {
        inner: RefCell<(Service, SimNrf, u32)>,
        hand: bool,
    }

    impl Fake {
        fn new(mut sim: SimNrf, hand: bool) -> Self {
            sim.erase_all_ns = 5_000_000;
            Self {
                inner: RefCell::new((Service::new(), sim, 0)),
                hand,
            }
        }
    }

    impl Device for Fake {
        fn exchange(&self, body: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
            let mut g = self.inner.borrow_mut();
            let (svc, sim, now) = &mut *g;
            *now += 2;
            // a USB round trip takes a little time on the chip's clock too
            sim.delay_us(2000);
            let Some(Vendor::Swd(r)) = Vendor::decode(body) else {
                let mut a = [0; REPORT_LEN];
                a[0] = body[0];
                a[1] = result::BAD_ARGUMENT;
                return Ok(a);
            };
            Ok(svc
                .handle(sim, &mut NoHooks, *now, &r, || self.hand)
                .encode())
        }
    }

    fn app_bytes(n: usize) -> Vec<u8> {
        let mut v: Vec<u8> = (0..n).map(|i| (i * 31 + 7) as u8).collect();
        v[0x100..0x100 + META_LEN].copy_from_slice(
            &ImageMeta {
                version: 3,
                kind: Kind::Keyboard,
            }
            .encode(),
        );
        v
    }

    fn flash_args() -> Flash {
        Flash {
            dry_run: false,
            bootloader: None,
            app: None,
            uicr_reset: true,
            kind: Kind::Keyboard,
            khz: 1000,
            reset: 0,
        }
    }

    /// A minimal ELF32 with the given (paddr, bytes) as PT_LOAD segments.
    fn elf(segs: &[(u32, &[u8])]) -> Vec<u8> {
        let mut e = vec![0u8; 52 + 32 * segs.len()];
        e[..4].copy_from_slice(b"\x7FELF");
        e[4] = 1;
        e[5] = 1;
        e[0x1C..0x20].copy_from_slice(&52u32.to_le_bytes());
        e[0x2A..0x2C].copy_from_slice(&32u16.to_le_bytes());
        e[0x2C..0x2E].copy_from_slice(&(segs.len() as u16).to_le_bytes());
        let mut data_at = e.len();
        let mut body = Vec::new();
        for (i, (paddr, d)) in segs.iter().enumerate() {
            let ph = 52 + 32 * i;
            e[ph..ph + 4].copy_from_slice(&1u32.to_le_bytes());
            e[ph + 4..ph + 8].copy_from_slice(&(data_at as u32).to_le_bytes());
            e[ph + 12..ph + 16].copy_from_slice(&paddr.to_le_bytes());
            e[ph + 16..ph + 20].copy_from_slice(&(d.len() as u32).to_le_bytes());
            body.extend_from_slice(d);
            data_at += d.len();
        }
        e.extend(body);
        e
    }

    #[test]
    fn parses() {
        let p = |s: &str| parse(&s.split_whitespace().collect::<Vec<_>>());
        assert_eq!(p("swd-recover"), Ok(Cmd::Recover { khz: 1000 }));
        assert_eq!(p("swd-recover --khz 250"), Ok(Cmd::Recover { khz: 250 }));
        assert!(p("swd-recover --khz 9000").is_err());
        assert!(p("swd-recover --khz 10").is_err());
        let Ok(Cmd::Flash(f)) = p("swd-flash --dry-run") else {
            panic!()
        };
        assert!(f.dry_run && f.uicr_reset);
        let Ok(Cmd::Flash(f)) = p(
            "swd-flash --bootloader b.bin --app a.elf --no-uicr --kind dongle --reset pin --khz 2000",
        ) else {
            panic!()
        };
        assert_eq!(
            (f.uicr_reset, f.kind, f.reset, f.khz),
            (false, Kind::Dongle, 2, 2000)
        );
        assert!(p("swd-flash").is_err());
        assert!(p("swd-flash --app a.bin").is_err());
        assert!(p("swd-flash --dry-run --app a.bin").is_err());
        assert!(p("swd-flash --dry-run --reset nope").is_err());
        assert!(is_swd(&["swd-flash"]) && is_swd(&["swd-recover"]) && !is_swd(&["pair"]));
    }

    #[test]
    fn an_elf_loads_by_physical_address_and_close_segments_merge() {
        let a = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let b = [9u8; 6];
        let c = [7u8; 4];
        let blocks = elf_blocks(&elf(&[(0x7030, &b), (0x7000, &a), (0x9000, &c)])).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].addr, 0x7000);
        // 8 bytes, a gap to 0x7030 filled with FF, 6 bytes padded to 8
        assert_eq!(blocks[0].data.len(), 0x30 + 8);
        assert_eq!(&blocks[0].data[..8], &a);
        assert!(blocks[0].data[8..0x30].iter().all(|x| *x == 0xFF));
        assert_eq!(&blocks[0].data[0x30..0x36], &b);
        assert_eq!(
            blocks[1],
            Block {
                addr: 0x9000,
                data: c.to_vec()
            }
        );
        assert!(elf_blocks(b"\x7FELF").is_err());
        assert!(
            elf_blocks(&elf(&[(0x7000, &a), (0x7004, &a)])).is_err(),
            "overlap"
        );
        assert!(blocks_of(b"", 0).is_err());
        assert_eq!(
            blocks_of(&[1, 2, 3], 0x7000).unwrap()[0].data,
            [1, 2, 3, 0xFF]
        );
    }

    #[test]
    fn the_plan_is_checked_against_the_flash_map() {
        let boot = vec![Block {
            addr: 0,
            data: vec![0; 3848],
        }];
        let app = vec![Block {
            addr: 0x7000,
            data: app_bytes(4000),
        }];
        assert!(check_plan(&boot, &app, Kind::Keyboard).is_ok());
        assert!(
            check_plan(&boot, &app, Kind::Dongle)
                .unwrap_err()
                .contains("Keyboard")
        );
        let big = vec![Block {
            addr: 0,
            data: vec![0; 25_000],
        }];
        assert!(
            check_plan(&big, &app, Kind::Keyboard)
                .unwrap_err()
                .contains("24 KB")
        );
        let low = vec![Block {
            addr: 0x6000,
            data: app_bytes(4000),
        }];
        assert!(
            check_plan(&boot, &low, Kind::Keyboard)
                .unwrap_err()
                .contains("active slot")
        );
        let nometa = vec![Block {
            addr: 0x7000,
            data: vec![0x55; 4000],
        }];
        assert!(
            check_plan(&boot, &nometa, Kind::Keyboard)
                .unwrap_err()
                .contains("header")
        );
        let staging = vec![Block {
            addr: 0x82000,
            data: app_bytes(4000),
        }];
        assert!(check_plan(&boot, &staging, Kind::Keyboard).is_err());
        let p = plan_blocks(boot, app, true);
        assert_eq!(p.last().unwrap().addr, 0x1000_1200);
        assert_eq!(p.last().unwrap().data, [18, 0, 0, 0, 18, 0, 0, 0]);
    }

    #[test]
    fn dry_run_prints_what_to_compare_and_changes_nothing() {
        let k = Fake::new(SimNrf::new(), true);
        let out = run_with(
            Cmd::Flash(Flash {
                dry_run: true,
                ..flash_args()
            }),
            Ok(&k),
            false,
        )
        .unwrap();
        for want in [
            "0x2ba01477",
            "nRF52840",
            "1024 KB",
            "256 KB",
            "open",
            "blank",
            "nothing was changed",
        ] {
            assert!(out.contains(want), "{want} missing in:\n{out}");
        }
        assert!(k.inner.borrow().1.flash.iter().all(|b| *b == 0xFF));
        // a locked chip is said to be locked
        let k = Fake::new(SimNrf::locked(), true);
        let out = run_with(
            Cmd::Flash(Flash {
                dry_run: true,
                ..flash_args()
            }),
            Ok(&k),
            false,
        )
        .unwrap();
        assert!(out.contains("LOCKED"), "{out}");
    }

    #[test]
    fn nothing_happens_without_the_hand() {
        let k = Fake::new(SimNrf::new(), false);
        let r = run_with(Cmd::Recover { khz: 1000 }, Ok(&k), false);
        assert!(r.unwrap_err().contains("Fn+Space"));
        assert!(k.inner.borrow().1.parked);
    }

    #[test]
    fn a_missing_service_or_chip_is_explained() {
        struct Old;
        impl Device for Old {
            fn exchange(&self, b: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
                let mut a = [0; REPORT_LEN];
                a[0] = b[0];
                a[1] = result::BAD_ARGUMENT;
                Ok(a)
            }
        }
        let e = run_with(
            Cmd::Flash(Flash {
                dry_run: true,
                ..flash_args()
            }),
            Ok(&Old),
            false,
        )
        .unwrap_err();
        assert!(e.contains("no SWD service"), "{e}");
        let mut sim = SimNrf::new();
        sim.power_off();
        let e = run_with(
            Cmd::Flash(Flash {
                dry_run: true,
                ..flash_args()
            }),
            Ok(&Fake::new(sim, true)),
            false,
        )
        .unwrap_err();
        assert!(e.contains("powered"), "{e}");
        let e = run_with(Cmd::Recover { khz: 1000 }, Err("no keyboard".into()), false).unwrap_err();
        assert!(e.contains("no keyboard"));
    }

    #[test]
    fn a_first_flash_end_to_end_through_the_commands() {
        let boot = vec![Block {
            addr: 0,
            data: vec![0xA5; 3848],
        }];
        let app_data = app_bytes(10_000);
        let app = vec![Block {
            addr: 0x7000,
            data: app_data.clone(),
        }];
        let k = Fake::new(SimNrf::locked(), true);
        let out = flash_blocks(
            &mut HidLink {
                dev: &k,
                sleep: false,
            },
            &flash_args(),
            boot,
            app,
            &mut || {},
            Instant::now(),
        )
        .unwrap();
        assert!(out.contains("Flashed and verified 13856 bytes"), "{out}");
        let g = k.inner.borrow();
        assert_eq!(&g.1.flash[..3848], &[0xA5; 3848][..]);
        assert_eq!(&g.1.flash[0x7000..0x7000 + 10_000], &app_data[..]);
        assert_eq!(g.1.uicr_word(0x1000_1200), 18);
        assert!(g.1.parked && g.1.ran);
    }

    #[test]
    fn recover_says_what_it_did() {
        let k = Fake::new(SimNrf::locked(), true);
        let out = run_with(Cmd::Recover { khz: 1000 }, Ok(&k), false).unwrap();
        assert!(
            out.contains("Full erase done") && out.contains("open"),
            "{out}"
        );
    }

    #[test]
    fn the_estimate_is_the_models() {
        // 500 KB at 1 MHz: 20.4 s in the model; at 4 MHz 9.1 s
        assert!((estimate_s(500_000, 1000) - 20.4).abs() < 1.5);
        assert!((estimate_s(500_000, 4000) - 9.1).abs() < 1.5);
    }
}
