//! embassy-usb driver for USB_OTG_HS on the STM32F723 with its internal high-speed (UTMI) PHY.
//!
//! embassy-stm32 0.6 has `usb::Driver::new_hs` for this, but on the F7 its bus init only enables the OTG_HS clock
//! and *clears* OTGHSULPIEN, and nothing sets up the F72x/F73x USB PHY controller (USBPHYC: LDO, PLL input
//! selection, tuning, PLL enable) or enables its clock (RCC_APB2ENR.OTGPHYCEN, absent from stm32-metapac 21).
//! ST's own F723 code does all of that: `USB_HS_PHYCInit` in `stm32f7xx_ll_usb.c`, and the STM32F723E-Discovery
//! HID example's `HAL_PCD_MspInit` enables OTGPHYC, OTG_HS and OTG_HS_ULPI clocks (both files fetched from ST's
//! GitHub repositories and read for this module). So this module drives the generic Synopsys OTG core driver
//! (`embassy-usb-synopsys-otg`, the same one embassy-stm32 wraps) and does the chip glue itself.
//!
//! Register facts used here (from ST's CMSIS header stm32f723xx.h): USBPHYC base 0x4001_7C00, PLL1 at +0x00
//! (PLLEN bit 0, PLLSEL bits 3:1), TUNE at +0x0C (ST writes 0x0000_0F13), LDO at +0x18 (bit 1 LDO_STATUS, bit 2
//! "LDO_DISABLE", which ST's driver sets to *enable* the LDO); RCC_APB2ENR.OTGPHYCEN bit 31; RCC_AHB1ENR.OTGHSULPIEN
//! bit 30; OTG GCCFG.PHYHSEN bit 23.
//!
//! At full speed the driver also makes the oversize depth-stream endpoint valid (`steno_common::usbfs`). The control
//! pipe is wrapped in `steno_common::usbctl::Control`: a control transfer the host abandons (a new SETUP or a bus
//! reset before its status stage) ends instead of hanging the device, and the other-speed configuration is answered.
//! The interrupt handler counts what ends a transfer ([`CONTROL_EVENTS`]).
//!
//! None of this has run on hardware. It is milestone 1 in firmware/README.md (prove HS on an STM32F723E-DISCO).

use embassy_stm32::interrupt::typelevel::{Binding, Handler, Interrupt, OTG_HS};
use embassy_stm32::{Peri, pac, peripherals};
use embassy_usb_driver::{
    Endpoint as _, EndpointAddress, EndpointAllocError, EndpointError, EndpointInfo, EndpointType,
    Event, Unsupported,
};
use embassy_usb_synopsys_otg::otg_v1::Otg;
use embassy_usb_synopsys_otg::otg_v1::vals::Dspd;
use embassy_usb_synopsys_otg::{
    Bus as OtgBus, Config, ControlPipe, Driver as OtgDriver, Endpoint, In, OtgInstance, Out,
    PhyType, State, on_interrupt,
};
use steno_common::clocks::{SYSCLK_HZ, usb_phyc_pllsel};
use steno_common::keytable::HSE_HZ;
use steno_common::usbctl::{self, ControlEvents, Ep0};
use steno_common::usbfs::FS_MAX_PACKET;

/// The USB serial number of this chip (`usb_ids::serial`: `LYK-` and its 96-bit unique ID in hex), written into
/// `buf`. The same in the app, the PoC image and the bootloader, and across firmware versions.
pub fn serial(buf: &'static mut [u8; steno_common::usb_ids::SERIAL_LEN]) -> &'static str {
    *buf = steno_common::usb_ids::serial(embassy_stm32::uid::uid());
    let buf: &'static [u8; steno_common::usb_ids::SERIAL_LEN] = buf;
    steno_common::usb_ids::serial_str(buf)
}

/// Endpoints of the F7 OTG_HS core (embassy-stm32 uses 9 for this core on stm32f7).
const EP_COUNT: usize = 9;
/// OTG_HS FIFO RAM, 4 KB (embassy-stm32: 1024 words for OTG_HS on stm32f7).
const FIFO_DEPTH_WORDS: u16 = 1024;
/// Extra RX FIFO words, as embassy-stm32 uses.
const RX_FIFO_EXTRA_SIZE_WORDS: u16 = 30;

const USBPHYC_BASE: usize = 0x4001_7C00;
const USBPHYC_PLL1: *mut u32 = USBPHYC_BASE as *mut u32;
const USBPHYC_TUNE: *mut u32 = (USBPHYC_BASE + 0x0C) as *mut u32;
const USBPHYC_LDO: *mut u32 = (USBPHYC_BASE + 0x18) as *mut u32;
const LDO_STATUS: u32 = 1 << 1;
const LDO_ENABLE: u32 = 1 << 2;
const PLL_EN: u32 = 1 << 0;
const TUNE_VALUE: u32 = 0x0000_0F13;
const RCC_APB2ENR_OTGPHYCEN: u32 = 1 << 31;

const PHY_PLLSEL: u32 = match usb_phyc_pllsel(HSE_HZ) {
    Some(v) => v,
    None => panic!("HSE frequency not supported by the USB HS PHY"),
};

static STATE: State<EP_COUNT> = State::new();

/// SETUP packets and bus resets / suspends, counted by the interrupt for the control pipe (`steno_common::usbctl`).
pub static CONTROL_EVENTS: ControlEvents = ControlEvents::new();

/// GINTSTS.SOF.
#[cfg(feature = "sof")]
const SOF_BIT: u32 = 1 << 3;
#[cfg(feature = "sof")]
static SOF_STAMP: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
#[cfg(feature = "sof")]
static SOF_COUNT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
#[cfg(feature = "sof")]
use core::sync::atomic::Ordering;

/// The start of frame that a visit of the scan's timer found pending ([`sof_look`]): its stamp, and that there is one.
#[cfg(feature = "sof")]
static SOF_SEEN_AT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
#[cfg(feature = "sof")]
static SOF_SEEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
#[cfg(feature = "sof")]
static SOF_BEHIND: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// The cycle counter at the end of the last visit.
#[cfg(feature = "sof")]
static HELD_UNTIL: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
/// What is handled within so many cycles of a visit's end may have waited behind it (the two interrupts' exit and
/// entry, with room for flash that is not in the cache).
#[cfg(feature = "sof")]
const HELD_TAIL: u32 = 400;
/// A look's stamp is this old at most when the frame's own interrupt comes: 20 us, well over the longest visit.
#[cfg(feature = "sof")]
const SEEN_MAX: u32 = SYSCLK_HZ / 50_000;

/// For an interrupt above this one that runs for microseconds (the WASD fast path's visit): a look for a start of frame.
///
/// Has a frame started since the last look, at `from`? Then it is stamped here, half way between the two looks, instead of when its interrupt
/// gets its turn. Returns the time of this look. One register read.
#[cfg(feature = "sof")]
#[allow(clippy::inline_always)] // compiled into the visit, which is linked into the ITCM
#[inline(always)]
pub fn sof_look(from: u32) -> u32 {
    let now = cortex_m::peripheral::DWT::cycle_count();
    if regs().gintsts().read().sof() && !SOF_SEEN.load(Ordering::Relaxed) {
        SOF_SEEN_AT.store(steno_common::sof::midway(from, now), Ordering::Relaxed);
        SOF_SEEN.store(true, Ordering::Release);
    }
    now
}

/// The visit ends, at `now`.
#[cfg(feature = "sof")]
pub fn held_until(now: u32) {
    HELD_UNTIL.store(now, Ordering::Relaxed);
}

/// Starts of frame that were stamped by a visit, since power-up (wrapping).
#[cfg(feature = "sof")]
pub fn sof_behind() -> u32 {
    SOF_BEHIND.load(Ordering::Relaxed)
}

/// (count, cycle-counter stamp) of the latest start-of-frame; the count says whether it is a new one. Consistent:
/// retried if a SOF came in between the two reads.
#[cfg(feature = "sof")]
pub fn sof_latest() -> (u32, u32) {
    loop {
        let c = SOF_COUNT.load(Ordering::Acquire);
        let s = SOF_STAMP.load(Ordering::Relaxed);
        if SOF_COUNT.load(Ordering::Acquire) == c {
            return (c, s);
        }
    }
}

/// Makes sure the SOF interrupt is enabled.
///
/// The Synopsys driver rewrites GINTMSK when it handles bus events and
/// leaves SOF out, so the scan calls this every period (a read, a write only when it was cleared).
#[cfg(feature = "sof")]
pub fn arm_sof() {
    let r = regs();
    if !r.gintmsk().read().sofm() {
        critical_section::with(|_| r.gintmsk().modify(|w| w.set_sofm(true)));
    }
}

/// The SOF interrupt off again (the scan no longer follows the host's frames).
#[cfg(feature = "sof")]
pub fn disarm_sof() {
    let r = regs();
    if r.gintmsk().read().sofm() {
        critical_section::with(|_| r.gintmsk().modify(|w| w.set_sofm(false)));
    }
}

const fn regs() -> Otg {
    // SAFETY: the OTG_HS register block address from the PAC; the Synopsys driver uses the same layout.
    unsafe { Otg::from_ptr(pac::USB_OTG_HS.as_ptr()) }
}

/// Off the bus until the next chip reset: soft disconnect, the PHY's D+ pull-up off, so the host sees the device
/// unplugged.
///
/// Only that. Resetting the core or clearing PHYHSEN afterwards brought the pull-up back (first board, 2026-12-25:
/// the host saw a device attach every few seconds that never answered). Stop mode halts the core's clocks anyway.
/// Harmless when USB never started. The caller has masked the OTG_HS interrupt (or every interrupt).
pub fn detach() {
    if pac::RCC.ahb1enr().read().usb_otg_hsen() {
        regs().dctl().modify(|w| w.set_sdis(true));
        // a full-speed bit time is 83 ns: 1 ms is plenty for the line to fall
        cortex_m::asm::delay(216_000);
    }
}

/// OTG_HS interrupt handler; bind it with `embassy_stm32::bind_interrupts!`.
pub struct InterruptHandler;

impl Handler<OTG_HS> for InterruptHandler {
    unsafe fn on_interrupt() {
        #[cfg(feature = "sof")]
        {
            let r = regs();
            let ints = r.gintsts().read();
            if ints.sof() {
                // stamp first: the latency to here is the same every time and sits in the scan's target phase. Unless
                // it waited behind a visit of the scan's timer, up to 8 us and more: then the visit has stamped it
                let mut at = cortex_m::peripheral::DWT::cycle_count();
                if SOF_SEEN.load(Ordering::Acquire) {
                    let seen = SOF_SEEN_AT.load(Ordering::Relaxed);
                    if at.wrapping_sub(seen) < SEEN_MAX {
                        at = seen;
                        SOF_BEHIND.fetch_add(1, Ordering::Relaxed);
                    }
                }
                SOF_STAMP.store(at, Ordering::Relaxed);
                SOF_COUNT.fetch_add(1, Ordering::Release);
                r.gintsts().write(|w| w.set_sof(true));
                // (after the flag: a visit that cut in here saw this same frame. The write is posted: read it back)
                let _ = r.gintsts().read();
                SOF_SEEN.store(false, Ordering::Release);
                if ints.0 & !SOF_BIT == 0 {
                    return;
                }
            }
        }
        stamp_keyboard_sent();
        count_control_events();
        // SAFETY: called from the OTG_HS interrupt only, with the matching state and endpoint count.
        unsafe { on_interrupt(regs(), &STATE, EP_COUNT) }
    }
}

/// The keyboard interface's IN endpoint: the first one the app's builder asks for (`app/src/main.rs` `start_usb`).
pub const KEYBOARD_EP_IN: usize = 1;
/// Keyboard reports the host has taken (the endpoint's transfer-complete interrupts, wrapping) and the cycle counter
/// at the last one, for the report latency on the diag's sampler page.
static KEYBOARD_SENT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);
static KEYBOARD_SENT_AT: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// The last one's stamp is not a visit of the scan's timer late.
#[cfg(feature = "sof")]
static KEYBOARD_SENT_SURE: core::sync::atomic::AtomicBool =
    core::sync::atomic::AtomicBool::new(false);

/// The stamp of [`keyboard_sent`] may be used for the token's place in the microframe.
#[cfg(feature = "sof")]
pub fn keyboard_sent_sure() -> bool {
    KEYBOARD_SENT_SURE.load(Ordering::Relaxed)
}

/// `(count, cycle counter at the last)` of the keyboard reports the host has taken.
pub fn keyboard_sent() -> (u32, u32) {
    use core::sync::atomic::Ordering::Relaxed;
    (KEYBOARD_SENT.load(Relaxed), KEYBOARD_SENT_AT.load(Relaxed))
}

/// Stamps a keyboard report's transfer-complete before the Synopsys handler clears it (three register reads an
/// interrupt).
fn stamp_keyboard_sent() {
    let r = regs();
    if r.gintsts().read().iepint()
        && r.daint().read().iepint() & (1 << KEYBOARD_EP_IN) != 0
        && r.diepint(KEYBOARD_EP_IN).read().xfrc()
    {
        use core::sync::atomic::Ordering::Relaxed;
        let now = cortex_m::peripheral::DWT::cycle_count();
        KEYBOARD_SENT_AT.store(now, Relaxed);
        #[cfg(feature = "sof")]
        KEYBOARD_SENT_SURE.store(
            now.wrapping_sub(HELD_UNTIL.load(Relaxed)) >= HELD_TAIL,
            Relaxed,
        );
        KEYBOARD_SENT.fetch_add(1, Relaxed);
    }
}

/// Counts what ends a control transfer in progress, before the Synopsys handler clears or masks it: a SETUP on endpoint
/// 0 (its STUP interrupt, which the handler turns into "SETUP ready") and the start of a bus reset or suspend (counted
/// once: the handler masks them until `Bus::poll` has handled them).
fn count_control_events() {
    let r = regs();
    let ints = r.gintsts().read();
    let mask = r.gintmsk().read();
    // the mask register names the suspend bit USBSUSPM, the reset bit USBRST
    let reset = ints.usbrst() && mask.usbrst();
    let suspend = ints.usbsusp() && mask.usbsuspm();
    if reset || suspend {
        CONTROL_EVENTS.bus();
    }
    if ints.oepint() && r.daint().read().oepint() & 1 != 0 && r.doepint(0).read().stup() {
        CONTROL_EVENTS.setup();
    }
}

/// Register reads while waiting for endpoint 0 IN to stop: each is an AHB access of several cycles, so this is well
/// over the 125 us of a microframe at 216 MHz and still short as a critical section.
const EP0_STOP_SPINS: u32 = 5_000;

fn spin_until(mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..EP0_STOP_SPINS {
        if done() {
            return true;
        }
    }
    done()
}

/// Stops endpoint 0 IN and empties its FIFO: a packet the host never collected keeps EPENA set, and the driver's next
/// write waits for EPENA to clear for ever. The disable sequence of RM0431 (OTG "IN endpoint disable": SNAK, wait for
/// INEPNE, EPDIS, wait for EPDISD) and a TX FIFO 0 flush, with the OTG interrupt held off so it does not clear the
/// bits waited for. Only that interrupt: the waits can add up to 2 ms when a bit never comes (one such poll of the USB
/// task was on the board's diag, 2026-12-29), and with every interrupt masked that was 16 scan periods in which the
/// scan's timer (`app/src/sampler.rs`) could take no sample. Nothing else touches these registers: the driver's
/// other code runs in the same thread as this.
fn stop_ep0_in() {
    let r = regs();
    let was_enabled = OTG_HS::is_enabled();
    OTG_HS::disable();
    {
        let ctl = r.diepctl(0);
        let int = r.diepint(0);
        if ctl.read().epena() {
            ctl.modify(|w| w.set_snak(true));
            spin_until(|| int.read().inepne());
            ctl.modify(|w| {
                w.set_snak(true);
                w.set_epdis(true);
            });
            spin_until(|| int.read().epdisd() || !ctl.read().epena());
            int.write(|w| w.set_epdisd(true));
        }
        r.grstctl().modify(|w| {
            w.set_txfnum(0);
            w.set_txfflsh(true);
        });
        spin_until(|| !r.grstctl().read().txfflsh());
    }
    if was_enabled {
        // SAFETY: the handler was bound and enabled when this began; the registers are as the driver expects.
        unsafe { OTG_HS::enable() };
    }
}

const fn calculate_trdt(speed: Dspd) -> u8 {
    // RM0431 TRDT table (as encoded in embassy-stm32): 9 for high speed; 6 for full speed with AHB >= 32 MHz.
    match speed {
        Dspd::HIGH_SPEED => 0x9,
        _ => 0x6,
    }
}

/// Enables the PHY controller and its PLL. Mirrors ST's `USB_HS_PHYCInit`.
fn phyc_init() {
    // SAFETY: USBPHYC registers, only touched here, before the core is configured.
    unsafe {
        core::ptr::write_volatile(
            USBPHYC_LDO,
            core::ptr::read_volatile(USBPHYC_LDO) | LDO_ENABLE,
        );
        let mut spins = 0u32;
        while core::ptr::read_volatile(USBPHYC_LDO) & LDO_STATUS == 0 {
            spins += 1;
            if spins > SYSCLK_HZ / 100 {
                break; // ST times out after 1 s and gives up; carry on and let enumeration fail visibly
            }
        }
        core::ptr::write_volatile(USBPHYC_PLL1, PHY_PLLSEL << 1);
        core::ptr::write_volatile(
            USBPHYC_TUNE,
            core::ptr::read_volatile(USBPHYC_TUNE) | TUNE_VALUE,
        );
        core::ptr::write_volatile(
            USBPHYC_PLL1,
            core::ptr::read_volatile(USBPHYC_PLL1) | PLL_EN,
        );
    }
    crate::delay_us(2_000, SYSCLK_HZ); // ST: "2ms Delay required to get internal phy clock stable"
}

/// The bus runs at high speed: a microframe of 125 us, the keyboard asked once in each.
#[must_use]
pub fn high_speed() -> bool {
    !full_speed()
}

/// The bus enumerated at full speed (a full-speed hub or port), see `steno_common::usbfs`.
fn full_speed() -> bool {
    regs().dsts().read().enumspd() != Dspd::HIGH_SPEED
}

/// USB driver for OTG_HS with the internal HS PHY.
pub struct Driver<'d> {
    inner: OtgDriver<'d, EP_COUNT>,
    /// Bit n: IN endpoint n is larger than a full-speed packet.
    big_in: u16,
    on_setup: fn([u8; 8]),
}

impl<'d> Driver<'d> {
    /// Show every SETUP packet to `f` before the USB stack handles it (embassy-usb answers the standard requests
    /// without telling anyone; the app guesses the host OS from them).
    pub fn observe_setup(&mut self, f: fn([u8; 8])) {
        self.on_setup = f;
    }

    /// `ep_out_buffer` must hold every OUT endpoint's max packet size.
    pub fn new(
        _peri: Peri<'d, peripherals::USB_OTG_HS>,
        _irq: impl Binding<OTG_HS, InterruptHandler> + 'd,
        ep_out_buffer: &'d mut [u8],
    ) -> Self {
        let instance = OtgInstance {
            regs: regs(),
            state: &STATE,
            fifo_depth_words: FIFO_DEPTH_WORDS,
            extra_rx_fifo_words: RX_FIFO_EXTRA_SIZE_WORDS,
            endpoint_count: EP_COUNT,
            phy_type: PhyType::InternalHighSpeed,
            calculate_trdt_fn: calculate_trdt,
        };
        // Bus-powered: VBUS is not wired to an MCU pin, so no VBUS sensing.
        let mut config = Config::default();
        config.vbus_detection = false;
        Self {
            inner: OtgDriver::new(ep_out_buffer, instance, config),
            big_in: 0,
            on_setup: |_| {},
        }
    }
}

impl<'d> embassy_usb_driver::Driver<'d> for Driver<'d> {
    type EndpointOut = Endpoint<'d, Out>;
    type EndpointIn = EndpointIn<'d>;
    type ControlPipe = Control<'d>;
    type Bus = Bus<'d>;

    fn alloc_endpoint_in(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointIn, EndpointAllocError> {
        let inner = self
            .inner
            .alloc_endpoint_in(ep_type, ep_addr, max_packet_size, interval_ms)?;
        if max_packet_size > FS_MAX_PACKET {
            self.big_in |= 1 << inner.info().addr.index();
        }
        Ok(EndpointIn { inner })
    }

    fn alloc_endpoint_out(
        &mut self,
        ep_type: EndpointType,
        ep_addr: Option<EndpointAddress>,
        max_packet_size: u16,
        interval_ms: u8,
    ) -> Result<Self::EndpointOut, EndpointAllocError> {
        self.inner
            .alloc_endpoint_out(ep_type, ep_addr, max_packet_size, interval_ms)
    }

    fn start(self, control_max_packet_size: u16) -> (Self::Bus, Self::ControlPipe) {
        let (bus, cp) = self.inner.start(control_max_packet_size);
        (
            Bus {
                inner: bus,
                inited: false,
            },
            Control::new(
                cp,
                Ep0Regs {
                    on_setup: self.on_setup,
                },
                &CONTROL_EVENTS,
                self.big_in,
            ),
        )
    }
}

/// IN endpoint: at full speed a report longer than a packet goes out in several.
pub struct EndpointIn<'d> {
    inner: Endpoint<'d, In>,
}

impl embassy_usb_driver::Endpoint for EndpointIn<'_> {
    fn info(&self) -> &EndpointInfo {
        self.inner.info()
    }

    async fn wait_enabled(&mut self) {
        self.inner.wait_enabled().await;
    }
}

impl embassy_usb_driver::EndpointIn for EndpointIn<'_> {
    async fn write(&mut self, buf: &[u8]) -> Result<(), EndpointError> {
        let max = usize::from(FS_MAX_PACKET);
        if buf.len() <= max || !full_speed() {
            return self.inner.write(buf).await;
        }
        for piece in buf.chunks(max) {
            self.inner.write(piece).await?;
        }
        Ok(())
    }
}

/// Endpoint 0 of this core, for `usbctl::Control`.
pub struct Ep0Regs {
    on_setup: fn([u8; 8]),
}

impl Ep0 for Ep0Regs {
    fn full_speed(&self) -> bool {
        full_speed()
    }

    fn abort(&mut self) {
        stop_ep0_in();
    }

    fn observe(&mut self, setup: [u8; 8]) {
        (self.on_setup)(setup);
    }
}

/// The control pipe: abandoned transfers end, the other-speed configuration is answered, the configuration descriptor
/// is clamped at full speed (`steno_common::usbctl`).
pub type Control<'d> = usbctl::Control<'static, ControlPipe<'d>, Ep0Regs>;

/// USB bus; does the chip-level init on the first poll, like embassy-stm32's bus.
pub struct Bus<'d> {
    inner: OtgBus<'d, EP_COUNT>,
    inited: bool,
}

impl Bus<'_> {
    fn init(&mut self) {
        let rcc = pac::RCC;
        critical_section::with(|_| {
            rcc.ahb1enr().modify(|w| {
                w.set_usb_otg_hsen(true);
                w.set_usb_otg_hsulpien(true);
            });
            rcc.ahb1lpenr().modify(|w| {
                w.set_usb_otg_hslpen(true);
                // Keep the ULPI clock running in Sleep: on the F723 the internal HS PHY's 60 MHz clock reaches the
                // core through this gate (ST enables OTGHSULPIEN for the embedded PHY and leaves this LP bit at its
                // reset value, 1). Cleared, the core stops whenever the executor sleeps (WFE): the host saw an attach
                // and a reset, then no answer to any SETUP (first board, 2026-12-22). embassy-stm32 clears it only
                // because its "internal PHY" there is the HS core's full-speed PHY, which has no ULPI clock.
                w.set_usb_otg_hsulpilpen(true);
            });
            rcc.apb2enr().modify(|w| w.0 |= RCC_APB2ENR_OTGPHYCEN);
            cortex_m::asm::dsb();
            rcc.ahb1rstr().modify(|w| w.set_usb_otg_hsrst(true));
            rcc.ahb1rstr().modify(|w| w.set_usb_otg_hsrst(false));
        });

        let r = regs();
        // ST order: PHYHSEN, then the PHY controller, then the core reset (done by the Synopsys driver).
        r.gccfg_v2().modify(|w| w.set_phyhsen(true));
        phyc_init();

        OTG_HS::unpend();
        // SAFETY: the handler is bound through `Driver::new`'s `Binding` argument.
        unsafe { OTG_HS::enable() };

        while !r.grstctl().read().ahbidl() {}
        self.inner.configure_as_device();
        self.inner.config_v2v3();
    }
}

impl embassy_usb_driver::Bus for Bus<'_> {
    async fn poll(&mut self) -> Event {
        if !self.inited {
            self.init();
            self.inited = true;
        }
        self.inner.poll().await
    }

    fn endpoint_set_stalled(&mut self, ep_addr: EndpointAddress, stalled: bool) {
        self.inner.endpoint_set_stalled(ep_addr, stalled);
    }

    fn endpoint_is_stalled(&mut self, ep_addr: EndpointAddress) -> bool {
        self.inner.endpoint_is_stalled(ep_addr)
    }

    fn endpoint_set_enabled(&mut self, ep_addr: EndpointAddress, enabled: bool) {
        self.inner.endpoint_set_enabled(ep_addr, enabled);
    }

    async fn enable(&mut self) {
        self.inner.enable().await;
    }

    async fn disable(&mut self) {
        self.inner.disable().await;
    }

    async fn remote_wakeup(&mut self) -> Result<(), Unsupported> {
        self.inner.remote_wakeup().await
    }
}
