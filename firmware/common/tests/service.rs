//! The device side of the profile commands, driven through the wire format: an example session, error answers, and
//! the rule that only `SaveProfile` writes flash.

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

use steno_common::keytable::NUM_KEYS;
use steno_common::profile::{self, *};
use steno_common::protocol::*;
use steno_common::service::{Handled, ProfileService};
use steno_common::socd::{MAX_SOCD_PAIRS, SocdMode, SocdPair};

/// A fake board: the service plus a flash page, going through the real wire encoding both ways.
struct Board {
    svc: ProfileService,
    flash: [u8; PAGE_BYTES],
    erases: usize,
    fail_writes: bool,
}

impl Board {
    fn new(flash: &[u8; PAGE_BYTES]) -> Self {
        Self {
            svc: ProfileService::from_page(flash),
            flash: *flash,
            erases: 0,
            fail_writes: false,
        }
    }

    fn blank() -> Self {
        Self::new(&[0xFF; PAGE_BYTES])
    }

    /// One report in, one report out, as the vendor HID task does it.
    fn call(&mut self, raw: &[u8]) -> Response {
        let req = match Request::decode_checked(raw) {
            Ok(r) => r,
            Err(status) => {
                return Response::Ack {
                    cmd: raw.first().copied().unwrap_or(0),
                    status,
                    detail: 0,
                };
            }
        };
        let resp = match self.svc.handle(&req) {
            Handled::Reply(r) => r,
            Handled::NotProfile => panic!("not a profile command: {req:?}"),
            Handled::Save { slot } => {
                let base = ProfileSet::deserialize(&self.flash).ok();
                match self.svc.plan_save(slot, base) {
                    Err(r) => r,
                    Ok(set) => {
                        if self.fail_writes {
                            ProfileService::flash_error()
                        } else {
                            self.erases += 1;
                            self.flash = set.serialize();
                            self.svc.commit_save(&set)
                        }
                    }
                }
            }
        };
        // answer goes through the wire too
        Response::decode(raw[0], &resp.encode()).expect("response decodes")
    }

    fn req(&mut self, r: Request) -> Response {
        self.call(&r.encode())
    }
}

const fn ok(cmd: u8, detail: u16) -> Response {
    Response::Ack {
        cmd,
        status: Status::Ok,
        detail,
    }
}

const fn err(cmd: u8, status: Status, detail: u16) -> Response {
    Response::Ack {
        cmd,
        status,
        detail,
    }
}

fn info(b: &mut Board) -> ProfileInfo {
    match b.req(Request::ProfileInfo) {
        Response::ProfileInfo(i) => i,
        r => panic!("{r:?}"),
    }
}

fn key_params(b: &mut Board, slot: u8, key: usize) -> KeyParams {
    let first = (key / KEYS_PER_PROFILE_READ * KEYS_PER_PROFILE_READ) as u8;
    match b.req(Request::GetProfile { slot, first }) {
        Response::ProfileKeys { keys, count, .. } => {
            assert!(key - first as usize <= count as usize);
            keys[key - first as usize]
        }
        r => panic!("{r:?}"),
    }
}

#[test]
fn info_reports_version_slots_and_active() {
    let mut b = Board::blank();
    let i = info(&mut b);
    assert_eq!(i.protocol, PROTOCOL_VERSION);
    assert_eq!(i.slots as usize, NUM_SLOTS);
    assert_eq!(i.active as usize, DEFAULT_BOOT_SLOT, "typing");
    assert_eq!(i.boot, i.active);
    assert_eq!(i.num_keys as usize, NUM_KEYS);
    assert_eq!(i.max_pairs as usize, MAX_SOCD_PAIRS);
    assert_eq!(
        profile::page_error_text(i.page_error),
        profile::page_error_text(2),
        "erased"
    );
}

#[test]
fn example_session() {
    let mut b = Board::blank();
    // switch to gaming; reported at once, running from the next scan
    assert_eq!(
        b.req(Request::ActivateProfile {
            slot: 0,
            focus: false
        }),
        ok(cmd::ACTIVATE_PROFILE, 0)
    );
    assert_eq!(info(&mut b).active, 0);
    // 12 keys get a deeper actuation point and a higher release point
    let keys: Vec<usize> = (10..22).collect();
    let r = b.req(Request::SetKeyParams {
        slot: 0,
        mask: field::ACTUATION | field::RELEASE_POINT,
        target: Target::keys(&keys),
        params: KeyParams {
            actuation: 300,
            release_point: 250,
            ..KeyParams::gaming()
        },
    });
    assert_eq!(r, ok(cmd::SET_KEY_PARAMS, 12));
    assert_eq!(key_params(&mut b, 0, 10).actuation, 300);
    assert_eq!(key_params(&mut b, 0, 21).release_point, 250);
    assert_eq!(key_params(&mut b, 0, 22).actuation, 120, "untouched");
    assert_eq!(
        key_params(&mut b, 0, 10).rt_press,
        40,
        "unmasked field kept"
    );
    // SOCD on a pair
    let cfg = SocdPair {
        key_a: 30,
        key_b: 31,
        mode: SocdMode::LastInputWins,
        hysteresis: 0,
    };
    assert_eq!(
        b.req(Request::SetSocd {
            slot: 0,
            pair: 1,
            cfg
        }),
        ok(cmd::SET_SOCD, 0)
    );
    assert_eq!(
        b.req(Request::GetSocd { slot: 0, pair: 1 }),
        Response::Socd {
            slot: 0,
            pair: 1,
            cfg
        }
    );
    assert_eq!(b.erases, 0, "nothing above wrote flash");
    assert!(ProfileSet::deserialize(&b.flash).is_err());
    // save gaming by name: flash written once, boots into slot 0
    assert_eq!(b.req(Request::SaveGamingBoot), ok(cmd::SAVE_PROFILE, 0));
    assert_eq!(b.erases, 1);
    let i = info(&mut b);
    assert_eq!((i.active, i.boot, i.page_error), (0, 0, 0));
    // power cycle
    let mut b2 = Board::new(&b.flash);
    let i = info(&mut b2);
    assert_eq!((i.active, i.boot, i.page_error), (0, 0, 0));
    assert_eq!(key_params(&mut b2, 0, 10).actuation, 300);
    assert_eq!(
        b2.req(Request::GetSocd { slot: 0, pair: 1 }),
        Response::Socd {
            slot: 0,
            pair: 1,
            cfg
        }
    );
    // defaults on slot 0 are RAM only: the saved page still has the edit
    assert_eq!(
        b2.req(Request::LoadDefaults { slot: 0 }),
        ok(cmd::LOAD_DEFAULTS, 0)
    );
    assert_eq!(key_params(&mut b2, 0, 10).actuation, 120);
    assert_eq!(b2.erases, 0);
    assert_eq!(
        ProfileSet::deserialize(&b2.flash).unwrap().slots[0].keys[10].actuation,
        300
    );
}

#[test]
fn save_keeps_other_slots_as_stored_not_as_edited() {
    let mut b = Board::blank();
    // edit slot 2 live but only save slot 3
    let p = KeyParams {
        actuation: 700,
        release_point: 650,
        ..KeyParams::steno()
    };
    let mask = field::ACTUATION | field::RELEASE_POINT;
    b.req(Request::SetKeyParams {
        slot: 2,
        mask,
        target: Target::all(),
        params: p,
    });
    b.req(Request::SetKeyParams {
        slot: 3,
        mask,
        target: Target::all(),
        params: p,
    });
    b.req(Request::SaveProfile { slot: 3 });
    let page = ProfileSet::deserialize(&b.flash).unwrap();
    assert_eq!(page.slots[3].keys[0].actuation, 700);
    assert_eq!(
        page.slots[2],
        Profile::default_for_slot(2),
        "slot 2 not saved"
    );
    assert_eq!(
        page.boot_slot as usize, DEFAULT_BOOT_SLOT,
        "the active slot"
    );
}

#[test]
fn errors_come_back_as_status_codes() {
    let mut b = Board::blank();
    // out of range slot / key / pair never reach the service: the decoder answers
    let mut raw = Request::ActivateProfile {
        slot: 0,
        focus: false,
    }
    .encode();
    raw[1] = 9;
    assert_eq!(b.call(&raw), err(cmd::ACTIVATE_PROFILE, Status::BadSlot, 0));
    assert_eq!(b.call(&[0x99]), err(0x99, Status::UnknownCommand, 0));
    assert_eq!(
        b.call(&[cmd::SET_SOCD, 0]),
        err(cmd::SET_SOCD, Status::BadArgument, 0)
    );

    // values that parse but do not validate come back from the engine
    let bad = KeyParams {
        actuation: 5000,
        ..KeyParams::typing()
    };
    let r = b.req(Request::SetKeyParams {
        slot: 1,
        mask: field::ACTUATION,
        target: Target::keys(&[3, 4]),
        params: bad,
    });
    assert_eq!(r, err(cmd::SET_KEY_PARAMS, Status::BadParams, 3));
    assert_eq!(
        key_params(&mut b, 1, 3),
        KeyParams::typing(),
        "nothing applied"
    );
    let same = SocdPair {
        key_a: 5,
        key_b: 5,
        mode: SocdMode::Neutral,
        hysteresis: 0,
    };
    assert_eq!(
        b.req(Request::SetSocd {
            slot: 1,
            pair: 0,
            cfg: same
        }),
        err(cmd::SET_SOCD, Status::BadSocd, 0)
    );
    b.req(Request::SetSocd {
        slot: 1,
        pair: 0,
        cfg: SocdPair {
            key_a: 5,
            key_b: 6,
            ..same
        },
    });
    assert_eq!(
        b.req(Request::SetSocd {
            slot: 1,
            pair: 1,
            cfg: SocdPair {
                key_a: 6,
                key_b: 7,
                ..same
            }
        }),
        err(cmd::SET_SOCD, Status::BadSocd, 0),
        "key 6 already in an active pair"
    );
    assert_eq!(
        b.req(Request::SetSocd {
            slot: 1,
            pair: 1,
            cfg: SocdPair {
                key_a: 7,
                key_b: 8,
                hysteresis: 1001,
                mode: SocdMode::DepthWins
            }
        }),
        err(cmd::SET_SOCD, Status::BadSocd, 0)
    );
    assert_eq!(b.erases, 0);
}

#[test]
fn a_failed_flash_write_is_reported_and_changes_nothing_stored() {
    let mut b = Board::blank();
    b.fail_writes = true;
    assert_eq!(
        b.req(Request::SaveProfile { slot: 1 }),
        err(cmd::SAVE_PROFILE, Status::FlashError, 0)
    );
    let i = info(&mut b);
    assert_eq!(
        profile::page_error_text(i.page_error),
        profile::page_error_text(2),
        "still no page"
    );
}

#[test]
fn a_corrupt_page_boots_the_typing_defaults() {
    let mut b = Board::blank();
    b.req(Request::ActivateProfile {
        slot: 2,
        focus: false,
    });
    b.req(Request::SaveProfile { slot: 2 });
    let mut flash = b.flash;
    assert_eq!(info(&mut Board::new(&flash)).boot, 2);
    flash[40] ^= 0xFF;
    let mut c = Board::new(&flash);
    let i = info(&mut c);
    assert_eq!(i.active as usize, DEFAULT_BOOT_SLOT);
    assert_ne!(i.page_error, 0);
    assert_eq!(key_params(&mut c, 2, 0), KeyParams::steno());
}

#[test]
fn get_profile_pages_cover_every_key() {
    let mut b = Board::blank();
    b.req(Request::SetKeyParams {
        slot: 1,
        mask: field::TOP_DEADZONE,
        target: Target::keys(&[NUM_KEYS - 1, 0]),
        params: KeyParams {
            top_deadzone: 17,
            ..KeyParams::typing()
        },
    });
    let mut seen = 0;
    let mut first = 0;
    while first < NUM_KEYS {
        match b.req(Request::GetProfile {
            slot: 1,
            first: first as u8,
        }) {
            Response::ProfileKeys { count, keys, .. } => {
                assert!(count > 0);
                for (n, k) in keys.iter().take(count as usize).enumerate() {
                    let i = first + n;
                    assert_eq!(
                        k.top_deadzone,
                        if i == 0 || i == NUM_KEYS - 1 { 17 } else { 40 }
                    );
                }
                seen += count as usize;
                first += count as usize;
            }
            r => panic!("{r:?}"),
        }
    }
    assert_eq!(seen, NUM_KEYS);
}

/// Whatever 64 bytes the host sends, through decode, the device side, and a scan with hostile depths: no panic,
/// and no active SOCD pair ever outputs both keys.
/// A request that says it only reads (`Request::reads_only`, the keymap protocol's too) leaves the service exactly
/// as it was, whatever its arguments: the scan's passes rest through it (`app/src/main.rs` `handle`). Random
/// requests with every command byte, on a service that other random requests keep changing.
#[test]
fn a_request_that_only_reads_changes_nothing() {
    use steno_common::keymap::Keyboard;
    use steno_common::protocol_keymap as pk;
    let mut x: u64 = 0x0DDB_A11C_0FFE_E123;
    let mut next = move || {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let mut svc = ProfileService::from_page(&[0xFF; PAGE_BYTES]);
    let kb = Keyboard::new();
    let (mut reads, mut keymap_reads, mut writes) = (0, 0, 0);
    for i in 0..400_000u32 {
        let mut b = [0u8; 64];
        for v in &mut b {
            *v = next() as u8;
            if next() % 3 != 0 {
                *v %= 8;
            }
        }
        b[0] = next() as u8;
        if let Ok(req) = Request::decode_checked(&b) {
            if req.reads_only() {
                let before = format!("{svc:?}");
                let _ = svc.handle(&req);
                assert_eq!(before, format!("{svc:?}"), "{req:?} changed the service");
                reads += 1;
            } else if !matches!(svc.handle(&req), Handled::NotProfile) {
                writes += 1;
            }
        } else if let Ok(req) = pk::Request::decode_checked(&b) {
            if req.reads_only() {
                let before = format!("{svc:?}");
                let _ = svc.handle_keymap(&req, &kb, i);
                assert_eq!(before, format!("{svc:?}"), "{req:?} changed the service");
                keymap_reads += 1;
            } else {
                let _ = svc.handle_keymap(&req, &kb, i);
                writes += 1;
            }
        }
    }
    assert!(
        reads > 1000 && keymap_reads > 1000 && writes > 1000,
        "{reads} {keymap_reads} {writes}"
    );
    // the requests keymux polls with are among them
    assert!(Request::KeyStatus { first: 0 }.reads_only());
    assert!(Request::ProfileInfo.reads_only());
    assert!(pk::Request::GetLayers { slot: 1 }.reads_only());
    assert!(!pk::Request::HostHeartbeat.reads_only());
}

#[test]
fn hostile_host_traffic_never_panics_the_service_or_the_engine() {
    let mut x: u64 = 0x1234_5678_9ABC_DEF1;
    let mut next = move || {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };
    let mut svc = ProfileService::from_page(&[0xFF; PAGE_BYTES]);
    let known = [
        cmd::PROFILE_INFO,
        cmd::ACTIVATE_PROFILE,
        cmd::GET_PROFILE,
        cmd::GET_SOCD,
        cmd::SET_KEY_PARAMS,
        cmd::SET_SOCD,
        cmd::LOAD_DEFAULTS,
    ];
    let mut applied = 0;
    for i in 0..150_000u32 {
        let len = (next() % 66) as usize;
        let mut b: Vec<u8> = (0..len).map(|_| next() as u8).collect();
        if !b.is_empty() && i % 4 != 0 {
            b[0] = known[(next() % known.len() as u64) as usize];
            for v in b.iter_mut().skip(1) {
                if next() % 3 != 0 {
                    *v %= 8;
                }
            }
        }
        if let Ok(req) = Request::decode_checked(&b)
            && let Handled::Reply(r) = svc.handle(&req)
        {
            let _ = r.encode();
            applied += 1;
        }
        let mut depths = [0u16; NUM_KEYS];
        for d in &mut depths {
            *d = match next() % 4 {
                0 => 0,
                1 => u16::MAX,
                _ => (next() % 1100) as u16,
            };
        }
        let out = *svc.engine.process(&depths);
        for s in 0..NUM_SLOTS {
            if s != svc.engine.active_slot() {
                continue;
            }
            for p in &svc.engine.slot(s).unwrap().socd {
                if p.is_active() {
                    assert!(
                        !(out[p.key_a as usize] && out[p.key_b as usize]),
                        "scan {i}"
                    );
                }
            }
        }
    }
    assert!(applied > 5_000, "{applied}");
}

fn boot_after_power_cycle(b: &Board) -> (u8, bool) {
    let mut b = Board::new(&b.flash);
    (info(&mut b).boot, b.svc.game_mode())
}

#[test]
fn the_game_mode_never_becomes_the_boot_slot() {
    // gaming from the host (keymux), from the board's profile key and from Fn + top-left
    let enter: [fn(&mut Board); 3] = [
        |b| {
            b.req(Request::ActivateProfile {
                slot: 0,
                focus: true,
            });
        },
        |b| b.svc.board_toggle(0),
        |b| b.svc.toggle_game(),
    ];
    // every save that does not name gaming as the boot slot: the gaming slot too (settings sync, `config apply`)
    for enter in enter {
        for slot in 0..4 {
            let mut b = Board::blank();
            enter(&mut b);
            b.req(Request::SaveProfile { slot });
            assert_eq!(info(&mut b).active, 0, "game mode stays on while running");
            assert_eq!(boot_after_power_cycle(&b), (1, false), "save {slot}");
        }
    }
}

#[test]
fn only_saving_gaming_by_name_boots_into_gaming() {
    let mut b = Board::blank();
    b.req(Request::SaveGamingBoot);
    assert_eq!(boot_after_power_cycle(&b).0, 0);
    // a later save that does not ask for it, with gaming still in front, goes back to typing
    let mut c = Board::new(&b.flash);
    c.req(Request::SaveProfile { slot: 0 });
    assert_eq!(boot_after_power_cycle(&c), (1, false));
}
