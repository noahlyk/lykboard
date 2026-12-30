//! The lykboard brain (ESP32-S3R8, rev B): keymux's steno engine and lyk's solver behind an SPI slave link to
//! the STM32F723 (ARCHITECTURE.md 5). Everything that is not the chip is `steno-brain-core` and is tested on the
//! host; this file is the glue: clocks, heap, SPI slave with DMA, the IRQ line, the flash partitions.
//!
//! esp-hal 1.2.3, esp-rtos 0.4, esp-storage 0.10, esp-bootloader-esp-idf 0.6, Xtensa toolchain from `espup`:
//! `make brain-build`. Boots on the chip (2026-12-27, `brain bootlog`) up to the link; the SPI link itself is not
//! yet seen working: its `link:` log lines (README.md) say where it stops. README.md lists what is unverified.
//!
//! Pins (brain side; must match pcb/brain-pins.md): SPI2 (FSPI) slave on GPIO12 SCK, GPIO11 MOSI (from the F723),
//! GPIO13 MISO, GPIO10 CS; GPIO9 IRQ out (low: a frame waits), GPIO14 IRQ in from the F723. GPIO0 and EN are the
//! F723's (boot strap and reset). U0TXD/U0RXD (GPIO43/44) go to the F723's USART2 (PD5 / PD6) for the ROM loader.

#![no_std]
#![no_main]
// The user's RUSTFLAGS turn on pedantic and nursery; the same opt-outs as steno-common (integer casts on a 32-bit
// target, documentation shape, style churn), plus the one-core executor: tasks never cross threads.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self,
    clippy::future_not_send,
    clippy::used_underscore_binding
)]

extern crate alloc;

mod flash;
mod spi_nor;

use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Timer};
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::spi::Mode;
use esp_hal::spi::slave::Spi;
use esp_hal::timer::timg::TimerGroup;
use esp_hal::{dma_rx_buffer, dma_tx_buffer};
use flash::Source;
use steno_brain_core::crash;
use steno_brain_core::diag::{LinkStats, LinkTimes};
use steno_brain_core::phases::Holds;
use steno_brain_core::session::{Identity, Session};
use steno_brain_core::turn::Line;
use steno_brain_core::steno::{Brain, SOLVER_AHEAD_US, SOLVER_BUDGET_US, SOLVER_SLICE_US, Solver};
use steno_protocol::link::FRAME_LEN;

esp_bootloader_esp_idf::esp_app_desc!();

/// The firmware version, stamped by `build.rs` like the F723's (`x+g<hash>[.dirty]`; `STENO_FW_VERSION` wins).
const VERSION: &str = env!("STENO_FW_VERSION");

/// The virtual range's 320 pages (20 MB, `flash.rs`), shared out (`docs/solver-bench.md`): the lexicon's sections
/// the solver reads most that are not copied into RAM ([`LEXICON_RAM`]) mapped whole in 14 MB, the rest of it (the
/// name lane, the context tables) through a window of 64 pages (4 MB); the dictionary through 32 pages (2 MB of
/// 8 MB, 1.2 page misses a lookup). Either is mapped whole instead when its image fits its pages.
const LEXICON_PIN: u32 = 14 << 20;
const LEXICON_SLOTS: usize = 64;
const DICT_SLOTS: usize = 32;

/// How much of the lexicon is copied into RAM at start, hottest sections first (`steno_solver::pin_plan`): the
/// trie's node words (3.5 MB) and count blocks (1.2 MB), the edge masks, the word text ends and the known-word table.
/// They land in the PSRAM (nothing this big fits the internal heap), whose cache lines come over eight
/// data lines; the flash's come over two or four, and a stroke fetches thousands. The other 2.5 MB of PSRAM stay
/// heap: the solver's remembered readings and the runs it keeps, about a megabyte each at most.
const LEXICON_RAM: u32 = 5632 << 10;

/// The internal RAM's data addresses (`esp-hal`'s `dram_seg` and `dram2_seg`, `ld/esp32s3/memory.x`): what lies here is
/// read and written with no cache in between; the PSRAM and the mapped flash are behind the 64 KB data cache.
const INTERNAL_RAM: core::ops::Range<usize> = 0x3FC8_8000..0x3FD0_0000;

/// A section of the lexicon copied into RAM for good (8-aligned, as the solver's tables need).
fn ram_copy(pages: &dyn steno_pages::Pages, off: u32, len: u32) -> Option<&'static [u8]> {
    let mut words: alloc::vec::Vec<u64> = alloc::vec::Vec::new();
    words.try_reserve_exact((len as usize).div_ceil(8)).ok()?;
    words.resize((len as usize).div_ceil(8), 0);
    let words: &'static mut [u64] = alloc::vec::Vec::leak(words);
    // SAFETY: the words' own bytes (at least `len` of them), leaked, so they live for the rest of the program;
    // any byte pattern is a valid u8
    let bytes =
        unsafe { core::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), len as usize) };
    for (i, chunk) in bytes.chunks_mut(4096).enumerate() {
        pages.read(off + i as u32 * 4096, chunk);
    }
    Some(bytes)
}

/// What fetching a cache line costs, in units of 10 ns: `PROBES` reads spread evenly over `bytes` (megabytes: each
/// read is a line the 64 KB data cache does not hold), timed with the cycle counter. For the status
/// (`lykboard-calib brain status`): the lexicon mapped from flash against its copy in RAM.
fn fetch_cost(bytes: &[u8]) -> u16 {
    const PROBES: u32 = 4096;
    if bytes.len() < 1 << 20 {
        return 0;
    }
    // A stride that is odd in cache lines, so the reads walk the whole range without repeating a line
    let stride = (bytes.len() / PROBES as usize) | 32;
    let mut sum = 0u32;
    let start = esp_hal::xtensa_lx::timer::get_cycle_count();
    let mut at = 0usize;
    for _ in 0..PROBES {
        sum = sum.wrapping_add(u32::from(bytes[at]));
        at += stride;
        if at >= bytes.len() {
            at -= bytes.len();
        }
    }
    let cycles = esp_hal::xtensa_lx::timer::get_cycle_count().wrapping_sub(start);
    core::hint::black_box(sum);
    // 240 MHz: a cycle is 4.17 ns, so cycles * 10 / 24 is units of 10 ns... per probe
    u16::try_from(u64::from(cycles) * 10 / 24 / u64::from(PROBES)).unwrap_or(u16::MAX)
}

/// The last panic, in memory a software reset leaves alone (the RTC's fast RAM; a power-up or the F723's reset line
/// clears it): written by the panic handler, read at the next start (`steno_brain_core::crash`).
#[esp_hal::ram(unstable(rtc_fast, persistent))]
static mut CRASH: [u8; crash::LEN] = [0; crash::LEN];

/// A panic (an allocation with no room left, an index out of bounds, an `expect`): said on the UART as before,
/// kept for the status, and then the brain starts again at once. It used to sit silent until the F723 reset it
/// some ten seconds later, and what had happened was gone with that reset. After a few panics right at the start,
/// one after another, it stays down as before.
#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    esp_println::println!();
    esp_println::println!("====================== PANIC ======================");
    esp_println::println!("{info}");
    let backtrace = esp_backtrace::Backtrace::capture();
    let mut pcs = [0u32; crash::PCS];
    for (slot, frame) in pcs.iter_mut().zip(backtrace.frames()) {
        *slot = frame.program_counter() as u32;
    }
    esp_println::println!("backtrace: {pcs:#010x?}");
    let (file, line) = info
        .location()
        .map_or(("?", 0), |at| (at.file(), at.line()));
    // SAFETY: one core, and a panic never returns: nothing else reads or writes the record from here on
    let kept = unsafe { &mut *core::ptr::addr_of_mut!(CRASH) };
    let record = crash::Record::write(kept, now_ms(), file, line, &info.message(), &pcs);
    if record.stay_down() {
        esp_println::println!("panic {} right after a start: staying down", record.early);
        loop {
            core::hint::spin_loop();
        }
    }
    esp_hal::system::software_reset()
}

fn now_us() -> u64 {
    Instant::now().as_micros()
}

fn now_ms() -> u32 {
    Instant::now().as_millis() as u32
}

#[esp_hal::main]
async fn main(_spawner: Spawner) {
    esp_println::logger::init_logger_from_env();
    let peripherals =
        esp_hal::init(esp_hal::Config::default().with_cpu_clock(esp_hal::clock::CpuClock::max()));
    // Heap: internal RAM first, the 72 KB the second-stage bootloader used and gave back (`dram2_seg`, otherwise
    // unused) and 160 KB beside the program's own data, then the PSRAM. The internal RAM is for the lists the
    // solver's beam is built in (`Solver::scratch` below, 222 KB: every step of the beam reads and writes them), the
    // PSRAM for the rest (the translation history, the runs and readings the solver keeps)
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 72 * 1024);
    esp_alloc::heap_allocator!(size: 160 * 1024);
    // The R8 in ESP32-S3R8: 8 MB octal PSRAM in the package. Named, not detected.
    let psram = esp_hal::psram::PsramConfig {
        mode: esp_hal::psram::PsramMode::OctalSpi,
        ..Default::default()
    };
    esp_alloc::psram_allocator!(peripherals.PSRAM, esp_hal::psram, psram);
    // The solver's lists before anything else is on the heap, so they get the internal RAM (what did not fit it
    // would go to the PSRAM: the status says how many lie where)
    let scratch = Solver::scratch();
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    log::info!("steno-brain {VERSION}");
    // Why this start, and the last panic if one is kept: for the log and the status
    let reset_reason = esp_hal::system::reset_reason().map_or(0, |reason| reason as u16);
    // SAFETY: read and marked as read once, here, before anything can panic into it from another context (one core)
    let last_panic = unsafe {
        let kept = &mut *core::ptr::addr_of_mut!(CRASH);
        let last = crash::Record::read(kept);
        crash::Record::seen(kept);
        last
    };
    match &last_panic {
        Some(last) => log::warn!(
            "start: reset reason {reset_reason:#04x}; {} panic(s) since the power came up, the last {} s after its \
             start{}: {} (backtrace {:#010x?})",
            last.count,
            last.uptime_ms / 1000,
            if last.fresh { ", just now" } else { "" },
            last.text(),
            last.pcs
        ),
        None => log::info!("start: reset reason {reset_reason:#04x}, no panic kept"),
    }

    // Partitions: the dictionary and the lexicon read in place, mapped whole or through the page window
    let mut store = flash::Store::new(peripherals.FLASH);
    let dict_src = store.open(steno_protocol::link::Part::Dict, DICT_SLOTS);
    let lexicon_src = store.open(steno_protocol::link::Part::Lexicon, LEXICON_SLOTS);
    let dict = dict_src.and_then(|src| match src {
        Source::Whole(image) => steno_engine::dict::PackedDict::open(image, false).ok(),
        Source::Paged(window) => steno_engine::dict::PackedDict::open_pages(window, false).ok(),
    });
    // A cache line's fetch from flash and where the trie is read, and where that is (for the status)
    let mut probe = (0u16, 0u16, 0u8);
    let mut lexicon_ram_kb = 0u32;
    let model = lexicon_src.and_then(|src| match src {
        Source::Whole(image) => steno_solver::Model::open_whole(image, false).ok(),
        Source::Paged(window) => {
            // Hottest first: into RAM while it fits, then mapped whole while that fits, the rest through the window
            let (mut ram_left, mut pin_left) = (LEXICON_RAM, LEXICON_PIN);
            let mut pinned: alloc::vec::Vec<(u32, &'static [u8])> = alloc::vec::Vec::new();
            let (mut in_ram, mut mapped) = (0u32, 0u32);
            for (i, (off, len)) in steno_solver::pin_plan(window, u32::MAX)
                .into_iter()
                .enumerate()
            {
                let span = ((off + len).div_ceil(steno_pages::PAGE) - off / steno_pages::PAGE)
                    * steno_pages::PAGE;
                if len <= ram_left
                    && let Some(bytes) = ram_copy(window, off, len)
                {
                    ram_left -= len;
                    in_ram += 1;
                    // The first is the trie's node words: what a line of them costs to fetch
                    if i == 0 {
                        probe.1 = fetch_cost(bytes);
                        probe.2 |= steno_protocol::dict::solver_flags::TRIE_IN_RAM;
                    }
                    pinned.push((off, bytes));
                } else if span <= pin_left
                    && let Some(bytes) =
                        store.map_range(steno_protocol::link::Part::Lexicon, off, len)
                {
                    pin_left -= span;
                    mapped += 1;
                    if probe.0 == 0 {
                        probe.0 = fetch_cost(bytes);
                    }
                    if i == 0 {
                        probe.1 = probe.0;
                    }
                    pinned.push((off, bytes));
                }
            }
            lexicon_ram_kb = (LEXICON_RAM - ram_left) >> 10;
            log::info!(
                "lexicon: {in_ram} sections in RAM ({} KB), {mapped} mapped whole, the rest through \
                 {LEXICON_SLOTS} pages; a line's fetch {} ns from flash, {} ns where the trie is",
                (LEXICON_RAM - ram_left) >> 10,
                u32::from(probe.0) * 10,
                u32::from(probe.1) * 10
            );
            steno_solver::Model::open_pages_pinned(window, &pinned, false).ok()
        }
    });
    let (have_dict, have_solver) = (dict.is_some(), model.is_some());
    let blob_id = lexicon_src
        .and_then(|src| match src {
            Source::Whole(image) => steno_solver::Model::blob_id(image),
            Source::Paged(window) => steno_solver::Model::blob_id_pages(window),
        })
        .unwrap_or(0);
    let dict_version = dict
        .as_ref()
        .map_or(0, steno_engine::dict::PackedDict::version);
    log::info!("dictionary {have_dict}, solver {have_solver}");
    let mut solver = Solver::with_scratch(model, scratch);
    // Where the beam's lists ended up: all of them in internal RAM, if the heap was as empty as it should be
    let homes = solver.homes();
    let lists_internal = homes.iter().filter(|at| INTERNAL_RAM.contains(at)).count();
    log::info!(
        "solver: {lists_internal} of {} lists in internal RAM",
        homes.len()
    );
    solver.stopwatch = Some(now_us);
    // A stroke's first reading has keymux's 30 ms; one that runs out is read on in slices of 25 ms between the
    // link's transfers (`Session::work` below), the solver going on where the slice before stopped
    solver.clock = Some((now_us, SOLVER_BUDGET_US));
    solver.slow_budget = Some(SOLVER_SLICE_US);
    // A chord whose keys are coming up is read ahead, a short go at a time, until its stroke comes
    solver.ahead_budget = Some(SOLVER_AHEAD_US);
    // Without a dictionary the brain still answers: an empty one types every stroke as its keys
    let dict = dict.unwrap_or_else(|| {
        let image = alloc::boxed::Box::leak(
            steno_engine::dict::Builder::new()
                .finish(0)
                .into_boxed_slice(),
        );
        steno_engine::dict::PackedDict::open(image, true).expect("an empty dictionary")
    });
    // The dictionary overlay: live edits in front of the packed dictionary (docs/board-sync.md)
    let overlay = steno_brain_core::overlay::Overlay::open(&mut steno_brain_core::overlay::Via(
        &mut store.data,
    ));
    log::info!(
        "overlay: {} entries, seq {}{}",
        overlay.len(),
        overlay.seq(),
        if overlay.repaired() {
            ", a torn tail compacted away"
        } else {
            ""
        }
    );
    let have_overlay = overlay.present();
    let mut brain = Brain::with_overlay(dict, overlay, solver);
    // The solver's timing for the status: strokes by how long their answer took, and the fetch costs measured above
    brain.stopwatch = Some(now_us);
    // keymux's answers in the solver race are taken only when they come from this blob (none without a lexicon)
    brain.blob_id = if have_solver { blob_id } else { 0 };
    // The page windows' reads and remaps, for the status's account of a solver stroke
    let windows = (
        match lexicon_src {
            Some(Source::Paged(window)) => Some(window),
            _ => None,
        },
        match dict_src {
            Some(Source::Paged(window)) => Some(window),
            _ => None,
        },
    );
    let io: &'static dyn Fn() -> [u64; 4] =
        alloc::boxed::Box::leak(alloc::boxed::Box::new(move || {
            let of = |window: Option<&steno_pages::Window<flash::MmuMapper>>| {
                window.map_or((0, 0), |w| {
                    let s = w.stats();
                    (s.reads, s.misses)
                })
            };
            let (lexicon, dict) = (of(windows.0), of(windows.1));
            [lexicon.0, lexicon.1, dict.0, dict.1]
        }));
    brain.io = Some(io);
    // What the start found in the lexicon's banks (a push cut off, a format this firmware cannot read, the older
    // lexicon in use), so the status says why there is no lexicon, or which one it is
    probe.2 |= store.lexicon_flags();
    if have_solver {
        probe.2 |= steno_protocol::dict::solver_flags::LEXICON;
    } else if lexicon_src.is_some() {
        // Complete and of this format by its header, and the solver still did not open it
        probe.2 |= steno_protocol::dict::solver_flags::LEXICON_UNREADABLE;
    }
    brain.probe = probe;
    brain.start_page = crash::page(reset_reason, last_panic.as_ref()).values;
    let mut session = Session::new();

    log::info!("engine ready");

    // The link: SPI slave with DMA, full duplex, one FRAME_LEN frame each way per transfer
    let mut rx = dma_rx_buffer!(FRAME_LEN).expect("rx buffer");
    let mut tx = dma_tx_buffer!(FRAME_LEN).expect("tx buffer");
    let mut spi = Spi::new(peripherals.SPI2, Mode::_0)
        .with_sck(peripherals.GPIO12)
        .with_mosi(peripherals.GPIO11)
        .with_miso(peripherals.GPIO13)
        .with_cs(peripherals.GPIO10)
        .with_dma(peripherals.DMA_CH0);
    let mut irq_out = Output::new(peripherals.GPIO9, Level::High, OutputConfig::default());
    // The F723's line: low while it asks to send a frame (its select still high) and until that frame is done. Read
    // with the other pads (`link_hw::pads`); the pin is held as an input with its pull-up
    let _f723_irq = Input::new(
        peripherals.GPIO14,
        InputConfig::default().with_pull(Pull::Up),
    );
    link_hw::setup();

    let mut caps = steno_brain_core::caps(have_dict, have_solver);
    // The lexicon lies above 16 MB: writable once the 4-byte commands passed their check at start
    if store.four_byte() {
        caps |= steno_protocol::link::caps::LEXICON_UPDATE;
    }
    if have_overlay {
        caps |= steno_protocol::link::caps::DICT_OVERLAY;
    }
    // This loop's line grants the F723's requests (`steno_brain_core::turn`)
    caps |= steno_protocol::link::caps::READY_LINE;
    let identity = Identity {
        caps,
        slot: store.running_slot(),
        blob_id,
        dict_version,
        fw: VERSION,
        have_dict,
    };
    // What the start left free of the heap, KB of internal RAM and of PSRAM (asked once: the heap walks its every
    // block to say, which is no work for the loop)
    let heap_free = (
        esp_alloc::HEAP.free_caps(esp_alloc::MemoryCapability::Internal.into()) >> 10,
        esp_alloc::HEAP.free_caps(esp_alloc::MemoryCapability::External.into()) >> 10,
    );
    log::info!(
        "heap: {} KB of internal RAM and {} KB of PSRAM free",
        heap_free.0,
        heap_free.1
    );
    let mut frame = [0u8; FRAME_LEN];
    let mut stats = LinkStats::new();
    let mut times = LinkTimes::new();
    // The brain's line: low only while the slave is armed, for a frame that wants out or a request of the F723's
    let mut line = Line::new();
    let mut page_at = 0u32;
    // The PSRAM free at the last look and the least at any look, KB. A look walks every block of the heap (some
    // milliseconds of the loop), so there is one every five minutes, and none while a stroke is owed
    let mut psram_kb = (heap_free.1, heap_free.1);
    let mut heap_at = 0u32;
    loop {
        let arming = now_ms();
        // Have the next frame ready before the F723 clocks
        session.link.next_frame(now_ms(), &mut frame);
        tx.as_mut_slice()[..FRAME_LEN].copy_from_slice(&frame);
        // The F723 is in the middle of a transfer (its select is low): arming now would catch the end of it. Let it
        // finish (a transfer is about 150 us; do not wait for ever on a stuck line). Its IRQ line alone being low is
        // no transfer: it asks for one and waits for this slave to be armed
        let mut waited = 0;
        while !link_hw::pads().cs && waited < 40 {
            Timer::after(Duration::from_micros(25)).await;
            waited += 1;
        }
        if waited > 0 {
            times.waited_out();
        }
        let transfer = match spi.transfer(FRAME_LEN, rx, FRAME_LEN, tx) {
            Ok(t) => t,
            Err((e, s, r, t)) => {
                spi = s;
                rx = r;
                tx = t;
                if stats.on_arm_error() {
                    log::warn!(
                        "link: spi.transfer failed: {e:?} (error {} of these)",
                        stats.arm_errors
                    );
                }
                stats.sample(link_hw::pads());
                beat(&mut stats, irq_out.is_set_low());
                Timer::after(Duration::from_millis(1)).await;
                continue;
            }
        };
        if stats.on_armed() {
            log::info!(
                "link: SPI2 slave armed (mode 0, {FRAME_LEN} B each way), pads {}",
                link_hw::pads()
            );
        }
        line.armed();
        session.held_up(
            now_ms().wrapping_sub(arming),
            Holds::ARM,
            &identity,
            now_ms(),
        );
        // Only now, with the slave armed, tell the F723 that a frame waits, or that the frame it asks to send may
        // come (a line pulled before this would have it clock into a slave that is not listening)
        let pads = link_hw::pads();
        let asking = line.look(
            now_us(),
            session.link.wants_irq(),
            !pads.host_irq,
            !pads.cs,
        );
        times.armed(now_us(), asking);
        if asking {
            irq_out.set_low();
        } else {
            irq_out.set_high();
        }
        // The master decides when: poll the DMA without blocking the executor, and use the time: the next piece of
        // a commit's CRC pass, a silent F723 ending an update, the restart once a committed update's ack is out
        while !transfer.is_done() {
            Timer::after(Duration::from_micros(50)).await;
            // The line follows the pads (`steno_brain_core::turn`): let go when the F723's select falls (still low
            // when the transfer ends, it had the F723 clock again at once, into a slave that is not armed yet),
            // pulled for a frame that wants out and for a request of the F723's
            let pads = link_hw::pads();
            stats.sample(pads);
            let was_low = line.low();
            let low = line.look(
                now_us(),
                session.link.wants_irq(),
                !pads.host_irq,
                !pads.cs,
            );
            if low {
                if !was_low {
                    times.asked(now_us());
                }
                irq_out.set_low();
            } else {
                irq_out.set_high();
            }
            // What keeps the loop from looking for a while and can wait (a log line, the status page, a sector of
            // the overlay erased) is done only while the line is high and the F723 is not clocking: nobody waits
            // for this slave then
            let quiet = !low && !line.clocking();
            let now = now_ms();
            if quiet && beat(&mut stats, false) {
                session.held_up(now_ms().wrapping_sub(now), Holds::LOG, &identity, now_ms());
            }
            // The link's and the memory's page of the status, once a second
            let now = now_ms();
            if quiet && now.wrapping_sub(page_at) >= 1000 {
                page_at = now;
                use steno_protocol::dict::detail::link as at;
                let mut page = times.page(&stats, session.link.resent);
                page.set(at::LISTS_INTERNAL, lists_internal as u64);
                page.set(at::LISTS, homes.len() as u64);
                page.set(at::FREE_INTERNAL_KB, heap_free.0 as u64);
                page.set(at::FREE_PSRAM_KB, heap_free.1 as u64);
                page.set(
                    at::HEAP_TLSF,
                    u64::from(option_env!("ESP_ALLOC_CONFIG_HEAP_ALGORITHM") == Some("TLSF")),
                );
                page.set(at::LEXICON_RAM_KB, u64::from(lexicon_ram_kb));
                if now.wrapping_sub(heap_at) >= 300_000 && !brain.reading_slow() {
                    heap_at = now;
                    psram_kb.0 = esp_alloc::HEAP
                        .free_caps(esp_alloc::MemoryCapability::External.into())
                        >> 10;
                    psram_kb.1 = psram_kb.1.min(psram_kb.0);
                }
                page.set(at::PSRAM_FREE_KB, psram_kb.0 as u64);
                page.set(at::PSRAM_LEAST_KB, psram_kb.1 as u64);
                brain.link_page = page.values;
                brain.turn_page = line.page(session.holds(), times.unarmed()).values;
                session.held_up(now_ms().wrapping_sub(now), Holds::PAGE, &identity, now_ms());
            }
            let now = now_ms();
            let verifying = session.updater.verifying();
            session.service(&mut store.data, &identity, now);
            // A stroke the solver needs long for: one slice of it now that a frame (with its ack and the busy flag)
            // is armed, then back to the link; the F723 has the ack while the brain reads, and waits patiently. A
            // frame the line asks for goes first (the F723 clocks it within a millisecond), and the line is let go
            // for the slice: a transfer that comes during it must not end on a low line
            if brain.reading_slow() {
                if line.may_work(now_us()) {
                    irq_out.set_high();
                    session.work(&mut brain, now);
                    session.held_up(now_ms().wrapping_sub(now), Holds::WORK, &identity, now_ms());
                }
            } else if verifying {
                session.held_up(
                    now_ms().wrapping_sub(now),
                    Holds::UPDATE,
                    &identity,
                    now_ms(),
                );
            } else if quiet && session.tidy(&mut brain, &mut store.data, now) {
                // A sector of the overlay's spare bank erased ahead of its next compaction
                session.held_up(
                    now_ms().wrapping_sub(now),
                    Holds::OVERLAY,
                    &identity,
                    now_ms(),
                );
            }
            if session.reboot_due(now) {
                esp_hal::system::software_reset();
            }
        }
        let (s, (r, t)) = transfer.wait();
        (spi, rx, tx) = (s, r, t);
        irq_out.set_high();
        line.done();
        times.done(now_us());
        let mut incoming = [0u8; FRAME_LEN];
        incoming.copy_from_slice(&rx.as_slice()[..FRAME_LEN]);
        if stats.on_done(&incoming, link_hw::last_bits()) {
            log::info!(
                "link: first transfer done, {} bits, F723 sent {:02x?}",
                stats.last_bits,
                &incoming[..8]
            );
        }
        let began = now_ms();
        session.on_frame(&mut brain, &mut store.data, &identity, began, &incoming);
        // A flash erase or write of an update holds the loop up: how long at most is in the status
        session.held_up(
            now_ms().wrapping_sub(began),
            session.frame_cause(),
            &identity,
            now_ms(),
        );
    }
}

/// The link's heartbeat line on the UART log, when one is due ([`LinkStats::beat_due`]): true when a line was written.
fn beat(stats: &mut LinkStats, irq_out_low: bool) -> bool {
    if !stats.beat_due(now_ms()) {
        return false;
    }
    log::info!(
        "link: armed {} done {} framed {} arm-errors {} | samples {} CS-low {} HOST_IRQ-low {} SCK-high {} \
         MISO-low-in-CS {} | last {} bits, began {:02x?} | pads {} IRQ_OUT {} | {}",
        stats.armed,
        stats.done,
        stats.framed,
        stats.arm_errors,
        stats.polls,
        stats.cs_low,
        stats.host_irq_low,
        stats.sck_high,
        stats.miso_low_in_cs,
        stats.last_bits,
        stats.last_head,
        link_hw::pads(),
        u8::from(!irq_out_low),
        stats.verdict()
    );
    true
}

/// The link's registers, read (and two bits set) without the driver: what esp-hal configured, checked on the chip.
mod link_hw {
    use esp_hal::gpio::{InputSignal, OutputSignal};
    use esp_hal::peripherals::{GPIO, IO_MUX, RTC_IO, SPI2};
    use steno_brain_core::diag::{Pads, pin};

    /// The link's pads now (`GPIO_IN_REG`; a read, nothing changes).
    pub fn pads() -> Pads {
        Pads::from_gpio_in(GPIO::regs().in_().read().bits())
    }

    /// The SPI2 slave's bit count of the last transfer (`SPI_SLV_DATA_BITLEN`).
    pub fn last_bits() -> u32 {
        SPI2::regs().slave1().read().slv_data_bitlen().bits()
    }

    /// After the driver set the link up: log the routing it chose (IO_MUX function, input enable, the GPIO
    /// matrix entries, the RTC mux, SPI2's registers) and make two changes ESP-IDF's slave driver makes and esp-hal
    /// 1.2.3 leaves out on the S3: `SPI_USR_MISO` / `SPI_USR_MOSI` on (`spi_slave_hal_enable_data_line`), and
    /// MISO's pad input enabled so the pads read back what the brain drives (input only, the output is untouched).
    pub fn setup() {
        let io = IO_MUX::regs();
        let rtc = RTC_IO::regs();
        for (n, name) in [
            (pin::IRQ_OUT, "IRQ_OUT"),
            (pin::CS, "CS"),
            (pin::MOSI, "MOSI"),
            (pin::SCK, "SCK"),
            (pin::MISO, "MISO"),
            (pin::HOST_IRQ, "HOST_IRQ"),
        ] {
            let r = io.gpio(n as usize).read();
            let t = rtc.touch_pad(n as usize).read();
            log::info!(
                "link: GPIO{n} {name}: IO_MUX function {} input {} pull-up {} pull-down {} drive {}, RTC mux {}",
                r.mcu_sel().bits(),
                u8::from(r.fun_ie().bit()),
                u8::from(r.fun_wpu().bit()),
                u8::from(r.fun_wpd().bit()),
                r.fun_drv().bits(),
                u8::from(t.mux_sel().bit())
            );
        }
        let gpio = GPIO::regs();
        for (sig, name) in [
            (InputSignal::FSPICS0 as usize, "FSPICS0"),
            (InputSignal::FSPICLK as usize, "FSPICLK"),
            (InputSignal::FSPID as usize, "FSPID"),
        ] {
            let c = gpio.func_in_sel_cfg(sig).read();
            log::info!(
                "link: {name} in: through the matrix {} from GPIO{} inverted {}",
                u8::from(c.sel().bit()),
                c.in_sel().bits(),
                u8::from(c.in_inv_sel().bit())
            );
        }
        let o = gpio.func_out_sel_cfg(pin::MISO as usize).read();
        log::info!(
            "link: GPIO13 out: signal {} (FSPIQ {}), output enable from {}",
            o.out_sel().bits(),
            OutputSignal::FSPIQ as usize,
            if o.oen_sel().bit() {
                "GPIO_ENABLE"
            } else {
                "the peripheral"
            }
        );
        let spi = SPI2::regs();
        spi.user()
            .modify(|_, w| w.usr_miso().set_bit().usr_mosi().set_bit());
        io.gpio(pin::MISO as usize)
            .modify(|_, w| w.fun_ie().set_bit());
        log::info!(
            "link: SPI2 user {:#010x} ctrl {:#010x} slave {:#010x} misc {:#010x} dma_conf {:#010x} clk_gate {:#010x}",
            spi.user().read().bits(),
            spi.ctrl().read().bits(),
            spi.slave().read().bits(),
            spi.misc().read().bits(),
            spi.dma_conf().read().bits(),
            spi.clk_gate().read().bits()
        );
        log::info!("link: pads {}", pads());
    }
}
