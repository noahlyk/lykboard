//! Profiles: defaults, validation, group helpers and the flash page.

// Same pedantic opt-outs as common/src/lib.rs.
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::needless_pass_by_value,
    clippy::redundant_closure_for_method_calls,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::uninlined_format_args,
    clippy::unused_self
)]
mod util;

use steno_common::crc::crc32;
use steno_common::keytable::{NUM_KEYS, TABLE_HASH};
use steno_common::profile::*;
use steno_common::settings::RT;
use steno_common::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair};

fn custom_set() -> ProfileSet {
    let mut set = ProfileSet::defaults();
    set.boot_slot = 2;
    set.slots[0]
        .set_keys(
            &[1, 5, 9],
            field::ACTUATION | field::RT_PRESS,
            &KeyParams {
                actuation: 222,
                rt_press: 33,
                ..KeyParams::gaming()
            },
        )
        .unwrap();
    set.slots[3]
        .set_pair(
            2,
            SocdPair {
                key_a: 10,
                key_b: 11,
                mode: SocdMode::DepthWins,
                hysteresis: 25,
            },
        )
        .unwrap();
    set
}

/// Re-signs a page after the test changed bytes in it.
fn resign(page: &mut [u8; PAGE_BYTES]) {
    let crc = crc32(&page[..PAGE_CRC_OFFSET]);
    page[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn named_defaults() {
    assert_eq!(SLOT_NAMES, ["gaming", "typing", "steno", "raw"]);
    assert_eq!(SLOT_NAMES[RAW_SLOT], "raw");
    assert_eq!(NUM_SLOTS, 4);
    let set = ProfileSet::defaults();
    assert_eq!(set.boot_slot as usize, DEFAULT_BOOT_SLOT);
    assert_eq!(SLOT_NAMES[DEFAULT_BOOT_SLOT], "typing");
    for (n, p) in set.slots.iter().enumerate() {
        assert_eq!(p.validate(), Ok(()), "slot {n}");
        assert!(p.socd.iter().all(|s| s.mode == SocdMode::Off), "SOCD off");
        assert!(p.keys.iter().all(|k| *k == p.keys[0]), "uniform");
    }
    let (gaming, typing, steno, raw) = (
        set.slots[0].keys[0],
        set.slots[1].keys[0],
        set.slots[2].keys[0],
        set.slots[3].keys[0],
    );
    // typing = today's static settings
    assert_eq!(typing.to_rt(), RT);
    // raw: a little less sensitive than typing, but still rapid trigger: 50 % / 45 %, 10 % / 10 %
    assert_eq!(raw, KeyParams::raw());
    assert_eq!(
        (
            raw.actuation,
            raw.release_point,
            raw.rapid_trigger,
            raw.rt_press,
            raw.rt_release
        ),
        (500, 450, true, 100, 100)
    );
    assert_eq!(
        (typing.actuation, typing.release_point, typing.rt_press),
        (400, 350, 60)
    );
    assert!(raw.actuation > typing.actuation && raw.rt_press > typing.rt_press);
    assert_eq!(
        Profile::default_for_slot(RAW_SLOT).socd,
        Profile::default_for_slot(1).socd,
        "no SOCD"
    );
    assert_eq!(
        Profile::default_for_slot(RAW_SLOT).extras,
        Profile::default_for_slot(1).extras,
        "no binds"
    );
    assert!(
        !Profile::default_for_slot(RAW_SLOT).stroke.enabled,
        "no depth strokes"
    );
    // gaming: shallower than typing, rapid trigger on
    assert!(gaming.rapid_trigger && gaming.actuation < typing.actuation);
    // steno: no rapid trigger, deep actuation, release a little above bottom (fixed)
    assert!(!steno.rapid_trigger);
    assert!(steno.actuation >= 850 && steno.actuation < 1000);
    assert!(steno.release_point < steno.actuation && steno.release_point >= 800);
    assert_eq!(
        steno.release_hysteresis(),
        steno.actuation - steno.release_point
    );
}

#[test]
fn key_params_wire_round_trip_and_reserved_bits() {
    for k in [
        KeyParams::gaming(),
        KeyParams::typing(),
        KeyParams::steno(),
        KeyParams::raw(),
    ] {
        assert_eq!(KeyParams::decode(&k.encode()), Some(k));
    }
    let mut b = KeyParams::typing().encode();
    b[12] |= 0x80;
    assert_eq!(KeyParams::decode(&b), None, "reserved flag bit");
    assert_eq!(KeyParams::decode(&b[..12]), None, "short");
    assert_eq!(KeyParams::decode(&[]), None);
}

#[test]
fn validation_rejects_nonsense_without_overflow() {
    let ok = KeyParams::typing();
    assert_eq!(ok.validate(), Ok(()));
    let bad = [
        KeyParams { actuation: 0, ..ok },
        KeyParams {
            release_point: ok.actuation,
            ..ok
        },
        KeyParams {
            release_point: 0xFFFF,
            ..ok
        },
        KeyParams {
            actuation: 0xFFFF,
            ..ok
        },
        KeyParams { rt_press: 0, ..ok },
        KeyParams {
            rt_release: 0xFFFF,
            ..ok
        },
        KeyParams {
            top_deadzone: 0xFFFF,
            bottom_deadzone: 0xFFFF,
            ..ok
        },
        KeyParams {
            top_deadzone: 600,
            bottom_deadzone: 600,
            ..ok
        },
        KeyParams {
            actuation: 980,
            release_point: 900,
            ..ok
        },
        KeyParams {
            release_point: 30,
            ..ok
        },
        KeyParams {
            release_point: ok.top_deadzone,
            ..ok
        },
    ];
    for (i, k) in bad.iter().enumerate() {
        assert!(k.validate().is_err(), "case {i}: {k:?}");
    }
}

#[test]
fn merge_takes_only_the_masked_fields() {
    let a = KeyParams::typing();
    let b = KeyParams::gaming();
    assert_eq!(a.merge(0, &b), a);
    assert_eq!(a.merge(field::ALL, &b), b);
    let m = a.merge(field::ACTUATION | field::RAPID_TRIGGER, &b);
    assert_eq!(m.actuation, b.actuation);
    assert_eq!(m.rapid_trigger, b.rapid_trigger);
    assert_eq!(m.release_point, a.release_point);
    assert_eq!(m.rt_press, a.rt_press);
    assert_eq!(m.top_deadzone, a.top_deadzone);
    type Getter = fn(&KeyParams) -> u16;
    let getters: [(u8, Getter); 5] = [
        (field::RELEASE_POINT, |k: &KeyParams| k.release_point),
        (field::RT_PRESS, |k: &KeyParams| k.rt_press),
        (field::RT_RELEASE, |k: &KeyParams| k.rt_release),
        (field::TOP_DEADZONE, |k: &KeyParams| k.top_deadzone),
        (field::BOTTOM_DEADZONE, |k: &KeyParams| k.bottom_deadzone),
    ];
    for (bit, get) in getters {
        let one = KeyParams {
            release_point: 1,
            rt_press: 2,
            rt_release: 3,
            top_deadzone: 4,
            bottom_deadzone: 5,
            ..b
        };
        assert_eq!(get(&a.merge(bit, &one)), get(&one));
    }
}

#[test]
fn group_helpers_apply_to_lists_and_all_keys() {
    let mut p = Profile::default_for_slot(1);
    let steno = KeyParams::steno();
    assert_eq!(p.set_keys(&[3, 7], field::ALL, &steno), Ok(2));
    assert_eq!(p.keys[3], steno);
    assert_eq!(p.keys[7], steno);
    assert_eq!(p.keys[4], KeyParams::typing());
    assert_eq!(
        p.set_all_keys(
            field::RT_PRESS,
            &KeyParams {
                rt_press: 99,
                ..steno
            }
        ),
        Ok(NUM_KEYS)
    );
    assert!(p.keys.iter().all(|k| k.rt_press == 99));
    assert_eq!(
        p.keys[3].actuation, steno.actuation,
        "other fields untouched"
    );
}

#[test]
fn group_edits_are_all_or_nothing() {
    let mut p = Profile::default_for_slot(1);
    let before = p;
    // key 70 is fine, key 400 does not exist
    assert_eq!(
        p.set_keys(&[70, 400], field::ALL, &KeyParams::steno()),
        Err(ProfileError::BadKey(400))
    );
    assert_eq!(p, before);
    assert_eq!(
        p.set_keys(&[], field::ALL, &KeyParams::steno()),
        Err(ProfileError::BadKey(0))
    );
    // partial update that breaks key 5 only (its release point would end up above the new actuation)
    let mut q = Profile::default_for_slot(1);
    q.keys[5].release_point = 300;
    let before = q;
    let r = q.set_all_keys(
        field::ACTUATION,
        &KeyParams {
            actuation: 200,
            ..KeyParams::typing()
        },
    );
    assert!(matches!(r, Err(ProfileError::BadParams(0, _))), "{r:?}");
    assert_eq!(q, before, "no key changed");
}

#[test]
fn set_pair_rules() {
    let mut p = Profile::default_for_slot(0);
    let pair = SocdPair {
        key_a: 20,
        key_b: 21,
        mode: SocdMode::LastInputWins,
        hysteresis: 0,
    };
    assert_eq!(p.set_pair(0, pair), Ok(()));
    assert_eq!(p.set_pair(MAX_SOCD_PAIRS, pair), Err(ProfileError::BadPair));
    // key 21 already belongs to pair 0
    let overlap = SocdPair {
        key_a: 21,
        key_b: 22,
        ..pair
    };
    assert_eq!(p.set_pair(1, overlap), Err(ProfileError::BadSocd));
    // re-configuring pair 0 itself with an overlapping key is fine
    assert_eq!(p.set_pair(0, overlap), Ok(()));
    assert_eq!(
        p.set_pair(
            1,
            SocdPair {
                key_a: 1,
                key_b: 1,
                ..pair
            }
        ),
        Err(ProfileError::BadSocd)
    );
    assert_eq!(
        p.set_pair(
            1,
            SocdPair {
                key_b: NUM_KEYS as u8,
                ..pair
            }
        ),
        Err(ProfileError::BadSocd)
    );
    // turning a pair off frees its keys
    assert_eq!(p.set_pair(0, SocdPair::default()), Ok(()));
    assert_eq!(p.set_pair(1, overlap), Ok(()));
}

#[test]
fn page_geometry() {
    assert_eq!(PAGE_BYTES % 16, 0);
    const { assert!(PAGE_BYTES >= PAGE_LEN) };
    assert_eq!(
        SLOT_LEN,
        NUM_KEYS * 13
            + MAX_SOCD_PAIRS * 6
            + steno_common::extras::EXTRAS_LEN
            + steno_common::strokecfg::STROKE_LEN
    );
    assert_eq!(SLOT_LEN, SLOT_LEN_V2 + 16 + NUM_KEYS);
    const { assert!(PAGE_BYTES < 128 * 1024) };
}

#[test]
fn page_round_trip() {
    for set in [ProfileSet::defaults(), custom_set()] {
        let page = set.serialize();
        assert_eq!(page.len(), PAGE_BYTES);
        assert_eq!(&page[..4], b"STPF");
        assert_eq!(ProfileSet::deserialize(&page), Ok(set));
    }
}

#[test]
fn page_rejections() {
    let good = custom_set().serialize();
    assert_eq!(
        ProfileSet::deserialize(&good[..PAGE_LEN - 1]),
        Err(PageError::TooShort)
    );
    assert_eq!(ProfileSet::deserialize(&[]), Err(PageError::TooShort));
    assert_eq!(
        ProfileSet::deserialize(&[0xFF; PAGE_BYTES]),
        Err(PageError::Erased)
    );

    let mut p = good;
    p[0] = b'X';
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::BadMagic));
    // the calibration page's magic is not accepted
    let mut p = good;
    p[..4].copy_from_slice(b"STCB");
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::BadMagic));

    let mut p = good;
    p[4] = 9;
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::BadVersion(9)));

    let mut p = good;
    p[6] = 3;
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::KeyCount(3)));

    let mut p = good;
    p[12] = 7;
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::SlotCount(7)));

    // a page from another board revision (other mux mapping) with an otherwise valid CRC
    let mut p = good;
    p[8..12].copy_from_slice(&(TABLE_HASH ^ 1).to_le_bytes());
    resign(&mut p);
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::TableMismatch));

    // corrupt content
    let mut p = good;
    p[HEADER_LEN + 100] ^= 0x40;
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::BadCrc));
}

#[test]
fn every_single_byte_flip_is_rejected() {
    let good = custom_set().serialize();
    for i in 0..PAGE_LEN {
        let mut p = good;
        p[i] ^= 0x01;
        assert!(
            ProfileSet::deserialize(&p).is_err(),
            "flip at byte {i} was accepted"
        );
    }
    // the padding after the CRC is not covered, and must not matter
    let mut p = good;
    p[PAGE_LEN..].fill(0);
    assert!(ProfileSet::deserialize(&p).is_ok());
}

#[test]
fn signed_but_invalid_content_is_rejected() {
    let good = ProfileSet::defaults().serialize();
    let slot_at = |s: usize| HEADER_LEN + s * SLOT_LEN;

    // actuation 0 in slot 2, key 0
    let mut p = good;
    p[slot_at(2)..slot_at(2) + 2].copy_from_slice(&0u16.to_le_bytes());
    resign(&mut p);
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::BadContent(2)));

    // reserved flag bit
    let mut p = good;
    p[slot_at(0) + 12] = 0x80;
    resign(&mut p);
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::BadContent(0)));

    // undefined SOCD mode
    let mut p = good;
    p[slot_at(1) + NUM_KEYS * KEY_PARAMS_LEN + 2] = 9;
    resign(&mut p);
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::BadContent(1)));

    // SOCD key beyond the key count
    let mut p = good;
    let o = slot_at(3) + NUM_KEYS * KEY_PARAMS_LEN;
    p[o] = 1;
    p[o + 1] = NUM_KEYS as u8;
    p[o + 2] = SocdMode::Neutral as u8;
    resign(&mut p);
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::BadContent(3)));

    // the same key in two active pairs
    let mut p = good;
    for (n, (a, b)) in [(1u8, 2u8), (2, 3)].into_iter().enumerate() {
        let o = slot_at(0) + NUM_KEYS * KEY_PARAMS_LEN + n * SOCD_PAIR_LEN;
        p[o] = a;
        p[o + 1] = b;
        p[o + 2] = SocdMode::LastInputWins as u8;
    }
    resign(&mut p);
    assert_eq!(ProfileSet::deserialize(&p), Err(PageError::BadContent(0)));

    // boot slot beyond the slot count
    let mut p = good;
    p[13] = NUM_SLOTS as u8;
    resign(&mut p);
    assert!(matches!(
        ProfileSet::deserialize(&p),
        Err(PageError::BadContent(_))
    ));

    // reserved header bytes
    let mut p = good;
    p[14] = 1;
    resign(&mut p);
    assert!(matches!(
        ProfileSet::deserialize(&p),
        Err(PageError::BadContent(_))
    ));
}

#[test]
fn random_garbage_never_loads_and_never_panics() {
    let mut rng = util::Rng::new(99);
    for len in [0, 1, 15, 16, 100, PAGE_LEN - 1, PAGE_LEN, PAGE_BYTES, 8192] {
        for _ in 0..50 {
            let b: Vec<u8> = (0..len).map(|_| rng.range(0, 255) as u8).collect();
            assert!(ProfileSet::deserialize(&b).is_err());
        }
    }
}

#[test]
fn saved_replaces_one_slot_and_sets_the_boot_slot() {
    let base = ProfileSet::defaults();
    let mut live = Profile::default_for_slot(0);
    live.set_all_keys(
        field::ACTUATION,
        &KeyParams {
            actuation: 150,
            ..KeyParams::gaming()
        },
    )
    .unwrap();
    let out = ProfileSet::saved(base.clone(), 0, &live, 2).unwrap();
    assert_eq!(out.slots[0], live);
    assert_eq!(out.slots[1], base.slots[1]);
    assert_eq!(out.slots[2], base.slots[2]);
    assert_eq!(out.boot_slot, 2);
    assert_eq!(ProfileSet::deserialize(&out.serialize()), Ok(out));
    assert_eq!(
        ProfileSet::saved(base.clone(), NUM_SLOTS, &live, 0),
        Err(ProfileError::BadSlot)
    );
    assert_eq!(
        ProfileSet::saved(base.clone(), 0, &live, NUM_SLOTS),
        Err(ProfileError::BadSlot)
    );
    let mut broken = live;
    broken.keys[0].actuation = 0;
    assert!(ProfileSet::saved(base, 0, &broken, 0).is_err());
}

#[test]
fn page_error_codes_are_distinct_and_described() {
    let errs = [
        None,
        Some(PageError::TooShort),
        Some(PageError::Erased),
        Some(PageError::BadMagic),
        Some(PageError::BadVersion(2)),
        Some(PageError::KeyCount(1)),
        Some(PageError::SlotCount(1)),
        Some(PageError::TableMismatch),
        Some(PageError::BadCrc),
        Some(PageError::BadContent(1)),
    ];
    for (i, e) in errs.iter().enumerate() {
        let c = page_error_code(*e);
        assert_eq!(c as usize, i);
        assert_ne!(page_error_text(c), "unknown");
    }
    assert_eq!(page_error_text(200), "unknown");
}

#[test]
fn stroke_settings_are_saved_per_slot_and_default_off() {
    use steno_common::strokecfg::DepthStrokeCfg;
    for n in 0..NUM_SLOTS {
        assert_eq!(ProfileSet::defaults().slots[n].stroke, DepthStrokeCfg::OFF);
        assert!(!ProfileSet::defaults().slots[n].stroke.enabled);
    }
    let mut set = custom_set();
    set.slots[2].stroke.enabled = true;
    set.slots[2].stroke.reach[7] = 66;
    assert_eq!(ProfileSet::deserialize(&set.serialize()), Ok(set.clone()));
    assert!(!set.slots[1].stroke.enabled);
    // A stored value that does not validate rejects the page
    let mut page = set.serialize();
    let at = HEADER_LEN + 2 * SLOT_LEN + SLOT_LEN_V2 + 1; // slot 2's first reserved byte
    page[at] = 7;
    let crc = crc32(&page[..PAGE_CRC_OFFSET]);
    page[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&crc.to_le_bytes());
    assert_eq!(
        ProfileSet::deserialize(&page),
        Err(PageError::BadContent(2))
    );
}

/// A version 3 page as the earlier firmware wrote it: a dial and a grouping window in the settings, which are ignored.
#[test]
fn a_version_3_page_still_loads_with_the_feature_off_and_its_dial_ignored() {
    let mut set = custom_set();
    set.slots[2].stroke.enabled = true;
    set.slots[2].stroke.reach[7] = 66;
    let mut page = set.serialize();
    page[4..6].copy_from_slice(&PAGE_VERSION_V3.to_le_bytes());
    // slot 2's parameter bytes as version 3 wrote them: enabled + adapt, dial 50, grace 20 ms, policy 0, brush 300 ...
    let at = HEADER_LEN + 2 * SLOT_LEN + SLOT_LEN_V2;
    page[at..at + 16].copy_from_slice(&[
        3, 50, 20, 0, 0x2C, 0x01, 12, 30, 0xC6, 0x02, 10, 0x7A, 0x01, 2, 0, 0,
    ]);
    let crc = crc32(&page[..PAGE_CRC_OFFSET]);
    page[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&crc.to_le_bytes());
    let loaded = ProfileSet::deserialize(&page).expect("loads");
    assert!(!loaded.slots[2].stroke.enabled, "the feature is off");
    assert_eq!(loaded.slots[2].stroke.reach[7], 66, "the reach is kept");
    assert!(loaded.slots.iter().all(|s| !s.stroke.enabled));
}

/// A version 2 page as the earlier firmware wrote it (no stroke settings): `ProfileSet::serialize` minus those bytes.
fn page_v2(set: &ProfileSet) -> Vec<u8> {
    let v3 = set.serialize();
    let mut b = vec![0xFFu8; HEADER_LEN + NUM_SLOTS * SLOT_LEN_V2 + 4];
    b[..HEADER_LEN].copy_from_slice(&v3[..HEADER_LEN]);
    b[4..6].copy_from_slice(&PAGE_VERSION_V2.to_le_bytes());
    for s in 0..NUM_SLOTS {
        let from = HEADER_LEN + s * SLOT_LEN;
        let to = HEADER_LEN + s * SLOT_LEN_V2;
        b[to..to + SLOT_LEN_V2].copy_from_slice(&v3[from..from + SLOT_LEN_V2]);
    }
    let at = HEADER_LEN + NUM_SLOTS * SLOT_LEN_V2;
    let crc = crc32(&b[..at]);
    b[at..].copy_from_slice(&crc.to_le_bytes());
    b
}

#[test]
fn a_version_2_page_still_loads_with_the_stroke_settings_off() {
    let mut set = custom_set();
    for slot in &mut set.slots {
        slot.stroke = steno_common::strokecfg::DepthStrokeCfg::OFF;
    }
    let old = page_v2(&set);
    // slot 3 was `practice` in every page before version 5: it comes back as the raw defaults
    let mut migrated = set.clone();
    migrated.slots[RAW_SLOT] = Profile::default_for_slot(RAW_SLOT);
    assert_eq!(ProfileSet::deserialize(&old), Ok(migrated.clone()));
    // padded like a flash read of PAGE_BYTES
    let mut padded = old.clone();
    padded.resize(PAGE_BYTES, 0xFF);
    assert_eq!(ProfileSet::deserialize(&padded), Ok(migrated));
    // a damaged one is still refused
    let mut bad = old;
    bad[HEADER_LEN + 5] ^= 1;
    assert_eq!(ProfileSet::deserialize(&bad), Err(PageError::BadCrc));
    // and a version 3 page cut short is too short, not read as version 2
    let v3 = custom_set().serialize();
    assert_eq!(
        ProfileSet::deserialize(&v3[..PAGE_LEN - 1]),
        Err(PageError::TooShort)
    );
}

/// A version 4 page as the firmware before the raw profile wrote it: the current layout with the old version
/// number, slot 3 holding `practice` (typing's numbers, here tuned by the owner).
fn page_v4(set: &ProfileSet) -> Vec<u8> {
    let mut b = set.serialize().to_vec();
    b[4..6].copy_from_slice(&PAGE_VERSION_V4.to_le_bytes());
    resign_vec(&mut b);
    b
}

fn resign_vec(b: &mut [u8]) {
    let crc = crc32(&b[..PAGE_CRC_OFFSET]);
    b[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn the_page_version_is_7_and_a_current_page_keeps_slot_3() {
    assert_eq!(PAGE_VERSION, 7);
    let mut set = custom_set();
    set.slots[RAW_SLOT]
        .set_all_keys(
            field::ACTUATION | field::RELEASE_POINT,
            &KeyParams {
                actuation: 600,
                release_point: 500,
                ..KeyParams::raw()
            },
        )
        .unwrap();
    let page = set.serialize();
    assert_eq!(u16::from_le_bytes([page[4], page[5]]), 7);
    assert_eq!(ProfileSet::deserialize(&page), Ok(set), "tuned raw is kept");
}

/// A version 5 page (before Plover HID) loads with every slot's mode off and slot 3 kept; a page of the current
/// version keeps the mode; the next save writes the current version.
#[test]
fn a_version_5_page_loads_with_plover_off_and_a_version_6_page_keeps_the_mode() {
    use steno_common::plover::Mode;
    let mut set = custom_set();
    set.slots[2].stroke.enabled = true;
    set.slots[RAW_SLOT].keys[4].actuation = 650;
    let mut v5 = set.serialize().to_vec();
    v5[4..6].copy_from_slice(&PAGE_VERSION_V5.to_le_bytes());
    resign_vec(&mut v5);
    let loaded = ProfileSet::deserialize(&v5).expect("a version 5 page loads");
    assert_eq!(loaded, set, "everything as saved, slot 3 included");
    assert!(loaded.slots.iter().all(|s| s.stroke.plover == Mode::Off));
    assert_eq!(
        u16::from_le_bytes([loaded.serialize()[4], loaded.serialize()[5]]),
        PAGE_VERSION
    );
    // version 5 never had a mode: a nonzero byte there is no version 5 page
    let at = HEADER_LEN + 2 * SLOT_LEN + SLOT_LEN_V2 + 1;
    let mut odd = set.serialize().to_vec();
    odd[at] = 1;
    odd[4..6].copy_from_slice(&PAGE_VERSION_V5.to_le_bytes());
    resign_vec(&mut odd);
    assert_eq!(ProfileSet::deserialize(&odd), Err(PageError::BadContent(2)));
    // version 6 keeps the mode, per slot
    for mode in [Mode::Mirror, Mode::Machine] {
        let mut set = custom_set();
        set.slots[2].stroke.plover = mode;
        let back = ProfileSet::deserialize(&set.serialize()).unwrap();
        assert_eq!(back.slots[2].stroke.plover, mode);
        assert_eq!(back.slots[1].stroke.plover, Mode::Off);
    }
    // a mode that does not exist is refused
    let mut bad = custom_set().serialize().to_vec();
    bad[at] = 3;
    resign_vec(&mut bad);
    assert_eq!(ProfileSet::deserialize(&bad), Err(PageError::BadContent(2)));
}

/// A version 6 page (before crack assist) loads with every level off; a current page keeps them per slot.
#[test]
fn a_version_6_page_loads_with_crack_assist_off_and_the_current_one_keeps_it() {
    let mut set = custom_set();
    set.slots[2].stroke.plover = steno_common::plover::Mode::Mirror;
    let mut v6 = set.serialize().to_vec();
    v6[4..6].copy_from_slice(&PAGE_VERSION_V6.to_le_bytes());
    resign_vec(&mut v6);
    assert_eq!(ProfileSet::deserialize(&v6), Ok(set.clone()));
    set.slots[2].stroke.crack[1] = 60;
    let page = set.serialize();
    assert_eq!(ProfileSet::deserialize(&page), Ok(set));
    let mut odd = page.to_vec();
    odd[4..6].copy_from_slice(&PAGE_VERSION_V6.to_le_bytes());
    resign_vec(&mut odd);
    assert_eq!(ProfileSet::deserialize(&odd), Err(PageError::BadContent(2)));
}

#[test]
fn an_old_page_with_a_practice_slot_loads_and_slot_3_becomes_raw() {
    let mut set = custom_set();
    // the owner had tuned practice (slot 3): a key at 70 % and a SOCD pair
    set.slots[RAW_SLOT]
        .set_keys(
            &[4],
            field::ACTUATION | field::RELEASE_POINT,
            &KeyParams {
                actuation: 700,
                release_point: 600,
                ..KeyParams::typing()
            },
        )
        .unwrap();
    let old = page_v4(&set);
    let loaded = ProfileSet::deserialize(&old).expect("an old page must not brick the board");
    assert_eq!(loaded.slots[RAW_SLOT], Profile::default_for_slot(RAW_SLOT));
    assert_eq!(loaded.slots[RAW_SLOT].keys[4], KeyParams::raw());
    // every other slot and the boot slot are as saved
    for n in 0..RAW_SLOT {
        assert_eq!(loaded.slots[n], set.slots[n], "slot {n}");
    }
    assert_eq!(loaded.boot_slot, set.boot_slot);
    // the next save writes the current version
    assert_eq!(
        u16::from_le_bytes([loaded.serialize()[4], loaded.serialize()[5]]),
        PAGE_VERSION
    );
    // a page of a version nobody wrote is still refused
    let mut bad = old.clone();
    bad[4..6].copy_from_slice(&9u16.to_le_bytes());
    resign_vec(&mut bad);
    assert_eq!(ProfileSet::deserialize(&bad), Err(PageError::BadVersion(9)));
    // and a damaged old page is refused, not half-read
    let mut broken = old;
    broken[HEADER_LEN + 7] ^= 1;
    assert_eq!(ProfileSet::deserialize(&broken), Err(PageError::BadCrc));
}

#[test]
fn a_service_on_an_old_page_boots_and_slot_3_runs_the_raw_numbers() {
    use steno_common::service::ProfileService;
    let old = page_v4(&custom_set());
    let svc = ProfileService::from_pages(&old, &[0xFF; 64]);
    assert_eq!(svc.page_error(), 0, "the old page was used");
    assert_eq!(svc.engine.slot(RAW_SLOT).unwrap().keys[0], KeyParams::raw());
}
