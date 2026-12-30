//! Settings store: image format, choosing the newest copy, where a save goes, power cuts, wear.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::missing_panics_doc,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::many_single_char_names,
    clippy::assertions_on_constants
)]

use steno_common::calib::PAGE_BYTES as CAL_BYTES;
use steno_common::keymaps::KeymapSet;
use steno_common::profile::ProfileSet;
use steno_common::store::*;

/// Two 16 KB sectors in RAM, with NOR flash rules (programming can only clear bits) and an optional power cut.
struct Sim {
    s: [Vec<u8>; 2],
    erases: [u32; 2],
    /// Cut the power after this many more bytes are programmed (the rest of that write is lost).
    cut_after: Option<usize>,
    /// Cut the power right after the next erase.
    cut_after_erase: bool,
}

impl Sim {
    fn new() -> Self {
        Self {
            s: [vec![0xFF; SECTOR_BYTES], vec![0xFF; SECTOR_BYTES]],
            erases: [0; 2],
            cut_after: None,
            cut_after_erase: false,
        }
    }
}

impl Flash for Sim {
    fn sector(&self, i: usize) -> &[u8] {
        &self.s[i]
    }
    fn erase(&mut self, i: usize) -> Result<(), FlashFault> {
        self.s[i].fill(0xFF);
        self.erases[i] += 1;
        if self.cut_after_erase {
            self.cut_after_erase = false;
            return Err(FlashFault);
        }
        Ok(())
    }
    fn program(&mut self, i: usize, offset: usize, data: &[u8]) -> Result<(), FlashFault> {
        assert_eq!(data.len() % 16, 0);
        assert_eq!(offset % 16, 0);
        for (j, &b) in data.iter().enumerate() {
            if let Some(n) = self.cut_after
                && j >= n
            {
                self.cut_after = None;
                return Err(FlashFault);
            }
            self.s[i][offset + j] &= b;
        }
        Ok(())
    }
}

fn pages(tag: u8) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut cal = vec![0xFF; CAL_LEN];
    cal[..4].copy_from_slice(&[tag, 1, 2, 3]);
    let mut prof = ProfileSet::defaults();
    prof.boot_slot = tag % 4;
    let km = KeymapSet::defaults();
    (cal, prof.serialize().to_vec(), km.serialize().to_vec())
}

fn save_tag(f: &mut Sim, tag: u8) -> Result<Saved, SaveError> {
    let (c, p, k) = pages(tag);
    let mut buf = [0u8; IMAGE_BYTES];
    save(f, &c, &p, &k, &mut buf)
}

fn newest_tag(f: &Sim) -> Option<u8> {
    load(f).map(|img| img.cal[0])
}

#[test]
fn sizes() {
    assert!(IMAGE_BYTES <= SECTOR_BYTES, "{IMAGE_BYTES}");
    assert_eq!(SLOTS_PER_SECTOR, SECTOR_BYTES / IMAGE_BYTES);
    assert_eq!(CAL_LEN, CAL_BYTES);
    println!("image {IMAGE_BYTES} bytes, {SLOTS_PER_SECTOR} per sector");
}

#[test]
fn an_erased_store_has_no_image_and_the_bootloader_sees_no_calibration() {
    let f = Sim::new();
    assert!(load(&f).is_none());
    assert_eq!(newest_calibration([f.sector(0), f.sector(1)]), []);
}

#[test]
fn image_round_trips_and_any_flipped_bit_is_rejected() {
    let (c, p, k) = pages(7);
    let mut buf = [0u8; IMAGE_BYTES];
    let n = build(42, &c, &p, &k, &mut buf);
    let img = parse(&buf[..n]).unwrap();
    assert_eq!(
        (img.seq, img.cal, img.profiles, img.keymaps),
        (42, &c[..], &p[..], &k[..])
    );
    for byte in [0, 5, 9, 13, 20, 26, 30, 33, 200, n - 1] {
        let mut bad = buf;
        bad[byte] ^= 0x10;
        assert!(parse(&bad[..n]).is_none(), "flip in byte {byte} not caught");
    }
    assert!(parse(&buf[..n - 16]).is_none(), "truncated");
}

#[test]
fn saves_alternate_between_the_sectors_and_the_newest_wins() {
    let mut f = Sim::new();
    assert_eq!(
        save_tag(&mut f, 1),
        Ok(Saved::Written {
            sector: 0,
            offset: 0,
            seq: 1
        })
    );
    assert_eq!(newest_tag(&f), Some(1));
    for (i, tag) in (2..10u8).enumerate() {
        let r = save_tag(&mut f, tag).unwrap();
        let Saved::Written { sector, seq, .. } = r else {
            panic!()
        };
        if SLOTS_PER_SECTOR == 1 {
            assert_eq!(sector, (i + 1) % 2, "ping-pong");
        }
        assert_eq!(seq, tag as u32);
        assert_eq!(newest_tag(&f), Some(tag));
    }
    // Wear is spread over both sectors.
    assert!(f.erases[0].abs_diff(f.erases[1]) <= 1, "{:?}", f.erases);
}

#[test]
fn saving_the_same_pages_again_writes_nothing() {
    let mut f = Sim::new();
    save_tag(&mut f, 3).unwrap();
    let before = f.erases;
    assert_eq!(save_tag(&mut f, 3), Ok(Saved::Unchanged));
    assert_eq!(f.erases, before);
}

#[test]
fn a_power_cut_during_a_save_keeps_the_previous_image() {
    // Cut during the erase of the other sector.
    let mut f = Sim::new();
    save_tag(&mut f, 1).unwrap();
    save_tag(&mut f, 2).unwrap();
    f.cut_after_erase = true;
    assert_eq!(save_tag(&mut f, 3), Err(SaveError::Flash));
    assert_eq!(newest_tag(&f), Some(2));
    // Cut part way through programming, at every 512 bytes of the image (this one has no trailer pages).
    for cut in (0..IMAGE_BYTES - LED_LEN - KNOB_LEN).step_by(512) {
        let mut f = Sim::new();
        save_tag(&mut f, 1).unwrap();
        save_tag(&mut f, 2).unwrap();
        f.cut_after = Some(cut);
        assert_eq!(save_tag(&mut f, 3), Err(SaveError::Flash));
        assert_eq!(newest_tag(&f), Some(2), "cut after {cut} bytes");
        // and the next save works and wins
        save_tag(&mut f, 4).unwrap();
        assert_eq!(newest_tag(&f), Some(4));
    }
}

#[test]
fn garbage_in_a_sector_is_erased_before_it_is_written() {
    let mut f = Sim::new();
    f.s[0][100] = 0x00;
    save_tag(&mut f, 5).unwrap();
    assert_eq!(f.erases[0], 1);
    assert_eq!(newest_tag(&f), Some(5));
}

#[test]
fn sequence_numbers_wrap() {
    assert!(newer(1, 0));
    assert!(newer(0, u32::MAX));
    assert!(!newer(u32::MAX, 0));
    let (c, p, k) = pages(9);
    let mut a = vec![0xFF; SECTOR_BYTES];
    let mut b = vec![0xFF; SECTOR_BYTES];
    let mut buf = [0u8; IMAGE_BYTES];
    let n = build(u32::MAX, &c, &p, &k, &mut buf);
    a[..n].copy_from_slice(&buf[..n]);
    let (c2, p2, k2) = pages(10);
    let n = build(0, &c2, &p2, &k2, &mut buf);
    b[..n].copy_from_slice(&buf[..n]);
    let l = newest([&a, &b]).unwrap();
    assert_eq!((l.sector, l.image.cal[0]), (1, 10));
}

#[test]
fn plan_uses_a_free_slot_in_the_same_sector_without_erasing() {
    // With today's sizes one image fills a sector; the log logic is checked on a hand-made sector anyway.
    let mut f = Sim::new();
    save_tag(&mut f, 1).unwrap();
    let p = plan([f.sector(0), f.sector(1)]);
    if SLOTS_PER_SECTOR > 1 {
        assert_eq!((p.sector, p.offset, p.erase), (0, IMAGE_BYTES, false));
    } else {
        assert_eq!(
            (p.sector, p.offset, p.erase),
            (1, 0, false),
            "sector B is erased already"
        );
    }
}

// ---- the LED settings page (a trailer after the keymap page) ----

fn led_page(brightness: u8) -> [u8; LED_LEN] {
    let mut c = steno_leds::config::LedConfig::DEFAULT;
    c.brightness = brightness;
    c.to_page()
}

#[test]
fn the_led_page_rides_along_and_is_kept_by_other_saves() {
    let mut f = Sim::new();
    let (c, p, k) = pages(1);
    let mut buf = [0u8; IMAGE_BYTES];
    let page = led_page(77);
    save_full(&mut f, &c, &p, &k, Board::default(), (&page, &[]), &mut buf).unwrap();
    let img = load(&f).unwrap();
    assert_eq!(img.leds, &page[..]);
    assert_eq!(
        steno_leds::config::LedConfig::from_page(img.leds)
            .unwrap()
            .brightness,
        77
    );
    // a calibration save and a setting save keep it
    save_tag(&mut f, 2).unwrap();
    assert_eq!(load(&f).unwrap().leds, &page[..]);
    assert_eq!(load(&f).unwrap().cal[0], 2);
    let (c, p, k) = pages(2);
    save_with(&mut f, &c, &p, &k, setting(5), &mut buf).unwrap();
    assert_eq!(load(&f).unwrap().board.setting, 5);
    assert_eq!(load(&f).unwrap().leds, &page[..]);
    // only the LED page changed: a new image; the same again: nothing written
    let other = led_page(80);
    assert!(matches!(
        save_full(&mut f, &c, &p, &k, setting(5), (&other, &[]), &mut buf),
        Ok(Saved::Written { .. })
    ));
    assert_eq!(
        save_full(&mut f, &c, &p, &k, setting(5), (&other, &[]), &mut buf),
        Ok(Saved::Unchanged)
    );
    assert_eq!(load(&f).unwrap().leds, &other[..]);
}

#[test]
fn an_image_from_before_the_led_page_reads_as_having_none() {
    let mut f = Sim::new();
    save_tag(&mut f, 3).unwrap();
    let img = load(&f).unwrap();
    assert_eq!(img.leds, &[] as &[u8]);
    assert!(steno_leds::config::LedConfig::from_page(img.leds).is_none());
}

#[test]
fn the_led_page_is_invisible_to_a_reader_from_before_it() {
    // What the old `parse` did: header and body CRC over exactly the three pages, bytes 19..24 ignored.
    let (c, p, k) = pages(9);
    let mut buf = [0u8; IMAGE_BYTES];
    let n = build_with(5, &c, &p, &k, &led_page(40), &[], &mut buf);
    let h = &buf[..32];
    let le32 = |o: usize| u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]);
    let mut crc = steno_common::crc::Crc32::new();
    crc.update(&buf[..28]);
    assert_eq!(crc.finish(), le32(28), "header CRC covers the length field");
    let (cl, pl, kl) = (c.len(), p.len(), k.len());
    let mut crc = steno_common::crc::Crc32::new();
    crc.update(&buf[32..32 + cl + pl + kl]);
    assert_eq!(
        crc.finish(),
        le32(24),
        "body CRC covers the three pages only"
    );
    assert_eq!(n.div_ceil(16) * 16, n);
    assert!(n >= 32 + cl + pl + kl + LED_LEN);
    // the new parser reads it all, and a damaged LED page leaves the rest usable (it has its own CRC)
    let img = parse(&buf[..n]).unwrap();
    assert_eq!(
        (img.cal, img.profiles, img.keymaps),
        (&c[..], &p[..], &k[..])
    );
    let mut bad = buf;
    bad[32 + cl + pl + kl + 8] ^= 1;
    let img = parse(&bad[..n]).unwrap();
    assert!(steno_leds::config::LedConfig::from_page(img.leds).is_none());
    // the bootloader's view
    let sector = {
        let mut s = vec![0xFF; SECTOR_BYTES];
        s[..n].copy_from_slice(&buf[..n]);
        s
    };
    let empty = vec![0xFF; SECTOR_BYTES];
    assert_eq!(newest_calibration([&sector, &empty]), &c[..]);
}

#[test]
fn an_image_with_the_led_page_still_fits_one_slot() {
    assert!(IMAGE_BYTES <= SECTOR_BYTES);
    assert_eq!(SLOTS_PER_SECTOR, 1);
}

#[test]
fn the_knob_page_follows_the_led_page_and_survives_other_saves() {
    let (c, p, k) = pages(1);
    let mut f = Sim::new();
    let mut buf = [0u8; IMAGE_BYTES];
    let knobs = steno_common::protocol_knob::to_page(&steno_common::knob::KnobSettings::DEFAULT);
    save_full(
        &mut f,
        &c,
        &p,
        &k,
        Board::default(),
        (&[7; 32], &knobs),
        &mut buf,
    )
    .unwrap();
    assert_eq!(load(&f).unwrap().leds, &[7; 32]);
    assert_eq!(load(&f).unwrap().knobs, &knobs[..]);
    // a save of the pages or of the setting byte keeps both
    let (c2, p2, k2) = pages(2);
    save(&mut f, &c2, &p2, &k2, &mut buf).unwrap();
    save_with(&mut f, &c2, &p2, &k2, setting(3), &mut buf).unwrap();
    let img = load(&f).unwrap();
    assert_eq!(
        (img.board.setting, img.leds, img.knobs),
        (3, &[7; 32][..], &knobs[..])
    );
}

/// The board bytes with this setting and no flags.
const fn setting(s: u8) -> Board {
    Board {
        setting: s,
        flags: 0,
    }
}

#[test]
fn the_board_flags_are_stored_and_kept_by_the_other_saves() {
    let (c, p, k) = pages(1);
    let mut f = Sim::new();
    let mut buf = [0u8; IMAGE_BYTES];
    save(&mut f, &c, &p, &k, &mut buf).unwrap();
    // an image without them reads every flag off
    assert_eq!(load(&f).unwrap().board, Board::default());
    let on = Board {
        setting: 2,
        flags: flag::SWITCH_OFF_WIRED | flag::RETIRED_HUB_MODE,
    };
    assert!(matches!(
        save_with(&mut f, &c, &p, &k, on, &mut buf),
        Ok(Saved::Written { .. })
    ));
    assert_eq!(load(&f).unwrap().board, on);
    // only the flags changing is a new image; the same again writes nothing
    assert_eq!(
        save_with(&mut f, &c, &p, &k, on, &mut buf),
        Ok(Saved::Unchanged)
    );
    // a plain save of new pages keeps them
    let (c2, p2, k2) = pages(2);
    save(&mut f, &c2, &p2, &k2, &mut buf).unwrap();
    assert_eq!(load(&f).unwrap().board, on);
    // and the calibration page the bootloader reads is still found
    let s = [f.sector(0).to_vec(), f.sector(1).to_vec()];
    assert_eq!(newest_calibration([&s[0], &s[1]]), &c2[..]);
}

#[test]
fn the_settings_fingerprint_follows_settings_and_ignores_calibration() {
    let mut f = Sim::new();
    let (cal, p, k) = pages(1);
    let mut buf = [0u8; IMAGE_BYTES];
    save(&mut f, &cal, &p, &k, &mut buf).unwrap();
    let first = settings_fingerprint(&load(&f).unwrap());
    // Another calibration, the same settings: the same fingerprint
    let mut cal2 = cal.clone();
    cal2[0] = 9;
    save(&mut f, &cal2, &p, &k, &mut buf).unwrap();
    assert_eq!(settings_fingerprint(&load(&f).unwrap()), first);
    // Another profile page: another fingerprint
    let (_, p3, _) = pages(2);
    assert_ne!(p3, p);
    save(&mut f, &cal2, &p3, &k, &mut buf).unwrap();
    assert_eq!(load(&f).unwrap().profiles, &p3[..]);
    assert_ne!(settings_fingerprint(&load(&f).unwrap()), first);
}

#[test]
fn the_settings_fingerprint_ignores_the_measured_spring_speeds() {
    use steno_common::knob::KnobSettings;
    use steno_common::protocol_knob as knobp;
    let img = Image {
        seq: 1,
        cal: &[],
        profiles: &[1, 2, 3],
        keymaps: &[4, 5],
        board: Board::default(),
        leds: &[],
        knobs: &[],
    };
    let mut s = KnobSettings::DEFAULT;
    let a = knobp::to_page(&s);
    // the range learner timed a spring: a measurement, not a setting
    s.speeds[3] = 200;
    let b = knobp::to_page(&s);
    assert_ne!(a, b);
    let fp = |k: &[u8]| settings_fingerprint(&Image { knobs: k, ..img });
    assert_eq!(fp(&a), fp(&b));
    // a tuning is a setting
    let mut c = a;
    c[knobp::SPEEDS_AT - 1] ^= 1;
    assert_ne!(fp(&a), fp(&c));
}
