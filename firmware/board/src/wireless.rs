//! The wireless revision's hardware (rev C).
//!
//! Sense inputs, the sensor rail, the radio's pins, battery and CC readings, the word kept across a deliberate reset,
//! and Stop mode. Pins come from `radio_link::pins`.
//!
//! Direct register access, like the scan. **None of it has run on a chip**; the Stop mode sequence, the injected
//! conversions and the VREFINT calibration address are from the reference manual and datasheet and need a bench.

use core::ptr;

use embassy_stm32::pac;
use pac::gpio::vals::{Moder, Ot, Pupdr};
use radio_link::pins::f723 as pins;

/// `(UART8, RX pin, TX pin)` from the peripherals (`pins::RADIO_RX`, `RADIO_TX`).
#[macro_export]
macro_rules! radio_pins {
    ($p:ident) => {
        ($p.UART8, $p.PE0, $p.PE1)
    };
}

fn port((p, _): (u8, u8)) -> pac::gpio::Gpio {
    crate::bootkey::gpio(p)
}

fn clock((p, _): (u8, u8)) {
    pac::RCC.ahb1enr().modify(|w| w.0 |= 1 << (p - b'A'));
    cortex_m::asm::dsb();
}

fn mode(pin: (u8, u8), m: Moder) {
    port(pin).moder().modify(|w| w.set_moder(pin.1 as usize, m));
}

pub fn input(pin: (u8, u8), pull: Pupdr) {
    clock(pin);
    port(pin)
        .pupdr()
        .modify(|w| w.set_pupdr(pin.1 as usize, pull));
    mode(pin, Moder::INPUT);
}

pub fn read(pin: (u8, u8)) -> bool {
    port(pin).idr().read().idr(pin.1 as usize) == pac::gpio::vals::Idr::HIGH
}

pub fn write(pin: (u8, u8), high: bool) {
    port(pin).bsrr().write(|w| {
        if high {
            w.set_bs(pin.1 as usize, true);
        } else {
            w.set_br(pin.1 as usize, true);
        }
    });
}

pub fn output(pin: (u8, u8), high: bool, open_drain: bool) {
    clock(pin);
    write(pin, high);
    if open_drain {
        port(pin)
            .otyper()
            .modify(|w| w.set_ot(pin.1 as usize, Ot::OPEN_DRAIN));
    }
    mode(pin, Moder::OUTPUT);
}

/// USB 5 V present, readable before the HAL is up (the clock tree depends on it).
pub fn usb_power_at_boot(cpu_hz: u32) -> bool {
    input(pins::USB_POWER_N, Pupdr::PULL_UP);
    crate::delay_us(20, cpu_hz);
    usb_power()
}

pub fn usb_power() -> bool {
    !read(pins::USB_POWER_N)
}

pub fn switch_on() -> bool {
    read(pins::SWITCH_SENSE) == pins::SWITCH_ON_LEVEL
}

pub fn charging() -> bool {
    !read(pins::CHARGING_N)
}

pub fn radio_irq() -> bool {
    read(pins::RADIO_IRQ)
}

pub fn radio_wake(on: bool) {
    write(pins::RADIO_WAKE, on);
}

pub fn radio_reset(held: bool) {
    write(pins::RADIO_RESET, !held);
}

/// The Hall sensors' and muxes' supply. The scan's selects must be low while it is off.
pub fn sensors(on: bool) {
    write(pins::SENSORS_OFF, !on);
}

/// The charger's input limit: about 700 mA instead of 500 mA.
pub fn high_input_current(on: bool) {
    if on {
        output(pins::CHARGER_EN1, false, false);
        output(pins::CHARGER_EN2, true, false);
    } else {
        input(pins::CHARGER_EN1, Pupdr::FLOATING);
        input(pins::CHARGER_EN2, Pupdr::FLOATING);
    }
}

/// Every pin of this module in its resting state. Call after `pins::park_unused`.
pub fn init() {
    input(pins::USB_POWER_N, Pupdr::PULL_UP);
    input(pins::CHARGING_N, Pupdr::PULL_UP);
    input(pins::SWITCH_SENSE, Pupdr::FLOATING);
    input(pins::RADIO_IRQ, Pupdr::PULL_DOWN);
    output(pins::SENSORS_OFF, false, false);
    output(pins::RADIO_WAKE, false, false);
    output(pins::RADIO_RESET, true, true);
    high_input_current(false);
    // the internal reference, for the ADC readings (the prescaler bits beside it are set by the scan)
    pac::ADC123_COMMON.ccr().modify(|w| w.set_tsvrefe(true));
    for analog in [pins::BATTERY, pins::CC1, pins::CC2] {
        clock(analog);
        mode(analog, Moder::ANALOG);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// ADC1 injected conversions: beside the scan's regular sequence and its DMA, between scans

const VREFINT_CHANNEL: u8 = 17;
/// The factory's VREFINT reading at 3.3 V (STM32F72x/73x datasheet).
const VREFINT_CAL: *const u16 = 0x1FF0_7A2A as *const u16;

/// One injected conversion on ADC1 with the longest sampling time (about 18 us at 27 MHz: the divider is 500 k with
/// 100 nF). `None` if it does not finish. ADC1 must be on.
fn convert(channel: u8) -> Option<u16> {
    let a = pac::ADC1;
    let ch = channel as usize;
    let long = pac::adc::vals::SampleTime::CYCLES480;
    if ch < 10 {
        a.smpr2().modify(|w| w.set_smp(ch, long));
    } else {
        a.smpr1().modify(|w| w.set_smp(ch - 10, long));
    }
    a.jsqr().write(|w| {
        w.set_jl(0);
        w.set_jsq(3, channel);
    });
    a.sr().modify(|w| w.set_jeoc(false));
    a.cr2().modify(|w| w.set_jswstart(true));
    for _ in 0..20_000 {
        if a.sr().read().jeoc() {
            return Some(a.jdr(0).read().0 as u16);
        }
    }
    None
}

#[derive(Clone, Copy, Debug)]
pub struct Readings {
    /// Cell voltage.
    pub battery_mv: u16,
    pub cc1_mv: u16,
    pub cc2_mv: u16,
}

/// The cell and the CC pins, referred to the internal reference.
///
/// The ADC's supply sags with a flat cell, hence the reference. One conversion a call, so that it never costs a scan its slot (about 20 us); every fourth call has a full set.
#[derive(Clone, Copy, Debug, Default)]
pub struct Analog {
    step: usize,
    raw: [u16; 4],
}

impl Analog {
    pub const fn new() -> Self {
        Self {
            step: 0,
            raw: [0; 4],
        }
    }

    pub fn step(&mut self) -> Option<Readings> {
        let channels = [
            VREFINT_CHANNEL,
            pins::BATTERY_ADC_CHANNEL,
            pins::CC1_ADC_CHANNEL,
            pins::CC2_ADC_CHANNEL,
        ];
        self.raw[self.step] = convert(channels[self.step])?;
        self.step = (self.step + 1) % channels.len();
        if self.step != 0 {
            return None;
        }
        let [vref, battery, cc1, cc2] = self.raw.map(u32::from);
        // SAFETY: a factory-programmed half word in system memory.
        let cal = u32::from(unsafe { ptr::read_volatile(VREFINT_CAL) });
        let vdda = 3300 * cal / vref.max(1);
        let pin_mv = |v: u32| v * vdda / 4095;
        let (num, den) = pins::BATTERY_DIVIDER;
        Some(Readings {
            battery_mv: (pin_mv(battery) * num / den) as u16,
            cc1_mv: pin_mv(cc1) as u16,
            cc2_mv: pin_mv(cc2) as u16,
        })
    }
}

// ---------------------------------------------------------------------------------------------------------------
// A word kept across a reset (RTC backup register 0; lost only with every supply)

fn backup_domain() {
    pac::RCC.apb1enr().modify(|w| w.set_pwren(true));
    cortex_m::asm::dsb();
    pac::PWR.cr1().modify(|w| w.set_dbp(true));
    cortex_m::asm::dsb();
}

const KEEP_MAGIC: u32 = 0x4C59_4B00;

pub fn keep(value: u8) {
    backup_domain();
    pac::RTC
        .bkpr(0)
        .write(|w| w.0 = KEEP_MAGIC | u32::from(value));
}

/// The kept value, once.
pub fn take_kept() -> Option<u8> {
    backup_domain();
    let v = pac::RTC.bkpr(0).read().0;
    pac::RTC.bkpr(0).write(|w| w.0 = 0);
    (v & !0xFF == KEEP_MAGIC).then_some(v as u8)
}

// ---------------------------------------------------------------------------------------------------------------
// Stop mode

/// The RTC wakeup timer runs from the LSI / 16: about 2 ticks a millisecond (17 to 47 kHz, so only roughly).
const WAKE_TICKS_PER_MS: u32 = 2;
const EXTI_RTC_WAKEUP: usize = 22;

/// Sets up what wakes from Stop: the RTC wakeup timer, the switch, the cable and the radio's IRQ, as EXTI events.
pub fn stop_init() {
    backup_domain();
    pac::RCC.csr().modify(|w| w.set_lsion(true));
    while !pac::RCC.csr().read().lsirdy() {}
    if !pac::RCC.bdcr().read().rtcen() {
        pac::RCC.bdcr().modify(|w| {
            w.set_rtcsel(pac::rcc::vals::Rtcsel::LSI);
            w.set_rtcen(true);
        });
    }
    pac::RCC.apb2enr().modify(|w| w.set_syscfgen(true));
    cortex_m::asm::dsb();
    for (p, n) in [pins::SWITCH_SENSE, pins::USB_POWER_N, pins::RADIO_IRQ] {
        let n = n as usize;
        pac::SYSCFG
            .exticr(n / 4)
            .modify(|w| w.set_exti(n % 4, p - b'A'));
        pac::EXTI.rtsr(0).modify(|w| w.set_line(n, true));
        pac::EXTI.ftsr(0).modify(|w| w.set_line(n, true));
        pac::EXTI.emr(0).modify(|w| w.set_line(n, true));
    }
    pac::EXTI
        .rtsr(0)
        .modify(|w| w.set_line(EXTI_RTC_WAKEUP, true));
    pac::EXTI
        .emr(0)
        .modify(|w| w.set_line(EXTI_RTC_WAKEUP, true));
}

/// Stop mode for about `ms` (or until a wake pin changes), then the PLL back as it was. Every clock but the LSI
/// stands still, the embassy time driver included: the caller adds `ms` to its own clock.
pub fn stop(ms: u32) {
    let rtc = pac::RTC;
    rtc.wpr().write(|w| w.set_key(0xCA));
    rtc.wpr().write(|w| w.set_key(0x53));
    rtc.cr().modify(|w| w.set_wute(false));
    while !rtc.isr().read().wutwf() {}
    rtc.wutr()
        .write(|w| w.set_wut((ms.max(1) * WAKE_TICKS_PER_MS - 1).min(0xFFFF) as u16));
    rtc.isr().modify(|w| w.set_wutf(false));
    rtc.cr().modify(|w| {
        w.set_wucksel(pac::rtc::vals::Wucksel::DIV16);
        w.set_wutie(true);
        w.set_wute(true);
    });
    pac::EXTI.pr(0).write(|w| w.set_line(EXTI_RTC_WAKEUP, true));
    cortex_m::interrupt::free(|_| {
        pac::PWR.cr1().modify(|w| {
            w.set_pdds(pac::pwr::vals::Pdds::STOP_MODE);
            w.set_lpds(true);
            w.set_fpds(true);
        });
        // SAFETY: the system control block's SLEEPDEEP bit only chooses what WFE enters.
        let mut scb = unsafe { cortex_m::Peripherals::steal() }.SCB;
        scb.set_sleepdeep();
        // clear a stale event, then wait for ours
        cortex_m::asm::sev();
        cortex_m::asm::wfe();
        cortex_m::asm::wfe();
        scb.clear_sleepdeep();
        restore_clocks();
    });
    rtc.cr().modify(|w| w.set_wute(false));
    rtc.wpr().write(|w| w.set_key(0xFF));
}

/// After Stop the chip runs from the HSI with the PLL, the crystal and the over-drive off; the dividers, flash wait
/// states and PLL factors are retained.
fn restore_clocks() {
    pac::RCC.cr().modify(|w| w.set_hseon(true));
    while !pac::RCC.cr().read().hserdy() {}
    pac::RCC.cr().modify(|w| w.set_pllon(true));
    // over-drive (needed above 180 MHz, harmless below)
    pac::PWR.cr1().modify(|w| w.set_oden(true));
    while !pac::PWR.csr1().read().odrdy() {}
    pac::PWR.cr1().modify(|w| w.set_odswen(true));
    while !pac::PWR.csr1().read().odswrdy() {}
    while !pac::RCC.cr().read().pllrdy() {}
    pac::RCC
        .cfgr()
        .modify(|w| w.set_sw(pac::rcc::vals::Sw::PLL1_P));
    while pac::RCC.cfgr().read().sws() != pac::rcc::vals::Sw::PLL1_P {}
}
