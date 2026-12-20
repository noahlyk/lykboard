//! Run-time keymaps: defaults equal the compile-time tables, the action and page encodings, validation, hands.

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
    clippy::unused_self,
    clippy::large_types_passed_by_value,
    clippy::missing_const_for_fn
)]

use keyengine::Hand;
use steno_common::hid::{consumer, key};
use steno_common::keymap::{Action, BASE, FN_LAYER, MOUSE_LAYER, Sub, slot_defaults};
use steno_common::keymaps::*;
use steno_common::keytable::{NUM_KEYS, key_index};
use steno_common::mouse::MouseAction;
use steno_common::profile::NUM_SLOTS;

fn all_kinds() -> Vec<Action> {
    vec![
        Action::Transparent,
        Action::NoOp,
        Action::Key(key::A),
        Action::KeyMods(key::C, 0x01),
        Action::Consumer(consumer::MUTE),
        Action::Fn,
        Action::MouseLayer,
        Action::Bootloader,
        Action::ToggleWasd,
        Action::Mouse(MouseAction::WheelUp),
        Action::Mouse(MouseAction::Button(5)),
        Action::Mo(3),
        Action::Tg(4),
        Action::To(0),
        Action::ModTap(key::F, key::LSHIFT),
        Action::TapDance(Sub::Key(key::B), Sub::Mo(3)),
        Action::TapDance(Sub::OneShot(key::LCTRL), Sub::To(5)),
        Action::OneShot(key::RALT),
        Action::Cmd(0xBEEF),
        Action::Profile(3, 0),
        Action::Profile(1, 4),
        Action::Socd(4, 7),
        Action::GameMode,
    ]
}

#[test]
fn defaults_are_the_compile_time_tables_plus_the_slot_defaults() {
    for slot in 0..NUM_SLOTS {
        let mut k = Keymap::default_for_slot(slot);
        // Put the common action back under every slot default (what they do: hands/tests/parity.rs).
        let mut seen = std::collections::HashSet::new();
        for &(layer, id, action) in slot_defaults(slot).iter().flat_map(|g| g.iter()) {
            let i = key_index(id).unwrap();
            let layer = layer as usize;
            assert!(
                seen.insert((layer, i)),
                "slot {slot}: {id} twice on layer {layer}"
            );
            assert_eq!(k.layers[layer][i], action);
            k.layers[layer][i] = match layer {
                0 => BASE[i],
                1 => FN_LAYER[i].unwrap_or(Action::Transparent),
                _ => Action::Transparent,
            };
        }
        for i in 0..NUM_KEYS {
            assert_eq!(k.layers[0][i], BASE[i]);
            if slot == steno_common::profile::RAW_SLOT {
                // raw has one layer: all the others are empty
                for layer in &k.layers[1..] {
                    assert_eq!(layer[i], Action::Transparent);
                }
                continue;
            }
            assert_eq!(k.layers[1][i], FN_LAYER[i].unwrap_or(Action::Transparent));
            assert_eq!(
                k.layers[2][i],
                MOUSE_LAYER[i].unwrap_or(Action::Transparent)
            );
            for layer in &k.layers[3..] {
                assert_eq!(layer[i], Action::Transparent);
            }
        }
        assert_eq!(k.priority, DEFAULT_PRIORITY);
        assert!(
            k.priority[LAYER_FN as usize] > k.priority[LAYER_MOUSE as usize],
            "Fn wins over the mouse layer"
        );
        assert_eq!(
            k.mt.learn,
            slot != 0 && slot != steno_common::profile::RAW_SLOT,
            "no learning in the gaming and raw slots"
        );
        assert!(k.modes.iter().all(|&m| m == KeyMode::Normal));
        assert_eq!(k.validate(), Ok(()));
    }
}

#[test]
fn every_action_kind_round_trips_in_four_bytes() {
    for a in all_kinds() {
        let b = a.encode().unwrap_or_else(|| panic!("{a:?} not storable"));
        assert_eq!(Action::decode(b), Some(a), "{a:?} {b:?}");
        assert_eq!(a.validate(), Ok(()), "{a:?}");
    }
}

#[test]
fn malformed_and_invalid_actions_are_refused() {
    assert_eq!(Action::decode([0xEE, 0, 0, 0]), None, "unknown kind");
    assert_eq!(
        Action::decode([kind::KEY, 4, 1, 0]),
        None,
        "unused byte set"
    );
    assert_eq!(Action::decode([kind::MOUSE, 0x16, 0, 0]), None, "button 6");
    assert_eq!(
        Action::decode([kind::TAP_DANCE, 0, 0, 0xF0]),
        None,
        "unknown tap-dance part"
    );
    for bad in [
        Action::Mo(NUM_LAYERS as u8),
        Action::To(200),
        Action::ModTap(0, key::LSHIFT),
        Action::OneShot(key::A),
        Action::Profile(NUM_SLOTS as u8, 0),
        Action::Profile(0, NUM_LAYERS as u8),
        Action::Socd(4, 4),
        Action::TapDance(Sub::Mo(9), Sub::Key(key::A)),
        Action::TapDance(Sub::KeyMods(key::A, 1), Sub::Key(key::A)),
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
    assert_eq!(
        Action::TapDance(Sub::KeyMods(key::A, 1), Sub::Key(key::A)).encode(),
        None
    );
}

#[test]
fn mod_tap_settings_round_trip_and_validate() {
    let mut s = MtSettings::DEFAULT;
    s.mt.adaptive_timing = true;
    s.mt.double_tap_then_hold = true;
    s.mt.tapping_term_ms = 175;
    s.dance_window_ms = 220;
    s.learn = false;
    s.tap_scans = 16;
    assert_eq!(MtSettings::decode(&s.encode()), Some(s));
    assert_eq!(MtSettings::DEFAULT.validate(), Ok(()));
    for bad in [
        MtSettings {
            mt: keyengine::mt::MtConfig {
                tapping_term_ms: 0,
                ..s.mt
            },
            ..s
        },
        MtSettings {
            mt: keyengine::mt::MtConfig {
                multi_mod_threshold: 1,
                ..s.mt
            },
            ..s
        },
        MtSettings { tap_scans: 0, ..s },
        MtSettings {
            oneshot_timeout_ms: 0,
            ..s
        },
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }
    let mut b = s.encode();
    b[20] = 1;
    assert_eq!(MtSettings::decode(&b), None, "reserved byte");
}

const fn custom() -> KeymapSet {
    let mut set = KeymapSet::defaults();
    let f = key_index("R4C5").unwrap();
    set.slots[1].layers[0][f] = Action::ModTap(key::F, key::LSHIFT);
    set.slots[2].layers[3][0] = Action::Cmd(7);
    set.slots[3].priority[4] = 9;
    set.slots[0].modes[5] = KeyMode::Raw;
    set.slots[0].mt.mt.tapping_term_ms = 150;
    set
}

#[test]
fn page_round_trips_and_rejects_damage() {
    let set = custom();
    let page = set.serialize();
    assert_eq!(page.len(), PAGE_BYTES);
    assert_eq!(KeymapSet::deserialize(&page), Ok(set));
    assert_eq!(
        KeymapSet::deserialize(&[0xFF; PAGE_BYTES]),
        Err(PageError::Erased)
    );
    let mut bad = page;
    bad[100] ^= 1;
    assert_eq!(KeymapSet::deserialize(&bad), Err(PageError::BadCrc));
    let mut bad = page;
    bad[4] = 9;
    assert_eq!(KeymapSet::deserialize(&bad), Err(PageError::BadVersion(9)));
    assert_eq!(
        KeymapSet::deserialize(&page[..100]),
        Err(PageError::TooShort)
    );
}

#[test]
fn saving_one_slot_keeps_the_others_as_stored() {
    let stored = custom();
    let mut live = Keymap::default_for_slot(2);
    live.layers[0][3] = Action::Key(key::Z);
    let saved = KeymapSet::saved(stored.clone(), 2, &live).unwrap();
    assert_eq!(saved.slots[2], live);
    assert_eq!(saved.slots[1], stored.slots[1]);
    live.layers[0][3] = Action::Mo(99);
    assert!(KeymapSet::saved(stored, 2, &live).is_err());
}

#[test]
fn hands_follow_the_key_position() {
    let h = |id: &str| HANDS[key_index(id).unwrap()];
    for id in ["R4C2", "R4C5", "R4C6", "R1C1", "R6C1", "T1", "T2"] {
        assert_eq!(h(id), Hand::Left, "{id}");
    }
    for id in ["R4C7", "R4C10", "R4C11", "R2C13", "R6C13", "T3", "T4"] {
        assert_eq!(h(id), Hand::Right, "{id}");
    }
    assert!(HANDS.iter().all(|&x| x != Hand::Unknown));
}

#[test]
fn page_fits_the_store_with_its_neighbours() {
    let (image, page) = (steno_common::store::IMAGE_BYTES, PAGE_BYTES);
    assert!(image <= 16 * 1024, "{image}");
    assert_eq!(page % 16, 0);
}

/// Re-signs a keymap page after the test changed bytes in it.
fn resign(page: &mut [u8]) {
    let crc = steno_common::crc::crc32(&page[..PAGE_CRC_OFFSET]);
    page[PAGE_CRC_OFFSET..PAGE_LEN].copy_from_slice(&crc.to_le_bytes());
}

#[test]
fn the_keymap_page_version_is_2_and_a_version_2_page_keeps_slot_3() {
    assert_eq!(PAGE_VERSION, 2);
    let mut set = KeymapSet::defaults();
    set.slots[3].layers[0][5] = Action::Key(key::Z);
    let page = set.serialize();
    assert_eq!(u16::from_le_bytes([page[4], page[5]]), 2);
    assert_eq!(KeymapSet::deserialize(&page), Ok(set));
}

#[test]
fn an_old_keymap_page_with_a_practice_slot_loads_and_slot_3_becomes_raw() {
    let f8 = key_index("R1C9").unwrap();
    let fn_key = key_index("R4C1").unwrap();
    let mut set = KeymapSet::defaults();
    // what the firmware before the raw profile saved: F8 was the practice key, Fn+Esc a profile key, slot 3 practice
    set.slots[1].layers[0][f8] = Action::Profile(3, 0);
    set.slots[0].layers[1][fn_key] = Action::Profile(3, 0);
    set.slots[2].layers[0][f8] = Action::Profile(3, 0);
    // a profile key to another slot stays
    set.slots[1].layers[0][f8 + 1] = Action::Profile(2, 0);
    set.slots[3].layers[0][7] = Action::Key(key::Q);
    set.slots[3].layers[3][7] = Action::Key(key::W); // practice had a nav layer
    let mut page = set.serialize();
    page[4..6].copy_from_slice(&PAGE_VERSION_V1.to_le_bytes());
    resign(&mut page);

    let loaded = KeymapSet::deserialize(&page).expect("an old page must not brick the board");
    assert_eq!(
        loaded.slots[3],
        Keymap::default_for_slot(3),
        "slot 3 is raw"
    );
    // no key goes to the old slot 3 any more, which is the raw profile now: they are what the common tables say
    assert_eq!(loaded.slots[1].layers[0][f8], BASE[f8]);
    assert_eq!(loaded.slots[2].layers[0][f8], BASE[f8]);
    assert_eq!(
        loaded.slots[0].layers[1][fn_key],
        FN_LAYER[fn_key].unwrap_or(Action::Transparent)
    );
    assert_eq!(loaded.slots[1].layers[0][f8 + 1], Action::Profile(2, 0));
    // everything else as saved
    for n in 0..3 {
        for l in 0..NUM_LAYERS {
            for k in 0..NUM_KEYS {
                let was = set.slots[n].layers[l][k];
                if !matches!(was, Action::Profile(3, _)) {
                    assert_eq!(
                        loaded.slots[n].layers[l][k], was,
                        "slot {n} layer {l} key {k}"
                    );
                }
            }
        }
    }
    // a page of a version nobody wrote is still refused
    let mut bad = page.to_vec();
    bad[4..6].copy_from_slice(&7u16.to_le_bytes());
    resign(&mut bad);
    assert_eq!(KeymapSet::deserialize(&bad), Err(PageError::BadVersion(7)));
    // and the service boots on it with the raw keymap in slot 3
    let svc = steno_common::service::ProfileService::from_pages(&[0xFF; 64], &page);
    assert_eq!(*svc.keymap(3).unwrap(), Keymap::default_for_slot(3));
}
