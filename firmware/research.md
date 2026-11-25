# Firmware research: analog magnetic 76-key ortholinear

Researched 2026-11-25 from public source and web pages only. Labels: **[read]** means I read the source code myself (in a throwaway clone). **[web]** means a web page states it. **UNVERIFIED** means I could not confirm it.

## Summary

1. **Recommended base: [libhmk](https://github.com/peppapighs/libhmk)** (C, TinyUSB, PlatformIO). It is the only mature open project that has analog mux+ADC scanning, rapid trigger, auto-calibration, NKRO, layers, a bootloader keycode and 8 kHz USB HS polling. It also supports a JSON board definition and has a near-twin board: [LE75HE](https://github.com/leenknegt-eu/LE75HE), a 75-key 15×5 ortholinear running libhmk.
2. **License: GPL-3.0-or-later.** This matches the project default. libhmk's main file headers say "version 3 … or any later version" [read].
3. **MCU implication: libhmk's 8 kHz / USB HS path exists only for the AT32F405.** Its two drivers are `at32f405xx` (HS) and `stm32f446xx` (FS only, so 1 kHz) [read]. **On an AT32F405 the port is a `keyboard.json` file. On an STM32F723 we must write a new MCU driver** (5 small files, about 600 lines) plus a bootloader (see risk 3).
4. **STM32F723 is still viable.** TinyUSB drives the F723 on-chip HS PHY ([dwc2_stm32.h](https://github.com/hathach/tinyusb/blob/master/src/portable/synopsys/dwc2/dwc2_stm32.h)), and [kbhe](https://github.com/Fefe-Nayz/kbhe-monorepo) is an F723 (LQFP100) Hall-effect board running TinyUSB at 8 kHz. kbhe has no license, so it can only be read as a reference.
5. **Firmware recommendation to the PCB agent: prefer the AT32F405** (zero driver work, proven by 3 boards). Keep the F723 only if its other advantages matter. Either way, use a **12 MHz HSE crystal**, which works for both.
6. **Risk 1, scan rate:** with 16:1 muxes, a full scan is 16 mux steps. At libhmk's default 20 µs settle delay that is about 370 µs per scan, roughly 2.7 kHz, below the 8 kHz poll. Fixes: tune the settle delay (it is a `keyboard.json` field) and/or use 8:1 muxes or two select buses.
7. **Risk 2, calibration:** libhmk captures the rest value in a 500 ms window at power-up and learns bottom-out live, without saving it. A key touched at plug-in or not yet bottomed out reads wrong. Plan: persist per-key bottom-out values.
8. **Risk 3, bootloader:** the STM32F7 ROM DFU reportedly runs only on OTG_FS PA11/PA12 ([ST forum](https://community.st.com/t5/stm32-mcus-products/stm32f7-h7-dfu-bootloader-on-usb-hs/m-p/403133/highlight/true)). With USB-C wired to the HS PHY, a Fn bootloader key would need our own HS bootloader. For the AT32F405 the sources conflict (UNVERIFIED).
9. **Risk 4, F7 specifics:** D-cache vs DMA buffers, and slow 128 KB flash-sector erases that stall the core (they affect libhmk's flash-backed config). libhmk has no LED support, so the single PWM LED channel is about 30 lines we add.
10. **Steno:** plain NKRO HID is enough for Plover. Plover HID is now built into Plover ([plover-machine-hid](https://github.com/dnaq/plover-machine-hid)) and is an optional extra.

---

## 1. Existing open-source analog firmware

| Project | License | Maturity / activity | MCUs | USB HS / 8 kHz | Scan | Features | Porting |
|---|---|---|---|---|---|---|---|
| **[libhmk](https://github.com/peppapighs/libhmk)** | GPL-3.0 | 175★. Last `main` commit 2026-10-11 ("fix HS polling interval") [read]. Boards: he16, he60, he60-v2, m256-whe [read]. | AT32F405 (`genericAT32F405RCT7`), STM32F446 [read] | Yes on AT32F405: `"port": "hs"`, `bInterval=1` = 125 µs, with a 1 kHz fallback option [read: `src/usb_descriptors.c`] | 1 ADC + DMA. Each DMA interrupt advances the mux select lines, then a timer waits `ADC_SAMPLE_DELAY` (default 20 µs) before the next sequence [read: `src/hardware/at32f405xx/analog.c`]. Raw (un-muxed) inputs also supported. | Per-key actuation, rapid trigger and continuous RT, auto-calibration, NKRO with 6KRO BIOS fallback, up to 8 layers, `MO(n)`, `SP_BOOT`, tap-hold/DKS/macros, SOCD, XInput, wear-levelled flash config, web configurator [hmkconf](https://hmk.prasertsuk.com) ([README](https://github.com/peppapighs/libhmk#readme)). **No LEDs** ([README](https://github.com/peppapighs/libhmk#readme)). | `keyboards/<name>/keyboard.json` (mux select pins, mux input pins, key matrix, calibration, keymaps, actuation) plus optional `config.h`, then `python setup.py -k <name>`. A new MCU needs `hardware/<mcu>/`, `src/hardware/<mcu>/{analog,board,flash,timer,crc32}.c`, a linker script and a `Driver` entry in `scripts/drivers.py` [read]. Maintainer: "implement a driver for the MCU … look at the existing driver for STM32F446" ([issue #1](https://github.com/peppapighs/libhmk/issues/1)). |
| **[Giris](https://github.com/dubnubdubnub/Giris)** | Apache-2.0 (firmware), CERN-OHL-P (hardware) | 5★, 78 commits, started 2026-05 [read]. Bring-up stage: 6-key dev pad running, keyboard output "gated off at boot", no keymap, layers or rapid trigger yet [read: `fw/README.md`, `fw/src/keys.c`]. | AT32F405 only (Artery BSP) | Yes. Measured about 7,900 reports/s at the host and 8,000/s on the device, on macOS and Windows ([fw/README](https://github.com/dubnubdubnub/Giris/tree/main/fw)) | Timer-triggered ADC with DMA ping-pong across two TMUX1574 banks at 8 kHz [read] | Raw-HID viewer, 8 kHz split link, KVM mode | No board abstraction yet. Useful as a reference for the scan engine and for its `ratetest.py` / `usb-check.py` tools. Known issue: a Windows soak test ended with a hidapi read error ([fw/README](https://github.com/dubnubdubnub/Giris/tree/main/fw)). |
| **[kbhe-monorepo](https://github.com/Fefe-Nayz/kbhe-monorepo)** | **No license file** (all rights reserved), so read only | 11★, pushed 2026-11 | **STM32F723VET (LQFP100)** [read: `firmware/kbhe.ioc`] | Yes. TinyUSB HS on the internal PHY (PB14/PB15, REXTPHYHS), `bInterval=1` for 8 kHz [read] | 8:1 muxes, 11 inputs on ADC1, 3-cycle sampling, design target of "one full-board scan every 125 µs" [read] | RT, SOCD, calibration, LUT, LEDs, custom RAW-HID bootloader [read] | Proves the F723 + TinyUSB HS + 8 kHz HE combination works. The code cannot be copied. |
| **[Keychron QMK fork](https://github.com/Keychron/qmk_firmware)**, branch `hall_effect_playground` | GPL-2.0 | 1,218★, branch last commit 2025-12 [read via API] | HE boards are STM32F401 (e.g. `k10_he/info.json`) [read] | No: F401 is full-speed only, so 1 kHz. Keychron's "8K" HE boards exist ([Guru3D](https://www.guru3d.com/story/keychron-q1-he-8k-brings-hall-effect-precision-and-8-khz-polling/)), but **I found no public source for them (UNVERIFIED)**. | ChibiOS ADC driver, one channel per row [read: `analog_matrix_scan.c`] | RT, SOCD, profiles, XInput, VIA/Launcher | QMK board folders. The HE code is a fork-only add-on, wireless-heavy. |
| **[MKF](https://mkf.gg/)** (Keychron) | GPL-3.0 (stated) | Source "link pending" on the site ([mkf.gg](https://mkf.gg/)); a report says the repo held only a license file ([Techtroduce](https://www.techtroduce.com/keychron-open-source-magnetic-keyboard-firmware)) | UNVERIFIED | Claims 8 kHz | UNVERIFIED | RT, SOCD, gamepad | Not usable yet. |
| **Wooting** | Firmware closed. [Analog SDK](https://github.com/WootingKb/wooting-analog-sdk) is MPL-2.0 (host side only) | n/a | n/a | n/a | n/a | n/a | Wooting decided open-sourcing the firmware "doesn't make sense … right now" ([Wooting blog](https://wooting.io/post/wooting-developer-portal-the-future-of-analog-input-keyboards)). [openwoot](https://github.com/Mewski/openwoot) (MIT, 1★, brand new) targets Wooting hardware only. |
| **[RMK](https://github.com/rmk-rs/rmk)** (Rust/Embassy) | Apache-2.0 | 1.8k★, very active | STM32, nRF, RP2040, ESP32 | HS not established for HE | Upstream ADC input devices exist only for nRF, RP2040 and ESP32, with **no Hall-effect matrix** [read: repo tree]. A third-party Q6 HE port ([docs](https://fuchskurt.github.io/keychron_q6_he_rmk/rmk_q6_he_ansi/matrix/analog_matrix/struct.AnalogHallMatrix.html)) now returns 404 on GitHub (UNVERIFIED). | — | We would write the analog layer ourselves. |
| **ZMK** | MIT | — | nRF/RP2040 focus | No 8 kHz | Community HE modules exist (e.g. [zmk-depth-mod](https://github.com/Palpatineli/zmk-depth-mod) builds on a "zmk hall effect module"), details UNVERIFIED | — | Not suitable for an 8 kHz wired board. |
| Others | [minipad-firmware](https://github.com/minipadKB/minipad-firmware) GPL-3.0 (RP2040, last push 2024-06); [oholeo](https://github.com/zhangqili/oholeo-keyboard-firmware) GPL-3.0 (RT, DKS, 5 layers, NKRO; MCU UNVERIFIED); [macrolev](https://github.com/heiso/macrolev) (no license, STM32F411); [PMK](https://github.com/Charading/pmk) (RP2040/RP2350, CD74HC4067 muxes, no license); [woodox](https://github.com/maxaudron/woodox) (Rust, RP2040, 1 kHz) | | | All FS (≤1 kHz) or unlicensed | | | |

**Twin board:** [LE75HE](https://github.com/leenknegt-eu/LE75HE) (GPL-3.0) is a 75-key XD75 15×5 ortholinear. It uses an AT32F405RCT7, a 12 MHz crystal, 10× 8:1 SN74LV4051A muxes and DRV5055A3 sensors, and its libhmk `keyboard.json` includes a Fn layer with a Bootloader key. Its README says the hardware is "not yet fabricated or verified".

## 2. Recommendation: libhmk

**Why libhmk:**
- It is the only candidate with every feature we need, already working at 8 kHz on real boards.
- Static settings are just compile-time defaults: `keymap`/`keymaps` and `actuation.actuation_point` in `keyboard.json`, plus `DEFAULT_*` macros in `config.h` [read: `include/eeconfig.h`, `scripts/schema/keyboard.py`]. The hmkconf configurator comes for free.
- GPL-3.0 matches the project default.
- Its mux model already matches ours: shared select lines, N mux outputs each on an ADC channel, and a `matrix[select_state][input] = key+1` table whose size must be `1 << num_select_pins`, so 4 select lines (16:1) are allowed [read].

**Why not the others:**
- Giris is Apache-2.0 and cleaner to fork, but has no keymap/RT/layers yet.
- kbhe has the right MCU but no license.
- Keychron is GPL-2.0, FS-only in public, and depends on QMK/ChibiOS.
- RMK has no HE matrix.

**Porting work, AT32F405 path (small):**
1. Add `keyboards/steno76/keyboard.json`:
   - `driver: at32f405xx`, `hse_value: 12000000`, `usb.port: "hs"`.
   - `mux.select`: 4 pins. `mux.input`: 5 ADC pins. `matrix`: 16×5 table.
   - `calibration`: rest and bottom-out from the sensor.
   - Keymap: layer 0 plus Fn layer with `SP_BOOT`.
   - `num_layers: 2`.
2. Tune `analog.delay` (the mux settle time).
3. Add an LED PWM driver (TMR channel, global brightness). No LED code exists upstream.

**Porting work, STM32F723 path (moderate):**
1. Add `stm32f723xx` to `scripts/drivers.py`:
   - PlatformIO board `disco_f723ie` exists in [platform-ststm32](https://github.com/platformio/platform-ststm32/tree/develop/boards).
   - TinyUSB mcu `stm32f7`.
   - Flash sectors: 4×16K, 64K, 3×128K for 512 KB. This is the same layout libhmk already handles for the F446 ([RM0431](https://www.st.com/resource/en/reference_manual/rm0431-stm32f72xxx-and-stm32f73xxx-advanced-armbased-32bit-mcus-stmicroelectronics.pdf); exact layout from memory, so check it).
   - ADC pin list PA0–7, PB0–1, PC0–5, the same as F446.
2. Copy `src/hardware/stm32f446xx/*` to `stm32f723xx/`. The STM32Cube HAL ADC/DMA/TIM APIs are close between F4 and F7. Change:
   - Clock: 12 MHz HSE → 216 MHz SYSCLK, 48 MHz from PLLQ.
   - USB HS: `__HAL_RCC_USB_OTG_HS_CLK_ENABLE` plus `__HAL_RCC_OTGPHYC_CLK_ENABLE` and `HSE_VALUE=12000000`. TinyUSB then sets up the PHY PLL, which it supports for HSE 12/12.5/16/24/25/32 MHz ([dwc2_stm32.h](https://github.com/hathach/tinyusb/blob/master/src/portable/synopsys/dwc2/dwc2_stm32.h)).
   - The OTG_HS interrupt handler.
3. Cortex-M7 cache: put `adc_buffer` in DTCM (0x2000_0000) or a non-cacheable MPU region, or leave the D-cache off. Otherwise the CPU reads stale DMA data. UNVERIFIED whether libhmk's code paths assume no cache.
4. Flash config: F7 128 KB sector erases take on the order of a second and stall instruction fetch (kbhe's `flash_storage.h` warns about stalls "far longer than one 125 µs scan period" [read]). Keep the wear-levelling area small or in 16 KB sectors, and only write on config changes.
5. Bootloader: see §3. Either write our own HS DFU bootloader (about 16–32 KB at 0x0800_0000, using TinyUSB's DFU class) or accept SWD-only reflashing.
6. LED PWM driver, as in the AT32 path.

**Both paths:** persist per-key bottom-out values after a guided "press every key" calibration. Add a raw-HID or debug command to dump rest/bottom/live ADC values (libhmk's `commands.c` already exposes key state to hmkconf [read]).

## 3. What the PCB must provide

### MCU-independent

| Item | Requirement | Why |
|---|---|---|
| Mux outputs | 5 CD74HC4067 `COM` pins → 5 ADC1 channels from the list PA0–PA7, PB0, PB1, PC0–PC5 (both MCUs use this list in libhmk [read]). Keep them off PA11/PA12/PA13/PA14. | libhmk converts all mux outputs in one ADC1 sequence per select state. |
| Mux select | 4 GPIOs, ideally on **one port**, consecutive (e.g. PC6–PC9 or PB4–PB7), shared by all 5 muxes. Mux `EN` tied low. | One-write select change. libhmk accepts any pins [read]. |
| Spare channels | 80 channels − 76 keys = 4 spare. Tie them to GND (as LE75HE does), or one to a mid-rail divider as an ADC self-test. | Unconnected inputs float and confuse diagnostics. |
| Scan speed option | Strongly consider **8:1 muxes (10× 74HC4051/SN74LV4051A, 3 select lines)**, or two independent select buses (5 muxes as 3+2). | 16 steps × (settle + about 3 µs conversion) must fit in 125 µs for true 8 kHz scans, so settle must be ≤ ~4.5 µs. libhmk boards use 8:1 muxes; kbhe uses 8:1 [read]; Giris interleaves two banks so one settles while the other converts [read]. |
| Analog supply | Clean 3.3 V for sensors, muxes and VDDA/VREF+ (separate LDO or ferrite, as LE75HE does). Sensors are ratiometric, so they should share the ADC reference supply. | Noise floor sets the usable rapid-trigger resolution. |
| Sensor output | Follow the sensor datasheet on output capacitors: DRV5055/56 must not have a capacitor directly on OUT without a series resistor ([LE75HE README](https://github.com/leenknegt-eu/LE75HE), citing TI). The TMR2617S output impedance and drive are **UNVERIFIED**. If it is a high-impedance bridge, the 3-cycle ADC sampling libhmk uses (`ADC_SAMPLETIME_3CYCLES` [read]) is too short. Add footprints for an RC per mux output (e.g. 100 Ω + small C). | Settling time and accuracy. |
| LED PWM | One timer-channel pin (F723 e.g. PA8 = TIM1_CH1 or PB6 = TIM4_CH1; AT32 equivalent) → low-side MOSFET for all LEDs. | Global brightness only. |
| SWD | 10-pin 1.27 mm Cortex debug header or Tag-Connect: SWDIO (PA13), SWCLK (PA14), NRST, 3V3, GND, optional SWO (PB3). | Bring-up and recovery. Non-negotiable. |
| Reset / BOOT0 | NRST button or pad. BOOT0 10 kΩ pull-down plus button or pad to 3V3. | ROM bootloader entry. |
| Test points | 3V3, VDDA, one mux COM, one select line, the LED PWM net, and a spare GPIO for a scan-timing strobe. | Milestone checks in §5. |

### STM32F723 specifics

- **Crystal:** 12 MHz HSE (supported by the PHY PLL; [dwc2_stm32.h](https://github.com/hathach/tinyusb/blob/master/src/portable/synopsys/dwc2/dwc2_stm32.h)). kbhe uses 16 MHz [read].
- **USB HS (internal PHY):**
  - Routing: PB14 = OTG_HS_DM, PB15 = OTG_HS_DP, as a 90 Ω differential pair with ESD (e.g. USBLC6-2) at the connector.
  - REXTPHYHS: **3.0 kΩ ±1% to GND** ([AN4879](https://www.st.com/resource/en/application_note/an4879-usb-hardware-design-guidelines-for-stm32-microcontrollers-stmicroelectronics.pdf)).
  - VDD12OTGHS: decoupling (2.2 µF reported by a working design in an [ST forum thread](https://community.st.com/stm32-mcus-products-25/stm32f723-usb-hs-phy-finally-95256); confirm against the datasheet).
  - Both LQFP100 and LQFP144 work for the firmware: kbhe uses the PHY on LQFP100 [read], and the firmware needs fewer than 20 pins.
- **VBUS:** not required. libhmk disables VBUS sensing and forces B-valid [read: `stm32f446xx/board.c`].
- **Bootloader reachability:**
  - The F7 ROM DFU reportedly runs only on OTG_FS ([ST forum](https://community.st.com/t5/stm32-mcus-products/stm32f7-h7-dfu-bootloader-on-usb-hs/m-p/403133/highlight/true); AN2606 not checked directly, UNVERIFIED). So **bring PA11/PA12 to pads** (or a small JST-SH header) for ROM DFU recovery.
  - Do not stub them onto the HS pair: a stub on a 480 Mb/s line hurts signal integrity.
  - The Fn bootloader key then needs our own HS bootloader. Reserve the first flash sectors (16–32 KB) for it.
  - Also bring out USART1 (PA9/PA10) or USART3 pads as a debug console and a ROM UART-bootloader fallback.

### AT32F405 specifics

- **Crystal:** 12 MHz HSE. libhmk's AT32 driver assumes 12 MHz for the 216 MHz PLL [read: `board.c`].
- **USB HS:** dedicated OTGHS1_D−/D+ pins and OTGHS1_R with **12 kΩ to GND** ([LE75HE README](https://github.com/leenknegt-eu/LE75HE); datasheet not checked).
- **Bootloader over the HS port is contested:**
  - Giris: the ROM bootloader is "on OTG_FS (PA11/PA12) only … J3 [HS] cannot reach the factory bootloader" ([fw/README](https://github.com/dubnubdubnub/Giris/tree/main/fw)).
  - The HE60 and LE75HE READMEs say "hold BOOT while plugging in" on HS-only boards ([he60-v2 README](https://github.com/peppapighs/libhmk/tree/main/keyboards/he60-v2), [LE75HE](https://github.com/leenknegt-eu/LE75HE)).
  - **UNVERIFIED.** Bring PA11/PA12 to pads either way.

## 4. Measuring latency and scan rate

| What | How | Published reference numbers |
|---|---|---|
| USB poll rate | Make the device send a report every interval (raw-HID counter) and count reports per second on the host. Separately check the descriptor reports HS (480 Mb/s) and `bInterval=1`. Giris ships `ratetest.py` and `usb-check.py` for exactly this ([fw/README](https://github.com/dubnubdubnub/Giris/tree/main/fw)). On Linux, `usbmon` / Wireshark timestamps give per-transfer intervals. | Giris: 8,000 reports/s on the device, 7,883–7,902/s observed on the host (macOS, Windows 11) ([fw/README](https://github.com/dubnubdubnub/Giris/tree/main/fw)). |
| Scan rate | Toggle a spare GPIO once per full mux cycle (in the DMA-complete interrupt when the select state wraps to 0) and read the frequency on a logic analyzer. Also expose a scan counter over raw HID. | Pulsar PCMK 2 HE: 5,500 Hz scan at 8,000 Hz poll (vendor, [X post](https://x.com/PulsarGears/status/1853286881053847728)). Wooting 80HE claims every key scanned at 8 kHz ([Wooting blog](https://wooting.io/post/wooting-80he-the-true-polling-rate)). Wooting itself warns that "8K" claims are often USB-side only. |
| Firmware latency (crossing to USB) | GPIO high when a key's distance crosses actuation, then time to the matching HID packet on a HS-capable USB analyzer (e.g. [Cynthion](https://greatscottgadgets.com/cynthion/), open hardware). Expected bound: ≤ 1 scan + 1 poll = 250 µs at 8 kHz. | — |
| Physical end-to-end | RTINGS method: a solenoid presses the key, copper tape on the keycap marks first contact, and a USB analyzer captures the report ([How we test](https://www.rtings.com/keyboard/learn/how-we-test), [TB 1.4.1](https://www.rtings.com/keyboard/tests/changelogs/1-4-1)). For a magnetic board, the optocoupler trick ([keyboard-latency-tester](https://github.com/joelspadin/keyboard-latency-tester)) does not apply. Use a solenoid, or move the magnet with a coil. Randomise the press timing so it does not lock step with the scan. | RTINGS Wooting 80HE multi-key ≈ 0.5 ms wired (search-result snippet of the paywalled [changelog](https://www.rtings.com/keyboard/tests/changelogs/1-4-1); **UNVERIFIED**). Pulsar PCMK 2: 537 µs average (vendor, method unpublished, [X](https://x.com/PulsarGears/status/1853286881053847728)). Igor's Lab: Chilkey SF60 HE 7.6 ms with LDAT, which includes the display, so it is not comparable ([igorslab](https://www.igorslab.de/en/chilkey-sf60-he-review-compact-60-percent-hall-effect-8000-hz/)). |
| Filter lag | libhmk applies an EMA with α = 1/16 per main-loop pass, not per ADC frame [read: `src/matrix.c`, `MATRIX_EMA_ALPHA_EXPONENT 4`]. The effective lag therefore depends on loop speed. Measure it with a step input: press a key sharply and compare the raw ADC trace with the filtered distance. | — |

**Targets for this board** (derived, not published): full-board scan ≥ 8 kHz, host-observed ≥ 7,800 reports/s, actuation-to-packet ≤ 250 µs at the 99th percentile, no dropped or duplicated presses over a 10-minute steno soak.

## 5. Porting plan

Each milestone is listed with how to verify it.

| # | Milestone | Verify |
|---|---|---|
| 0 | Toolchain: build an unmodified libhmk target (`python setup.py -k he60-v2 && pio run`) | `.bin` produced, no warnings in our files |
| 1 | **Blink:** board boots on HSE, PLL at 216 MHz, LED PWM pin toggles. (F723: new `board.c` clock code first.) | SWD attach. Logic analyzer shows the toggle frequency matching the clock maths. `SystemCoreClock` read over SWD = 216 MHz |
| 2 | **USB enumerate (HS):** TinyUSB HID device only | `lsusb -t` shows 480M. Descriptor dump shows `bInterval=1`. Survives 50 replugs and host suspend/resume (libhmk had an AT32 suspend bug, [#8](https://github.com/peppapighs/libhmk/issues/8)) |
| 3 | **Single-key ADC read:** one mux output, select lines fixed | Raw value streamed over raw HID. Rest stable within a few counts. Pressing the key gives a monotonic change in the expected direction (set `invert_adc` if needed) |
| 4 | **Full scan:** all 5 muxes × 16 states, `matrix` table filled | Viewer shows 76 live channels with the 4 spares reading 0. Pressing each key moves exactly one channel (scripted key-by-key check). Scan-strobe GPIO frequency recorded. Tune `analog.delay` down until adjacent-channel crosstalk appears, then back off by 2× |
| 5 | **Calibration:** rest window at boot, bottom-out learning, and persisted per-key bottom-out (our addition) | After calibration every key reads 0 at rest and 255 at bottom-out (±3). Replug with no presses: values unchanged. Hold a key during plug-in and confirm the guard detects it |
| 6 | **NKRO HID at 1 kHz** (`high_polling_rate_enabled=false`, HS `bInterval=4`) | All 76 keys pressed together reported (NKRO bitmap). Plover with keyboard input: a full steno chord (all keys) registers. BIOS / boot protocol falls back to 6KRO |
| 7 | **8 kHz** | Raw-HID counter at ≥ 7,800/s on the host. Scan strobe ≥ 8 kHz, or record the real figure and fix the mux/settle design. 10-minute soak, 0 sequence gaps |
| 8 | **Fn layer and LEDs:** `MO(1)`, `SP_BOOT` on Fn, PWM brightness | Fn+key gives the layer-1 code. `SP_BOOT` lands in the bootloader (ROM DFU on AT32, our HS DFU on F723) and the board reflashes. LED brightness steps visible, no scan-rate drop with LEDs on (scan strobe unchanged) |
| 9 | **Latency** | Actuation-GPIO to USB-packet on an analyzer: report the median and 99th percentile. Physical solenoid test if a rig is available |
| 10 | Optional: Plover HID or GeminiPR | Plover's machine setting recognises the device. Chords identical to keyboard mode |

## Sources not reachable or not checked

- RTINGS review bodies (paywalled, JS-rendered). The AT32F405 and STM32F723 datasheets and the ST AN2606 bootloader table were not opened directly; the claims that depend on them are marked above.
- Scratch clones (libhmk, Giris, kbhe) were made under `~/.cache/fw-research` and deleted afterwards.
