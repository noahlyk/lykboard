//! Fault visibility: the board's counters, self-test, reset cause and stack mark, and the `Request::Diag` answers.
//!
//! What the board counts about itself, the boot self-test, the reset cause, the stack high-water mark, and the two
//! answers that carry them to `lykboard-calib status` / `lykboard-bench`.
//!
//! Everything here is pure: the app reads the registers and the clock, this module decides what they mean (and
//! the host tests check the decoding). The counters are plain `u32`s kept by the app in atomics; they are read by
//! the vendor command and never reset except at power-up.
//!
//! Layout version [`DIAG_VERSION`] is byte 2 of both answers; a host that sees another version shows the raw
//! numbers it can and says so. New fields go at the end of a page, and a page that outgrows 64 bytes becomes a new page.

use crate::flash_layout;

/// Layout version of the two `Diag` answers.
pub const DIAG_VERSION: u8 = 1;

/// Stack words are painted with this at boot; the high-water mark is the lowest word that is not it any more.
pub const STACK_PAINT: u32 = 0xC5C5_C5C5;

/// Bytes of stack used at most.
///
/// From the painted region `words` (lowest address first; the stack grows down, so
/// the untouched part is a run of [`STACK_PAINT`] at the start). A used word that happens to equal the paint
/// counts as unused, which can only under-report by that word.
pub fn stack_used(words: &[u32]) -> u32 {
    let untouched = leading_paint(words);
    ((words.len() - untouched) * 4) as u32
}

/// The bootloader runs at every reset and clears RCC_CSR's flags, so it leaves what it read in a RAM word for the app:
/// the flags (bits 31..25 of RCC_CSR) with this marker below them.
const CAUSE_MARK: u32 = 0x0000_5AA5;

pub const fn pack_cause(csr: u32) -> u32 {
    (csr & 0xFE00_0000) | CAUSE_MARK
}

/// The cause from that word, `None` if it was never written (a firmware flashed without the bootloader: the app
/// then reads RCC_CSR itself).
pub const fn unpack_cause(word: u32) -> Option<ResetCause> {
    if word & 0x01FF_FFFF == CAUSE_MARK {
        Some(ResetCause::from_csr(word))
    } else {
        None
    }
}

/// Number of leading [`STACK_PAINT`] words.
pub fn leading_paint(words: &[u32]) -> usize {
    words.iter().take_while(|&&w| w == STACK_PAINT).count()
}

/// Why the chip last reset, from RCC_CSR (bits 31..25; the app clears them after reading so the next reset is
/// seen on its own).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ResetCause(pub u8);

impl ResetCause {
    pub const LOW_POWER: u8 = 1 << 0;
    pub const WINDOW_WATCHDOG: u8 = 1 << 1;
    pub const WATCHDOG: u8 = 1 << 2;
    pub const SOFTWARE: u8 = 1 << 3;
    pub const POWER_ON: u8 = 1 << 4;
    pub const PIN: u8 = 1 << 5;
    /// Brown-out: the supply dropped below the BOR level (2.1 to 3.6 V depending on the option byte).
    pub const BROWN_OUT: u8 = 1 << 6;

    /// From the RCC_CSR value (LPWRRSTF 31, WWDGRSTF 30, IWDGRSTF 29, SFTRSTF 28, PORRSTF 27, PINRSTF 26, BORRSTF 25).
    pub const fn from_csr(csr: u32) -> Self {
        const fn b(csr: u32, bit: u32, flag: u8) -> u8 {
            if csr & (1 << bit) != 0 { flag } else { 0 }
        }
        Self(
            b(csr, 31, Self::LOW_POWER)
                | b(csr, 30, Self::WINDOW_WATCHDOG)
                | b(csr, 29, Self::WATCHDOG)
                | b(csr, 28, Self::SOFTWARE)
                | b(csr, 27, Self::POWER_ON)
                | b(csr, 26, Self::PIN)
                | b(csr, 25, Self::BROWN_OUT),
        )
    }

    pub const fn has(self, flag: u8) -> bool {
        self.0 & flag != 0
    }

    /// A reset the keyboard did not ask for: a watchdog, the low-power reset, or a brown-out without a power-on. (The
    /// F723 sets BORRSTF at every power-on too: a plain plug-in reads "power-on, brown-out, reset pin", seen on the
    /// board 2026-12-28.)
    pub const fn unexpected(self) -> bool {
        self.0 & (Self::LOW_POWER | Self::WINDOW_WATCHDOG | Self::WATCHDOG) != 0
            || (self.has(Self::BROWN_OUT) && !self.has(Self::POWER_ON))
    }

    /// Names of the flags set, for the host.
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        const NAMES: [(u8, &str); 7] = [
            (ResetCause::POWER_ON, "power-on"),
            (ResetCause::BROWN_OUT, "brown-out"),
            (ResetCause::PIN, "reset pin"),
            (ResetCause::SOFTWARE, "software"),
            (ResetCause::WATCHDOG, "watchdog"),
            (ResetCause::WINDOW_WATCHDOG, "window watchdog"),
            (ResetCause::LOW_POWER, "low-power"),
        ];
        NAMES
            .into_iter()
            .filter(move |&(f, _)| self.0 & f != 0)
            .map(|(_, n)| n)
    }
}

/// Why the app stopped itself last time, if it did.
///
/// Written just before its own resets (the bootloader request, a panic or a fault, the cable restart, the power switch,
/// a trip of the brown-out guard) into a reserved RAM word
/// (`flash_layout::STOP_REASON_ADDR`), and read and cleared at the next boot. It survives the reset, the bootloader
/// and a DFU download (the bootloader starts the new app without a reset), not a power cycle. A watchdog reset or a
/// power-down reset cannot write it: then it reads [`StopReason::NONE`] and the reset cause says the rest. This is what tells
/// a board found in DFU mode by a stray Fn+B (`BOOT_KEY`) from one sent there by crashes (`PANIC` / `FAULT`, with the
/// crash-loop rule).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StopReason(pub u8);

impl StopReason {
    pub const NONE: u8 = 0;
    /// The bootloader key combination (Fn+B, `keymap::Extra::Bootloader`).
    pub const BOOT_KEY: u8 = 1;
    /// The vendor command (`lykboard-calib bootloader`).
    pub const BOOT_COMMAND: u8 = 2;
    /// A DFU detach from the host (`cargo fw-flash`, `dfu-util`).
    pub const DFU_DETACH: u8 = 3;
    /// A panic (the crash counter counted it).
    pub const PANIC: u8 = 4;
    /// A HardFault (counted as a crash too).
    pub const FAULT: u8 = 5;
    /// The cable was plugged or unplugged: the app restarts as the other keyboard.
    pub const CABLE: u8 = 6;
    /// The power switch was out and is back in (`power_off`, then a reset).
    pub const SWITCH: u8 = 7;
    /// The brown-out guard tripped: VDD fell below the PVD level (`pvd::LEVEL`, 2.85-2.99 V) and came back, then a
    /// reset (`lykboard_board::pvd`). The detail byte is the LED estimate on the wire then ([`Self::led_ma`]).
    pub const BROWN_OUT: u8 = 8;
    const LAST: u8 = Self::BROWN_OUT;

    /// Marker in bits 16-31; bits 8-15 hold the detail ([`Self::pack_detail`]), [`Self::NO_DETAIL`] otherwise.
    const MARK: u32 = 0x570F_0000;
    /// The detail byte of a reason without one (the word is then what older firmware wrote: `0x570F_51xx`).
    pub const NO_DETAIL: u8 = 0x51;

    /// The RAM word for this reason.
    pub const fn pack(self) -> u32 {
        self.pack_detail(Self::NO_DETAIL)
    }

    /// The RAM word for this reason with a detail byte.
    pub const fn pack_detail(self, detail: u8) -> u32 {
        Self::MARK | (detail as u32) << 8 | self.0 as u32
    }

    /// The reason in a RAM word; [`Self::NONE`] for anything this module did not write (power-up garbage).
    pub const fn unpack(word: u32) -> Self {
        Self::unpack_detail(word).0
    }

    /// The reason and its detail byte (0 with [`Self::NONE`]). Only [`Self::BROWN_OUT`] carries a detail; the other
    /// reasons must have [`Self::NO_DETAIL`] there, so a garbage word is still very unlikely to read as one.
    pub const fn unpack_detail(word: u32) -> (Self, u8) {
        let (reason, detail) = (word as u8, (word >> 8) as u8);
        if word & 0xFFFF_0000 == Self::MARK
            && (reason == Self::BROWN_OUT || reason <= Self::LAST && detail == Self::NO_DETAIL)
        {
            (Self(reason), detail)
        } else {
            (Self(Self::NONE), 0)
        }
    }

    /// The detail byte for [`Self::BROWN_OUT`]: the LEDs' estimated current (`steno_leds::power`) of the frame on
    /// the wire, in 2 mA steps (254 = 508 mA or more), or 0 with the LED supply off.
    pub const fn led_detail(powered: bool, ma: u32) -> u8 {
        if !powered {
            0
        } else if ma >= 508 {
            254
        } else if ma < 2 {
            1
        } else {
            (ma / 2) as u8
        }
    }

    /// [`Self::led_detail`] back: `None` with the LED supply off, else the estimate in mA (to 2 mA).
    pub const fn led_ma(detail: u8) -> Option<u32> {
        if detail == 0 {
            None
        } else {
            Some(detail as u32 * 2)
        }
    }

    pub const fn name(self) -> &'static str {
        match self.0 {
            Self::BOOT_KEY => "bootloader key (Fn+B)",
            Self::BOOT_COMMAND => "bootloader command (lykboard-calib bootloader)",
            Self::DFU_DETACH => "DFU detach (a flash tool)",
            Self::PANIC => "panic",
            Self::FAULT => "hard fault",
            Self::CABLE => "restart for the cable",
            Self::SWITCH => "power switch off and on",
            Self::BROWN_OUT => "brown-out guard (VDD fell below about 2.9 V)",
            _ => "none recorded",
        }
    }
}

/// Boot self-test word. Bit set = that check passed; [`SelfTest::RAN`] says the test ran at all (0 = an old or
/// unrun firmware).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelfTest(pub u32);

impl SelfTest {
    /// HSE and the PLL ready, the PLL is the system clock.
    pub const CLOCKS: u32 = 1 << 0;
    /// The flash size register reads 512 KB and the layout constants are consistent (`flash_layout`).
    pub const FLASH_MAP: u32 = 1 << 1;
    /// The internal reference read through ADC1 is in a plausible range and its factory value is programmed.
    pub const ADC_REF: u32 = 1 << 2;
    /// The analog supply computed from that reading is 3.0 to 3.6 V (the sensors' 3V3A).
    pub const VDDA: u32 = 1 << 3;
    /// The OTG core's ID register answers (not 0, not all ones).
    pub const OTG_ID: u32 = 1 << 4;
    /// The USB HS PHY's regulator reports ready and its PLL is enabled.
    pub const USB_PHY: u32 = 1 << 5;
    pub const RAN: u32 = 1 << 31;
    /// Every check there is.
    pub const ALL: u32 =
        Self::CLOCKS | Self::FLASH_MAP | Self::ADC_REF | Self::VDDA | Self::OTG_ID | Self::USB_PHY;

    pub const fn passed(self) -> bool {
        self.0 & Self::RAN != 0 && self.0 & Self::ALL == Self::ALL
    }

    pub const fn ran(self) -> bool {
        self.0 & Self::RAN != 0
    }

    /// Names of the checks that failed (none if it did not run).
    pub fn failed(self) -> impl Iterator<Item = &'static str> {
        const NAMES: [(u32, &str); 6] = [
            (SelfTest::CLOCKS, "clocks"),
            (SelfTest::FLASH_MAP, "flash map"),
            (SelfTest::ADC_REF, "adc reference"),
            (SelfTest::VDDA, "3V3A"),
            (SelfTest::OTG_ID, "otg id"),
            (SelfTest::USB_PHY, "usb phy"),
        ];
        let ran = self.ran();
        NAMES
            .into_iter()
            .filter(move |&(b, _)| ran && self.0 & b == 0)
            .map(|(_, n)| n)
    }
}

/// What the app read at boot. Raw register values, so the decision is testable.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SelfTestInput {
    /// RCC_CR and RCC_CFGR.
    pub rcc_cr: u32,
    pub rcc_cfgr: u32,
    /// The flash size register (KB).
    pub flash_kb: u16,
    /// ADC1 reading of the internal reference (12 bit) and its factory value (measured at 3.3 V).
    pub vrefint_raw: u16,
    pub vrefint_cal: u16,
    /// OTG_HS_CID.
    pub otg_id: u32,
    /// USBPHYC LDO and PLL1 registers.
    pub phyc_ldo: u32,
    pub phyc_pll1: u32,
}

/// The analog supply in millivolts from the reference reading: `3300 * cal / raw` (the reference is 1.2 V whatever
/// the supply, so a lower supply reads higher). 0 if either value is 0.
pub const fn vdda_mv(vrefint_raw: u16, vrefint_cal: u16) -> u16 {
    if vrefint_raw == 0 || vrefint_cal == 0 {
        return 0;
    }
    let mv = 3300u32 * vrefint_cal as u32 / vrefint_raw as u32;
    if mv > 0xFFFF { 0xFFFF } else { mv as u16 }
}

/// Whether the OTG core answers.
///
/// True if its core ID register (OTG_HS_CID, offset 0x3C) reads neither 0 (what an unclocked
/// peripheral returns) nor all ones (a dead bus). The value itself is ST's product ID and is only recorded: the F7
/// reference manual's reset value is not in the repo, so it is not asserted (`docs/bringup.md` B9 notes what the
/// first board reads).
pub const fn otg_answers(id: u32) -> bool {
    id != 0 && id != 0xFFFF_FFFF
}

const RCC_CR_HSERDY: u32 = 1 << 17;
const RCC_CR_PLLRDY: u32 = 1 << 25;
const RCC_CFGR_SWS_MASK: u32 = 0b11 << 2;
const RCC_CFGR_SWS_PLL: u32 = 0b10 << 2;
const PHYC_LDO_STATUS: u32 = 1 << 1;
const PHYC_PLL_EN: u32 = 1;

/// Decides the checks. `usb_phy` and `otg_id` are only expected to pass when the USB core was started (`usb_up`).
pub fn self_test(i: &SelfTestInput, usb_up: bool) -> SelfTest {
    let mut w = SelfTest::RAN;
    if i.rcc_cr & RCC_CR_HSERDY != 0
        && i.rcc_cr & RCC_CR_PLLRDY != 0
        && i.rcc_cfgr & RCC_CFGR_SWS_MASK == RCC_CFGR_SWS_PLL
    {
        w |= SelfTest::CLOCKS;
    }
    if u32::from(i.flash_kb) * 1024 == flash_layout::FLASH_SIZE && flash_layout::layout_consistent()
    {
        w |= SelfTest::FLASH_MAP;
    }
    // VREFINT is 1.18 to 1.24 V: 1470 to 1540 counts at 3.3 V, so 1300 to 1800 allows the whole 2.7 to 3.6 V and
    // the part-to-part spread. The factory value is erased (0 or 0xFFFF) on a part that was never calibrated.
    if (1300..=1800).contains(&i.vrefint_raw) && (1300..=1800).contains(&i.vrefint_cal) {
        w |= SelfTest::ADC_REF;
        if (3000..=3600).contains(&vdda_mv(i.vrefint_raw, i.vrefint_cal)) {
            w |= SelfTest::VDDA;
        }
    }
    if !usb_up || otg_answers(i.otg_id) {
        w |= SelfTest::OTG_ID;
    }
    if !usb_up || (i.phyc_ldo & PHYC_LDO_STATUS != 0 && i.phyc_pll1 & PHYC_PLL_EN != 0) {
        w |= SelfTest::USB_PHY;
    }
    SelfTest(w)
}

/// Page 0 of the answer: faults and counters of the scan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagFaults {
    pub self_test: SelfTest,
    pub reset: ResetCause,
    /// Why the app stopped itself before this boot (0 also from firmware that does not record it).
    pub stop: StopReason,
    /// The stop's detail byte (`StopReason::led_detail` for a brown-out; 0 from firmware that does not send it).
    pub stop_detail: u8,
    /// 3V3A at boot, from the internal reference (0 = not measured).
    pub vdda_mv: u16,
    /// Steps that timed out, per ADC (the first ADC that did not finish in a timed-out step).
    pub adc_timeouts: [u32; 3],
    /// ADC and DMA restarts after a timeout.
    pub dma_restarts: u32,
    /// Scans that began more than half a period after their time.
    pub late_scans: u32,
    /// Longest scan (cycles; `Info` carries the last one).
    pub max_scan_cycles: u32,
    /// Reports replaced by a newer one before the USB task sent them.
    pub report_drops: u32,
    /// Stack high-water mark and its size, bytes.
    pub stack_used: u32,
    pub stack_total: u32,
}

/// Page 1: the bus, the SOF lock, suspend, flash saves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagBus {
    /// OTG_HS_CID read at start-up (0 = USB not started).
    pub otg_id: u32,
    /// USB PHY state at start-up: bit 0 LDO ready, bit 1 PLL enabled, bit 7 the core runs at high speed now.
    pub phy: u8,
    /// Enumerated speed: 0 unknown, 1 high, 2 full.
    pub speed: u8,
    /// `suspend::Policy` and the state flags (`suspend::flags`).
    pub suspend_policy: u8,
    pub suspend_flags: u8,
    pub suspends: u16,
    pub resumes: u16,
    pub bus_resets: u16,
    /// Remote wakeups the keyboard sent.
    pub remote_wakeups: u16,
    /// SOF lock: `sof::State`, 0 also when the feature is not built.
    pub sof_state: u8,
    pub sof_sofs: u32,
    pub sof_locks: u16,
    pub sof_losses: u16,
    /// Largest and mean |phase error| while locked, in CPU cycles / 256 for the mean.
    pub sof_peak_err: u16,
    pub sof_mean_err_q8: u16,
    /// The tracker's idea of the clock difference host - board, ppm.
    pub sof_ppm: i16,
    /// Stall of the last and the longest profile / calibration save (flash erase + write), microseconds.
    pub save_last_us: u32,
    pub save_max_us: u32,
    pub saves: u16,
}

/// Page 2: the LED chain (`app/src/leds.rs`, `steno_leds::power`), counted since boot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagLeds {
    /// Frames sent, each one DMA transfer.
    pub frames: u32,
    /// Transfers the SPI driver ended with an error (that frame may not have gone out whole).
    pub send_errors: u32,
    /// Transfers that took more than the frame's time on the wire plus [`SLOW_SEND_US`]. A stall inside a frame (a low
    /// longer than the chips' 80 us reset breaks it) can only hide in these. Timed from the start to the DMA's
    /// transfer-complete interrupt (`lykboard_board::leds::DmaDone`), so the LED task's wake-up is not in it; firmware
    /// before that counted the wake-up too (an upper bound, about a fifth of the frames over).
    pub slow_sends: u32,
    /// The longest transfer, microseconds (a 76-LED frame is about 2590 on the wire; the DMA ends about 12 us before
    /// the last bit, which is in the latch).
    pub max_send_us: u32,
    /// Transfers after which the LED task ran more than [`SLOW_WAKE_US`] after the DMA's end: another task held the
    /// executor. Harmless to the frame (the line is low then, the latch only gets longer). 0 from firmware before it.
    pub slow_wakes: u32,
    /// The longest of those waits, microseconds.
    pub max_wake_us: u32,
    /// LED_EN rises since boot (each one charges the LED supply's capacitors through the load switch).
    pub power_ons: u16,
    /// The worst estimate since boot of the brightest dithered frame sent, mA (`steno_leds::power`).
    pub max_ma: u16,
    /// The worst burst of a frame sent since boot (`steno_leds::power::Counts::burst_nc`), nanocoulombs.
    pub max_burst_nc: u32,
    /// Content frames the cap scaled down ...
    pub capped: u32,
    /// ... and those of them the burst limit scaled further than the average needed.
    pub burst_capped: u32,
}

/// Page 3: the USB power budget (`usbpower`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagPower {
    /// `usbpower::Phase`.
    pub phase: u8,
    /// `usbpower::Grant`: 0 not configured yet, 1 configured. (2: the 100 mA configuration of hub mode, firmware
    /// 48f0c80 to 0450ee4.)
    pub grant: u8,
    /// A host has sent a SETUP since power-up.
    pub host: u8,
    /// On now: [`power_flags`].
    pub flags: u8,
    /// bMaxPower the board declares, mA (`usbpower::DECLARED_MA`; 500 from firmware before it).
    pub budget_ma: u16,
    /// Estimated draw, not measured, without the cell's charge current, mA.
    pub estimate_ma: u16,
    /// The plug-in session's profile, `usbpower::Low`: 0 normal, else why it is low (0 from firmware before it).
    pub session: u8,
    /// Brown-outs (guard trips, brown-out resets) in this plug-in session.
    pub brown_outs: u8,
    /// The latest VDD reading, mV (0: none yet, or firmware before it).
    pub vdd_mv: u16,
}

/// Phases of one scan loop pass, the index into [`DiagScan::max_us`] and [`DiagScan::mean_q4`].
pub mod scan_phase {
    /// From the scan's start to its last key through the filter.
    ///
    /// The loop: the ADC scan itself (the busy conversion of every key, each step's keys filtered inside its wait).
    /// The timer: from the scan's first interrupt, so the
    /// scan plus whatever the scan task was late by (a pass before it that ran long; `DiagEdge` has it apart);
    /// `Info`'s measured scan time and `DiagSampler::chain_mean_q4` are the scan alone.
    pub const ADC: usize = 0;
    /// From the readings to the keys down: filter, calibration, rapid trigger, steno capture, keymap, knobs, power.
    pub const ENGINE: usize = 1;
    /// After the engine: the typer, the reports signalled to USB and the radio.
    pub const OUTPUT: usize = 2;
    /// The whole pass, scan start to the last report signalled (the work of one scan; the loop period is at least
    /// this).
    pub const WORK: usize = 3;
    pub const COUNT: usize = 4;
    /// Short names, in index order, for the host tool.
    pub const NAMES: [&str; COUNT] = ["scan start to filtered", "engine", "output", "work"];
}

/// Page 4: the scan loop's timing (`app/src/main.rs` `scan_task`), since boot.
///
/// With `scans` over `uptime_ms` it shows the real scan rate, which [`DiagFaults::late_scans`] alone could not: a loop whose work runs past its period skips
/// slots without starting late, so `missed_slots` counts those.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagScan {
    /// Scan passes run (good readings or not).
    pub scans: u32,
    /// Board time when the page was read, milliseconds (wraps).
    pub uptime_ms: u32,
    /// Slots of the scan period's grid with no scan: the pass before ran past them (its own work, or another task
    /// that held the executor). A wired board at 8 kHz should show 0 here.
    pub missed_slots: u32,
    /// Scans that began more than half a period after their slot (as `DiagFaults::late_scans`).
    pub late_starts: u32,
    /// The scan period in force now, microseconds (125 wired; longer in the wireless power tiers).
    pub period_us: u16,
    /// The longest time from a scan's slot to its start, microseconds (saturating).
    pub max_late_us: u16,
    /// Per phase ([`scan_phase`]): the longest, microseconds, and the recent mean (an average over the last 64 or so
    /// passes), in 1/16 microseconds. Cycles converted at the core clock of the moment of the read.
    pub max_us: [u16; scan_phase::COUNT],
    pub mean_q4: [u16; scan_phase::COUNT],
}

impl DiagScan {
    /// Scans a second over the whole uptime (0 before the first second).
    pub fn rate_hz(&self) -> u32 {
        if self.uptime_ms < 1000 {
            return 0;
        }
        (u64::from(self.scans) * 1000 / u64::from(self.uptime_ms)) as u32
    }
}

/// The executor tasks [`DiagTasks`] reports, by code (spawn order does not matter). 0: a slot not in use.
pub mod task {
    pub const NONE: u8 = 0;
    pub const USB: u8 = 1;
    pub const HID: u8 = 2;
    pub const CONSUMER: u8 = 3;
    pub const GAMEPAD: u8 = 4;
    pub const STREAM: u8 = 5;
    pub const MOUSE: u8 = 6;
    pub const PLOVER: u8 = 7;
    pub const VENDOR: u8 = 8;
    pub const RADIO: u8 = 9;
    pub const SCAN: u8 = 10;
    pub const LEDS: u8 = 11;
    pub const BRAIN: u8 = 12;
    pub const DFU: u8 = 13;
    /// The task's name for a code (`?` for one this host does not know).
    pub const fn name(code: u8) -> &'static str {
        match code {
            USB => "usb",
            HID => "hid",
            CONSUMER => "consumer",
            GAMEPAD => "gamepad",
            STREAM => "stream",
            MOUSE => "mouse",
            PLOVER => "plover",
            VENDOR => "vendor",
            RADIO => "radio",
            SCAN => "scan",
            LEDS => "leds",
            BRAIN => "brain",
            DFU => "dfu",
            NONE => "-",
            _ => "?",
        }
    }
}

/// Task slots on page 5.
pub const TASK_SLOTS: usize = 12;
/// A poll of a task this long or longer counts as long ([`DiagTasks::long`]).
///
/// Every task shares one cooperative
/// executor, so a poll this long can hold the next scan's start back by as much (half the 125 us period is when
/// a scan counts as late).
pub const LONG_POLL_US: u32 = 50;

/// Page 5: how long each executor task held the CPU per poll, since boot.
///
/// From embassy-executor's trace hooks (`lykboard_board::tasktime`). Interrupts that ran during a poll are counted in it. The scan task's polls are long
/// by design (the ADC scan is busy-waited); any other task with long polls is what delays the scans.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagTasks {
    /// [`task`] code per slot (0: unused).
    pub code: [u8; TASK_SLOTS],
    /// The longest poll, microseconds (saturating).
    pub max_us: [u16; TASK_SLOTS],
    /// Polls of at least [`LONG_POLL_US`] (saturating).
    pub long: [u16; TASK_SLOTS],
}

/// Parts of one scan loop pass inside [`scan_phase::ENGINE`].
///
/// The index into [`DiagPass::max_us`] and [`DiagPass::mean_q4`]. The first three and the last run on every pass;
/// `KEYS` and `KEYMAP` only on a full pass (`steno_common::rest`), and their means are over full passes.
pub mod pass_phase {
    /// The calibrator, the filter and calibrated depth of every key, rest tracking, the learner's events.
    pub const FRONT: usize = 0;
    /// The rapid-trigger engine (SOCD, binds, analog WASD).
    pub const RT: usize = 1;
    /// What decides whether the pass rests: the steno prelude, the probe, the radio keys' state.
    pub const GATE: usize = 2;
    /// Full passes: the range learner's note, the Fn + Space gesture, the radio's chords, the steno filter.
    pub const KEYS: usize = 3;
    /// Full passes: key modes, the rescue light, the keymap's presses and releases, profile keys, reports, mouse,
    /// knobs.
    pub const KEYMAP: usize = 4;
    /// The measurement mode, the depth stream, the power plan.
    pub const TAIL: usize = 5;
    /// The whole engine phase of a rest pass.
    pub const REST: usize = 6;
    /// The whole engine phase of a full pass.
    pub const FULL: usize = 7;
    pub const COUNT: usize = 8;
    pub const NAMES: [&str; COUNT] = [
        "front",
        "rapid trigger",
        "gate",
        "keys",
        "keymap",
        "tail",
        "rest pass",
        "full pass",
    ];
}

/// The LED task's stretches between two `await`s, the index into [`DiagPass::led_max_us`].
///
/// Every task shares one cooperative executor, so the longest of them is how late the LED task can make a scan.
pub mod led_part {
    /// A tick's reading of the keyboard (depths, key masks, the layers' roles when they changed).
    pub const READ: usize = 0;
    /// A tick's bookkeeping (keys, knobs, alerts, the depth peaks), and a content frame's start.
    pub const STATE: usize = 1;
    /// One slice of a content frame's effects.
    pub const RENDER: usize = 2;
    /// One slice of the current cap or of the burst's scaling.
    pub const CAP: usize = 3;
    /// One slice of a frame's dither step and encoding.
    pub const SEND: usize = 4;
    pub const COUNT: usize = 5;
    pub const NAMES: [&str; COUNT] = ["read", "state", "render", "cap", "send"];
}

/// [`DiagPass::cpu`].
pub mod cpu_flags {
    /// SCB_CCR.IC / DC: the instruction and data caches are on.
    pub const ICACHE: u8 = 1 << 0;
    pub const DCACHE: u8 = 1 << 1;
    /// FLASH_ACR.PRFTEN / ARTEN (both only serve the flash's ITCM alias, which the app does not run from).
    pub const PREFETCH: u8 = 1 << 2;
    pub const ART: u8 = 1 << 3;
    /// The scan's rest passes are switched off (the bench flag): every pass runs in full.
    pub const REST_OFF: u8 = 1 << 4;
}

/// Page 6: where a pass's engine phase goes, how many passes rested, and what the CPU runs on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagPass {
    /// Passes that rested and passes that ran in full since power-up (wrapping).
    pub rested: u32,
    pub full: u32,
    /// Per part ([`pass_phase`]): the longest, microseconds, and the recent mean in 1/16 microseconds (as
    /// [`DiagScan::max_us`]).
    pub max_us: [u16; pass_phase::COUNT],
    pub mean_q4: [u16; pass_phase::COUNT],
    /// [`cpu_flags`].
    pub cpu: u8,
    /// FLASH_ACR.LATENCY: wait states of a flash read.
    pub flash_latency: u8,
    /// The instruction and data cache sizes, KB, from CCSIDR ([`cache_kb`]).
    pub icache_kb: u8,
    pub dcache_kb: u8,
    /// The core clock by the PLL registers, MHz.
    pub hclk_mhz: u16,
    /// The cycle counter against the time driver's microseconds over the last 4096 passes: cycles per millisecond
    /// (216,000 at 216 MHz; 0 before the first measurement). Says whether the times on these pages are real.
    pub cycles_per_ms: u32,
    /// The LED task's longest stretch of each kind ([`led_part`]) since boot, microseconds (saturating).
    pub led_max_us: [u16; led_part::COUNT],
}

/// Parts of a pass that rested, the index into [`DiagRest::max_us`] and [`DiagRest::mean_q4`].
///
/// One after the other they are the whole of a rest pass from the scan task's wake-up to its next wait, but for the
/// ADC scan itself ([`scan_phase::ADC`]). Only passes that rested are counted, so the numbers are the fixed cost of
/// every pass.
pub mod rest_part {
    /// The loop's top: from the wake-up to the scan's start (the deadline, the late count, the watchdog).
    pub const TOP: usize = 0;
    /// From the ADC's end to the shared state: the scan's health, the power rig's after-scan, the clocks, dry mode.
    pub const AFTER: usize = 1;
    /// The calibrator, the front end (a scan filtered in steps: only its end; else the whole filter), the learner's
    /// events.
    pub const FRONT: usize = 2;
    /// The rapid-trigger engine.
    pub const RT: usize = 3;
    /// The steno prelude (`steno::before_scan`).
    pub const PRELUDE: usize = 4;
    /// The probe, the radio keys' state and the decision to rest.
    pub const GATE: usize = 5;
    /// What a rest pass leaves behind: the learner's note, the knobs' history.
    pub const NOTES: usize = 6;
    /// The measurement mode, the depth stream, the gamepad and the taps.
    pub const STREAM: usize = 7;
    /// The power plan (`wireless::Rig::update`).
    pub const POWER: usize = 8;
    /// After the shared state: the pass counters, dry mode's watch.
    pub const DRY: usize = 9;
    /// The typist's record and the typer.
    pub const TYPER: usize = 10;
    /// The reports compared and handed on, the wake-up check.
    pub const REPORTS: usize = 11;
    pub const COUNT: usize = 12;
    pub const NAMES: [&str; COUNT] = [
        "top",
        "after",
        "front",
        "rapid trigger",
        "prelude",
        "gate",
        "notes",
        "stream",
        "power",
        "dry",
        "typer",
        "reports",
    ];
}

/// Page 7: where a pass that rested goes, part by part, and what runs from the ITCM.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagRest {
    /// Per part ([`rest_part`]), over rest passes: the longest, microseconds, and the recent mean in 1/16
    /// microseconds (as [`DiagScan::max_us`]).
    pub max_us: [u16; rest_part::COUNT],
    pub mean_q4: [u16; rest_part::COUNT],
    /// Bytes of code in the ITCM (0: none, everything runs from flash).
    pub itcm_bytes: u16,
    /// Scans whose keys were filtered while the ADCs converted (`Scanner::scan_stepped`), since power-up (wrapping).
    pub stepped: u32,
}

/// [`DiagSampler::flags`].
pub mod sampler_flags {
    /// The timer takes the samples now (else the scan task's loop does).
    pub const RUNNING: u8 = 1 << 0;
    /// Switched to the loop by the bench flag (`lykboard-calib diag sampler loop`).
    pub const SWITCHED_OFF: u8 = 1 << 1;
    /// A step of a timer scan never finished: the loop took over until the next power-up.
    pub const FAULT: u8 = 1 << 2;
    /// No sample came for 2 ms with the timer on: the loop took over until the next power-up.
    pub const SILENT: u8 = 1 << 3;
    /// This power-up followed a watchdog reset or a crash: the timer was left off.
    pub const AFTER_RESET: u8 = 1 << 4;
}

/// The stretches of [`DiagSampler::lat_max_us`], from the start of the scan whose pass made a keyboard report.
pub mod latency {
    pub const COUNT: usize = 3;
    /// To the report handed to the USB task.
    pub const GIVEN: usize = 0;
    /// To the report written into the endpoint's FIFO.
    pub const FIFO: usize = 1;
    /// To the host having taken it (the endpoint's transfer-complete interrupt).
    pub const HOST: usize = 2;
    pub const NAMES: [&str; COUNT] = ["pass done", "in the USB FIFO", "taken by the host"];
}

/// Page 8: the timer-driven scan (`steno_common::sampler`, `app/src/sampler.rs`) and the keyboard report's latency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagSampler {
    /// [`sampler_flags`].
    pub flags: u8,
    /// The ADC (0-2) of the last fault.
    pub fault_adc: u8,
    /// Scans the timer took, whole, since it was last started (wrapping), over `since_ms` milliseconds.
    pub samples: u32,
    pub since_ms: u32,
    /// Scan periods in which the running timer took no scan (its interrupt held off for a period, or a scan that
    /// ran into the next one), since power-up. 0 on a healthy board: this is what "missed" means now.
    pub missed: u32,
    /// Scans overwritten in the ring before the scan task read them (it was more than 30 scans behind), since
    /// power-up.
    pub lost: u32,
    /// Scans that went through the filter and the learner only, because a newer one was waiting too
    /// (`steno_common::sampler`): the pass ran on the newer one. Since power-up.
    pub merged: u32,
    /// The most scans found waiting at once, since power-up.
    pub backlog_max: u16,
    /// The furthest a scan's start was from the period's grid, 1/16 microseconds.
    pub jitter_max_q4: u16,
    /// A scan from its first interrupt to its last: the longest, microseconds, and the recent mean, 1/16 us.
    pub chain_max_us: u16,
    pub chain_mean_q4: u16,
    /// One interrupt of the chain: the longest, 1/16 microseconds.
    pub handler_max_q4: u16,
    /// Times the timer was started, faults (a step that never finished) and silences (no sample for 2 ms).
    pub starts: u16,
    pub faults: u16,
    pub silences: u16,
    /// Keyboard reports timed ([`latency`]), and per stretch the longest, microseconds, and the recent mean, 1/16
    /// us. Measured in either mode (the loop's scan start is its first select write too).
    pub lat_reports: u32,
    pub lat_max_us: [u16; latency::COUNT],
    pub lat_mean_q4: [u16; latency::COUNT],
}

impl DiagSampler {
    /// Scans a second the timer took (0 in the first second).
    pub fn rate(&self) -> u32 {
        if self.since_ms < 1000 {
            0
        } else {
            (u64::from(self.samples) * 1000 / u64::from(self.since_ms)) as u32
        }
    }
}

/// The stages of [`DiagEdge::stage_max_us`].
///
/// A pass that handed a keyboard report over, in order, from the start of its scan to the report in the USB task's
/// hands. Their means add up to the latency page's "pass done".
pub mod edge_stage {
    /// The scan's first interrupt (the loop's first select write) to its last key through the filter: the scan
    /// itself, plus whatever the scan task was late by.
    pub const SAMPLE: usize = 0;
    /// Then to the gate: the front end's last step, the rapid-trigger engine, the steno prelude, the rest check.
    pub const ENGINE: usize = 1;
    /// Then the stages before the keymap (gestures, the radio's chords, the steno capture, the layers' clock).
    pub const KEYS: usize = 2;
    /// Then the keymap's presses and releases, profile keys, the reports built, mouse and knobs.
    pub const KEYMAP: usize = 3;
    /// Then to the report handed over: the stream, the power plan, dry mode, the typer.
    pub const OUT: usize = 4;
    pub const COUNT: usize = 5;
    pub const NAMES: [&str; COUNT] = ["sample", "engine", "keys", "keymap", "out"];
}

/// The parts of [`DiagEdge::split_max_us`]: where inside two of the stages the time goes (the next cut's map).
pub mod edge_split {
    /// Of `KEYS`, its first part: the range learner's note, the Fn + Space gesture, the radio's chords. The rest of
    /// the stage is the keyboard's clock and the steno capture.
    pub const GESTURES: usize = 0;
    /// Of `KEYMAP`, its first part: key modes, the Fn light, the presses and releases, profile keys, the reports
    /// built. The rest of the stage is the host's key status, mouse, knobs and the calm check.
    pub const REPORTS: usize = 1;
    pub const COUNT: usize = 2;
}

/// The upper edges of [`DiagEdge::fifo_hist`]'s buckets but the last, microseconds.
///
/// From the start of the scan that saw the key to its report in the endpoint's FIFO. The last bucket is everything
/// from the last edge on.
pub const FIFO_HIST_US: [u16; 7] = [100, 150, 200, 250, 300, 400, 600];

/// The bucket of [`DiagEdge::fifo_hist`] for a latency of `us` microseconds.
pub const fn fifo_bucket(us: u32) -> usize {
    let mut n = 0;
    while n < FIFO_HIST_US.len() {
        if us < FIFO_HIST_US[n] as u32 {
            return n;
        }
        n += 1;
    }
    n
}

/// Page 9: where a key edge's time goes (the passes that handed a keyboard report over), the spread of the report's
/// latency into the USB FIFO, and how late the scan task is at its samples.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagEdge {
    /// Keyboard reports written into the endpoint's FIFO since power-up, by their latency from the start of the scan
    /// that saw the key ([`FIFO_HIST_US`]); each count stops at 65535.
    pub fifo_hist: [u16; FIFO_HIST_US.len() + 1],
    /// Per [`edge_stage`], over the passes that handed a keyboard report over: the longest, microseconds, and the
    /// recent mean in 1/16 microseconds.
    pub stage_max_us: [u16; edge_stage::COUNT],
    pub stage_mean_q4: [u16; edge_stage::COUNT],
    /// Every pass of a timer scan: from the scan's first interrupt to its last key through the filter (the scan,
    /// plus what the scan task was late by): the longest, microseconds, and the recent mean, 1/16 us.
    pub age_max_us: u16,
    pub age_mean_q4: u16,
    /// From the interrupt that woke the scan task to the task running: the longest, microseconds, and the recent
    /// mean, 1/16 us.
    pub wake_max_us: u16,
    pub wake_mean_q4: u16,
    /// Per [`edge_split`], over the same passes as the stages: the first part of the keys stage and of the keymap
    /// stage, the longest, microseconds, and the recent mean in 1/16 microseconds. After everything an older host
    /// reads (zeros from an older board).
    pub split_max_us: [u16; edge_split::COUNT],
    pub split_mean_q4: [u16; edge_split::COUNT],
}

impl DiagEdge {
    /// Reports in the histogram (a bucket that stopped at 65535 counts as that).
    pub fn reports(&self) -> u32 {
        self.fifo_hist.iter().map(|&n| u32::from(n)).sum()
    }

    /// The bucket the median report fell into; `None` without reports.
    pub fn median_bucket(&self) -> Option<usize> {
        self.fraction_bucket(1, 2)
    }

    /// The bucket below whose upper edge `num / den` of the reports fell; `None` without reports.
    pub fn fraction_bucket(&self, num: u32, den: u32) -> Option<usize> {
        let total = self.reports();
        if total == 0 || den == 0 {
            return None;
        }
        let want = (u64::from(total) * u64::from(num)).div_ceil(u64::from(den)) as u32;
        let mut seen = 0;
        for (n, &c) in self.fifo_hist.iter().enumerate() {
            seen += u32::from(c);
            if seen >= want.max(1) {
                return Some(n);
            }
        }
        Some(self.fifo_hist.len() - 1)
    }
}

/// [`DiagFirst::flags`].
pub mod first_flags {
    /// A key edge's report goes first (`crate::early`); off: the bench switch.
    pub const FIRST: u8 = 1 << 0;
    /// The newest reading decides (`Frontend::set_lead`), in the profile that runs now; off: the bench switch, or
    /// the steno profile.
    pub const LEAD: u8 = 1 << 1;
    /// The scan follows the host's frames (`crate::sof`): switched on, and in lock.
    pub const SOF_ON: u8 = 1 << 2;
    pub const SOF_LOCKED: u8 = 1 << 3;
}

/// The upper edges of [`DiagFirst::fifo_hist`]'s buckets but the last, microseconds.
pub const FIRST_HIST_US: [u16; 7] = [70, 90, 110, 130, 150, 175, 200];

/// The bucket of [`DiagFirst::fifo_hist`] for a latency of `us` microseconds.
pub const fn first_bucket(us: u32) -> usize {
    let mut n = 0;
    while n < FIRST_HIST_US.len() {
        if us < FIRST_HIST_US[n] as u32 {
            return n;
        }
        n += 1;
    }
    n
}

/// Page 10: the keyboard reports that went first (`crate::early`), the newest reading deciding
/// (`Frontend::set_lead`) and the scan's place in the host's microframe.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagFirst {
    /// [`first_flags`].
    pub flags: u8,
    /// Keyboard reports handed over first since power-up, and those of them the pass's walk then replaced with
    /// another (0 unless a condition of `crate::early` is wrong).
    pub first: u32,
    pub wrong: u16,
    /// From the start of the scan that saw the key to the report handed over, and of that the part after the gate
    /// (the keymap's presses and the report built): the longest, microseconds, and the recent mean, 1/16 us.
    pub given_max_us: u16,
    pub given_mean_q4: u16,
    pub own_max_us: u16,
    pub own_mean_q4: u16,
    /// Those reports by their latency from the scan's start into the endpoint's FIFO ([`FIRST_HIST_US`]); each count
    /// stops at 65535.
    pub fifo_hist: [u16; FIRST_HIST_US.len() + 1],
    /// `Frontend::lead_visits`: 0 while every key is still.
    pub lead_visits: u32,
    /// Where in the host's 125 us microframe things are, microseconds after its start of frame (0 without the
    /// start-of-frame capture): the scan's first interrupt, a report that went first reaching the FIFO, and the
    /// host having taken a keyboard report (recent means, by the angle).
    pub scan_at_us: u8,
    pub fifo_at_us: u8,
    pub taken_at_us: u8,
    /// Start-of-frame captures a second (0: none, the scan runs on its own clock).
    pub sof_hz: u16,
}

impl DiagFirst {
    pub fn reports(&self) -> u32 {
        self.fifo_hist.iter().map(|&n| u32::from(n)).sum()
    }

    /// The bucket below whose upper edge `num / den` of the reports fell; `None` without reports.
    pub fn fraction_bucket(&self, num: u32, den: u32) -> Option<usize> {
        let total = self.reports();
        if total == 0 || den == 0 {
            return None;
        }
        let want = (u64::from(total) * u64::from(num)).div_ceil(u64::from(den)) as u32;
        let mut seen = 0;
        for (n, &c) in self.fifo_hist.iter().enumerate() {
            seen += u32::from(c);
            if seen >= want.max(1) {
                return Some(n);
            }
        }
        Some(self.fifo_hist.len() - 1)
    }
}

/// [`DiagWasd::state`].
pub mod wasd_state {
    /// The fast path has the four keys now; the gamepad report is its own too.
    pub const ARMED: u8 = 1 << 0;
    pub const PAD: u8 = 1 << 1;
    /// What it needs besides the gaming profile: the timer takes the scans, they are held to the host's frames (in lock,
    /// the token's place known, steered), the bus runs at high speed.
    pub const TIMER: u8 = 1 << 2;
    pub const LOCKED: u8 = 1 << 3;
    pub const HIGH_SPEED: u8 = 1 << 4;
}

/// Page 11: the WASD fast path (`crate::wasd`). The counts start when the switches are set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagWasd {
    /// `wasd::flag`.
    pub flags: u8,
    /// [`wasd_state`].
    pub state: u8,
    /// 0, or 1 + the ADC whose conversion never finished: off until the next power-up.
    pub fault: u8,
    /// The margin before the host's token in use, microseconds.
    pub margin_us: u8,
    /// Times it took the keys over.
    pub arms: u16,
    /// Visits, keys that took a step, their edges, edges a second conversion did not confirm.
    pub visits: u32,
    pub steps: u32,
    pub edges: u32,
    pub refuted: u16,
    /// Keyboard reports from the interrupt, those of them the host's next report shows taken, and those it took more
    /// than half a microframe after they were in the FIFO (they missed the token they were made for).
    pub reports: u32,
    pub taken: u32,
    pub late: u32,
    /// A visit in the interrupt, 1/16 us: the longest and the recent mean.
    pub visit_max_q4: u16,
    pub visit_mean_q4: u16,
    /// From the scan's start to a fast report in the FIFO, microseconds (what the scan is steered by).
    pub work_us: u16,
    /// Measurements of the scan's place that came too late to steer by (since power-up; 0 is right), and how far the
    /// last one was from its place, 1/16 us (within 16 or so once it is there).
    pub skipped: u16,
    pub off_q4: i16,
    /// Reports sent again because the endpoint had another.
    pub healed: u16,
    /// Starts of frame that came while a visit ran, and were stamped by it.
    pub behind: u16,
}

/// Page 12: the latency meter of the four movement keys (`crate::wasd_meter`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiagMeter {
    pub press: crate::wasd_meter::Timed,
    pub release: crate::wasd_meter::Timed,
    pub alone: u16,
    /// Edges that SOCD made, not a finger: not timed.
    pub socd: u16,
}

/// A cache's size in KB from its CCSIDR (ARMv7-M: line size, associativity and sets), rounded down; 0 for none.
pub const fn cache_kb(ccsidr: u32) -> u8 {
    let line = 1u32 << ((ccsidr & 7) + 4);
    let ways = ((ccsidr >> 3) & 0x3FF) + 1;
    let sets = ((ccsidr >> 13) & 0x7FFF) + 1;
    let kb = line * ways * sets / 1024;
    if kb > 255 { 255 } else { kb as u8 }
}

/// [`DiagPower::flags`].
pub mod power_flags {
    pub const LOW_CLOCK: u8 = 1 << 0;
    pub const SENSORS: u8 = 1 << 1;
    pub const BRAIN: u8 = 1 << 2;
    pub const LEDS: u8 = 1 << 3;
}

/// Margin over the wire time before a transfer counts as slow ([`DiagLeds::slow_sends`]), microseconds.
pub const SLOW_SEND_US: u32 = 50;

/// The wait after an LED transfer's end before the LED task's wake-up counts as late ([`DiagLeds::slow_wakes`]), us.
///
/// One scan period plus the send margin. All tasks share one cooperative executor and the scan task
/// holds it for its ADC scan and its work every period, so a wake-up within a period is the executor working as
/// designed; firmware before this counted from 50 us, which nearly every frame passed (the transfer's end falls in
/// a scan pass) though the line was low and nothing was wrong.
pub const SLOW_WAKE_US: u32 = 125 + SLOW_SEND_US;

/// PHY flag bits of [`DiagBus::phy`].
pub mod phy {
    pub const LDO_READY: u8 = 1 << 0;
    pub const PLL_ENABLED: u8 = 1 << 1;
    pub const HIGH_SPEED: u8 = 1 << 7;
}

impl DiagBus {
    /// The PHY bits from the two PHYC registers.
    pub const fn phy_bits(ldo: u32, pll1: u32) -> u8 {
        (if ldo & PHYC_LDO_STATUS != 0 {
            phy::LDO_READY
        } else {
            0
        }) | (if pll1 & PHYC_PLL_EN != 0 {
            phy::PLL_ENABLED
        } else {
            0
        })
    }
}

/// Saturating `u32` to `u16` for the counters that are kept wider on the board.
pub const fn sat16(v: u32) -> u16 {
    if v > 0xFFFF { 0xFFFF } else { v as u16 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn good() -> SelfTestInput {
        SelfTestInput {
            rcc_cr: RCC_CR_HSERDY | RCC_CR_PLLRDY,
            rcc_cfgr: RCC_CFGR_SWS_PLL,
            flash_kb: 512,
            vrefint_raw: 1490,
            vrefint_cal: 1490,
            otg_id: 0x0000_2000,
            phyc_ldo: PHYC_LDO_STATUS | 4,
            phyc_pll1: 1,
        }
    }

    #[test]
    fn a_healthy_board_passes() {
        let t = self_test(&good(), true);
        assert!(t.passed(), "{:?}", t.failed().collect::<Vec<_>>());
        assert_eq!(t.failed().count(), 0);
    }

    #[test]
    fn each_failure_is_named() {
        let mut i = good();
        i.rcc_cfgr = 0; // still on HSI
        assert_eq!(self_test(&i, true).failed().collect::<Vec<_>>(), ["clocks"]);
        let mut i = good();
        i.flash_kb = 256;
        assert_eq!(
            self_test(&i, true).failed().collect::<Vec<_>>(),
            ["flash map"]
        );
        let mut i = good();
        i.vrefint_raw = 0;
        let f: Vec<_> = self_test(&i, true).failed().collect();
        assert_eq!(f, ["adc reference", "3V3A"]);
        let mut i = good();
        i.vrefint_raw = 1700; // reference reads high: the supply is low (3300 * 1490 / 1700 = 2892 mV)
        assert_eq!(self_test(&i, true).failed().collect::<Vec<_>>(), ["3V3A"]);
        let mut i = good();
        i.otg_id = 0;
        assert_eq!(self_test(&i, true).failed().collect::<Vec<_>>(), ["otg id"]);
        let mut i = good();
        i.phyc_ldo = 0;
        assert_eq!(
            self_test(&i, true).failed().collect::<Vec<_>>(),
            ["usb phy"]
        );
    }

    #[test]
    fn usb_checks_are_skipped_without_usb() {
        let mut i = good();
        i.otg_id = 0;
        i.phyc_ldo = 0;
        assert!(self_test(&i, false).passed());
    }

    #[test]
    fn unrun_test_names_nothing() {
        let t = SelfTest(0);
        assert!(!t.ran() && !t.passed());
        assert_eq!(t.failed().count(), 0);
    }

    #[test]
    fn vdda_arithmetic() {
        assert_eq!(vdda_mv(1490, 1490), 3300);
        assert_eq!(vdda_mv(1655, 1490), 2970);
        assert_eq!(vdda_mv(0, 1490), 0);
        assert_eq!(vdda_mv(1490, 0), 0);
    }

    #[test]
    fn stop_reasons_round_trip_and_garbage_is_none() {
        for r in 0..=StopReason::BROWN_OUT {
            assert_eq!(StopReason::unpack(StopReason(r).pack()), StopReason(r));
            assert_ne!(StopReason(r).name(), "", "{r}");
        }
        for w in [
            0,
            u32::MAX,
            0xDEAD_BEEF,
            StopReason::MARK | 0xFF,
            0x570F_5000 | 1,
        ] {
            assert_eq!(
                StopReason::unpack(w),
                StopReason(StopReason::NONE),
                "{w:#x}"
            );
        }
        assert_eq!(
            StopReason(StopReason::BOOT_KEY).name(),
            "bootloader key (Fn+B)"
        );
    }

    #[test]
    fn reset_causes() {
        // POR sets PORRSTF and PINRSTF together on the F7
        let c = ResetCause::from_csr((1 << 27) | (1 << 26));
        assert!(c.has(ResetCause::POWER_ON) && c.has(ResetCause::PIN));
        assert!(!c.unexpected());
        assert_eq!(c.names().collect::<Vec<_>>(), ["power-on", "reset pin"]);
        let c = ResetCause::from_csr((1 << 29) | (1 << 26));
        assert!(c.unexpected() && c.has(ResetCause::WATCHDOG));
        let c = ResetCause::from_csr(1 << 25);
        assert!(c.has(ResetCause::BROWN_OUT) && c.unexpected());
        // a plain plug-in on the F723 (read on the board): power-on, brown-out and pin together
        let c = ResetCause::from_csr((1 << 27) | (1 << 26) | (1 << 25));
        assert!(!c.unexpected());
        assert_eq!(
            c.names().collect::<Vec<_>>(),
            ["power-on", "brown-out", "reset pin"]
        );
        assert_eq!(ResetCause::from_csr(0), ResetCause(0));
        assert_eq!(
            ResetCause::from_csr(1 << 28).names().collect::<Vec<_>>(),
            ["software"]
        );
    }

    #[test]
    fn cause_word_round_trips() {
        let csr = (1 << 29) | (1 << 26) | 0x00FF_0000 | 1;
        let w = pack_cause(csr);
        assert_eq!(unpack_cause(w), Some(ResetCause::from_csr(csr)));
        assert!(unpack_cause(w).unwrap().has(ResetCause::WATCHDOG));
        assert_eq!(unpack_cause(0), None);
        assert_eq!(unpack_cause(0xFFFF_FFFF), None);
        assert_eq!(unpack_cause(0xB007_DF11), None);
    }

    #[test]
    fn stack_high_water() {
        let mut s = [STACK_PAINT; 100];
        assert_eq!(stack_used(&s), 0);
        s[99] = 1;
        s[98] = 2;
        assert_eq!(stack_used(&s), 8);
        s[10] = 7;
        assert_eq!(stack_used(&s), 360);
        let all = [0u32; 10];
        assert_eq!(stack_used(&all), 40);
    }

    #[test]
    fn phy_bits_and_saturation() {
        assert_eq!(DiagBus::phy_bits(2, 1), phy::LDO_READY | phy::PLL_ENABLED);
        assert_eq!(DiagBus::phy_bits(0, 0), 0);
        assert_eq!(sat16(70_000), 0xFFFF);
        assert_eq!(sat16(5), 5);
    }
}
