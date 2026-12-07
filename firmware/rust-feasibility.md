# Rust firmware feasibility: analog Hall 76-key board

Researched 2026-11-25 from public web pages and public source only (GitHub API, raw files, docs.rs, crates.io API, ST forum). Nothing installed, nothing cloned (no scratch left behind). **UNVERIFIED** means I could not confirm it from a source. Effort numbers are my estimates, not sourced.

Earlier C-firmware research (libhmk, scan design, PCB requirements) is kept in the untracked notes-private/. Not repeated here.

## Summary and recommendation

1. **Rust on the AT32F405 is possible but means writing the HAL ourselves.** A svd2rust PAC exists ([at32f4xx-pac 0.4.0](https://docs.rs/crate/at32f4xx-pac/latest), 2025-10; a newer [at32-pac 0.1.0](https://crates.io/crates/at32-pac) from 2026-11-22 lists an `at32f405` feature). probe-rs knows the chip ([AT32F4_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/AT32F4_Series.yaml)). There is **no AT32F405 HAL and no embassy port**. Only two hobby HALs exist for other AT32 chips (F435, F403A), both days-to-weeks old and one-project scope.
2. **Honest effort on AT32F405 in Rust: about 7 to 11 focused weeks** to a keyboard with 8 kHz HS, ADC/DMA scan and bootloader (clocks, GPIO, DMA, ADC, timer, flash, OTG HS bring-up are all ours). The same on an STM32F723 is about 3 to 5 weeks, because embassy-stm32 already covers the chip.
3. **STM32F723 is the only candidate I found that is on-chip HS PHY + mainstream Rust support + LQFP.** embassy-stm32 lists all F723 variants and has a `Driver::new_hs` (internal HS PHY) constructor ([otg.rs](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/usb/otg.rs)). **I found no report of anyone running it on a real F723 (UNVERIFIED)**, and ST forum threads report core-reset problems on F723 HS ([thread](https://community.st.com/stm32-mcus-products-25/stm32f723x-usb-hs-corereset-issue-151703)).
4. **STM32H7 (H723 etc.) needs an external ULPI PHY for HS** (forum-level evidence, UNVERIFIED against the RM): not hand-solderable-simple. STM32U5 (U595/U5A5) has an on-chip HS PHY and embassy supports it, but it is pricey and one forum report has an LQFP64 U5A5 board failing USB bring-up. **RP2350 is full-speed only**, so it cannot do 8 kHz. CH32V307 has HS + a Rust HAL but is a long shot.
5. **Bootloader in Rust:** the pieces exist for the runtime side (`embassy-usb-dfu` application mode, `usbd-dfu-rt`) and for the DFU-mode USB protocol (`embassy-usb` `dfu_mode::Handler`, `usbd-dfu`). **embassy-boot is swap-based** and fits badly on the F7's 16/64/128 KB sectors (its own F7 example uses 256 KB partitions). For a one-user keyboard, write a **small direct-write DFU bootloader** (about 400 to 800 lines, my estimate) instead of using embassy-boot.
6. **One-command flash works with stock `dfu-util`:** `dfu-util` asks a runtime-mode device to detach and waits for re-enumeration ([man page](https://dfu-util.sourceforge.net/dfu-util.1.html)). The cargo runner is a 5-line script (objcopy to bin, then `dfu-util -w -D`).
7. **Best C route: stay on the AT32F405 with libhmk.** No PCB change. About 2 to 4 weeks including a bootloader. TinyUSB has an AT32F402/405 BSP and a `dfu_runtime` example.
8. **Best Rust route: change the MCU to STM32F723VE (LQFP100) + embassy-stm32 + our own direct-write DFU bootloader.** It means a new MCU footprint, a re-pin of the ADC/mux nets and an HS PHY power/REXT network on the PCB.
9. **Recommendation:** if the goal is a working 8 kHz board soonest, **keep the AT32F405 and write C** (libhmk). If the goal is Rust, **switch to the STM32F723 now, before the board is finalised**, and budget for the HS bring-up being the main risk. Do **not** choose Rust on the AT32F405 unless writing a HAL is itself a goal.
10. **Decide before layout:** whichever MCU, keep SWD pads, a BOOT0 pad/button, and PA11/PA12 pads (ROM DFU recovery), as in the untracked research notes.

---

## 1. Rust support for the AT32F405 today

| Item | State | Source |
|---|---|---|
| PAC (svd2rust) | `at32f4xx-pac` 0.4.0, released 2025-10-21, svd2rust 0.37.1, one feature per chip including `at32f405`, MIT/Apache-2.0. Repo: 47 commits, 12 stars, last push 2025-10-21 (about 13 months idle). | [docs.rs](https://docs.rs/crate/at32f4xx-pac/latest), [repo](https://github.com/kossnikita/at32f4xx-pac), [crates.io API](https://crates.io/crates/at32f4xx-pac) |
| Newer PAC | `at32-pac` 0.1.0, published 2026-11-22, features include `at32f405`, `at32f402`, `at32f435`, etc. (23 chips). No repository link on crates.io, 16 downloads. Quality UNVERIFIED. | [crates.io](https://crates.io/crates/at32-pac) |
| Does the PAC expose OTGHS, ADC1, DMA, TMR? | Not confirmed from docs.rs (module page did not list peripherals). TinyUSB's AT32F405 BSP uses `OTGHS_IRQHandler` and `OTGFS1_IRQHandler`, so the hardware has an OTGHS block, UNVERIFIED that it is in the SVD. | [docs.rs](https://docs.rs/at32f4xx-pac/0.4.0/at32f4xx_pac/), [TinyUSB family.c](https://github.com/hathach/tinyusb/blob/master/hw/bsp/at32f402_405/family.c) |
| HAL for F405 | **None found.** A GitHub search for Rust + AT32F4 shows only the PAC, `kossnikita/at32f4xx-hal` (8 stars, last push 2024-03, repo now returns 404 for its README), `danclive/at32-hal` (404 now), `slabpanic/at32f435-hal` and `giedriuslt/at32f403a-embassy-rs`. | GitHub search (API), [at32f4xx-hal](https://github.com/kossnikita/at32f4xx-hal) |
| Embassy port | No official one. Two community attempts: [slabpanic/at32f435-hal](https://github.com/slabpanic/at32f435-hal) (created 2026-11-16, pushed 2026-11-22, 0 stars, "under active development"; Embassy time drivers, GPIO, DMA, timers, ADC scan/DMA tested on an F435 EVB, **USB OTG FS device only**, no HS) and [giedriuslt/at32f403a-embassy-rs](https://github.com/giedriuslt/at32f403a-embassy-rs) (explicitly "built for one project", ADC not started, flash not started). | READMEs linked |
| probe-rs | Yes. `AT32F4_Series.yaml` lists AT32F405RCT7, RCT7-7, CBT7, CCT7, KBU7-4 and others. Works on silicon: UNVERIFIED (I did not find a user report). | [target file](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/AT32F4_Series.yaml) |
| USB OTG HS driver | embassy-usb-synopsys-otg is a generic DWC2 driver with `PhyType::InternalHighSpeed` ([docs](https://docs.embassy.dev/embassy-usb-synopsys-otg/0.3.3/default/enum.PhyType.html)). TinyUSB drives the AT32 OTGHS with its DWC2 port (libhmk proves 8 kHz works in C). Whether the AT32 core's PHY/FIFO/clock init fits embassy-usb-synopsys-otg unchanged: **UNVERIFIED**; expect to write the AT32 clock, GPIO and PHY init (the part embassy-stm32 normally does) and debug FIFO sizing. | links |
| ADC / DMA / timers | Only in the F435 HAL (different chip; DMAMUX, not the same as F405). For F405 we would write them on the PAC. A libhmk-style scan (timer or DMA-interrupt driven, 5 channels, mux select GPIOs) is about 300 to 500 lines of register code. Reference for the register sequence: libhmk `src/hardware/at32f405xx/analog.c` (C, GPL-3.0) and Artery's [firmware library](https://github.com/ArteryTek/AT32F402_405_Firmware_Library). | [libhmk](https://github.com/peppapighs/libhmk) |

**Verdict.** Usable pieces: PAC (with a gap-check needed), probe-rs target, the generic synopsys OTG driver, embassy-usb, embassy-executor. Missing: clocks/CRM, GPIO, DMA, ADC, TMR/PWM, flash controller, time driver, USB HS init glue. The F435 HAL is a useful template (similar Artery register style, same author conventions) but is 9 days old, unreviewed and for a different DMA design.

**Honest effort, AT32F405 in Rust (focused working time, my estimate):**

| Piece | Days |
|---|---|
| Clocks 12 MHz HEXT to 216 MHz PLL, 48 MHz USB clock, SysTick time driver | 2 to 3 |
| GPIO (modes, AF, fast select-line writes) | 1 |
| ADC1 + DMA + timer scan loop (the keyboard core) | 5 to 8 |
| Flash controller (config sector, erase/write) | 2 to 3 |
| OTG HS bring-up on embassy-usb-synopsys-otg (PHY init, FIFOs, HS enumeration, suspend/resume) | 5 to 15 (largest uncertainty) |
| PWM for LED | 1 |
| Debugging against silicon with no existing reference | 5 to 10 |
| **Subtotal HAL** | **about 20 to 40 days (4 to 8 weeks)** |

Add the keyboard logic and bootloader from section 4: about 3 to 4 weeks. Total about 7 to 11 weeks.

---

## 2. Rust-supported alternatives with USB High-Speed

Needed: HS device (8 kHz needs 125 µs microframes; FS is 1 ms frames, so FS caps at 1 kHz), 12-bit ADC fast enough for 76 channels in 125 µs, LQFP.

ADC budget: with 8:1 muxes (8 select states) and 10 inputs on, say, 5 ADC channels per state, a full scan needs 8 steps. 125 µs / 8 = 15.6 µs per step including mux settling. With 16:1 muxes it is 7.8 µs per step. Any of the chips below (2+ Msps ADC) can convert 5 channels in about 3 to 6 µs, so **the real limit is mux settle time and sensor output impedance, not the MCU** (see the untracked research notes section 3).

| MCU | Rust support | HS USB | ADC | Hand-solderable package | JLCPCB/LCSC |
|---|---|---|---|---|---|
| **AT32F405** (current) | PAC only, no HAL (section 1) | Yes, on-chip PHY (libhmk, TinyUSB) | 12-bit, works for libhmk at 8 kHz | LQFP64 (RCT7), LQFP48 (CxT7) | AT32F405 LCSC/JLCPCB listing **UNVERIFIED** (my search found only AT32F407/F403A listings, e.g. [AT32F407RCT7 C528443](https://lcsc.com/product-detail/Microcontrollers-MCU-MPU-SOC_ARTERY-AT32F407RCT7_C528443.html)) |
| **STM32F723** (F7x3 only; F722 uses ULPI) | embassy-stm32: every F722/F723 variant is a feature in [Cargo.toml](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/Cargo.toml); `Driver::new_hs` for the internal PHY; HS **untested on F723 as far as I can find (UNVERIFIED)**. embassy-boot-stm32 lists F7. | **Yes, internal HS PHY**: ST says "STM32F7x3: internal UTMI … connected to an internal HS PHY" ([ST forum](https://community.st.com/stm32-mcus-products-25/stm32f723-usb-hs-phy-finally-95256), [AN4879](https://www.st.com/content/st_com/en/technical-documents/an4879-introduction-to-usb-hardware-and-pcb-guidelines-using-stm32-mcus-stmicroelectronics_asset/chunk-004-topic-an4879-otg-hs-phy-connected-through-ulpi.html)). Real HS C reference: the kbhe board in the untracked research notes. | 12-bit, 3 ADCs. embassy-stm32's F4/F7 ADC driver depth for DMA scan: **UNVERIFIED**; the PAC (`stm32-metapac`) gives full register access, so a custom scan is fine. | LQFP100 (VET6 / VCT6), LQFP144 (ZET6). Also UFBGA. | F723VET6 = LCSC [C5270022](https://www.lcsc.com/product-image/C5270022.html?whichImg=0) with **1 unit in stock** and about $13 to $16 each in a search snapshot (undated); F723ZET6 = [C1340305](https://www.lcsc.com/product-image/C1340305.html). Live stock UNVERIFIED; this is the supply risk. |
| **STM32H723/H725/H733/H735** | Excellent (embassy examples [stm32h723](https://github.com/embassy-rs/embassy/tree/main/examples/stm32h723), h725, h735). | **Needs an external ULPI PHY for HS**; ST-forum evidence: OTG_HS integrated transceiver is full-speed only, HS via external PHY (USB3300/3320/3340 reported working) ([thread](https://community.st.com/t5/stm32-mcus-products/stm32h723-ulpi-compatible-devices/td-p/603736)). Not confirmed against the reference manual. | 16-bit ADCs, fast | LQFP100 (VET6/VGT6) | H723VET6 [C730141](https://www.lcsc.com/product-detail/C730141.html) listed; the search snapshot showed several hundred in stock (UNVERIFIED, undated). Adds a PHY (QFN32) plus 24 MHz or 60 MHz clock: not recommended. |
| **STM32U5 (U595/U5A5/U5G9)** | embassy-stm32 supports U5 including the HS PHY via `new_hs` ([otg.rs](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/usb/otg.rs) doc comment names U5 and H7RS); embassy examples dir [stm32u5](https://github.com/embassy-rs/embassy/tree/main/examples/stm32u5). | Yes, integrated HS PHY ([ST U595/5A5](https://www.st.com/en/microcontrollers-microprocessors/stm32u595-5a5.html)); PHY needs an HSE-derived 60 MHz clock; a forum user had an LQFP64 U5A5 board fail USB bring-up while a Nucleo worked ([thread](https://community.st.com/t5/stm32-mcus-products/stm32u5a5-vs-stm32u575-as-usb-pa11-pa12/m-p/628155)). U575/585 are FS only. | 14-bit ADC (UNVERIFIED); embassy ADC is v3/u5 | LQFP64+ for U595/5A5 per [Farnell/ST table](https://ro.farnell.com/wcsstore/ExtendedSitesCatalogAssetStore/cms/asset/pdf/common/nucleo-development-boards/flstm32u5.pdf) (exact part numbers UNVERIFIED) | UNVERIFIED; expensive (UNVERIFIED) |
| **RP2350** | Very good (embassy-rp, [examples/rp235x](https://github.com/embassy-rs/embassy/tree/main/examples/rp235x)). | **No**: USB 1.1 controller, full-speed device ([product brief](https://datasheets.raspberrypi.com/rp2350/rp2350-product-brief.pdf)). Max 1 kHz. | RP2350 ADC is 12-bit, 500 ksps (UNVERIFIED here) | QFN only | n/a. **Ruled out for 8 kHz.** |
| **CH32V307** (WCH RISC-V) | [ch32-hal](https://github.com/ch32-rs/ch32-hal): 261 stars, pushed 2026-11-25; has `usbhs` device driver for embassy-usb (HS, 125 µs SOF callback) and examples `usb_hs_serial`, `usb_hs_int`, `usbfs_dfu`; ADC marked supported. Unofficial, small community. | Yes, on-chip PHY ([WCH repo](https://github.com/openwch/ch32v307)). HS driver marked with an asterisk in the README table. | 12-bit | LQFP64M / LQFP100 | Likely cheap and stocked (UNVERIFIED). |
| Others seen | HPM5300 ([hpm-hal](https://github.com/hpmicro-rs/hpm-hal), 2 stars, README says WIP) has embassy-usb device, ADC row not confirmed for 5300. i.MX RT1011 has an embassy example dir but I did not verify its USB HS driver. | | | | Not pursued. |

**Why not just use the 8:1 mux timing as a reason to pick H7?** It is not a reason. 125 µs full-scan is easy for every ADC above; the constraint is the analog front end.

**STM32F7 details that matter for firmware design** (all UNVERIFIED unless linked): 128 KB flash sectors make config storage awkward (see the untracked research notes), and the D-cache needs DMA buffers in DTCM or a non-cacheable region. The F730 variant (LQFP64, internal HS PHY) would shrink the footprint but I did not verify flash size (believed 64 KB, too small).

### What each route would change on the existing PCB

| Route | MCU / package | PCB change |
|---|---|---|
| **Best C: libhmk on AT32F405** | AT32F405RCT7, LQFP64, 12 MHz | **None.** Add SWD, BOOT0, PA11/PA12 pads (already planned). Keep the pin list of the reference design. |
| **Best Rust: embassy-stm32 on STM32F723VE** | LQFP100, 12 MHz HSE (embassy RCC config for the HS PHY clock on F723 needs checking: UNVERIFIED) | New MCU footprint (LQFP64 to LQFP100). Re-pin the 5 ADC inputs, 4 mux selects, LED PWM. PB14/PB15 as the 90 Ω HS pair, REXTPHYHS 3.0 kΩ to GND, VDD12OTGHS decoupling (values from the untracked research notes citing AN4879, to re-check on the datasheet). Pads for PA11/PA12 for ROM DFU recovery. Same SWD/BOOT0 as above. |
| **Rust on AT32F405** | same as C | None. All cost is software (section 1). |

---

## 3. Bootloader and flashing in Rust

### What exists today

| Piece | What it gives | State |
|---|---|---|
| [embassy-boot](https://github.com/embassy-rs/embassy/tree/main/embassy-boot) | Power-fail-safe **swap** bootloader: partitions BOOTLOADER, ACTIVE, DFU (must be at least 1 page larger than ACTIVE) and STATE; trial boot with rollback if the app never calls `mark_booted`. Generic over `embedded_storage::NorFlash`. Bootloader about 8 kB. | Active (commits 2026-11-12 incl. a new fuzzer). Hardware crates: nRF, RP, STM32 (`embassy-boot-stm32`: L4, WB, WL, L1, L0, F3, F7, H7 per its docs). **No AT32 crate**; we would write a small NorFlash impl for the AT32 flash controller. |
| [embassy-usb-dfu](https://docs.rs/crate/embassy-usb-dfu/latest) 0.3.0 (2026-03-20) | `application` feature: DFU runtime interface, answers DFU_DETACH, then **writes a magic number into the embassy-boot state partition and resets**. `dfu` feature: DFU-mode transfer into the DFU partition, optional ed25519 verification. docs.rs build of 0.3.0 reported failed. Only tested on STM32WB55 and, in examples, F3/F7/H7/L-series bootloaders. | Usable, but tied to embassy-boot's swap model. [Example (WB55)](https://github.com/embassy-rs/embassy/tree/main/examples/boot/bootloader/stm32wb-dfu): `dfu-util -d c0de:cafe -w -D fw.bin`. |
| `embassy-usb` [`class::dfu::device::{app_mode, dfu_mode}`](https://github.com/embassy-rs/embassy/tree/main/embassy-usb/src/class/dfu/device) | The generic DFU classes underneath: `app_mode::usb_dfu` (runtime, with a `Handler` trait) and `dfu_mode::usb_dfu` with a `Handler` trait **we can implement ourselves** to write flash directly. | Present in main; handler signatures not read in detail. |
| [usbd-dfu](https://docs.rs/usbd-dfu) 0.4.0 (2024-03) and [usbd-dfu-rt](https://github.com/jedrzejboczar/usbd-dfu-rt) (last push 2025-01) | Same idea for the older `usb-device` stack; DFU 1.1a with a user memory trait. Example bootloader: [usbd-dfu-example](https://github.com/vitalyvb/usbd-dfu-example) (Bluepill, 2024-03). Control transfer size limited to what `usb-device` allows (128 B default). | Stale; no HS story. Prefer the embassy-usb classes. |
| Vendor ROM DFU | ST F7 ROM DFU runs only on OTG_FS PA11/PA12, not on HS PB14/PB15 (forum, [thread](https://community.st.com/t5/stm32-mcus-products/stm32f7-h7-dfu-bootloader-on-usb-hs/m-p/403133/highlight/true)). AT32F405 ROM DFU appears as `2e3c:df11 "DFU in FS Mode"` and works with `dfu-util --dfuse-address 0x08000000` ([koendv/at32f405-uf2boot README](https://github.com/koendv/at32f405-uf2boot)), but that board's wiring (HS vs FS pins) is unclear, so whether the ROM DFU is reachable over the HS port stays **UNVERIFIED** (conflicts with the Giris note in the untracked research notes). | Good recovery path either way: put the pads out. |
| C reference bootloaders | TinyUSB `examples/device/dfu` and `dfu_runtime` (the latter reboots to the bootloader on DFU_DETACH) ([dfu_runtime](https://github.com/hathach/tinyusb/tree/master/examples/device/dfu_runtime)) and an AT32F402/405 BSP. [koendv/at32f405-uf2boot](https://github.com/koendv/at32f405-uf2boot) is an HS UF2 bootloader for the AT32F405 (QSPI-flash variant, CherryUSB, 8 stars): shows HS in a bootloader works on this chip. | Existing. |

### Flashing in one command

1. App contains the DFU **runtime** interface (class 0xFE, subclass 1, protocol 1) with `bitWillDetach` or relying on host USB reset.
2. `dfu-util -d VID:PID -w -D fw.bin` finds the runtime device, sends DETACH, waits for re-enumeration in DFU mode (default 5 s, `-E`), then downloads ([man page](https://dfu-util.sourceforge.net/dfu-util.1.html)). Raw `.bin` works when the device is not DfuSe; `-s ADDR` is for DfuSe devices only.
3. Cargo runner in `.cargo/config.toml`: `runner = "tools/flash.sh"`, where `tools/flash.sh` runs `rust-objcopy -O binary "$1" fw.bin` then `dfu-util -d VID:PID -w -D fw.bin -R`. About 5 lines. A small Rust wrapper is optional.
4. First flash and recovery: SWD via `probe-rs` (`cargo flash --chip ...`), using the probe-rs target files above. SWD pads stay on the board.

### If the app is corrupt

| Design | Result |
|---|---|
| embassy-boot swap | The bootloader swaps, boots, and if the new app never calls `mark_booted`, the next reset **rolls back** to the old image. This protects against an app that boots but crashes. It does **not** by itself handle a corrupt *active* image whose vector table is garbage (it jumps and hard-faults): we would add a check (stack pointer in RAM, reset vector in flash, optional CRC) and stay in DFU on failure. The STATE partition design is power-fail-safe. |
| Direct-write (ours) | Power loss mid-update leaves a partial app. The bootloader validates SP, reset vector and a CRC at boot; if invalid it stays in DFU mode, so the board can always be reflashed with the same one command (`dfu-util -w`). Cost: no automatic rollback. For a single keyboard with SWD pads this is the better trade. |

### What exists vs what we write

| Item | Exists | We write |
|---|---|---|
| USB DFU class (runtime and DFU mode) | yes (embassy-usb) | handler glue |
| Swap bootloader | yes (embassy-boot, no AT32 crate) | only if we choose it; AT32 NorFlash impl |
| Direct-write bootloader | no | about 400 to 800 lines: flash erase/write, validate, jump, magic-word handoff |
| Magic-word handoff (app to bootloader) | embassy-usb-dfu writes flash state; for direct-write use a RAM word or backup register | few lines |
| HS in the bootloader itself | no Rust reference | USB HS bring-up is needed *again* in the bootloader (same code as the app; share a crate). On F723 this doubles exposure to the HS PHY risk. |
| udev rule, runner script | no | trivial |

**F7 flash note:** the embassy F7 example uses 256 KB partitions on a 2 MB part ([memory.x](https://github.com/embassy-rs/embassy/blob/main/examples/boot/application/stm32f7/memory.x)), because swap needs uniform pages. On the 512 KB F723 a swap layout (16/64/128 KB sectors) is not practical, which is a further reason for direct-write there. On a 256 KB AT32F405 with small pages, embassy-boot swap would fit (about 24 KB bootloader + state + app + app+1 page) but needs the AT32 flash driver.

---

## 4. Plans and time estimates

Focused working days for one person; "weeks" = 5 focused days. Assumes the PCB works and mux/sensor analog is sound. Not padded, but bring-up of new silicon always overruns.

### Rust route (STM32F723, embassy-stm32)

| # | Milestone | Days | Main risk |
|---|---|---|---|
| 1 | Blink: clocks 12 MHz to 216 MHz, probe-rs flash, `defmt-rtt` | 0.5 to 1 | none (chip is supported) |
| 2 | USB enumerate at HS: `Driver::new_hs`, descriptor `bInterval=1`, replug/suspend | 2 to 8 | **High.** No F723 report found; ST threads mention `RCC OTGHSULPIEN` needed even with internal PHY, while embassy sets `ulpien = !phy.internal()` for F7 HS ([otg.rs](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/usb/otg.rs)). Hardware: 3.0 kΩ REXT, VDD12OTGHS cap, crystal accuracy (UNVERIFIED). |
| 3 | ADC read of one sensor | 1 | |
| 4 | Full mux scan: timer or DMA-driven, 5 channels, select lines in one port write, 8 or 16 states | 3 to 6 | embassy ADC for F7 may not give a ready scan loop (UNVERIFIED), so we use PAC registers; D-cache vs DMA buffer; mux settle tuning |
| 5 | HID NKRO (bitmap report + 6KRO boot fallback), 8 kHz poll | 2 to 3 | host-side poll-rate verification |
| 6 | Rapid trigger, rapid tap, SOCD, Fn layer, calibration with persisted bottom-out | 5 to 8 | porting libhmk logic (GPL-3.0 reference; we are GPL-3.0-or-later, so porting is license-compatible) |
| 7 | Config in flash (F7 128 KB sectors, erase stalls) | 2 to 3 | erase stalls the core (see the untracked research notes); only write on change |
| 8 | DFU runtime + direct-write bootloader + runner | 4 to 8 | HS bring-up repeated in the bootloader |
| 9 | Soak, latency measurement, tuning | 3 to 5 | |
| | **Total** | **about 22 to 43 days (4.5 to 9 weeks), most likely about 5 to 6 weeks** | |

### Rust route on AT32F405

Same as above but milestone 1, 2, 3, 4 and 7 each get the HAL work from section 1: **about 7 to 11 weeks**. Plus a second unknown: HS init on a non-ST DWC2 core with the embassy driver.

### C route (libhmk on AT32F405)

| # | Milestone | Days | Main risk |
|---|---|---|---|
| 1 | Build unmodified libhmk target, flash via SWD or ROM DFU | 0.5 to 1 | none |
| 2 | `keyboards/<name>/keyboard.json` for this board (12 MHz, HS, 8:1 mux table, 8 select states, ADC pins, keymap with Fn) | 1 to 2 | pin list must match the real PCB |
| 3 | Enumerate at HS, 8 kHz, key scan, tune `analog.delay` | 2 to 4 | scan-time budget; analog front end |
| 4 | Persist bottom-out calibration, LED PWM (not in upstream) | 2 to 3 | libhmk learns bottom-out live only (the untracked research notes) |
| 5 | Bootloader: either rely on ROM DFU or small TinyUSB DFU-mode bootloader + `dfu_runtime` in the app | 3 to 6 | ROM DFU over HS unverified; keep SP_BOOT path |
| 6 | Soak, latency | 2 to 3 | |
| | **Total** | **about 10 to 19 days (2 to 4 weeks)** | |

### Main risks

| Risk | Rust | C |
|---|---|---|
| HS USB bring-up on new silicon | high on F723 (no reference), high on AT32 (no HAL) | low (libhmk proven on AT32F405 boards at 8 kHz) |
| Analog front end (settling, sensor drive) | same | same |
| Maintenance burden of own HAL/drivers | high on AT32; low on F723 | low |
| Supply of the MCU on JLCPCB/LCSC | F723: thin stock in a snapshot, price about 3 to 4 times a mid-range AT32 (UNVERIFIED) | AT32F405: unverified |
| Bootloader recovery | needs own HS bootloader in Rust | ROM DFU may suffice; TinyUSB examples exist |
| Single-developer project health | embassy is very active (10k stars, daily commits); AT32 PAC/HAL are one-person and weeks old | libhmk active (last main commit 2026-10 per the untracked research notes) |

### Final call

- **Fastest working 8 kHz board:** C + libhmk on the AT32F405, no PCB change.
- **If Rust matters more than time:** change to **STM32F723VET6 (LQFP100)** + embassy-stm32, accept 5 to 6 weeks and the HS bring-up risk. Order one F723 dev board (the [STM32F723E-DISCO](https://github.com/hathach/tinyusb/tree/master/hw/bsp/stm32f7/boards/stm32f723disco) is a TinyUSB BSP target with the internal HS PHY) and prove milestone 2 *before* committing the PCB. That is a cheap, decisive test.
- **Rust on AT32F405** only as a deliberate HAL-writing project, not as the path to a keyboard.

## Sources not reachable or not confirmed

- LCSC and JLCPCB live search returned 403 or not-in-index: all stock claims are snapshots from search results (undated) or UNVERIFIED.
- Peripheral coverage of the AT32F405 SVD (OTGHS, DMA, TMR) was not read; the docs.rs module listing did not enumerate them.
- AN2606 (ST bootloader table), the F723/AT32F405 datasheets and reference manuals were not opened; bootloader-port claims rest on forum posts and the koendv/Giris READMEs.
- Whether embassy-stm32 ADC offers DMA scan on F4/F7 was not confirmed (the `v2` ADC is for other families per its module doc; F7 uses another driver I did not read).
