//! The wireless revision's hardware (rev C).
//!
//! Sense inputs, the sensor rail, the radio's pins, battery readings, the word kept across a deliberate reset,
//! Stop mode, and off by the switch while the supply stays up (`power_off`). Pins come from `radio_link::pins`.
//!
//! Direct register access, like the scan. **None of it has run on a chip**; the Stop mode sequence, the injected
//! conversions and the VREFINT calibration address are from the reference manual and datasheet and need a bench.

use core::ptr;

use embassy_stm32::pac;
use pac::gpio::vals::{Moder, Ot, Pupdr};
use radio_link::pins::f723 as pins;
use steno_common::power::{Boot, BootCheck, CellWatch, ChargeLight as Light, Switch};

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

/// Every pin of this module in its resting state. Call after `pins::park_unused`.
pub fn init() {
    input(pins::USB_POWER_N, Pupdr::PULL_UP);
    input(pins::CHARGING_N, Pupdr::PULL_UP);
    input(pins::SWITCH_SENSE, Pupdr::FLOATING);
    input(pins::RADIO_IRQ, Pupdr::PULL_DOWN);
    output(pins::SENSORS_OFF, false, false);
    output(pins::RADIO_WAKE, false, false);
    output(pins::RADIO_RESET, true, true);
    battery_sense_init();
}

/// What the battery readings need besides ADC1 being on: the internal reference, the ADC clock divider and the sense
/// pin as analog. Also for images that do not call `init` (the PoC).
pub fn battery_sense_init() {
    // ADC1's clock divider, as the scan sets it: APB2 (108 MHz at most) / 4, inside the ADC's 36 MHz
    pac::ADC123_COMMON.ccr().modify(|w| {
        w.set_tsvrefe(true);
        w.set_adcpre(pac::adccommon::vals::Adcpre::DIV4);
    });
    clock(pins::BATTERY);
    mode(pins::BATTERY, Moder::ANALOG);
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
}

/// The cell, referred to the internal reference.
///
/// The ADC's supply sags with a flat cell, hence the reference. One conversion a call, so that it never costs a scan its slot (about 20 us); every second call has a full set.
#[derive(Clone, Copy, Debug, Default)]
pub struct Analog {
    step: usize,
    raw: [u16; 2],
}

impl Analog {
    pub const fn new() -> Self {
        Self {
            step: 0,
            raw: [0; 2],
        }
    }

    pub fn step(&mut self) -> Option<Readings> {
        let channels = [VREFINT_CHANNEL, pins::BATTERY_ADC_CHANNEL];
        self.raw[self.step] = convert(channels[self.step])?;
        self.step = (self.step + 1) % channels.len();
        if self.step != 0 {
            return None;
        }
        let [vref, battery] = self.raw;
        Some(Readings {
            battery_mv: battery_mv(vref, battery),
        })
    }
}

/// The cell voltage from a VREFINT and a sense pin conversion.
fn battery_mv(vref: u16, battery: u16) -> u16 {
    // SAFETY: a factory-programmed half word in system memory.
    let cal = u32::from(unsafe { ptr::read_volatile(VREFINT_CAL) });
    let vdda = 3300 * cal / u32::from(vref).max(1);
    let pin_mv = u32::from(battery) * vdda / 4095;
    let (num, den) = pins::BATTERY_DIVIDER;
    (pin_mv * num / den).min(u32::from(u16::MAX)) as u16
}

/// The cell voltage once, with ADC1 off before and after (the off loop: interrupts masked, the scan gone).
///
/// ADC1 is set up from scratch (no scan, no DMA), switched on, given its start-up time, and off again after the two
/// conversions (about 40 us).
fn battery_mv_once() -> Option<u16> {
    pac::RCC.apb2enr().modify(|w| w.set_adc1en(true));
    cortex_m::asm::dsb();
    battery_sense_init();
    let a = pac::ADC1;
    a.cr2().write(|w| w.set_adon(false));
    a.cr1().write(|w| w.set_res(pac::adc::vals::Res::BITS12));
    a.cr2().write(|w| w.set_adon(true));
    // tSTAB (3 us) and VREFINT's start-up (10 us): 4000 cycles is 18 us at 216 MHz, more at a slower clock
    cortex_m::asm::delay(4000);
    let mv = match (convert(VREFINT_CHANNEL), convert(pins::BATTERY_ADC_CHANNEL)) {
        (Some(v), Some(b)) => Some(battery_mv(v, b)),
        _ => None,
    };
    a.cr2().write(|w| w.set_adon(false));
    mv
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
    stop_unless(ms, || false);
}

/// [`stop`], unless `awake` says otherwise just before the chip would stop: then it returns at once.
///
/// `awake` is asked after the event register has been cleared, so a wake pin that changes after it was asked ends the
/// Stop (the change sets the event register again), and one that changed before is in what it reads. Nothing that
/// `awake` watches through a wake pin can be slept through.
pub fn stop_unless(ms: u32, awake: impl Fn() -> bool) {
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
        // clear a stale event (with the event register set, WFE only clears it), then wait for ours
        cortex_m::asm::sev();
        cortex_m::asm::wfe();
        if !awake() {
            cortex_m::asm::wfe();
        }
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

// ---------------------------------------------------------------------------------------------------------------
// Off by the switch while the chip still has power

/// At power-up: true when the switch is out, judged by `power::BootCheck`.
///
/// Out is `power::SWITCH_OFF_MS` of low with a cell known (no USB 5 V, or the cell voltage high during the out), else
/// `power::SWITCH_OFF_NOCELL_MS` without a break. False at the first reading in. So at most about 0.7 s.
///
/// The sense and the cell voltage are read every `BOOT_SAMPLE_MS` at `cpu_hz`, the watchdog fed; ADC1 is set up for
/// each reading and left off (call before the scan claims it). The caller then goes straight to `power_off`, before
/// USB starts.
pub fn switched_off_at_boot(cpu_hz: u32) -> bool {
    input(pins::SWITCH_SENSE, Pupdr::FLOATING);
    let on_cell = !usb_power_at_boot(cpu_hz);
    let mut check = BootCheck::new();
    let mut t = 0;
    loop {
        let on = switch_on();
        match check.update(t, on, if on { None } else { battery_mv_once() }, on_cell) {
            Boot::On => return false,
            Boot::Off => return true,
            Boot::Undecided => {}
        }
        crate::watchdog::pet();
        crate::delay_us(BOOT_SAMPLE_MS * 1000, cpu_hz);
        t += BOOT_SAMPLE_MS;
    }
}

/// How often the power-up check reads the switch and the cell.
const BOOT_SAMPLE_MS: u32 = 10;

// The off loop wakes every `power::CELL_WAKE_MIN_MS` to `CELL_WAKE_MAX_MS` (at most 1 s) to feed the watchdog
// (`crash::WATCHDOG_TIMEOUT_US`, 4 s) and read the cell, and at once when the switch moves (its EXTI event, which
// `stop_unless` cannot sleep through). Both timers run from the LSI, so its spread (17 to 47 kHz) stretches them alike.
/// While the switch reads in the off loop stays awake and reads it this often (busy-waiting on the core clock, so the
/// time is exact), until it has read in for `power::SWITCH_ON_MS` without a break.
const ON_SAMPLE_MS: u32 = 1;
/// The charge light (LED1, the first of the chain, under T3) while off on USB: dim red charging, dim green charged.
#[cfg(not(feature = "led-stb"))]
const CHARGE_LEVEL: u8 = 12;
/// The LED supply needs this long before the first frame (the one-key image's `SUPPLY_SETTLE_MS`).
#[cfg(not(feature = "led-stb"))]
const LED_SETTLE_MS: u32 = 20;

/// The core clock now, from the PLL factors and the AHB divider (the cell and USB boots differ).
fn hclk_hz() -> u32 {
    let pll = pac::RCC.pllcfgr().read().0;
    let (m, n, p) = (pll & 0x3F, (pll >> 6) & 0x1FF, 2 * (((pll >> 16) & 3) + 1));
    let hpre = (pac::RCC.cfgr().read().0 >> 4) & 0xF;
    let ahb = match hpre {
        0..=7 => 1,
        8..=11 => 2 << (hpre - 8),
        h => 64 << (h - 12),
    };
    steno_common::keytable::HSE_HZ / m.max(1) * n / p / ahb
}

/// One pixel (G, R, B, MSB first) on the LED data pin, bit-banged against the cycle counter: interrupts are masked
/// here, so the SPI and DMA path of `leds` cannot run. SK6812 timing: 0.3 / 0.6 us high for 0 / 1 in a 1.25 us bit,
/// then over 80 us low to latch. Only LED1 gets a colour; the others keep the dark they powered up with.
#[cfg(not(feature = "led-stb"))]
fn send_pixel(g: u8, r: u8, b: u8) {
    // SAFETY: the debug block's trace enable and the DWT cycle counter; nothing else uses them here.
    let cyc = unsafe {
        let mut cp = cortex_m::Peripherals::steal();
        cp.DCB.enable_trace();
        cortex_m::peripheral::DWT::unlock();
        cp.DWT.enable_cycle_counter();
        &(*cortex_m::peripheral::DWT::PTR).cyccnt
    };
    let per_us = hclk_hz() / 1_000_000;
    let (t0h, t1h, bit) = (per_us * 3 / 10, per_us * 6 / 10, per_us * 5 / 4);
    let (port_letter, pin) = crate::leds::LED_DATA;
    let port = crate::bootkey::gpio(port_letter);
    let pin = pin as usize;
    let mut start = cyc.read().wrapping_sub(bit);
    for byte in [g, r, b] {
        for k in (0..8).rev() {
            let high = if byte >> k & 1 == 1 { t1h } else { t0h };
            while cyc.read().wrapping_sub(start) < bit {}
            start = cyc.read();
            port.bsrr().write(|w| w.set_bs(pin, true));
            while cyc.read().wrapping_sub(start) < high {}
            port.bsrr().write(|w| w.set_br(pin, true));
        }
    }
    let latch = cyc.read();
    while cyc.read().wrapping_sub(latch) < per_us * 100 {}
}

/// The LED supply and the light. `on`: the supply is up (after `LED_SETTLE_MS`).
#[cfg(not(feature = "led-stb"))]
fn show(light: Light, on: &mut bool) {
    if matches!(light, Light::Dark) {
        if *on {
            write(crate::leds::LED_DATA, false);
            write(crate::leds::LED_EN, false);
            *on = false;
        }
        return;
    }
    if !*on {
        let data = crate::leds::LED_DATA;
        output(data, false, false);
        port(data)
            .ospeedr()
            .modify(|w| w.set_ospeedr(data.1 as usize, pac::gpio::vals::Ospeedr::VERY_HIGH_SPEED));
        output(crate::leds::LED_EN, true, false);
        stop(LED_SETTLE_MS);
        *on = true;
    }
    let (g, r) = if matches!(light, Light::Charging) {
        (0, CHARGE_LEVEL)
    } else {
        (CHARGE_LEVEL, 0)
    };
    // sent at every wake: a pixel upset by noise is right again a second later
    send_pixel(g, r, 0);
}

/// `led-stb` boards take the LED data from TIM1 on the STB pad: no charge light there.
#[cfg(feature = "led-stb")]
const fn show(_: Light, _: &mut bool) {}

/// The sensor rail on this long before `reset_with_sensors_on` resets.
const RESET_RAIL_MS: u32 = 30;

/// The sensor rail on and settled, any DFU request and crash count dropped, `why` recorded (`StopReason`), then the
/// reset. Never returns.
///
/// For the switch back in, and the app starting over for a cable change.
///
/// Every bootloader reads R1C1 straight after the reset, and the one on the first board (0.1.0+gec4a8c9) reads it
/// once, about 1 ms in. A reset lets SENS_OFF float: R714 (1 M) alone then pulls Q703's gate down against C704
/// (4.7 nF), so a rail that was off comes up over about 10 ms, and the reading caught the ramp or what was left of the
/// rail after a short off: a low reading, which for R1C1 (rest above bottom) counts as a press. The board stayed in
/// the bootloader (2026-12-29, a switch cycle of about 1 s on USB). With the rail driven on here and given time to
/// settle, the gate is already low when the pin lets go and R714 keeps it there, so any bootloader reads the key as
/// it is. The mux selects are low already (channel 0, as their pull-downs hold them through the reset).
pub fn reset_with_sensors_on(why: u8) -> ! {
    output(pins::SENSORS_OFF, false, false);
    crate::watchdog::pet();
    crate::delay_us(RESET_RAIL_MS * 1000, hclk_hz());
    crate::boot_request::clear();
    crate::watchdog::healthy();
    crate::boot_request::note_stop(why);
    cortex_m::peripheral::SCB::sys_reset()
}

/// Switched off while the supply stays up. Never returns.
///
/// With USB 5 V the board cannot cut its own supply: the charger's output follows USB, and Q701 holds SYSOFF low so
/// the cell keeps charging. (On the cell the switch cuts the power in hardware; this runs there only if something
/// holds the supply up.) So everything that draws or talks goes down: interrupts masked, LEDs off, USB detached (the
/// host sees the keyboard unplugged), sensors and muxes off with the selects low, ADCs off, radio held in reset, brain
/// off. The chip then waits in Stop mode (every clock but the LSI stopped, a fraction of a milliampere), waking about
/// once a second for the watchdog, and at once when the switch moves. When the switch reads in again (for
/// `power::SWITCH_ON_MS` without a break, judged by `power::Switch`) it switches the sensor rail back on, waits for
/// it and resets (`reset_with_sensors_on`), and boots as from power-up; the power-up check then reads the switch
/// again, so a press out during the restart still ends off.
///
/// While USB is in, LED1 (under T3) is a dim charge light: red while the charger's CHG pin says charging, green when
/// it has stopped (charged). Dark without USB, with no cell fitted (`power::CellWatch` on the cell voltage, read at
/// every wake: a burst of readings over the first half second, before the light first shows, then one about every
/// second), and never while the keyboard runs. The switch works the same with or without a cell.
///
/// Stop, not Standby: Standby lets go of every pin, and SENSORS_OFF floating powers the sensors, RADIO_RESET floating
/// runs the radio.
pub fn power_off() -> ! {
    cortex_m::interrupt::disable();
    // SAFETY: masks every NVIC line. Nothing runs after this but the loop below, and it ends in a reset.
    unsafe {
        let nvic = &*cortex_m::peripheral::NVIC::PTR;
        for r in &nvic.icer {
            r.write(!0);
        }
    }
    crate::leds::force_off();
    crate::usb::detach();
    for a in [pac::ADC1, pac::ADC2, pac::ADC3] {
        a.cr2().modify(|w| w.set_adon(false));
    }
    for p in &steno_common::keytable::SELECT_PINS {
        output((p.port, p.pin), false, false);
    }
    output(pins::SENSORS_OFF, true, false);
    output(pins::RADIO_WAKE, false, false);
    output(pins::RADIO_RESET, false, true);
    output(pins::BRAIN_EN, false, false);
    input(pins::SWITCH_SENSE, Pupdr::FLOATING);
    input(pins::USB_POWER_N, Pupdr::PULL_UP);
    input(pins::CHARGING_N, Pupdr::PULL_UP);
    stop_init();
    let mut led_on = false;
    let mut cell = CellWatch::new();
    loop {
        crate::watchdog::pet();
        match battery_mv_once() {
            Some(mv) => cell.push(mv),
            None => cell.missed(),
        }
        // dark until the burst is in (the LEDs are off already), so a cell-less board never flashes green
        if cell.ready() {
            let light = steno_common::power::charge_light(usb_power(), charging(), cell.verdict());
            show(light, &mut led_on);
        }
        // asleep until the next cell reading, or at once when the switch moves; not at all if it already reads in
        stop_unless(cell.wake_ms(), switch_on);
        // back in: judged by `power::Switch` (in for SWITCH_ON_MS without a break), awake, read every millisecond
        let (mut switch, mut t) = (Switch::out(), 0);
        loop {
            let on = switch_on();
            switch.update(t, on, None, true);
            if switch.is_in() {
                reset_with_sensors_on(steno_common::diag::StopReason::SWITCH);
            }
            if !on {
                break;
            }
            crate::watchdog::pet();
            crate::delay_us(ON_SAMPLE_MS * 1000, hclk_hz());
            t += ON_SAMPLE_MS;
        }
    }
}
