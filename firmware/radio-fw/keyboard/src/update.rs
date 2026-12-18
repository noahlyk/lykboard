//! Updating this module over the F723 link (`radio_link::update`).
//!
//! In normal mode only `Enter` is understood: it sets GPREGRET and resets into update mode, where no radio stack runs
//! (a page erase stalls the CPU for 85 ms, which Nordic's controller does not survive) and the UART task hands every
//! update request to the `Receiver`. `Activate` writes the bootloader's swap request after the signature checks out
//! and resets: the bootloader swaps the staging partition into place and starts the new image once; unless it calls
//! `mark_booted` the next reset swaps back. Nothing here touches the active image or the settings.

use core::cell::RefCell;
use core::sync::atomic::{AtomicBool, Ordering};

use embassy_boot::AlignedBuffer;
use embassy_nrf::Peri;
use embassy_nrf::nvmc::Nvmc;
use embassy_nrf::peripherals::NVMC;
use embassy_sync::blocking_mutex::Mutex;
use embassy_sync::blocking_mutex::raw::ThreadModeRawMutex;
use embassy_time::{Instant, Timer};
use lykboard_nrf::boot::FlashTarget;
use radio_link::image::{ImageMeta, Kind, RELEASE};
use radio_link::layout::MAX_IMAGE;
use radio_link::uart::LinkState;
use radio_link::update::{Action, Code, Config, Receiver, Reply, Request, RxState, op};
use static_cell::StaticCell;

use crate::{UPDATE_AFTER_RESET, publish};

type Target = FlashTarget<'static, ThreadModeRawMutex, Nvmc<'static>>;

static IN_UPDATE_MODE: AtomicBool = AtomicBool::new(false);
static RECEIVER: Mutex<ThreadModeRawMutex, RefCell<Option<Receiver<Target>>>> =
    Mutex::new(RefCell::new(None));

fn now_ms() -> u32 {
    Instant::now().as_millis() as u32
}

/// An update request from the F723: the answer to send and what to do after it is on the wire.
pub fn handle(req: &Request) -> (Reply, Action) {
    if !IN_UPDATE_MODE.load(Ordering::Relaxed) {
        let mut reply = Reply {
            op: req.op(),
            state: RxState::Idle,
            code: Code::NotInUpdateMode,
            next: 0,
        };
        if *req == Request::Enter {
            embassy_nrf::pac::POWER
                .gpregret()
                .write(|w| w.set_gpregret(UPDATE_AFTER_RESET));
            reply.code = Code::Ok;
            return (reply, Action::Reset);
        }
        return (reply, Action::None);
    }
    RECEIVER.lock(|r| {
        r.borrow_mut().as_mut().map_or_else(
            || {
                (
                    Reply {
                        op: op::STATUS,
                        state: RxState::Idle,
                        code: Code::BadState,
                        next: 0,
                    },
                    Action::None,
                )
            },
            |rx| rx.handle(now_ms(), req),
        )
    })
}

/// Update mode: never returns. Resets by itself when the F723 goes quiet (`update::IDLE_RESET_MS`).
pub async fn run(nvmc: Peri<'static, NVMC>) -> ! {
    static FLASH: StaticCell<Mutex<ThreadModeRawMutex, RefCell<Nvmc<'static>>>> = StaticCell::new();
    static ALIGNED: StaticCell<AlignedBuffer<4>> = StaticCell::new();
    let flash = &*FLASH.init(Mutex::new(RefCell::new(Nvmc::new(nvmc))));
    // this image got here, so it is good (the state must read "booted" before a new image can be staged)
    flash.lock(|f| {
        let _ = lykboard_nrf::boot::mark_booted(&mut *f.borrow_mut());
    });
    let target = FlashTarget::new(flash, &mut ALIGNED.init(AlignedBuffer([0; 4])).0);
    let config = Config {
        kind: Kind::Keyboard,
        current: Some(ImageMeta {
            version: RELEASE,
            kind: Kind::Keyboard,
        }),
        capacity: MAX_IMAGE,
    };
    RECEIVER.lock(|r| *r.borrow_mut() = Some(Receiver::new(target, config, now_ms())));
    IN_UPDATE_MODE.store(true, Ordering::Relaxed);
    publish(|s| s.link = LinkState::Off);
    loop {
        Timer::after_secs(1).await;
        let reset = RECEIVER.lock(|r| {
            r.borrow_mut()
                .as_mut()
                .is_some_and(|rx| rx.tick(now_ms()) == Action::Reset)
        });
        if reset {
            cortex_m::peripheral::SCB::sys_reset();
        }
    }
}
