//! `lykboard-calib radio keygen | image | verify | update`: signed update images for the two nRF52840 firmwares and
//! sending them (`radio_link::update`, docs/wireless.md section 4).
//!
//! The image is the firmware (`objcopy -O binary`) padded to a multiple of 4 with `0xFF`, then its 64-byte
//! signature: plain Ed25519 over the SHA-512 of the padded firmware, the form embassy-boot verifies in the bootloader
//! and in the keyboard module. The same file goes to both devices: over the F723 link to the keyboard module
//! (`update keyboard`), or to the dongle's bootloader with `dfu-util` (`update dongle`).

use std::path::PathBuf;
use std::process::Command as Process;
use std::time::{Duration, Instant};

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use radio_link::image::{ImageMeta, Kind, SIG_LEN, UPDATE_PUBKEY, pad_len};
use radio_link::layout::{MAX_IMAGE, PID_RECEIVER_DFU};
use radio_link::update::{Code, Fail, Request as Update, Sender, Step};
use radio_link::vendor::{Request, UpdateAnswer, result};
use sha2::{Digest, Sha512};

use crate::radio::Device;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    Keygen {
        seed: PathBuf,
    },
    Image {
        fw: PathBuf,
        kind: Kind,
        key: PathBuf,
        out: PathBuf,
    },
    Verify {
        image: PathBuf,
        public: Option<PathBuf>,
    },
    Keyboard {
        image: PathBuf,
    },
    Dongle {
        image: PathBuf,
    },
}

fn kind_of(s: &str) -> Result<Kind, String> {
    match s {
        "keyboard" => Ok(Kind::Keyboard),
        "dongle" => Ok(Kind::Dongle),
        _ => Err(format!("kind must be keyboard or dongle, not {s:?}")),
    }
}

pub fn parse(words: &[&str]) -> Result<Cmd, String> {
    let bad = || format!("radio: bad arguments\n{}", crate::radio::USAGE);
    // `--name value` pairs after the positional ones
    let flag = |rest: &[&str], name: &str| -> Option<String> {
        rest.iter()
            .position(|w| *w == name)
            .and_then(|i| rest.get(i + 1))
            .map(|s| (*s).to_owned())
    };
    Ok(match words {
        ["keygen", seed] => Cmd::Keygen {
            seed: (*seed).into(),
        },
        ["image", fw, rest @ ..] => Cmd::Image {
            fw: (*fw).into(),
            kind: kind_of(&flag(rest, "--kind").ok_or_else(bad)?)?,
            key: flag(rest, "--key").ok_or_else(bad)?.into(),
            out: flag(rest, "-o").ok_or_else(bad)?.into(),
        },
        ["verify", image, rest @ ..] => Cmd::Verify {
            image: (*image).into(),
            public: flag(rest, "--pub").map(Into::into),
        },
        ["update", "keyboard", image] => Cmd::Keyboard {
            image: (*image).into(),
        },
        ["update", "dongle", image] => Cmd::Dongle {
            image: (*image).into(),
        },
        _ => return Err(bad()),
    })
}

/// Whether `words` start one of these commands (the rest of `radio` is in `radio.rs`).
pub fn is_update(words: &[&str]) -> bool {
    matches!(
        words.first(),
        Some(&("keygen" | "image" | "verify" | "update"))
    )
}

fn digest(fw: &[u8]) -> [u8; 64] {
    Sha512::digest(fw).into()
}

/// The image of `fw` (a raw binary) for `kind`: padded firmware, then the signature.
pub fn make_image(fw: &[u8], seed: &[u8; 32], kind: Kind) -> Result<Vec<u8>, String> {
    let meta = ImageMeta::find(fw)
        .ok_or("no image header (LYKMETA1) in the first 2 KB: is this the firmware .bin?")?;
    if meta.kind != kind {
        return Err(format!(
            "the firmware says it is for the {:?}, not the {kind:?}",
            meta.kind
        ));
    }
    let mut padded = fw.to_vec();
    padded.resize(pad_len(fw.len()), 0xFF);
    if padded.len() > MAX_IMAGE as usize {
        return Err(format!(
            "{} bytes do not fit the {} byte staging area",
            padded.len(),
            MAX_IMAGE
        ));
    }
    let sig = SigningKey::from_bytes(seed)
        .sign(&digest(&padded))
        .to_bytes();
    padded.extend_from_slice(&sig);
    Ok(padded)
}

/// (firmware, signature) of an image file.
pub fn split_image(image: &[u8]) -> Result<(&[u8], [u8; SIG_LEN]), String> {
    let at = image
        .len()
        .checked_sub(SIG_LEN)
        .filter(|n| *n > 0 && n % 4 == 0)
        .ok_or("not an update image (too short, or not whole words)")?;
    let (fw, sig) = image.split_at(at);
    Ok((fw, sig.try_into().expect("64 bytes")))
}

/// The header of a good image, or why it is not good.
pub fn verify_image(image: &[u8], public: &[u8; 32]) -> Result<ImageMeta, String> {
    let (fw, sig) = split_image(image)?;
    let meta = ImageMeta::find(fw).ok_or("no image header in the firmware")?;
    let key = VerifyingKey::from_bytes(public).map_err(|e| format!("bad public key: {e}"))?;
    key.verify(&digest(fw), &Signature::from_bytes(&sig))
        .map_err(|_| "the signature does not verify with this key".to_owned())?;
    Ok(meta)
}

fn read_seed(path: &PathBuf) -> Result<[u8; 32], String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let hex = text.trim();
    if hex.len() != 64 || !hex.is_ascii() {
        return Err(format!(
            "{}: expected 64 hex digits (a 32-byte seed)",
            path.display()
        ));
    }
    let mut seed = [0u8; 32];
    for (i, b) in seed.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(seed)
}

fn hex(b: &[u8]) -> String {
    use std::fmt::Write as _;
    b.iter().fold(String::new(), |mut s, v| {
        let _ = write!(s, "{v:02x}");
        s
    })
}

// ---- sending to the keyboard ----------------------------------------------------------------------------

/// Drives `Sender` over the vendor interface until the module has activated the image.
pub fn send_to_keyboard(
    dev: &dyn Device,
    image: &[u8],
    say: &mut dyn FnMut(&str),
    pace: Duration,
) -> Result<(), String> {
    let (fw, sig) = split_image(image)?;
    let meta = ImageMeta::find(fw).ok_or("no image header in the firmware")?;
    if meta.kind != Kind::Keyboard {
        return Err("this image is for the dongle".into());
    }
    let exchange = |u: Update| -> Result<UpdateAnswer, String> {
        Ok(UpdateAnswer::decode(
            &dev.exchange(&Request::Update(u).encode())?,
        ))
    };
    let start = Instant::now();
    let now = || start.elapsed().as_millis() as u32;
    let mut enters = 0;
    'attempt: loop {
        // into update mode (a no-op when it is there already), then give the module its reset
        let a = exchange(Update::Enter)?;
        if a.result == result::NO_RADIO {
            return Err("the keyboard has no answer from its radio module".into());
        }
        say("radio module: entering update mode ...");
        std::thread::sleep(pace * 600);
        let mut sender = Sender::new(fw, sig).map_err(|f| format!("{f:?}"))?;
        let mut shown = 0;
        loop {
            let t = now();
            let step = sender.poll(t);
            let answer = match step {
                Step::Send(req) => exchange(req)?,
                Step::Wait => {
                    std::thread::sleep(pace);
                    exchange(Update::Status)?
                }
                Step::Done => {
                    say("activated: the module resets and the bootloader swaps the image in");
                    return Ok(());
                }
                Step::Failed(Fail::Rejected(Code::NotInUpdateMode)) if enters < 5 => {
                    enters += 1;
                    continue 'attempt;
                }
                Step::Failed(Fail::Rejected(c)) => {
                    return Err(format!("the radio module refused: {}", c.text()));
                }
                Step::Failed(f) => return Err(format!("update failed: {f:?}")),
            };
            if let Some(r) = answer.reply {
                sender.on_reply(now(), &r);
            }
            let pct = sender.acked() * 100 / sender.total();
            if pct >= shown + 10 {
                shown = pct / 10 * 10;
                say(&format!(
                    "{} / {} bytes ({pct} %)",
                    sender.acked(),
                    sender.total()
                ));
            }
        }
    }
}

// ---- the dongle ----------------------------------------------------------------------------------------

/// What to run for the dongle: `dfu-util` finds the DFU-mode device by its USB id.
pub fn dfu_util_args(image: &str) -> Vec<String> {
    vec![
        "-d".into(),
        format!("1209:{PID_RECEIVER_DFU:04x}"),
        "-D".into(),
        image.into(),
    ]
}

// ---- the commands ---------------------------------------------------------------------------------------

pub fn run(
    cmd: Cmd,
    keyboard: Result<&dyn Device, String>,
    dongle: Result<&dyn Device, String>,
) -> Result<String, String> {
    match cmd {
        Cmd::Keygen { seed } => {
            let mut s = [0u8; 32];
            getrandom::fill(&mut s).map_err(|e| format!("no randomness: {e}"))?;
            if seed.exists() {
                return Err(format!("{} exists: not overwritten", seed.display()));
            }
            write_private(&seed, &format!("{}\n", hex(&s)))?;
            let public = SigningKey::from_bytes(&s).verifying_key().to_bytes();
            let pub_path = PathBuf::from(format!("{}.pub", seed.display()));
            std::fs::write(&pub_path, public)
                .map_err(|e| format!("{}: {e}", pub_path.display()))?;
            Ok(format!(
                "Signing seed: {} (keep it secret and backed up; mode 600)\nPublic key:  {} ({})\n\
                 Next: cp {} firmware/radio-fw/keys/update.pub, rebuild bootloader and apps, flash the bootloader once \
                 over SWD. Images signed before are refused afterwards.\n",
                seed.display(),
                hex(&public),
                pub_path.display(),
                pub_path.display()
            ))
        }
        Cmd::Image { fw, kind, key, out } => {
            let bytes = std::fs::read(&fw).map_err(|e| format!("{}: {e}", fw.display()))?;
            let image = make_image(&bytes, &read_seed(&key)?, kind)?;
            std::fs::write(&out, &image).map_err(|e| format!("{}: {e}", out.display()))?;
            let meta = ImageMeta::find(&bytes).expect("checked");
            Ok(format!(
                "{}: {} bytes, {kind:?}, release counter {}, signed.\n",
                out.display(),
                image.len(),
                meta.version
            ))
        }
        Cmd::Verify { image, public } => {
            let bytes = std::fs::read(&image).map_err(|e| format!("{}: {e}", image.display()))?;
            let key = match public {
                Some(p) => std::fs::read(&p)
                    .map_err(|e| format!("{}: {e}", p.display()))?
                    .try_into()
                    .map_err(|_| "public key file: 32 bytes expected")?,
                None => UPDATE_PUBKEY,
            };
            let meta = verify_image(&bytes, &key)?;
            Ok(format!(
                "good: {:?}, release counter {}, signature verifies.\n",
                meta.kind, meta.version
            ))
        }
        Cmd::Keyboard { image } => {
            let bytes = std::fs::read(&image).map_err(|e| format!("{}: {e}", image.display()))?;
            let dev = keyboard?;
            send_to_keyboard(
                dev,
                &bytes,
                &mut |s| println!("{s}"),
                Duration::from_millis(2),
            )?;
            Ok("Keyboard radio module updated. Keep it powered 5 s so the new image confirms itself, or it swaps back.\n".into())
        }
        Cmd::Dongle { image } => {
            let bytes = std::fs::read(&image).map_err(|e| format!("{}: {e}", image.display()))?;
            let (fw, _) = split_image(&bytes)?;
            if ImageMeta::find(fw).map(|m| m.kind) != Some(Kind::Dongle) {
                return Err("this image is not for the dongle".into());
            }
            if let Ok(d) = dongle {
                let _ = d.exchange(&Request::EnterDfu.encode());
                std::thread::sleep(Duration::from_secs(2));
            } else {
                println!("No dongle in run mode found: assuming it is in DFU mode already.");
            }
            let args = dfu_util_args(&image.display().to_string());
            match Process::new("dfu-util").args(&args).status() {
                Ok(s) if s.success() => {
                    Ok("Dongle updated: it resets, swaps and starts the new image.\n".into())
                }
                Ok(s) => Err(format!(
                    "dfu-util failed ({s}); run: dfu-util {}",
                    args.join(" ")
                )),
                Err(e) => Err(format!(
                    "cannot run dfu-util ({e}); install it, then run: dfu-util {}",
                    args.join(" ")
                )),
            }
        }
    }
}

fn write_private(path: &PathBuf, text: &str) -> Result<(), String> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use radio_link::image::META_LEN;
    use radio_link::update::{Action, ActivateError, Config, Fault, Receiver, RxState, Target};
    use radio_link::vendor::REPORT_LEN;

    use super::*;

    const SEED: [u8; 32] = [9; 32];

    fn firmware(len: usize, version: u32, kind: Kind) -> Vec<u8> {
        let mut v: Vec<u8> = (0..len).map(|i| (i * 7 + 3) as u8).collect();
        v[256..256 + META_LEN].copy_from_slice(&ImageMeta { version, kind }.encode());
        v
    }

    fn public() -> [u8; 32] {
        SigningKey::from_bytes(&SEED).verifying_key().to_bytes()
    }

    #[test]
    fn an_image_is_padded_signed_and_verifies() {
        let fw = firmware(10_001, 4, Kind::Keyboard);
        let img = make_image(&fw, &SEED, Kind::Keyboard).unwrap();
        assert_eq!(img.len(), 10_004 + SIG_LEN);
        assert_eq!(&img[..10_001], &fw[..]);
        assert_eq!(&img[10_001..10_004], &[0xFF; 3]);
        let meta = verify_image(&img, &public()).unwrap();
        assert_eq!((meta.version, meta.kind), (4, Kind::Keyboard));
        // another key, a flipped bit, a cut image
        assert!(
            verify_image(
                &img,
                &SigningKey::from_bytes(&[1; 32]).verifying_key().to_bytes()
            )
            .is_err()
        );
        let mut bad = img.clone();
        bad[500] ^= 1;
        assert!(verify_image(&bad, &public()).is_err());
        assert!(verify_image(&img[..img.len() - 4], &public()).is_err());
        assert!(verify_image(&[0; 8], &public()).is_err());
    }

    #[test]
    fn the_signature_is_what_the_bootloader_checks() {
        // embassy-boot: SHA-512 of the firmware, then a plain Ed25519 verify over those 64 bytes
        let fw = firmware(4096, 1, Kind::Dongle);
        let img = make_image(&fw, &SEED, Kind::Dongle).unwrap();
        let (body, sig) = split_image(&img).unwrap();
        let key = VerifyingKey::from_bytes(&public()).unwrap();
        let d: [u8; 64] = Sha512::digest(body).into();
        assert!(key.verify(&d, &Signature::from_bytes(&sig)).is_ok());
    }

    #[test]
    fn the_wrong_kind_or_no_header_is_not_signed() {
        let fw = firmware(4096, 1, Kind::Dongle);
        assert!(make_image(&fw, &SEED, Kind::Keyboard).is_err());
        assert!(
            make_image(&[0x55; 4096], &SEED, Kind::Keyboard)
                .unwrap_err()
                .contains("header")
        );
        assert!(make_image(&vec![0; 600_000], &SEED, Kind::Keyboard).is_err());
    }

    #[test]
    fn parses() {
        let p = |s: &str| parse(&s.split_whitespace().collect::<Vec<_>>());
        assert_eq!(
            p("keygen k.seed"),
            Ok(Cmd::Keygen {
                seed: "k.seed".into()
            })
        );
        assert_eq!(
            p("image fw.bin --kind dongle --key k.seed -o out.img"),
            Ok(Cmd::Image {
                fw: "fw.bin".into(),
                kind: Kind::Dongle,
                key: "k.seed".into(),
                out: "out.img".into()
            })
        );
        assert_eq!(
            p("verify a.img"),
            Ok(Cmd::Verify {
                image: "a.img".into(),
                public: None
            })
        );
        assert_eq!(
            p("verify a.img --pub k.pub"),
            Ok(Cmd::Verify {
                image: "a.img".into(),
                public: Some("k.pub".into())
            })
        );
        assert_eq!(
            p("update keyboard a.img"),
            Ok(Cmd::Keyboard {
                image: "a.img".into()
            })
        );
        assert_eq!(
            p("update dongle a.img"),
            Ok(Cmd::Dongle {
                image: "a.img".into()
            })
        );
        assert!(p("image fw.bin --kind toaster --key k -o o").is_err());
        assert!(p("image fw.bin --kind dongle").is_err());
        assert!(p("update radio a.img").is_err());
        assert!(is_update(&["keygen"]) && !is_update(&["pair"]));
    }

    #[test]
    fn dfu_util_finds_the_dfu_mode_device() {
        assert_eq!(dfu_util_args("a.img"), ["-d", "1209:0004", "-D", "a.img"]);
    }

    // ---- the F723 relay and a radio module, as one fake device ----------------------------------------

    struct Flash {
        mem: Vec<u8>,
        pubkey: VerifyingKey,
        activated: u32,
    }

    impl Target for Flash {
        fn erase(&mut self, len: u32) -> Result<(), Fault> {
            self.mem[..len.next_multiple_of(4096) as usize].fill(0xFF);
            Ok(())
        }
        fn write(&mut self, offset: u32, data: &[u8]) -> Result<(), Fault> {
            self.mem[offset as usize..offset as usize + data.len()].copy_from_slice(data);
            Ok(())
        }
        fn read(&mut self, offset: u32, out: &mut [u8]) -> Result<(), Fault> {
            out.copy_from_slice(&self.mem[offset as usize..offset as usize + out.len()]);
            Ok(())
        }
        fn activate(&mut self, len: u32, sig: &[u8; SIG_LEN]) -> Result<(), ActivateError> {
            let d: [u8; 64] = Sha512::digest(&self.mem[..len as usize]).into();
            self.pubkey
                .verify(&d, &Signature::from_bytes(sig))
                .map_err(|_| ActivateError::BadSignature)?;
            self.activated += 1;
            Ok(())
        }
    }

    /// The keyboard as the host tool sees it: vendor reports in, vendor reports out. Mirrors `app/src/wireless.rs`
    /// (`Status` is answered locally with the newest reply, everything else is relayed) and the radio module's
    /// modes (`Enter` is the reset into update mode, answered `NotInUpdateMode` until it has happened).
    struct Keyboard {
        radio: RefCell<Receiver<Flash>>,
        in_update_mode: RefCell<bool>,
        enters: RefCell<u32>,
        newest: RefCell<Option<radio_link::update::Reply>>,
        now: RefCell<u32>,
        /// Begin must be asked this many times before the module is up (it is resetting).
        not_ready_for: RefCell<u32>,
    }

    impl Keyboard {
        fn new(current: u32, ready_after: u32) -> Self {
            let flash = Flash {
                mem: vec![0; 64 * 1024],
                pubkey: VerifyingKey::from_bytes(&public()).unwrap(),
                activated: 0,
            };
            let cfg = Config {
                kind: Kind::Keyboard,
                current: Some(ImageMeta {
                    version: current,
                    kind: Kind::Keyboard,
                }),
                capacity: 64 * 1024,
            };
            Self {
                radio: RefCell::new(Receiver::new(flash, cfg, 0)),
                in_update_mode: RefCell::new(false),
                enters: RefCell::new(0),
                newest: RefCell::new(None),
                now: RefCell::new(0),
                not_ready_for: RefCell::new(ready_after),
            }
        }
    }

    impl Device for Keyboard {
        fn exchange(&self, body: &[u8; REPORT_LEN]) -> Result<[u8; REPORT_LEN], String> {
            let Some(Request::Update(u)) = Request::decode(body) else {
                return Err("not an update report".into());
            };
            *self.now.borrow_mut() += 1;
            if u != Update::Status {
                if u == Update::Enter {
                    *self.enters.borrow_mut() += 1;
                    *self.in_update_mode.borrow_mut() = true;
                    *self.newest.borrow_mut() = None;
                } else if !*self.in_update_mode.borrow() || *self.not_ready_for.borrow() > 0 {
                    if *self.not_ready_for.borrow() > 0 && *self.in_update_mode.borrow() {
                        *self.not_ready_for.borrow_mut() -= 1;
                    }
                    *self.newest.borrow_mut() = Some(radio_link::update::Reply {
                        op: u.op(),
                        state: RxState::Idle,
                        code: Code::NotInUpdateMode,
                        next: 0,
                    });
                } else {
                    let (reply, action) = self.radio.borrow_mut().handle(*self.now.borrow(), &u);
                    *self.newest.borrow_mut() = Some(reply);
                    let _ = action == Action::Reset;
                }
            }
            let reply = self.newest.borrow_mut().take();
            Ok(UpdateAnswer {
                result: result::OK,
                reply,
            }
            .encode())
        }
    }

    #[test]
    fn the_host_driver_updates_a_keyboard_end_to_end_through_vendor_reports() {
        let fw = firmware(20_000, 3, Kind::Keyboard);
        let img = make_image(&fw, &SEED, Kind::Keyboard).unwrap();
        let kb = Keyboard::new(1, 2);
        let mut said = vec![];
        send_to_keyboard(
            &kb,
            &img,
            &mut |s| said.push(s.to_owned()),
            Duration::from_micros(10),
        )
        .unwrap();
        let mut radio = kb.radio.borrow_mut();
        assert_eq!(radio.state(), RxState::Activated);
        assert_eq!(radio.target().activated, 1);
        assert_eq!(&radio.target().mem[..fw.len()], &fw[..]);
        assert!(
            said.iter()
                .any(|s| s.contains("100 %") || s.contains("activated"))
        );
    }

    #[test]
    fn a_signature_of_another_key_is_refused_by_the_module() {
        let fw = firmware(8_000, 3, Kind::Keyboard);
        let img = make_image(&fw, &[1; 32], Kind::Keyboard).unwrap();
        let kb = Keyboard::new(1, 0);
        let e = send_to_keyboard(&kb, &img, &mut |_| {}, Duration::from_micros(10)).unwrap_err();
        assert!(e.contains("signature"), "{e}");
        assert_eq!(kb.radio.borrow_mut().target().activated, 0);
    }

    #[test]
    fn an_older_image_is_refused_before_anything_is_sent() {
        let fw = firmware(8_000, 2, Kind::Keyboard);
        let img = make_image(&fw, &SEED, Kind::Keyboard).unwrap();
        let kb = Keyboard::new(5, 0);
        let e = send_to_keyboard(&kb, &img, &mut |_| {}, Duration::from_micros(10)).unwrap_err();
        assert!(e.contains("older"), "{e}");
    }

    #[test]
    fn a_dongle_image_is_not_sent_to_the_keyboard() {
        let fw = firmware(8_000, 2, Kind::Dongle);
        let img = make_image(&fw, &SEED, Kind::Dongle).unwrap();
        let kb = Keyboard::new(1, 0);
        assert!(send_to_keyboard(&kb, &img, &mut |_| {}, Duration::from_micros(10)).is_err());
        assert_eq!(
            *kb.enters.borrow(),
            0,
            "the module was not even asked to reset"
        );
    }
}
