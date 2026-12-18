//! The settings record (`radio_link::settings`) in the last two flash pages.
//!
//! A save writes the page that does not hold the newest good record, so a power cut at any moment leaves the newest
//! complete one readable (`settings::save`).

use core::sync::atomic::{AtomicU32, Ordering};

use radio_link::settings::{LEN, Settings, Slot, load as load_pages};

pub const PAGE: u32 = 4096;
/// The two pages, outside the active and staging partitions (`radio_link::layout`).
pub const PAGES: [u32; 2] = radio_link::layout::SETTINGS_PAGES;

/// Where the newest good record is (set by `load`, moved by every save). One core, one saver at a time.
static SEQ: AtomicU32 = AtomicU32::new(0);
static PAGE_NOW: AtomicU32 = AtomicU32::new(1);

/// The stored settings (the newest good record of the two pages); defaults when neither is good.
pub fn load() -> Settings {
    let (s, slot) = load_pages(|page, b| {
        for (i, b) in b.iter_mut().enumerate() {
            // SAFETY: inside the 1 MB flash, which is memory mapped.
            *b = unsafe { core::ptr::read_volatile((PAGES[page] + i as u32) as *const u8) };
        }
    });
    set_slot(slot);
    s
}

/// Where the newest good record is.
pub fn slot() -> Slot {
    Slot {
        page: PAGE_NOW.load(Ordering::Relaxed) as u8,
        seq: SEQ.load(Ordering::Relaxed),
    }
}

/// A save completed: the record at `slot` is now the newest.
pub fn set_slot(slot: Slot) {
    SEQ.store(slot.seq, Ordering::Relaxed);
    PAGE_NOW.store(u32::from(slot.page), Ordering::Relaxed);
}

/// Saves `s` with the blocking NVMC (`settings::save`); the slot moves only when it completes.
pub fn save_blocking<F: embedded_storage::nor_flash::NorFlash>(
    flash: &mut F,
    s: &Settings,
) -> bool {
    use core::cell::RefCell;
    let flash = RefCell::new(flash);
    let mut at = slot();
    let ok = radio_link::settings::save(
        |p| {
            flash
                .borrow_mut()
                .erase(PAGES[p], PAGES[p] + PAGE)
                .map_err(|_| ())
        },
        |p, b: &[u8; LEN]| flash.borrow_mut().write(PAGES[p], b).map_err(|_| ()),
        s,
        &mut at,
    )
    .is_ok();
    if ok {
        set_slot(at);
    }
    ok
}
