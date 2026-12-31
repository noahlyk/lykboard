//! Analog scan: 10 mux outputs on ADC1-3, DMA into RAM, mux selects on PE7-PE9.
//!
//! Per select step: one BSRR write sets the three select lines, a cycle-counted wait lets the mux output settle
//! (`timing::MUX_SETTLE_NS`), then ADC1, ADC2 and ADC3 each convert their sequence (scan mode, 15-cycle sampling at
//! 27 MHz) and their DMA2 streams append the results to one buffer per ADC. After 8 steps the buffers hold a full
//! scan in the layout `steno_common::scan` expects. Scans are started every 125 us by the app's ticker (embassy
//! time driver on a hardware timer); PE10 is high while a scan runs, for a scope.
//!
//! Every pin and channel comes from the generated key table; nothing here names a key or a pin by hand except the
//! DMA stream mapping, which is fixed by the chip (RM0431 DMA2 request mapping, as listed in stm32-metapac 21's
//! STM32F723 data: ADC1 = DMA2 stream 0/4 channel 0, ADC2 = stream 2/3 channel 1, ADC3 = stream 0/1 channel 2).
//!
//! Register access is direct (stm32-metapac via embassy_stm32::pac): embassy-stm32 0.6's ADC driver for this family
//! has no multi-ADC, mux-stepped DMA scan. The D-cache stays off (embassy does not enable it), so DMA buffers need
//! no cache maintenance. UNVERIFIED on hardware: all of it, including the settle time and the real scan duration.

use core::mem::MaybeUninit;
use core::ptr::{addr_of, addr_of_mut};

use embassy_stm32::pac;
use pac::adc::vals::{Align, Dds, Eocs, Res, SampleTime};
use pac::adccommon::vals::Adcpre;
use pac::dma::vals::{Dir, Pl, Size};
use pac::gpio::vals::{Moder, Ospeedr, Ot};
use steno_common::clocks::{ADC_DIV, SYSCLK_HZ};
use steno_common::keytable::{ADC_SEQ, ADC_SEQ_LEN, MUX_INPUTS, NUM_KEYS, SCAN_STEPS, SELECT_PINS};
use steno_common::scan::{DMA_LEN, DmaBuffers, Grid, KEY_SRC, grid_from_dma, keys_from_dma};
use steno_common::timing::{SAMPLE_CYCLES, settle_cycles};

/// (DMA2 stream, request channel) for ADC1, ADC2, ADC3.
const DMA_MAP: [(usize, u8); 3] = [(4, 0), (2, 1), (0, 2)];
/// Scan strobe test pad (pcb/README.md 5.1: "Scan strobe | 40 PE10").
const STROBE_PORT: u8 = b'E';
const STROBE_PIN: u8 = 10;
/// Off with `no-strobe`: on the first board a wire joins the STB pad (PE10) to the LED data line, so the strobe must
/// not drive it.
const STROBE: bool = !cfg!(feature = "no-strobe");
/// Give up on a step after this many polls (a full step is about 6 us).
const STEP_TIMEOUT_SPINS: u32 = 20_000;

const SETTLE_CYCLES: u32 = settle_cycles(SYSCLK_HZ);

const _: () = assert!(
    SAMPLE_CYCLES == 15,
    "SampleTime below is hard-coded to CYCLES15"
);
const _: () = assert!(ADC_DIV == 4, "Adcpre below is hard-coded to DIV4");
const _: () = {
    let mut i = 0;
    while i < 3 {
        assert!(SELECT_PINS[i].port == SELECT_PINS[0].port);
        i += 1;
    }
};

/// ADC DMA target. Lives in SRAM1 (section `.dma`, see memory.x), not in the CPU-only DTCM where the linker would
/// otherwise put statics. Not initialised by the loader: `Scanner::new` zeroes it before the DMA starts.
#[unsafe(link_section = ".dma")]
static mut DMA_BUF: MaybeUninit<DmaBuffers> = MaybeUninit::uninit();

/// The readings of the select step being handed over by `Scanner::scan_stepped`.
pub struct Readings(());

impl Readings {
    /// The reading of `key`, a key of the step being handed over (or of a step before it).
    #[allow(clippy::inline_always)] // compiled into `scan_stepped`, which is linked into the ITCM
    #[inline(always)]
    pub fn key(&self, key: usize) -> u16 {
        let (adc, idx) = KEY_SRC[key % NUM_KEYS];
        // SAFETY: inside the buffers (`KEY_SRC` is checked against `DMA_LEN` at build time). The entry is read only
        // after the DMA transfer that wrote it was seen done (NDTR or the transfer-complete flag, `wait_step`), and
        // nothing writes it again before the next scan's SWSTART; volatile, through the raw pointer, because the DMA
        // writes other entries of the buffers meanwhile.
        unsafe {
            addr_of!(DMA_BUF)
                .cast::<u16>()
                .add(adc as usize * DMA_LEN + idx as usize)
                .read_volatile()
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ScanTimeout {
    /// The ADC (0-2) whose DMA stream had not finished the step.
    pub adc: usize,
}

fn gpio(port: u8) -> pac::gpio::Gpio {
    match port {
        b'A' => pac::GPIOA,
        b'B' => pac::GPIOB,
        b'C' => pac::GPIOC,
        b'D' => pac::GPIOD,
        b'E' => pac::GPIOE,
        _ => panic!("GPIO port not on LQFP100"),
    }
}

const fn adc(i: usize) -> pac::adc::Adc {
    [pac::ADC1, pac::ADC2, pac::ADC3][i]
}

pub struct Scanner {
    select_set: [u32; SCAN_STEPS],
}

/// BSRR word per select step: set the bits that are 1, reset the ones that are 0.
const SELECT_SET: [u32; SCAN_STEPS] = {
    let mut set = [0u32; SCAN_STEPS];
    let mut step = 0;
    while step < SCAN_STEPS {
        let mut bit = 0;
        while bit < SELECT_PINS.len() {
            let pin = SELECT_PINS[bit].pin as u32;
            set[step] |= if step & (1 << bit) != 0 {
                1 << pin
            } else {
                1 << (pin + 16)
            };
            bit += 1;
        }
        step += 1;
    }
    set
};

/// [`SELECT_SET`] for the timer's chain, in the DTCM (`.data`): the interrupt reads it between its entry and the
/// select write, where a miss of the data cache on the table in flash would be part of every step.
#[cfg(not(feature = "poc"))]
#[unsafe(link_section = ".data.chain_select")]
static CHAIN_SELECT: [u32; SCAN_STEPS] = SELECT_SET;

#[cfg(not(feature = "poc"))]
/// A step of a timer-driven scan is waited for this many polls at most (the loop's `STEP_TIMEOUT_SPINS` would hold an
/// interrupt for milliseconds): about ten times a step.
const CHAIN_STEP_SPINS: u32 = 2_000;

/// The scan's hardware as the timer's chain uses it (`steno_common::sampler::Chain`, `crate::sampler`): the same
/// register writes in the same order as [`Scanner::scan_stepped`], one step an interrupt. Only the chain's handler
/// makes one, and only while the scan task leaves the [`Scanner`] alone (`crate::sampler::start` takes it `&mut`).
#[cfg(not(feature = "poc"))]
pub struct ChainHw {
    /// The timer's counter right after the last step's SWSTART (`steno_common::sampler::next_compare`).
    started: u32,
}

#[cfg(not(feature = "poc"))]
impl ChainHw {
    /// # Safety
    /// The caller is the timer chain's interrupt handler, started through `crate::sampler::start`.
    pub const unsafe fn new() -> Self {
        Self { started: 0 }
    }

    /// The timer's counter when the step last started began to convert.
    #[allow(clippy::inline_always)] // compiled into the chain's handler, which is linked into the ITCM
    #[inline(always)]
    pub const fn started(&self) -> u32 {
        self.started
    }
}

#[cfg(not(feature = "poc"))]
#[allow(clippy::inline_always)] // compiled into the chain's handler, which is linked into the ITCM
impl steno_common::sampler::Hw for ChainHw {
    #[inline(always)]
    fn begin(&mut self) {
        if STROBE {
            gpio(STROBE_PORT)
                .bsrr()
                .write(|w| w.set_bs(STROBE_PIN as usize, true));
        }
    }

    #[inline(always)]
    fn wait_step(&mut self, step: usize) -> Result<(), usize> {
        wait_step_for(step, CHAIN_STEP_SPINS).map_err(|e| e.adc)
    }

    #[inline(always)]
    fn convert(&mut self, step: usize) {
        gpio(SELECT_PINS[0].port)
            .bsrr()
            .write_value(pac::gpio::regs::Bsrr(CHAIN_SELECT[step % SCAN_STEPS]));
        // The settle time by the cycle counter: `timing::MUX_SETTLE_NS`, 1.0 us, and a few cycles. The loop's
        // `asm::delay` below is 217 turns of a two-instruction loop, which this core runs at two cycles a turn: 2.0 us
        // (read on the board: 49 us a scan by the loop, 8 x (2 + 4 x 1.0 + 0.1)). Bounded by turns too: a cycle
        // counter that stood still ends the wait after about 4 us, not never.
        let t = cortex_m::peripheral::DWT::cycle_count();
        for _ in 0..SETTLE_CYCLES {
            if cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t) >= SETTLE_CYCLES {
                break;
            }
        }
        // the three start bits one after the other, nothing between them (the loop over `ADC_SEQ_LEN` read a table
        // in flash and built the three ADCs' addresses on the stack between the settle time and each start)
        if ADC_SEQ_LEN[0] != 0 {
            pac::ADC1.cr2().modify(|w| w.set_swstart(true));
        }
        if ADC_SEQ_LEN[1] != 0 {
            pac::ADC2.cr2().modify(|w| w.set_swstart(true));
        }
        if ADC_SEQ_LEN[2] != 0 {
            pac::ADC3.cr2().modify(|w| w.set_swstart(true));
        }
        self.started = crate::sampler::count();
    }

    #[inline(always)]
    fn reading(&self, key: usize) -> u16 {
        Readings(()).key(key)
    }

    #[inline(always)]
    fn end(&mut self) {
        for (n, &len) in ADC_SEQ_LEN.iter().enumerate() {
            if len != 0 {
                clear_flags(DMA_MAP[n].0);
            }
        }
        if STROBE {
            gpio(STROBE_PORT)
                .bsrr()
                .write(|w| w.set_br(STROBE_PIN as usize, true));
        }
    }
}

/// The registers a visit of the WASD fast path uses (`steno_common::wasd`): the mux selects, and each ADC's injected
/// sequence, which has its own channel list, start bit, end flag and data registers, so the scan's sequences and their
/// DMA streams are left as they are. The settle time and the sampling time are the scan's. (The radio board's
/// conversion of the cell uses ADC1's injected sequence too: it writes the list before every start, as this does, and
/// runs only when no scan, and so no visit, can begin: `crate::sampler::quiet`.)
#[cfg(all(feature = "sof_follow", feature = "wireless", not(feature = "poc")))]
pub struct VisitHw {
    /// The cycle counter at the last look for a start of frame (`usb::sof_look`).
    looked: u32,
    /// The ADC that never finished: nothing more is converted, and nothing waited for, in this visit.
    hung: Option<u8>,
}

/// The longest a stop's injected sequences are waited for: 5 us, its four keys on one ADC and a microsecond over. The
/// brown-out guard's interrupt has this one's level and waits for the visit's end. In cycles, and in polls (a register
/// read each, several cycles) should the cycle counter stand still.
#[cfg(all(feature = "sof_follow", feature = "wireless", not(feature = "poc")))]
const VISIT_WAIT: u32 = steno_common::sof::ticks(
    SYSCLK_HZ,
    steno_common::wasd::KEYS as u32 * steno_common::timing::conversion_ns() + 1_000,
);

#[cfg(all(feature = "sof_follow", feature = "wireless", not(feature = "poc")))]
impl VisitHw {
    /// A visit that begins at `t` (the cycle counter).
    #[inline]
    pub const fn new(t: u32) -> Self {
        Self {
            looked: t,
            hung: None,
        }
    }

    pub const fn hung(&self) -> Option<u8> {
        self.hung
    }

    /// Looks for a start of frame, whose own interrupt waits for this one. Never more than about 3 us apart: at every
    /// stop's settle time, which has room for it, and at the visit's end.
    #[allow(clippy::inline_always)] // compiled into the visit, which is linked into the ITCM
    #[inline(always)]
    pub fn look(&mut self) {
        self.looked = lykboard_board::usb::sof_look(self.looked);
    }
}

#[cfg(all(feature = "sof_follow", feature = "wireless", not(feature = "poc")))]
#[allow(clippy::inline_always)] // compiled into the chain's handler, which is linked into the ITCM
impl steno_common::wasd::Hw for VisitHw {
    #[inline(always)]
    fn convert(&mut self, stop: &steno_common::wasd::Stop) {
        if self.hung.is_some() {
            return;
        }
        gpio(SELECT_PINS[0].port)
            .bsrr()
            .write_value(pac::gpio::regs::Bsrr(
                CHAIN_SELECT[usize::from(stop.step) % SCAN_STEPS],
            ));
        let t = cortex_m::peripheral::DWT::cycle_count();
        for (n, &jsqr) in stop.jsqr.iter().enumerate() {
            if stop.adcs & (1 << n) != 0 {
                adc(n).jsqr().write_value(pac::adc::regs::Jsqr(jsqr));
                // JEOC and JSTRT are cleared by a 0, the flags written 1 stay
                adc(n).sr().write_value(pac::adc::regs::Sr(0x33));
            }
        }
        self.look();
        for _ in 0..SETTLE_CYCLES {
            if cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t) >= SETTLE_CYCLES {
                break;
            }
        }
        for n in 0..3 {
            if stop.adcs & (1 << n) != 0 {
                adc(n).cr2().modify(|w| w.set_jswstart(true));
            }
        }
    }

    #[inline(always)]
    fn wait(&mut self, stop: &steno_common::wasd::Stop) -> Result<(), usize> {
        if let Some(n) = self.hung {
            return Err(usize::from(n));
        }
        let t = cortex_m::peripheral::DWT::cycle_count();
        for n in 0..3 {
            if stop.adcs & (1 << n) == 0 {
                continue;
            }
            let mut spins = 0;
            while !adc(n).sr().read().jeoc() {
                spins += 1;
                if spins > VISIT_WAIT
                    || cortex_m::peripheral::DWT::cycle_count().wrapping_sub(t) > VISIT_WAIT
                {
                    // (the core itself may have stood still since the flag was read, a flash erase: ask once more, the
                    // path is off until the next power-up otherwise)
                    if adc(n).sr().read().jeoc() {
                        break;
                    }
                    self.hung = Some(n as u8);
                    return Err(n);
                }
            }
        }
        Ok(())
    }

    #[inline(always)]
    fn reading(&self, read: steno_common::wasd::Read) -> u16 {
        adc(usize::from(read.adc) % 3)
            .jdr(usize::from(read.rank) % 4)
            .read()
            .0 as u16
    }
}

impl Scanner {
    /// Takes the peripherals it drives so nothing else can claim them.
    pub fn new(
        _adc1: embassy_stm32::Peri<'static, embassy_stm32::peripherals::ADC1>,
        _adc2: embassy_stm32::Peri<'static, embassy_stm32::peripherals::ADC2>,
        _adc3: embassy_stm32::Peri<'static, embassy_stm32::peripherals::ADC3>,
        _dma2: embassy_stm32::Peri<'static, embassy_stm32::peripherals::DMA2>,
    ) -> Self {
        let select_set = SELECT_SET;
        // SAFETY: nothing else touches DMA_BUF yet and no DMA is running; all-zero is a valid [[u16; N]; 3].
        unsafe {
            addr_of_mut!(DMA_BUF)
                .cast::<DmaBuffers>()
                .write([[0; DMA_LEN]; 3]);
        };
        let s = Self { select_set };
        s.init_pins();
        s.init_adcs();
        s.init_dma();
        s
    }

    fn init_pins(&self) {
        let rcc = pac::RCC;
        let mut ports = if STROBE {
            1u32 << (STROBE_PORT - b'A')
        } else {
            0
        };
        for i in &MUX_INPUTS {
            ports |= 1 << i.pin.port_index();
        }
        for p in &SELECT_PINS {
            ports |= 1 << p.port_index();
        }
        rcc.ahb1enr().modify(|w| w.0 |= ports);
        cortex_m::asm::dsb();
        for i in &MUX_INPUTS {
            gpio(i.pin.port)
                .moder()
                .modify(|w| w.set_moder(i.pin.pin as usize, Moder::ANALOG));
        }
        for p in SELECT_PINS
            .iter()
            .map(|p| (p.port, p.pin))
            .chain(STROBE.then_some((STROBE_PORT, STROBE_PIN)))
        {
            let g = gpio(p.0);
            g.bsrr().write(|w| w.set_br(p.1 as usize, true));
            g.otyper().modify(|w| w.set_ot(p.1 as usize, Ot::PUSH_PULL));
            g.ospeedr()
                .modify(|w| w.set_ospeedr(p.1 as usize, Ospeedr::MEDIUM_SPEED));
            g.moder()
                .modify(|w| w.set_moder(p.1 as usize, Moder::OUTPUT));
        }
    }

    fn init_adcs(&self) {
        let rcc = pac::RCC;
        rcc.apb2enr().modify(|w| {
            w.set_adc1en(true);
            w.set_adc2en(true);
            w.set_adc3en(true);
        });
        cortex_m::asm::dsb();
        pac::ADC123_COMMON
            .ccr()
            .modify(|w| w.set_adcpre(Adcpre::DIV4));
        for n in 0..3 {
            let len = ADC_SEQ_LEN[n];
            if len == 0 {
                continue;
            }
            let a = adc(n);
            a.cr2().write(|w| w.set_adon(false));
            a.cr1().write(|w| {
                w.set_scan(true);
                w.set_res(Res::BITS12);
            });
            for pos in 0..len {
                let ch = MUX_INPUTS[ADC_SEQ[n][pos] as usize].channel as usize;
                if ch < 10 {
                    a.smpr2().modify(|w| w.set_smp(ch, SampleTime::CYCLES15));
                } else {
                    a.smpr1()
                        .modify(|w| w.set_smp(ch - 10, SampleTime::CYCLES15));
                }
                match pos {
                    0..=5 => a.sqr3().modify(|w| w.set_sq(pos, ch as u8)),
                    6..=11 => a.sqr2().modify(|w| w.set_sq(pos - 6, ch as u8)),
                    _ => a.sqr1().modify(|w| w.set_sq(pos - 12, ch as u8)),
                }
            }
            a.sqr1().modify(|w| w.set_l(len as u8 - 1));
            a.cr2().write(|w| {
                w.set_dma(true);
                w.set_dds(Dds::CONTINUOUS);
                w.set_eocs(Eocs::EACH_SEQUENCE);
                w.set_align(Align::RIGHT);
                w.set_cont(false);
                w.set_adon(true);
            });
        }
        lykboard_board::delay_us(5, SYSCLK_HZ); // ADC stabilisation (tSTAB)
    }

    fn init_dma(&self) {
        pac::RCC.ahb1enr().modify(|w| w.set_dma2en(true));
        cortex_m::asm::dsb();
        let dma = pac::DMA2;
        for n in 0..3 {
            let len = ADC_SEQ_LEN[n];
            if len == 0 {
                continue;
            }
            let (stream, chsel) = DMA_MAP[n];
            let st = dma.st(stream);
            st.cr().modify(|w| w.set_en(false));
            while st.cr().read().en() {}
            clear_flags(stream);
            st.par().write_value(adc(n).dr().as_ptr() as u32);
            // SAFETY: DMA_BUF is only written by DMA and read by `scan` after the transfers it waits for.
            st.m0ar().write_value(
                unsafe { addr_of_mut!(DMA_BUF).cast::<[u16; DMA_LEN]>().add(n) } as u32,
            );
            st.ndtr().write(|w| w.set_ndt((len * SCAN_STEPS) as u16));
            st.cr().write(|w| {
                w.set_chsel(chsel);
                w.set_dir(Dir::PERIPHERAL_TO_MEMORY);
                w.set_minc(true);
                w.set_psize(Size::BITS16);
                w.set_msize(Size::BITS16);
                w.set_circ(true);
                w.set_pl(Pl::VERY_HIGH);
            });
            st.cr().modify(|w| w.set_en(true));
        }
    }

    /// Restarts ADCs and DMA after a timeout (overrun or a missed conversion would misalign the buffers).
    #[allow(clippy::needless_pass_by_ref_mut)] // &mut: exclusive use of the ADCs and DMA streams
    pub fn recover(&mut self) {
        crate::diag::DMA_RESTARTS.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
        for n in 0..3 {
            let a = adc(n);
            a.cr2().modify(|w| w.set_adon(false));
            a.sr().write(|w| w.0 = 0);
        }
        self.init_adcs();
        self.init_dma();
    }

    /// Every ADC's DMA stream stands at the start of a scan (no scan half done): a timer-driven scan may start.
    #[cfg(not(feature = "poc"))]
    pub fn aligned(&self) -> bool {
        ADC_SEQ_LEN.iter().enumerate().all(|(n, &len)| {
            len == 0 || pac::DMA2.st(DMA_MAP[n].0).ndtr().read().ndt() == (len * SCAN_STEPS) as u16
        })
    }

    /// Between gated scans (wireless): the ADCs off, the mux selects low (the sensor rail and the muxes are about
    /// to lose their supply and must not be driven).
    #[cfg(feature = "wireless")]
    #[allow(clippy::needless_pass_by_ref_mut)]
    pub fn sleep(&mut self) {
        for n in 0..3 {
            adc(n).cr2().modify(|w| w.set_adon(false));
        }
        gpio(SELECT_PINS[0].port).bsrr().write(|w| {
            for p in &SELECT_PINS {
                w.set_br(p.pin as usize, true);
            }
        });
    }

    /// The ADCs on again (after `sleep`).
    #[cfg(feature = "wireless")]
    pub fn wake(&mut self) {
        self.recover();
    }

    /// Runs one full scan (busy, about `timing::full_scan_ns`) and stores it as a [mux][channel] grid.
    pub fn scan(&mut self, grid: &mut Grid) -> Result<(), ScanTimeout> {
        *grid = grid_from_dma(self.convert()?);
        Ok(())
    }

    /// Runs one full scan and stores the readings by key index, straight from the DMA buffers (the hot path).
    #[inline]
    pub fn scan_keys(&mut self, keys: &mut [u16; NUM_KEYS]) -> Result<(), ScanTimeout> {
        keys_from_dma(self.convert()?, keys);
        Ok(())
    }

    /// One full scan with the readings handed over a mux state at a time: `step(s, read)` is called once for each
    /// select step `s`, as soon as that step's conversions are in the buffers, with `read(key)` the reading of a key
    /// of that step (`steno_common::scan::step_keys_of(s)`; no other key's). The steps before the last are handed
    /// over while the next one converts: the ADCs and their DMA streams run by themselves for about 4 us from
    /// SWSTART, which the plain scan spends polling for the end, so what `step` does in that time (the filter and
    /// depth of the step's keys, `Frontend::step`) is free. The settle time and the conversions are timed as in
    /// [`Self::scan_keys`]: nothing is done between the select write and SWSTART but the wait.
    ///
    /// `Err`: a step timed out; steps already handed over were good readings of a scan that is to be thrown away
    /// (the caller takes them back, `Frontend::undo`).
    ///
    /// In the ITCM with its callback (`memory.x`, `itcm.rs`): the scan's busiest loop does not go through the
    /// instruction cache. UNVERIFIED on hardware.
    #[cfg_attr(not(feature = "poc"), unsafe(link_section = ".itcm.scan"))]
    #[inline(never)]
    #[allow(clippy::needless_pass_by_ref_mut)] // &mut: exclusive use of the ADCs and DMA streams
    pub fn scan_stepped(
        &mut self,
        mut step: impl FnMut(usize, &Readings),
    ) -> Result<(), ScanTimeout> {
        let read = Readings(());
        let sel = gpio(SELECT_PINS[0].port);
        let strobe = gpio(STROBE_PORT);
        if STROBE {
            strobe.bsrr().write(|w| w.set_bs(STROBE_PIN as usize, true));
        }
        let mut result = Ok(());
        // One turn more than there are steps: the last one only hands over the last step. The callback has this one
        // call site, so it is compiled into this function (and with it into the ITCM).
        for s in 0..=SCAN_STEPS {
            if let Some(&select) = self.select_set.get(s) {
                sel.bsrr().write_value(pac::gpio::regs::Bsrr(select));
                cortex_m::asm::delay(SETTLE_CYCLES);
                for (n, &len) in ADC_SEQ_LEN.iter().enumerate() {
                    if len != 0 {
                        adc(n).cr2().modify(|w| w.set_swstart(true));
                    }
                }
            } else {
                // The buffer was written by DMA, which the compiler cannot see: order the reads after the register
                // polls.
                core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
            }
            // the step before this one, while this one converts
            if s != 0 {
                step(s - 1, &read);
            }
            if s < SCAN_STEPS {
                result = wait_step(s);
                if result.is_err() {
                    break;
                }
            }
        }
        for (n, &len) in ADC_SEQ_LEN.iter().enumerate() {
            if len != 0 {
                clear_flags(DMA_MAP[n].0);
            }
        }
        if STROBE {
            strobe.bsrr().write(|w| w.set_br(STROBE_PIN as usize, true));
        }
        result
    }

    /// Steps the mux through its 8 states and converts; returns the filled DMA buffers.
    #[allow(clippy::needless_pass_by_ref_mut)] // &mut: exclusive use of the ADCs and DMA streams
    fn convert(&mut self) -> Result<&DmaBuffers, ScanTimeout> {
        let sel = gpio(SELECT_PINS[0].port);
        let strobe = gpio(STROBE_PORT);
        if STROBE {
            strobe.bsrr().write(|w| w.set_bs(STROBE_PIN as usize, true));
        }
        let mut result = Ok(());
        for (step, &select) in self.select_set.iter().enumerate() {
            sel.bsrr().write_value(pac::gpio::regs::Bsrr(select));
            cortex_m::asm::delay(SETTLE_CYCLES);
            for (n, &len) in ADC_SEQ_LEN.iter().enumerate() {
                if len != 0 {
                    adc(n).cr2().modify(|w| w.set_swstart(true));
                }
            }
            result = wait_step(step);
            if result.is_err() {
                break;
            }
        }
        for (n, &len) in ADC_SEQ_LEN.iter().enumerate() {
            if len != 0 {
                clear_flags(DMA_MAP[n].0);
            }
        }
        if STROBE {
            strobe.bsrr().write(|w| w.set_br(STROBE_PIN as usize, true));
        }
        result?;
        // The buffer was written by DMA, which the compiler cannot see: order the reads after the register polls.
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        // SAFETY: every stream finished its transfers for this scan; nothing writes the buffers until the next
        // SWSTART, which only this scanner issues, and the returned borrow keeps it exclusively borrowed.
        Ok(unsafe { &*addr_of!(DMA_BUF).cast::<DmaBuffers>() })
    }
}

/// Waits until every ADC's DMA stream has moved this step's conversions.
#[cfg_attr(not(feature = "poc"), unsafe(link_section = ".itcm.scan"))]
fn wait_step(step: usize) -> Result<(), ScanTimeout> {
    wait_step_for(step, STEP_TIMEOUT_SPINS)
}

/// [`wait_step`] giving up after `limit` polls of a stream.
#[cfg_attr(not(feature = "poc"), unsafe(link_section = ".itcm.scan"))]
fn wait_step_for(step: usize, limit: u32) -> Result<(), ScanTimeout> {
    let dma = pac::DMA2;
    for (n, &len) in ADC_SEQ_LEN.iter().enumerate() {
        if len == 0 {
            continue;
        }
        let (stream, _) = DMA_MAP[n];
        let total = (len * SCAN_STEPS) as u16;
        let mut spins = 0;
        loop {
            // In circular mode NDTR reloads after the last transfer, so the last step waits for transfer-complete.
            let done = if step + 1 == SCAN_STEPS {
                dma.isr(stream / 4).read().tcif(stream % 4)
            } else {
                dma.st(stream).ndtr().read().ndt() == total - ((step + 1) * len) as u16
            };
            if done {
                break;
            }
            spins += 1;
            if spins > limit {
                return Err(ScanTimeout { adc: n });
            }
        }
    }
    Ok(())
}

/// The five flags of a DMA stream in its half of the clear register (RM0431 DMA_LIFCR / DMA_HIFCR: FEIF, DMEIF, TEIF,
/// HTIF, TCIF; bit 1 of each group is reserved).
const fn stream_flags(stream: usize) -> u32 {
    0x3D << [0, 6, 16, 22][stream % 4]
}

/// Clears a stream's flags: one write.
#[allow(clippy::inline_always)] // a load and a store, compiled into the scans in the ITCM
#[inline(always)]
fn clear_flags(stream: usize) {
    pac::DMA2
        .ifcr(stream / 4)
        .write(|w| w.0 = stream_flags(stream));
}
