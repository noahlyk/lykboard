//! Keymap and Fn layer sanity against the locked layout, and NKRO report construction.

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

use steno_common::hid::{BootReport, NkroReport, key};
use steno_common::keymap::*;
use steno_common::keymaps::Keymap;
use steno_common::keytable::*;
use steno_common::knob::codes;

#[test]
fn every_binding_matches_the_layout_legends() {
    for i in 0..NUM_KEYS {
        let (base_legend, fn_legend) = KEY_LEGENDS[i];
        assert_eq!(
            legend(BASE[i]),
            base_legend,
            "base legend of {}",
            KEY_IDS[i]
        );
        match FN_LAYER[i] {
            Some(a) => assert_eq!(legend(a), fn_legend, "Fn legend of {}", KEY_IDS[i]),
            // The layout prints "Fn" on the Fn key in the Fn view; it has no Fn-layer binding of its own.
            None if BASE[i] == Action::Fn => assert_eq!(fn_legend, "Fn"),
            None => assert_eq!(
                fn_legend, "",
                "{} has an Fn legend but no Fn binding",
                KEY_IDS[i]
            ),
        }
    }
}

#[test]
fn legends_also_match_the_layout_page_source() {
    // layout.json is generated from layout/layout.html; check a few Fn bindings straight in the HTML too, so a
    // stale layout.json cannot hide a change on the page.
    let html = util::read(util::repo_file("layout/layout.html"));
    for needle in [
        "[7,'H','','\\u2190']",
        "[10,'L','','\\u2192']",
        "[6,'B','','Boot']",
        "[13,'\\\\','|','Lock']",
        "[2,'1','!','F13']",
        "[13,'=','+','F24']",
        "[7,'Y','','Home']",
        "[11,'P','','Ins']",
        "[2,'A','','Super']",
        "[5,'F','','Shift']",
        "[11,';',':','Super']",
        "[2,'Q','','Rew']",
        "[7,'N','','Back']",
        "[10,'.','>','Search']",
        "[13,']','}','Zoom+']",
        "[5,'V','','Tasks']",
    ] {
        assert!(
            html.contains(needle),
            "layout.html no longer contains {needle}"
        );
    }
    assert!(html.contains("var LP = ['Ctrl','Super','Alt'], RP = ['Ctrl','Fn','Alt'];"));
}

#[test]
fn no_duplicate_base_bindings() {
    for i in 0..NUM_KEYS {
        for j in 0..i {
            assert_ne!(
                BASE[i], BASE[j],
                "{} and {} do the same thing",
                KEY_IDS[i], KEY_IDS[j]
            );
        }
    }
}

/// Modifier usages (0xE0..=0xE7). The only Fn-layer actions allowed to repeat a base key.
fn is_modifier(a: Action) -> bool {
    matches!(a, Action::Key(u) if (key::LCTRL..=key::RGUI).contains(&u))
}

#[test]
fn fn_layer_only_holds_things_with_no_other_key() {
    for i in 0..NUM_KEYS {
        if let Some(a) = FN_LAYER[i] {
            // Modifiers are the one deliberate exception (A S D F and ; on the Fn layer, see keymap.rs).
            assert!(
                is_modifier(a) || !BASE.contains(&a),
                "Fn+{} duplicates a base key ({:?})",
                KEY_IDS[i],
                a
            );
            assert_ne!(a, Action::Fn, "Fn layer cannot hold Fn");
            assert!(
                !FN_LAYER[..i].contains(&Some(a)),
                "Fn layer binds {:?} twice",
                a
            );
        }
    }
}

#[test]
fn exactly_one_fn_key_and_one_bootloader_key() {
    let fns: Vec<_> = (0..NUM_KEYS).filter(|&i| BASE[i] == Action::Fn).collect();
    assert_eq!(fns.len(), 1);
    assert_eq!(KEY_IDS[fns[0]], "R6C11");
    assert_eq!(
        FN_LAYER[fns[0]], None,
        "Fn is a plain key with no layer binding (no tap function)"
    );
    let boots: Vec<_> = (0..NUM_KEYS)
        .filter(|&i| FN_LAYER[i] == Some(Action::Bootloader))
        .collect();
    assert_eq!(
        boots.iter().map(|&i| KEY_IDS[i]).collect::<Vec<_>>(),
        ["R5C6"]
    );
    assert!(!BASE.contains(&Action::Bootloader));
}

#[test]
fn fn_layer_size_and_arrows() {
    let n = FN_LAYER.iter().filter(|a| a.is_some()).count();
    // 12 media/system on the F row + 12 F13-F24 + 5 transport (Q to T) + Home/End/Ins + 2 zoom ([ ]) + 4 modifiers (A S D F)
    // + ; Super + 4 arrows + Lock + 4 apps (Z to V) + Boot + 5 browser toolbar (N M , . /) + Wasd toggle on G
    // + Tab (the mouse layer key sits on Tab, Tab moves to the Fn layer) + Caps Lock on Esc + the Application key on PgUp
    assert_eq!(
        n,
        12 + 12 + 5 + 3 + 2 + 4 + 1 + 4 + 1 + 4 + 1 + 5 + 1 + 1 + 1 + 1
    );
    let arrows = [
        ("R4C7", key::LEFT),
        ("R4C8", key::DOWN),
        ("R4C9", key::UP),
        ("R4C10", key::RIGHT),
    ];
    for (id, usage) in arrows {
        assert_eq!(FN_LAYER[key_index(id).unwrap()], Some(Action::Key(usage)));
    }
}

#[test]
fn fn_layer_groups_follow_the_layout() {
    use steno_common::hid::consumer as c;
    let at = |id: &str| FN_LAYER[key_index(id).unwrap()];
    // Media and system stay on the F row, in clusters: Mute Vol- Vol+ | Prev Play Next | Br- Br+.
    // volume and brightness are the analog knobs (`knob`), the rest plain consumer keys
    let media = [
        Action::Consumer(c::MUTE),
        Action::Knob(codes::VOL_DOWN),
        Action::Knob(codes::VOL_UP),
        Action::Consumer(c::PREV_TRACK),
        Action::Consumer(c::PLAY_PAUSE),
        Action::Consumer(c::NEXT_TRACK),
        Action::Knob(codes::BRI_DOWN),
        Action::Knob(codes::BRI_UP),
    ];
    for (i, a) in media.into_iter().enumerate() {
        assert_eq!(at(&format!("R1C{}", i + 2)), Some(a), "F row key {}", i + 1);
    }
    // F13..F24 on the number row, in order.
    for i in 0..12 {
        assert_eq!(
            at(&format!("R2C{}", i + 2)),
            Some(Action::Key(key::F13 + i as u8))
        );
    }
    // Navigation: Home above Left, End above Right, arrows in Vim order on H J K L.
    assert_eq!(at("R3C7"), Some(Action::Key(key::HOME)));
    assert_eq!(at("R4C7"), Some(Action::Key(key::LEFT)));
    assert_eq!(at("R3C10"), Some(Action::Key(key::END)));
    assert_eq!(at("R4C10"), Some(Action::Key(key::RIGHT)));
    // Browser toolbar directly under the arrows, in toolbar order (Back Forward Reload Search), Web under the slash.
    assert_eq!(at("R5C7"), Some(Action::Consumer(c::AC_BACK)));
    assert_eq!(at("R5C8"), Some(Action::Consumer(c::AC_FORWARD)));
    assert_eq!(at("R5C9"), Some(Action::Consumer(c::AC_REFRESH)));
    assert_eq!(at("R5C10"), Some(Action::Consumer(c::AC_SEARCH)));
    assert_eq!(at("R5C11"), Some(Action::Consumer(c::AC_HOME)));
    // Zoom out and in on the adjacent brackets, out first.
    assert_eq!(at("R3C12"), Some(Action::Consumer(c::AC_ZOOM_OUT)));
    assert_eq!(at("R3C13"), Some(Action::Consumer(c::AC_ZOOM_IN)));
    // Transport on the left top row Q to T: Rewind Stop Fast-forward Eject Record.
    let transport = [c::REWIND, c::STOP, c::FAST_FORWARD, c::EJECT, c::RECORD];
    for (i, u) in transport.into_iter().enumerate() {
        assert_eq!(
            at(&format!("R3C{}", i + 2)),
            Some(Action::Consumer(u)),
            "transport key {}",
            i + 1
        );
    }
    // Apps on the left bottom row Z to V.
    assert_eq!(at("R5C2"), Some(Action::Consumer(c::AL_EMAIL)));
    assert_eq!(at("R5C3"), Some(Action::Consumer(c::AL_FILE_BROWSER)));
    assert_eq!(at("R5C4"), Some(Action::Consumer(c::AL_CALCULATOR)));
    assert_eq!(at("R5C5"), Some(Action::Consumer(c::AL_TASK_MANAGER)));
    // Analog WASD on/off: Fn + G, a latched action (it fires at key-down).
    assert_eq!(at("R4C6"), Some(Action::ToggleWasd));
    // Tab sits on the mouse layer key, so Tab itself is Fn + Tab.
    assert_eq!(at("R3C1"), Some(Action::Key(key::TAB)));
    // Fn+Esc is Caps Lock, Fn+top-right is F12 (it was the Application key, now Fn+PgUp)
    assert_eq!(at("R4C1"), Some(Action::Key(key::CAPS_LOCK)));
    assert_eq!(at("R1C13"), Some(Action::Key(key::F12)));
    assert_eq!(at("R5C13"), Some(Action::Key(key::APPLICATION)));
    // Left transparent on purpose so combinations still work under Fn.
    for id in [
        "R1C1", "R2C1", "R3C8", "R3C9", "R4C12", "T1", "T2", "T3", "T4",
    ] {
        assert_eq!(at(id), None, "{id} should stay transparent");
    }
}

#[test]
fn every_modifier_is_reachable_from_both_hands_under_fn() {
    // Left hand: the home row A S D F in the keymux order, plus the physical left modifiers (transparent under Fn).
    let left = [
        ("R4C2", key::LGUI),
        ("R4C3", key::LALT),
        ("R4C4", key::LCTRL),
        ("R4C5", key::LSHIFT),
        ("R6C1", key::LCTRL),
        ("R6C2", key::LGUI),
        ("R6C3", key::LALT),
        ("R5C1", key::LSHIFT),
    ];
    // Right hand: ; is Super, the physical Right Shift, Right Ctrl and Right Alt stay where they are.
    let right = [
        ("R4C11", key::RGUI),
        ("R5C12", key::RSHIFT),
        ("R6C12", key::RCTRL),
        ("R6C10", key::RALT),
    ];
    for (id, usage) in left.into_iter().chain(right) {
        assert_eq!(
            resolve(key_index(id).unwrap(), true),
            Action::Key(usage),
            "{id} under Fn"
        );
    }
    // Each hand can reach all four kinds (Ctrl, Alt, Shift, Super).
    let kinds = |ids: &[(&str, u8)]| {
        let mut m = [false; 4];
        for &(_, u) in ids {
            match u {
                key::LCTRL | key::RCTRL => m[0] = true,
                key::LALT | key::RALT => m[1] = true,
                key::LSHIFT | key::RSHIFT => m[2] = true,
                key::LGUI | key::RGUI => m[3] = true,
                _ => {}
            }
        }
        m
    };
    assert_eq!(kinds(&left), [true; 4]);
    assert_eq!(kinds(&right), [true; 4]);
}

#[test]
fn fn_home_row_modifiers_are_plain_modifiers_not_dual_role() {
    let f = key_index("R6C11").unwrap();
    let a = key_index("R4C2").unwrap();
    let h = key_index("R4C7").unwrap();
    let mut kb = Keyboard::new();
    kb.press(f);
    kb.press(a); // Fn + A = Super, and never the letter A
    kb.press(h); // Fn + H = Left: Super+Left
    let r = kb.reports().keyboard;
    assert!(r.contains(key::LGUI) && r.contains(key::LEFT));
    assert!(!r.contains(key::A) && !r.contains(key::H));
    // Tapping A under Fn and releasing it sends nothing else: no tap role at all.
    kb.release(a);
    kb.release(h);
    kb.release(f);
    assert_eq!(kb.reports().keyboard, NkroReport::default());
    // Without Fn, A is just the letter.
    kb.press(a);
    assert!(kb.reports().keyboard.contains(key::A) && !kb.reports().keyboard.contains(key::LGUI));
}

#[test]
fn any_modifier_combination_with_a_misc_key_under_fn() {
    // Ctrl+Shift+Alt+Super (D F S A) held with the Fn layer's F13 (R2C2) and Back (N, R5C7, consumer).
    let ids = ["R6C11", "R4C4", "R4C5", "R4C3", "R4C2", "R2C2", "R5C7"];
    let mut kb = Keyboard::new();
    for id in ids {
        kb.press(key_index(id).unwrap());
    }
    let r = kb.reports();
    for m in [key::LCTRL, key::LSHIFT, key::LALT, key::LGUI, key::F13] {
        assert!(r.keyboard.contains(m), "usage {m:#x} missing");
    }
    assert_eq!(r.consumer.usage(), steno_common::hid::consumer::AC_BACK);
}

#[test]
fn transparent_fn_layer() {
    // Esc, Caps, Space, Enter, Del and Bksp stay transparent so Fn + modifiers + them still work. Tab is Fn + Tab
    // (the mouse layer key took its base place), so Fn + Alt + Tab is Alt+Tab with one more finger.
    let tab = key_index("R3C1").unwrap();
    assert_eq!(resolve(tab, true), Action::Key(key::TAB));
    assert_eq!(resolve(tab, false), Action::MouseLayer);
    let h = key_index("R4C7").unwrap();
    assert_eq!(resolve(h, false), Action::Key(key::H));
    assert_eq!(resolve(h, true), Action::Key(key::LEFT));
    let lshift = key_index("R5C1").unwrap();
    assert_eq!(
        resolve(lshift, true),
        Action::Key(key::LSHIFT),
        "modifiers work under Fn"
    );
}

#[test]
fn action_latched_at_press() {
    let f = key_index("R6C11").unwrap();
    let h = key_index("R4C7").unwrap();
    let mut kb = Keyboard::new();
    kb.press(f);
    kb.press(h);
    assert!(kb.reports().keyboard.contains(key::LEFT));
    kb.release(f); // Fn up first: H must keep sending Left until it is released
    let r = kb.reports().keyboard;
    assert!(r.contains(key::LEFT) && !r.contains(key::H));
    kb.release(h);
    assert_eq!(kb.reports().keyboard, NkroReport::default());
    // and the other way round: H first, then Fn, stays H
    kb.press(h);
    kb.press(f);
    assert!(kb.reports().keyboard.contains(key::H));
}

#[test]
fn shift_ctrl_on_top_of_fn_arrows() {
    let ids = ["R6C11", "R5C1", "R6C1", "R4C10"];
    let mut kb = Keyboard::new();
    for id in ids {
        kb.press(key_index(id).unwrap());
    }
    let r = kb.reports().keyboard;
    assert!(r.contains(key::RIGHT) && r.contains(key::LSHIFT) && r.contains(key::LCTRL));
    assert!(!r.contains(key::L));
}

#[test]
fn all_76_keys_at_once_nkro() {
    // The common tables: the slots have profile keys, home-row mods and layer keys.
    let map = Keymap::plain();
    let mut kb = Keyboard::new();
    // The mouse layer key goes down last: pressed first it would turn the right-hand keys into mouse keys.
    let layer = key_index("R3C1").unwrap();
    for i in (0..NUM_KEYS).filter(|&i| i != layer) {
        kb.press_in(&map, i);
    }
    kb.press_in(&map, layer);
    let r = kb.reports().keyboard;
    let mut expected = 0;
    for a in BASE {
        if let Action::Key(u) = a {
            assert!(r.contains(u), "usage {u:#x} missing");
            expected += 1;
        }
    }
    assert_eq!(
        expected,
        NUM_KEYS - 4,
        "every key but Fn, the mouse layer key and the two profile keys (top left, top right) sends a keyboard usage"
    );
    // Fn is down by then, and Fn + the layer key is Tab: that is the one usage beyond the base layer's.
    assert!(r.contains(key::TAB));
    assert_eq!(r.usages().count(), expected + 1);
    assert_eq!(
        r.modifiers(),
        0b0111_1111,
        "both Ctrl, Shift and Alt, left Super, no right Super"
    );
    // the boot report cannot carry 69 keys: ErrorRollOver, modifiers intact
    let b = r.to_boot();
    assert_eq!(b.0[0], r.modifiers());
    assert_eq!(&b.0[2..], &[key::ERROR_ROLLOVER; 6]);
}

#[test]
fn press_order_does_not_matter_for_the_report() {
    let mut rng = util::Rng::new(7);
    for _ in 0..200 {
        let mut keys: Vec<usize> = (0..NUM_KEYS).filter(|_| rng.bool()).collect();
        let mut a = Keyboard::new();
        for &k in &keys {
            a.press(k);
        }
        keys.reverse();
        let mut b = Keyboard::new();
        // Fn and the mouse layer key change what later keys latch, so compare only when neither is among them.
        if keys.contains(&key_index("R6C11").unwrap()) || keys.contains(&key_index("R3C1").unwrap())
        {
            continue;
        }
        for &k in &keys {
            b.press(k);
        }
        assert_eq!(a.reports(), b.reports());
    }
}

#[test]
fn consumer_and_bootloader_reports() {
    let f = key_index("R6C11").unwrap();
    let mut kb = Keyboard::new();
    kb.press(f);
    kb.press(key_index("R1C2").unwrap()); // Fn+F1 = Mute
    let r = kb.reports();
    assert_eq!(r.consumer.usage(), steno_common::hid::consumer::MUTE);
    assert_eq!(r.keyboard.usages().count(), 0, "Fn itself sends nothing");
    assert!(!r.bootloader);
    kb.press(key_index("R5C6").unwrap()); // Fn+B
    assert!(kb.reports().bootloader);
    kb.release_all();
    assert_eq!(kb.reports(), Reports::default());
}

#[test]
fn six_keys_fit_the_boot_report() {
    let mut kb = Keyboard::new();
    for id in ["R4C2", "R4C3", "R4C4", "R4C5", "R4C6", "R5C1"] {
        kb.press(key_index(id).unwrap());
    }
    let b: BootReport = kb.reports().keyboard.to_boot();
    assert_eq!(b.0, [0x02, 0, key::A, key::D, key::F, key::G, key::S, 0]);
}

// ---- mouse layer ----

use steno_common::mouse::{MouseAction, MouseInput};
use steno_common::settings::{MOUSE_MAX_SPEED, MOUSE_MIN_SPEED, TRAVEL_FULL};

const fn idx(id: &str) -> usize {
    key_index(id).unwrap()
}

const MOUSE_KEY: &str = "R3C1";

#[test]
fn mouse_layer_is_on_only_while_the_layer_key_is_down() {
    let mut kb = Keyboard::new();
    assert!(!kb.mouse_layer());
    kb.press(idx("R4C7"));
    assert!(
        kb.reports().keyboard.usages().any(|u| u == key::H),
        "H types H without the layer key"
    );
    assert!(!kb.mouse_active());
    kb.release(idx("R4C7"));

    kb.press(idx(MOUSE_KEY));
    assert!(kb.mouse_layer());
    assert_eq!(
        kb.reports(),
        Reports::default(),
        "the layer key sends nothing"
    );
    kb.press(idx("R4C7"));
    assert!(kb.mouse_active());
    assert_eq!(
        kb.reports().keyboard.usages().count(),
        0,
        "a mouse key sends no keyboard usage"
    );
    kb.release(idx("R4C7"));
    kb.release(idx(MOUSE_KEY));
    assert!(!kb.mouse_layer() && !kb.mouse_active());
    kb.press(idx("R4C7"));
    assert!(kb.reports().keyboard.usages().any(|u| u == key::H));
}

#[test]
fn a_mouse_key_outlives_the_layer_key_and_keeps_its_depth_speed() {
    // the layer is decided at key-down: let go of Tab while L is still moving the pointer, and L keeps moving it
    let mut kb = Keyboard::new();
    let mut scaled = [0u16; NUM_KEYS];
    kb.press(idx(MOUSE_KEY));
    kb.press(idx("R4C10")); // L = pointer right
    kb.release(idx(MOUSE_KEY));
    assert!(!kb.mouse_layer());
    assert!(kb.mouse_active(), "still a mouse key");
    assert_eq!(kb.reports().keyboard.usages().count(), 0, "no stray L");
    scaled[idx("R4C10")] = 300;
    let slow = kb.mouse_input(&scaled).x;
    scaled[idx("R4C10")] = TRAVEL_FULL;
    let fast = kb.mouse_input(&scaled).x;
    assert!(
        slow < fast && fast == MOUSE_MAX_SPEED as i32,
        "depth still sets the speed: {slow} {fast}"
    );
    // a second press of L with the layer key up is an ordinary L
    kb.release(idx("R4C10"));
    assert!(!kb.mouse_active());
    kb.press(idx("R4C10"));
    assert!(kb.reports().keyboard.usages().any(|u| u == key::L));
}

#[test]
fn a_key_already_down_keeps_its_action_when_the_layer_key_goes_down() {
    let mut kb = Keyboard::new();
    kb.press(idx("R4C7")); // H, typing
    kb.press(idx(MOUSE_KEY));
    assert!(!kb.mouse_active());
    assert!(
        kb.reports().keyboard.usages().any(|u| u == key::H),
        "H stays H"
    );
    kb.release(idx(MOUSE_KEY));
    kb.release(idx("R4C7"));
    assert_eq!(kb.reports(), Reports::default());
}

#[test]
fn pressing_the_layer_key_again_without_a_release_changes_nothing() {
    let mut kb = Keyboard::new();
    kb.press(idx(MOUSE_KEY));
    kb.press(idx(MOUSE_KEY));
    assert!(kb.mouse_layer());
    kb.release(idx(MOUSE_KEY));
    assert!(!kb.mouse_layer());
}

#[test]
fn mouse_layer_bindings() {
    let at = |id: &str| MOUSE_LAYER[idx(id)];
    let m = |a| Some(Action::Mouse(a));
    assert_eq!(at("R4C7"), m(MouseAction::Left));
    assert_eq!(at("R4C8"), m(MouseAction::Down));
    assert_eq!(at("R4C9"), m(MouseAction::Up));
    assert_eq!(at("R4C10"), m(MouseAction::Right));
    assert_eq!(at("R3C8"), m(MouseAction::WheelDown));
    assert_eq!(at("R3C9"), m(MouseAction::WheelUp));
    assert_eq!(at("R4C5"), m(MouseAction::Button(1)));
    assert_eq!(at("R4C4"), m(MouseAction::Button(2)));
    assert_eq!(at("R4C3"), m(MouseAction::Button(3)));
    assert_eq!(MOUSE_LAYER.iter().filter(|a| a.is_some()).count(), 13);
    // Never the Fn key, a thumb key or a physical modifier: the layer can always be left and chords still work.
    for (i, a) in MOUSE_LAYER.iter().enumerate() {
        if a.is_some() {
            assert!(
                matches!(BASE[i], Action::Key(u) if !key::is_modifier(u)),
                "key {}",
                KEY_IDS[i]
            );
            assert!(!KEY_IDS[i].starts_with('T'));
        }
    }
    // The base layer and the Fn layer reach no mouse action on their own.
    assert!(!BASE.iter().any(|a| matches!(a, Action::Mouse(_))));
    assert_eq!(BASE[idx(MOUSE_KEY)], Action::MouseLayer);
    assert_eq!(BASE.iter().filter(|a| **a == Action::MouseLayer).count(), 1);
    assert!(!FN_LAYER.iter().any(|a| matches!(a, Some(Action::Mouse(_)))));
}

#[test]
fn fn_layer_wins_over_the_mouse_layer() {
    let mut kb = Keyboard::new();
    kb.press(idx(MOUSE_KEY));
    kb.press(idx("R6C11"));
    kb.press(idx("R4C7")); // Fn + H = Left arrow, also in mouse mode
    assert!(kb.reports().keyboard.usages().any(|u| u == key::LEFT));
    assert!(!kb.mouse_active());
    assert_eq!(
        resolve_layers(idx("R4C7"), false, true),
        Action::Mouse(MouseAction::Left)
    );
    assert_eq!(
        resolve_layers(idx("R4C7"), true, true),
        Action::Key(key::LEFT)
    );
    assert_eq!(
        resolve_layers(idx("R4C7"), false, false),
        Action::Key(key::H)
    );
    assert_eq!(
        resolve_layers(idx("R2C2"), false, true),
        Action::Key(key::N1),
        "transparent"
    );
}

#[test]
fn mouse_input_follows_each_keys_depth() {
    let mut kb = Keyboard::new();
    kb.press(idx(MOUSE_KEY));
    let mut scaled = [0u16; NUM_KEYS];
    kb.press(idx("R4C10")); // right
    kb.press(idx("R4C9")); // up
    kb.press(idx("R4C5")); // left button
    scaled[idx("R4C10")] = TRAVEL_FULL;
    scaled[idx("R4C9")] = 0;
    let i = kb.mouse_input(&scaled);
    assert_eq!(
        i,
        MouseInput {
            buttons: 1,
            x: MOUSE_MAX_SPEED as i32,
            y: -(MOUSE_MIN_SPEED as i32),
            wheel: 0,
            pan: 0
        }
    );
    kb.release(idx("R4C10"));
    kb.release(idx("R4C9"));
    assert!(kb.mouse_active(), "the button is still down");
    assert_eq!(
        kb.mouse_input(&scaled),
        MouseInput {
            buttons: 1,
            ..MouseInput::default()
        }
    );
    kb.release_all();
    assert!(!kb.mouse_active());
}

#[test]
fn a_mouse_key_held_while_the_layer_is_switched_off_stays_a_mouse_key_until_it_is_up() {
    let mut kb = Keyboard::new();
    kb.press(idx(MOUSE_KEY));
    kb.press(idx("R4C5"));
    kb.press(idx(MOUSE_KEY));
    assert!(kb.mouse_active());
    assert_eq!(kb.reports().keyboard.usages().count(), 0, "no stray F");
    kb.release(idx("R4C5"));
    assert!(!kb.mouse_active());
}
