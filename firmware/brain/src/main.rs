//! The steno-board brain (ESP32-S3R8, rev B): keymux's steno engine and lyk's solver behind an SPI slave link to
//! the STM32F723 (ARCHITECTURE.md 5). Everything that is not the chip is `steno-brain-core` and is tested on the
//! host; this file is the glue: clocks, heap, SPI slave with DMA, the IRQ line, the flash partitions.
//!
//! NOT COMPILED: written without the Xtensa toolchain, against esp-hal 1.2 (docs.rs) and the esp-hal main branch's
//! examples (2026-12: `esp_rtos::start`, `esp_hal::flash::Flash`, `esp_bootloader_esp_idf::{partitions,
//! ota_updater}`). Expect small API fixes on the first `cargo +esp build`. README.md: build, flash, recovery.
//!
//! Pins (brain side; must match pcb/brain-pins.md): SPI2 (FSPI) slave on GPIO12 SCK, GPIO11 MOSI (from the F723),
//! GPIO13 MISO, GPIO10 CS; GPIO9 IRQ out (low: a frame waits), GPIO14 IRQ in from the F723. GPIO0 and EN are the
//! F723's (boot strap and reset). U0TXD/U0RXD (GPIO43/44) go to the F723's USART2 (PD5 / PD6) for the ROM loader.

#![no_std]
#![no_main]

extern crate alloc;

mod flash;

use core::cell::RefCell;
use embassy_executor::Spawner;
use embassy_time::{Duration, Instant, Timer};
use esp_backtrace as _;
use esp_hal::dma_buffers;
use esp_hal::gpio::{Input, InputConfig, Level, Output, OutputConfig, Pull};
use esp_hal::spi::Mode;
use esp_hal::spi::slave::Spi;
use esp_hal::timer::timg::TimerGroup;
use flash::Source;
use steno_brain_core::link::{BrainLink, In, Out};
use steno_brain_core::steno::{Brain, Solver};
use steno_brain_core::update::Updater;
use steno_protocol::link::{BrainState, FRAME_LEN};

esp_bootloader_esp_idf::esp_app_desc!();

/// The firmware version (`STENO_FW_VERSION` from the build, like the F723's).
const VERSION: &str = match option_env!("STENO_FW_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

/// The solver's deadline per question, in microseconds (ARCHITECTURE.md 5.3: 2-5 ms).
const SOLVER_BUDGET_US: u64 = 5_000;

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
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(esp_hal::clock::CpuClock::max()));
    // Heap: internal RAM for the engine's small allocations, PSRAM for the rest (translation history, solver
    // working memory: a few hundred KB, ARCHITECTURE.md 5.5 row 4)
    esp_alloc::heap_allocator!(size: 160 * 1024);
    esp_alloc::psram_allocator!(peripherals.PSRAM, esp_hal::psram);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0);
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
            let pinned: alloc::vec::Vec<(u32, &'static [u8])> = steno_solver::pin_plan(window, LEXICON_PIN)
                .into_iter()
                .filter_map(|(off, len)| {
                    store.map_range(steno_protocol::link::Part::Lexicon, off, len).map(|bytes| (off, bytes))
                })
                .collect();
            log::info!("lexicon: {} sections mapped whole, the rest through {LEXICON_SLOTS} pages", pinned.len());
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
    let dict_version = dict.as_ref().map_or(0, steno_engine::dict::PackedDict::version);
    log::info!("dictionary {have_dict}, solver {have_solver}");
    let mut solver = Solver::new(model);
    solver.clock = Some((now_us, SOLVER_BUDGET_US));
    // Without a dictionary the brain still answers: an empty one types every stroke as its keys
    let dict = dict.unwrap_or_else(|| {
        let image = alloc::boxed::Box::leak(steno_engine::dict::Builder::new().finish(0).into_boxed_slice());
        steno_engine::dict::PackedDict::open(image, true).expect("an empty dictionary")
    });
    let brain = RefCell::new(Brain::new(dict, solver));
    let mut link = BrainLink::new();
    let mut updater = Updater::new();

    // The link: SPI slave with DMA, full duplex, one FRAME_LEN frame each way per transfer
    let (rx_buffer, rx_descriptors, tx_buffer, tx_descriptors) = dma_buffers!(FRAME_LEN);
    let mut rx = esp_hal::dma::DmaRxBuf::new(rx_descriptors, rx_buffer).expect("rx buffer");
    let mut tx = esp_hal::dma::DmaTxBuf::new(tx_descriptors, tx_buffer).expect("tx buffer");
    let mut spi = Spi::new(peripherals.SPI2, Mode::_0)
        .with_sck(peripherals.GPIO12)
        .with_mosi(peripherals.GPIO11)
        .with_miso(peripherals.GPIO13)
        .with_cs(peripherals.GPIO10)
        .with_dma(peripherals.DMA_CH0);
    let mut irq_out = Output::new(peripherals.GPIO9, Level::High, OutputConfig::default());
    let f723_irq = Input::new(peripherals.GPIO14, InputConfig::default().with_pull(Pull::Up));
    let _ = &f723_irq;

    let caps = steno_brain_core::caps(have_dict, have_solver);
    let mut frame = [0u8; FRAME_LEN];
    loop {
        // Have the next frame ready before the F723 clocks, then raise the IRQ line if it carries something
        link.next_frame(now_ms(), &mut frame);
        tx.as_mut_slice()[..FRAME_LEN].copy_from_slice(&frame);
        if link.wants_irq() {
            irq_out.set_low();
        } else {
            irq_out.set_high();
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
        // The master decides when: poll the DMA without blocking the executor
        while !transfer.is_done() {
            Timer::after(Duration::from_micros(50)).await;
        }
        let (s, (r, t)) = transfer.wait();
        (spi, rx, tx) = (s, r, t);
        irq_out.set_high();
        let mut incoming = [0u8; FRAME_LEN];
        incoming.copy_from_slice(&rx.as_slice()[..FRAME_LEN]);
        let now = now_ms();
        // A stroke held for keymux past its deadline types the brain's own reading
        brain.borrow_mut().poll(&mut link, now);
        match link.on_frame(now, &incoming) {
            In::None => {}
            In::Hello { .. } => {
                brain.borrow_mut().reset();
                link.send(Out::HelloReply { caps, slot: store.running_slot(), blob_id, dict_version, fw: VERSION.into() });
                let state = if have_dict { BrainState::Ready } else { BrainState::NoDictionary };
                link.send(Out::Status { state, slot: store.running_slot(), detail: 0, uptime_ms: now });
            }
            // A data partition being rewritten is not read: steno pauses until the update's reboot
            In::Stroke { .. } if updater.busy() => {}
            In::Stroke { seq, bits, .. } => brain.borrow_mut().stroke(&mut link, seq, bits, now),
            In::ResetContext => brain.borrow_mut().reset(),
            // What keymux agreed to: solver misses are offloaded while it reads them too
            In::Host { caps } => brain.borrow_mut().set_host(&mut link, caps, now),
            In::Options { spaces_after, start_attached, start_capitalized } => {
                brain.borrow_mut().set_options(spaces_after, start_attached, start_capitalized);
            }
            In::PartBegin { seq, part, size, crc, version } => {
                let code = updater.begin(&store, part, size, crc, version);
                link.send(Out::Ack { of_seq: seq, code });
            }
            In::PartChunk { seq, part, offset, data } => {
                let code = updater.chunk(&mut store, part, offset, data);
                link.send(Out::Ack { of_seq: seq, code });
            }
            In::PartCommit { seq, part } => {
                // A new dictionary or lexicon is opened at the next boot: the running engine keeps reading the old
                // mapping until then (the partition was rewritten under it, so the brain restarts right away)
                let code = updater.commit(&mut store, part);
                link.send(Out::Ack { of_seq: seq, code });
                if code == steno_protocol::link::ack::OK {
                    Timer::after(Duration::from_millis(20)).await;
                    esp_hal::system::software_reset();
                }
            }
            In::PartAbort { seq, part } => {
                let code = updater.abort(part);
                link.send(Out::Ack { of_seq: seq, code });
            }
            In::OffloadAnswer { for_seq, text } => {
                let text = core::str::from_utf8(text).unwrap_or("");
                brain.borrow_mut().offload_answer(&mut link, for_seq, text, now);
            }
        }
    }
}
