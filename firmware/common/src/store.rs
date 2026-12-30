//! Settings store: the calibration page, the profile page and the keymap page in one image, kept in flash sectors
//! 2 and 3 (`flash_layout::STORE_A`, `STORE_B`) and written alternately.
//!
//! Each sector holds `SLOTS_PER_SECTOR` image slots (one with today's sizes). A save writes the next free slot after
//! the newest image if there is one in the same sector (no erase), otherwise erases the other sector and writes its
//! first slot. The newest valid image is never erased by a save, so a power cut at any point leaves either the old
//! or the new image readable; at boot the valid image with the highest sequence number wins. A save whose content
//! equals the newest image writes nothing.
//!
//! Wear: one 16 KB erase per save, alternating between the two sectors (F7 flash: 10 000 erase cycles per sector,
//! datasheet class figure), so about 20 000 saves. The stall per save is one 16 KB erase (about 0.25-0.5 s, not
//! measured) instead of the old 128 KB sector (up to about 2 s).
//!
//! Image (little endian, `IMAGE_BYTES` long, padded with 0xFF to the 16-byte row):
//!
//! | offset | size | field                                                            |
//! |--------|------|------------------------------------------------------------------|
//! | 0      | 4    | magic `"STIM"`                                                    |
//! | 4      | 2    | version (`IMAGE_VERSION`)                                         |
//! | 6      | 2    | header length (32)                                               |
//! | 8      | 4    | sequence number (wrapping; the newer of two is the one ahead)     |
//! | 12     | 2    | calibration page length                                          |
//! | 14     | 2    | profile page length                                              |
//! | 16     | 2    | keymap page length                                               |
//! | 18     | 1    | board setting: the Unicode input mode (`steno_protocol::tagteam::unicode_mode`) |
//! | 19     | 2    | LED page length                                                  |
//! | 21     | 2    | knob page length                                                 |
//! | 23     | 1    | board flags (`flag::*`; images from before them hold 0 = every flag off) |
//! | 24     | 4    | CRC-32 of the body (the three pages)                             |
//! | 28     | 4    | CRC-32 of bytes 0..28                                            |
//! | 32     | ...  | calibration page, profile page, keymap page, each as their module writes it (with its own CRC) |
//! | after the keymap page | LED page, then knob page | the LED and the knob settings (own magic and CRC each); **not** in the body CRC, so firmware and bootloader from before them read the image as before and ignore them |
//!
//! The pages keep their own formats and checks: a page this firmware does not accept (another version, another
//! board revision, or "nothing", all 0xFF) falls back to its defaults on its own, without touching the others.
//! The bootloader reads only the calibration page out of the newest image (the R1C1 threshold).

use crate::crc::Crc32;

pub const IMAGE_MAGIC: u32 = u32::from_le_bytes(*b"STIM");
pub const IMAGE_VERSION: u16 = 1;
pub const HEADER_LEN: usize = 32;
pub const CAL_LEN: usize = crate::calib::PAGE_BYTES;
pub const PROFILE_LEN: usize = crate::profile::PAGE_BYTES;
pub const KEYMAP_LEN: usize = crate::keymaps::PAGE_BYTES;
pub const BODY_LEN: usize = CAL_LEN + PROFILE_LEN + KEYMAP_LEN;
/// The LED settings page after the three pages (a trailer: see the module comment).
pub const LED_LEN: usize = steno_leds::config::PAGE_LEN;
/// The knob settings page after the LED page (also a trailer).
pub const KNOB_LEN: usize = crate::protocol_knob::PAGE_LEN;
pub const IMAGE_LEN: usize = HEADER_LEN + BODY_LEN + LED_LEN + KNOB_LEN;
/// `IMAGE_LEN` rounded up to the 16-byte flash programming row.
pub const IMAGE_BYTES: usize = IMAGE_LEN.div_ceil(16) * 16;
pub const SECTOR_BYTES: usize = crate::flash_layout::STORE_A.size() as usize;
pub const SLOTS_PER_SECTOR: usize = SECTOR_BYTES / IMAGE_BYTES;

/// The board flags (header byte 23). Every one is off in an image from before them.
pub mod flag {
    /// The power switch out turns the keyboard off with USB present too (`power::Power::set_switch_off_wired`).
    pub const SWITCH_OFF_WIRED: u8 = 1;
    /// Retired: was hub mode (a second, 100 mA USB configuration, 48f0c80 to 0450ee4).
    ///
    /// The one configuration asks 100 mA now (`usbpower::DECLARED_MA`): the bit is ignored, and the next save of the
    /// board flags clears it. Never reuse it.
    pub const RETIRED_HUB_MODE: u8 = 1 << 1;
}

/// The two board bytes of the header: the setting (byte 18) and the flags (byte 23).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Board {
    /// The Unicode input mode (`steno_protocol::tagteam::unicode_mode`).
    pub setting: u8,
    /// `flag::*`.
    pub flags: u8,
}

/// One valid image, borrowed from the flash bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Image<'a> {
    pub seq: u32,
    pub cal: &'a [u8],
    pub profiles: &'a [u8],
    pub keymaps: &'a [u8],
    /// The board setting and flag bytes (0 when never set).
    pub board: Board,
    /// The LED settings page (empty when the image has none).
    pub leds: &'a [u8],
    /// The knob settings page (empty when the image has none).
    pub knobs: &'a [u8],
}

/// Where an image lies: sector 0 (A) or 1 (B), slot within the sector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Located<'a> {
    pub sector: usize,
    pub slot: usize,
    pub image: Image<'a>,
}

/// What a save has to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub sector: usize,
    /// Byte offset of the slot inside the sector.
    pub offset: usize,
    /// Erase the sector first.
    pub erase: bool,
    pub seq: u32,
}

const fn u16_at(b: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([b[o], b[o + 1]])
}

const fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

fn crc(b: &[u8]) -> u32 {
    let mut c = Crc32::new();
    c.update(b);
    c.finish()
}

/// The image at the start of `b`, if it is a complete, valid one.
pub fn parse(b: &[u8]) -> Option<Image<'_>> {
    let h = b.get(..HEADER_LEN)?;
    if u32_at(h, 0) != IMAGE_MAGIC
        || u16_at(h, 4) != IMAGE_VERSION
        || u16_at(h, 6) as usize != HEADER_LEN
        || crc(&h[..28]) != u32_at(h, 28)
    {
        return None;
    }
    let (cl, pl, kl) = (
        u16_at(h, 12) as usize,
        u16_at(h, 14) as usize,
        u16_at(h, 16) as usize,
    );
    let body = b.get(HEADER_LEN..HEADER_LEN + cl + pl + kl)?;
    if crc(body) != u32_at(h, 24) {
        return None;
    }
    let ll = u16_at(h, 19) as usize;
    let leds = if ll == 0 {
        &[][..]
    } else {
        b.get(HEADER_LEN + cl + pl + kl..HEADER_LEN + cl + pl + kl + ll)
            .unwrap_or(&[])
    };
    let at = HEADER_LEN + cl + pl + kl + ll;
    let knobs = b.get(at..at + u16_at(h, 21) as usize).unwrap_or(&[]);
    Some(Image {
        seq: u32_at(h, 8),
        cal: &body[..cl],
        profiles: &body[cl..cl + pl],
        keymaps: &body[cl + pl..],
        board: Board {
            setting: h[18],
            flags: h[23],
        },
        leds,
        knobs,
    })
}

/// `a` was written after `b` (wrapping sequence numbers).
pub const fn newer(a: u32, b: u32) -> bool {
    (a.wrapping_sub(b) as i32) > 0
}

/// The newest valid image in the two sectors.
pub fn newest<'a>(sectors: [&'a [u8]; 2]) -> Option<Located<'a>> {
    let mut best: Option<Located<'a>> = None;
    for (sector, bytes) in sectors.iter().enumerate() {
        for slot in 0..SLOTS_PER_SECTOR {
            let Some(img) = bytes.get(slot * IMAGE_BYTES..).and_then(parse) else {
                continue;
            };
            if best.is_none_or(|b| newer(img.seq, b.image.seq)) {
                best = Some(Located {
                    sector,
                    slot,
                    image: img,
                });
            }
        }
    }
    best
}

/// The calibration page of the newest image (empty if there is none): what the bootloader reads.
pub fn newest_calibration(sectors: [&[u8]; 2]) -> &[u8] {
    newest(sectors).map_or(&[], |l| l.image.cal)
}

fn erased(b: &[u8]) -> bool {
    b.iter().all(|&x| x == 0xFF)
}

/// Where the next image goes (see the module comment).
pub fn plan(sectors: [&[u8]; 2]) -> Plan {
    let Some(cur) = newest(sectors) else {
        // Nothing valid: sector A, erased first unless it already is.
        return Plan {
            sector: 0,
            offset: 0,
            erase: !erased(sectors[0]),
            seq: 1,
        };
    };
    let seq = cur.image.seq.wrapping_add(1);
    let next = cur.slot + 1;
    if next < SLOTS_PER_SECTOR {
        let o = next * IMAGE_BYTES;
        if sectors[cur.sector]
            .get(o..o + IMAGE_BYTES)
            .is_some_and(erased)
        {
            return Plan {
                sector: cur.sector,
                offset: o,
                erase: false,
                seq,
            };
        }
    }
    let other = 1 - cur.sector;
    Plan {
        sector: other,
        offset: 0,
        erase: !erased(sectors[other]),
        seq,
    }
}

/// Writes an image with these pages into `out` (at least `HEADER_LEN` + the pages, rounded to 16; the rest of
/// `out` up to `IMAGE_BYTES` is 0xFF). Returns the number of bytes to program.
pub fn build(seq: u32, cal: &[u8], profiles: &[u8], keymaps: &[u8], out: &mut [u8]) -> usize {
    build_with(seq, cal, profiles, keymaps, &[], &[], out)
}

/// [`build`] with the LED and knob settings pages after the keymap page (outside the body CRC; their lengths in the
/// header).
pub fn build_with(
    seq: u32,
    cal: &[u8],
    profiles: &[u8],
    keymaps: &[u8],
    leds: &[u8],
    knobs: &[u8],
    out: &mut [u8],
) -> usize {
    let body_len = HEADER_LEN + cal.len() + profiles.len() + keymaps.len();
    let len = body_len + leds.len() + knobs.len();
    let total = len.div_ceil(16) * 16;
    out[..total].fill(0xFF);
    let mut o = HEADER_LEN;
    for p in [cal, profiles, keymaps] {
        out[o..o + p.len()].copy_from_slice(p);
        o += p.len();
    }
    out[o..o + leds.len()].copy_from_slice(leds);
    o += leds.len();
    out[o..o + knobs.len()].copy_from_slice(knobs);
    out[0..4].copy_from_slice(&IMAGE_MAGIC.to_le_bytes());
    out[4..6].copy_from_slice(&IMAGE_VERSION.to_le_bytes());
    out[6..8].copy_from_slice(&(HEADER_LEN as u16).to_le_bytes());
    out[8..12].copy_from_slice(&seq.to_le_bytes());
    out[12..14].copy_from_slice(&(cal.len() as u16).to_le_bytes());
    out[14..16].copy_from_slice(&(profiles.len() as u16).to_le_bytes());
    out[16..18].copy_from_slice(&(keymaps.len() as u16).to_le_bytes());
    out[18..24].fill(0);
    out[19..21].copy_from_slice(&(leds.len() as u16).to_le_bytes());
    out[21..23].copy_from_slice(&(knobs.len() as u16).to_le_bytes());
    let body = crc(&out[HEADER_LEN..body_len]);
    out[24..28].copy_from_slice(&body.to_le_bytes());
    let head = crc(&out[..28]);
    out[28..32].copy_from_slice(&head.to_le_bytes());
    total
}

/// Puts the board bytes into an image [`build`] wrote.
pub fn set_board(image: &mut [u8], board: Board) {
    image[18] = board.setting;
    image[23] = board.flags;
    let head = crc(&image[..28]);
    image[28..32].copy_from_slice(&head.to_le_bytes());
}

/// True if `img` already holds exactly these pages (a save can be skipped).
pub fn same(img: &Image<'_>, cal: &[u8], profiles: &[u8], keymaps: &[u8]) -> bool {
    img.cal == cal && img.profiles == profiles && img.keymaps == keymaps
}

const _: () = {
    assert!(SLOTS_PER_SECTOR >= 1, "an image must fit a store sector");
    assert!(IMAGE_BYTES <= SECTOR_BYTES);
    assert!(
        CAL_LEN.is_multiple_of(16)
            && PROFILE_LEN.is_multiple_of(16)
            && KEYMAP_LEN.is_multiple_of(16)
    );
};

/// An erase or program that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlashFault;

/// The flash operations a save needs (the app implements them on the F7 flash, tests on RAM).
pub trait Flash {
    /// The current bytes of store sector `i` (0 = A, 1 = B), `SECTOR_BYTES` long.
    fn sector(&self, i: usize) -> &[u8];
    fn erase(&mut self, i: usize) -> Result<(), FlashFault>;
    /// Programs `data` (a multiple of 16 bytes) at `offset` in sector `i`.
    fn program(&mut self, i: usize, offset: usize, data: &[u8]) -> Result<(), FlashFault>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveError {
    /// Erase or program failed.
    Flash,
    /// Written, but it does not read back as the image meant.
    Verify,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Saved {
    Written {
        sector: usize,
        offset: usize,
        seq: u32,
    },
    /// The newest image already holds exactly these pages: nothing written.
    Unchanged,
}

/// Saves these pages as the newest image (see the module comment for the order that keeps the old one safe).
/// `buf` is scratch for the image. The board bytes stay what they were.
pub fn save(
    f: &mut impl Flash,
    cal: &[u8],
    profiles: &[u8],
    keymaps: &[u8],
    buf: &mut [u8; IMAGE_BYTES],
) -> Result<Saved, SaveError> {
    let board = load(f).map_or_else(Board::default, |img| img.board);
    save_with(f, cal, profiles, keymaps, board, buf)
}

/// [`save`] with these board bytes; the LED and knob pages stay what they were.
pub fn save_with(
    f: &mut impl Flash,
    cal: &[u8],
    profiles: &[u8],
    keymaps: &[u8],
    board: Board,
    buf: &mut [u8; IMAGE_BYTES],
) -> Result<Saved, SaveError> {
    let mut leds = [0u8; LED_LEN];
    let mut knobs = [0u8; KNOB_LEN];
    let (n, k) = load(f).map_or((0, 0), |img| {
        let n = img.leds.len().min(LED_LEN);
        leds[..n].copy_from_slice(&img.leds[..n]);
        let k = img.knobs.len().min(KNOB_LEN);
        knobs[..k].copy_from_slice(&img.knobs[..k]);
        (n, k)
    });
    let trailers = (&leds[..n], &knobs[..k]);
    save_full(f, cal, profiles, keymaps, board, trailers, buf)
}

/// Everything: the three pages, the board bytes and the LED and knob pages (empty = none).
pub fn save_full(
    f: &mut impl Flash,
    cal: &[u8],
    profiles: &[u8],
    keymaps: &[u8],
    board: Board,
    (leds, knobs): (&[u8], &[u8]),
    buf: &mut [u8; IMAGE_BYTES],
) -> Result<Saved, SaveError> {
    let sectors = [f.sector(0), f.sector(1)];
    if let Some(cur) = newest(sectors)
        && cur.image.board == board
        && cur.image.leds == leds
        && cur.image.knobs == knobs
        && same(&cur.image, cal, profiles, keymaps)
    {
        return Ok(Saved::Unchanged);
    }
    let p = plan(sectors);
    let n = build_with(p.seq, cal, profiles, keymaps, leds, knobs, buf);
    set_board(buf, board);
    if p.erase {
        f.erase(p.sector).map_err(|FlashFault| SaveError::Flash)?;
    }
    f.program(p.sector, p.offset, &buf[..n])
        .map_err(|FlashFault| SaveError::Flash)?;
    let back = f.sector(p.sector).get(p.offset..).and_then(parse);
    match back {
        Some(img)
            if img.seq == p.seq
                && img.board == board
                && img.leds == leds
                && img.knobs == knobs
                && same(&img, cal, profiles, keymaps) =>
        {
            Ok(Saved::Written {
                sector: p.sector,
                offset: p.offset,
                seq: p.seq,
            })
        }
        _ => Err(SaveError::Verify),
    }
}

/// The settings fingerprint keymux compares (tag-team 0x8D, `docs/board-sync.md` "Settings sync").
///
/// FNV-1a (32 bits) over the profile, keymap, LED and knob pages and the board setting and flag bytes of `img`,
/// without the calibration (never applied from a settings file) and without the knob page's measured spring speeds
/// and CRC (the range learner writes speeds as keys lock in; they are measurements, not settings, so keymux does not
/// see a "changed on the board" for them). Changes with every save that changes a setting. Not a CRC-32:
/// each page ends in its own CRC-32, and a CRC-32 over data followed by its CRC is the same constant for any data.
pub fn settings_fingerprint(img: &Image<'_>) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    let mut eat = |bytes: &[u8]| {
        for &b in bytes {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
    };
    let knobs = crate::protocol_knob::settings_part(img.knobs);
    for page in [img.profiles, img.keymaps, img.leds, knobs] {
        eat(&(page.len() as u32).to_le_bytes());
        eat(page);
    }
    eat(&[img.board.setting, img.board.flags]);
    h
}

/// The pages of the newest image, or "nothing stored" (empty slices) for each.
pub fn load<F: Flash + ?Sized>(f: &F) -> Option<Image<'_>> {
    newest([f.sector(0), f.sector(1)]).map(|l| l.image)
}
