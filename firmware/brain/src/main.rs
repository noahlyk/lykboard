//! The lykboard brain (ESP32-S3R8, rev B): keymux's steno engine and lyk's solver behind an SPI slave link to
//! the STM32F723 (ARCHITECTURE.md 5). Everything that is not the chip is `steno-brain-core` and is tested on the
//! host; this file is the glue: clocks, heap, SPI slave with DMA, the IRQ line, the flash partitions.
//!
//! COMPILED, NOT RUN (2026-12-06: esp-hal 1.2.3, esp-rtos 0.4, esp-storage 0.10, esp-bootloader-esp-idf 0.6, Xtensa
//! toolchain from `espup`): `make brain-build`. Nothing here has run on a chip: README.md lists what is unverified.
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

use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Timer};
use esp_backtrace as _;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::spi::Mode;
use esp_hal::spi::slave::Spi;
use esp_hal::timer::timg::TimerGroup;
use esp_hal::{dma_rx_buffer, dma_tx_buffer};
use flash::Source;
use steno_brain_core::session::{Identity, Session};
use steno_brain_core::steno::{Brain, Solver};
use steno_protocol::link::FRAME_LEN;

esp_bootloader_esp_idf::esp_app_desc!();

/// The firmware version, stamped by `build.rs` like the F723's (`x+g<hash>[.dirty]`; `STENO_FW_VERSION` wins).
const VERSION: &str = env!("STENO_FW_VERSION");

/// The solver's deadline per question, in microseconds: keymux's `plugin_deadline_ms`. Shorter, and the board would
/// answer best-so-far where keymux answers in full (the beam is 512, tens of ms estimated on this core).
const SOLVER_BUDGET_US: u64 = 30_000;

/// The virtual range's 320 pages (20 MB, `flash.rs`), shared out (`docs/solver-bench.md`, "Page window"): the
/// lexicon's hottest sections mapped whole in 14 MB (the trie's nodes, 10.4 MB, and the hottest tables after them,
/// 10 sections: `steno_solver::pin_plan`, 98.5 % of its reads), the rest of it through a window of 64 pages (4 MB,
/// 44 page misses a stroke at beam 32); the dictionary
/// through 32 pages (2 MB of 8 MB, 1.2 page misses a lookup). Either is mapped whole instead when its image
/// fits its pages.
const LEXICON_PIN: u32 = 14 << 20;
const LEXICON_SLOTS: usize = 64;
const DICT_SLOTS: usize = 32;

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
    // Heap: internal RAM for the engine's small allocations, PSRAM for the rest (translation history, solver
    // working memory: a few hundred KB, ARCHITECTURE.md 5.5 row 4)
    esp_alloc::heap_allocator!(size: 160 * 1024);
    // The R8 in ESP32-S3R8: 8 MB octal PSRAM in the package. Named, not detected.
    let psram = esp_hal::psram::PsramConfig {
        mode: esp_hal::psram::PsramMode::OctalSpi,
        ..Default::default()
    };
    esp_alloc::psram_allocator!(peripherals.PSRAM, esp_hal::psram, psram);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);
    log::info!("steno-brain {VERSION}");

    // Partitions: the dictionary and the lexicon read in place, mapped whole or through the page window
    let mut store = flash::Store::new(peripherals.FLASH);
    let dict_src = store.open(steno_protocol::link::Part::Dict, DICT_SLOTS);
    let lexicon_src = store.open(steno_protocol::link::Part::Lexicon, LEXICON_SLOTS);
    let dict = dict_src.and_then(|src| match src {
        Source::Whole(image) => steno_engine::dict::PackedDict::open(image, false).ok(),
        Source::Paged(window) => steno_engine::dict::PackedDict::open_pages(window, false).ok(),
    });
    let model = lexicon_src.and_then(|src| match src {
        Source::Whole(image) => steno_solver::Model::open_whole(image, false).ok(),
        Source::Paged(window) => {
            // The hot sections mapped whole (read as slices), the rest through the window
            let pinned: alloc::vec::Vec<(u32, &'static [u8])> =
                steno_solver::pin_plan(window, LEXICON_PIN)
                    .into_iter()
                    .filter_map(|(off, len)| {
                        store
                            .map_range(steno_protocol::link::Part::Lexicon, off, len)
                            .map(|bytes| (off, bytes))
                    })
                    .collect();
            log::info!(
                "lexicon: {} sections mapped whole, the rest through {LEXICON_SLOTS} pages",
                pinned.len()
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
    let mut solver = Solver::new(model);
    solver.clock = Some((now_us, SOLVER_BUDGET_US));
    // Without a dictionary the brain still answers: an empty one types every stroke as its keys
    let dict = dict.unwrap_or_else(|| {
        let image = alloc::boxed::Box::leak(
            steno_engine::dict::Builder::new()
                .finish(0)
                .into_boxed_slice(),
        );
        steno_engine::dict::PackedDict::open(image, true).expect("an empty dictionary")
    });
    let mut brain = Brain::new(dict, solver);
    let mut session = Session::new();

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
    // The F723's line: low from just before it clocks a frame until the frame is done
    let f723_irq = Input::new(
        peripherals.GPIO14,
        InputConfig::default().with_pull(Pull::Up),
    );

    let mut caps = steno_brain_core::caps(have_dict, have_solver);
    if flash::FLASH_4BYTE_WRITES {
        caps |= steno_protocol::link::caps::LEXICON_UPDATE;
    }
    let identity = Identity {
        caps,
        slot: store.running_slot(),
        blob_id,
        dict_version,
        fw: VERSION,
        have_dict,
    };
    let mut frame = [0u8; FRAME_LEN];
    loop {
        // Have the next frame ready before the F723 clocks
        session.link.next_frame(now_ms(), &mut frame);
        tx.as_mut_slice()[..FRAME_LEN].copy_from_slice(&frame);
        // The F723 is in the middle of a transfer (its line is low): arming now would catch the end of it. Let it
        // finish (a transfer is about 150 us; do not wait for ever on a stuck line).
        let mut waited = 0;
        while f723_irq.is_low() && waited < 40 {
            Timer::after(Duration::from_micros(25)).await;
            waited += 1;
        }
        let transfer = match spi.transfer(FRAME_LEN, rx, FRAME_LEN, tx) {
            Ok(t) => t,
            Err((_, s, r, t)) => {
                spi = s;
                rx = r;
                tx = t;
                Timer::after(Duration::from_millis(1)).await;
                continue;
            }
        };
        // Only now, with the slave armed, tell the F723 that a frame waits (an IRQ before this would have it clock
        // into a slave that is not listening)
        if session.link.wants_irq() {
            irq_out.set_low();
        } else {
            irq_out.set_high();
        }
        // The master decides when: poll the DMA without blocking the executor, and use the time: the next piece of
        // a commit's CRC pass, a silent F723 ending an update, the restart once a committed update's ack is out
        while !transfer.is_done() {
            Timer::after(Duration::from_micros(50)).await;
            let now = now_ms();
            session.service(&mut store, &identity, now);
            if session.reboot_due(now) {
                esp_hal::system::software_reset();
            }
            if session.link.wants_irq() {
                irq_out.set_low();
            }
        }
        let (s, (r, t)) = transfer.wait();
        (spi, rx, tx) = (s, r, t);
        irq_out.set_high();
        let mut incoming = [0u8; FRAME_LEN];
        incoming.copy_from_slice(&rx.as_slice()[..FRAME_LEN]);
        session.on_frame(&mut brain, &mut store, &identity, now_ms(), &incoming);
    }
}
