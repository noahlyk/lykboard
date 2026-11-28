//! Clock tree for the STM32F723 with the board's crystal (HSE from the key table, 25 MHz).
//!
//! PLL: HSE / M = 1 MHz VCO input, x N = 432 MHz VCO, / P = 216 MHz SYSCLK, / Q = 48 MHz. AHB 216 MHz, APB1 54 MHz,
//! APB2 108 MHz, ADC clock APB2 / 4 = 27 MHz. Limits from DS11853 (as read for pcb/BUILD-REPORT.md: ADC max 36 MHz
//! at VDDA >= 2.4 V, Table 67) and the RCC chapter of RM0431 (VCO input 1-2 MHz, VCO 100-432 MHz, SYSCLK 216 MHz,
//! APB1 54 MHz, APB2 108 MHz: from memory of RM0431, not re-read for this file; the const checks below encode them).
//! The app's `embassy_stm32` RCC configuration is built from these numbers.

use crate::keytable::HSE_HZ;

pub const PLL_M: u32 = HSE_HZ / 1_000_000;
pub const PLL_N: u32 = 432;
pub const PLL_P: u32 = 2;
pub const PLL_Q: u32 = 9;
pub const AHB_DIV: u32 = 1;
pub const APB1_DIV: u32 = 4;
pub const APB2_DIV: u32 = 2;
/// ADC prescaler from PCLK2 (ADC_CCR.ADCPRE).
pub const ADC_DIV: u32 = 4;

pub const VCO_IN_HZ: u32 = HSE_HZ / PLL_M;
pub const VCO_HZ: u32 = VCO_IN_HZ * PLL_N;
pub const SYSCLK_HZ: u32 = VCO_HZ / PLL_P;
pub const PLL48_HZ: u32 = VCO_HZ / PLL_Q;
pub const HCLK_HZ: u32 = SYSCLK_HZ / AHB_DIV;
pub const PCLK1_HZ: u32 = HCLK_HZ / APB1_DIV;
pub const PCLK2_HZ: u32 = HCLK_HZ / APB2_DIV;
pub const ADC_HZ: u32 = PCLK2_HZ / ADC_DIV;

/// USB HS PHY controller PLL selection (USB_HS_PHYC_PLL bits 3:1) for an HSE frequency.
///
/// Values from ST's
/// `stm32f7xx_ll_usb.c` `USB_HS_PHYCInit` (fetched from STMicroelectronics/stm32f7xx-hal-driver); the PHY only
/// accepts these six input clocks (DS11853 Table 48, per pcb/BUILD-REPORT.md).
pub const fn usb_phyc_pllsel(hse_hz: u32) -> Option<u32> {
    match hse_hz {
        12_000_000 => Some(0),
        12_500_000 => Some(2),
        16_000_000 => Some(3),
        24_000_000 => Some(4),
        25_000_000 => Some(5),
        32_000_000 => Some(7),
        _ => None,
    }
}

const _: () = {
    assert!(
        HSE_HZ.is_multiple_of(1_000_000),
        "HSE must be a whole number of MHz for PLL_M = HSE / 1 MHz"
    );
    assert!(VCO_IN_HZ >= 1_000_000 && VCO_IN_HZ <= 2_000_000);
    assert!(VCO_HZ >= 100_000_000 && VCO_HZ <= 432_000_000);
    assert!(SYSCLK_HZ <= 216_000_000);
    assert!(PLL48_HZ == 48_000_000);
    assert!(PCLK1_HZ <= 54_000_000);
    assert!(PCLK2_HZ <= 108_000_000);
    assert!(ADC_HZ <= 36_000_000);
    assert!(
        usb_phyc_pllsel(HSE_HZ).is_some(),
        "HSE frequency not supported by the USB HS PHY"
    );
};
