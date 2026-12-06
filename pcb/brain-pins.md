# Brain pin map (rev B): STM32F723 ↔ ESP32-S3R8

Source of truth: `tools/generate.py` (`MCU_PINS`, `ESP_PINS`, `FLASH_PINS`); this file is for the firmware. Sources:
ST DS11853 Rev 10, stm32-metapac 21 (`STM32F723VE`: AF numbers, DMA request map), ESP32-S3 Series Datasheet v2.2,
Espressif ESP32-S3 Hardware Design Guidelines (schematic checklist), Winbond W25Q512JV / W25Q256JV (same WSON-8 pinout).

## Link

| Signal | F723 pin | F723 function | Net | ESP32-S3 pin | ESP32-S3 function | J400 pad |
|---|---|---|---|---|---|---|
| SPI chip select | 77 PA15 | SPI3_NSS, AF6 (JTDI pull-up at reset: idles high) | `BRAIN_CS` | 15 GPIO10 | FSPICS0 (IO MUX) | 5 |
| SPI clock | 78 PC10 | SPI3_SCK, AF6 | `BRAIN_SCK` | 17 GPIO12 | FSPICLK | 3 |
| SPI MISO | 79 PC11 | SPI3_MISO, AF6 | `BRAIN_MISO` | 18 GPIO13 | FSPIQ | 2 |
| SPI MOSI | 80 PC12 | SPI3_MOSI, AF6 | `BRAIN_MOSI` | 16 GPIO11 | FSPID | 4 |
| Brain → F723 data ready | 59 PD12 | input, EXTI12 (vector `EXTI15_10`) | `BRAIN_IRQ` | 14 GPIO9 | output | 6 |
| F723 → brain | 60 PD13 | output | `HOST_IRQ` | 19 GPIO14 | input | 1 |
| Brain enable | 61 PD14 | output, push-pull (high = run) | `BRAIN_EN` | 4 CHIP_PU | R400 100 k to GND | 8 |
| Brain boot strap | 62 PD15 | output, open-drain (firmware; R402 pulls up) | `BRAIN_BOOT` | 5 GPIO0 | R402 10 k to +3V3B | 7 |
| F723 TX → brain RX | 86 PD5 | USART2_TX, AF7 | `BRAIN_RXD` | 50 U0RXD (GPIO44) | UART0 (ROM loader) | 9 |
| Brain TX → F723 RX | 87 PD6 | USART2_RX, AF7 | `BRAIN_TXD` | 49 U0TXD (GPIO43) | UART0 (ROM loader) | 10 |

- **Firmware matches this map** (`firmware/board/src/brain_link.rs`, `tests/test_brain_pins.py` cross-checks it with
  this file and the netlist): SPI3 PC10/PC11/PC12 + PA15, IRQs PD12 / PD13, EN PD14, GPIO0 PD15 open-drain, UART
  **USART2 PD5 / PD6** (AF7, pins 86 / 87; the earlier USART3 PB10 / PB11 sat on the MCU's north edge among the ADC and
  mux-select lines).
- **SPI3** on APB1 (54 MHz at 216 MHz SYSCLK): prescaler 2 = **27 MHz** SCK maximum. F723 is master, brain is GP-SPI2
  slave on its IO MUX pins (no GPIO matrix in the path). Routing: about 50 to 65 mm including the J400 pad row, 0.15 to
  0.2 mm tracks over the In1 GND plane, no series resistors; check edges on board 1.
- **DMA (F723)**: SPI3_RX **DMA1 stream 0 channel 0**, SPI3_TX **DMA1 stream 7 channel 0**; USART2_RX DMA1 stream 5
  channel 4, USART2_TX DMA1 stream 6 channel 4. No conflict: the ADCs use DMA2 streams 4 (ADC1), 2 (ADC2), 0 (ADC3)
  (`firmware/app/src/scan.rs` `DMA_MAP`), USB HS has its own DMA. Not usable: SPI1 (RX only on DMA2 stream 0 or 2),
  SPI3_TX on DMA1 stream 5 (USART2_RX).
- **EXTI**: `BRAIN_IRQ` on EXTI line 12 (PD12, SYSCFG_EXTICR4 EXTI12 = port D), shared vector `EXTI15_10`; no other
  EXTI 10-15 line is used today.
- **F723 pins now in use**: 59-62, 77-80, 86-87. `park_unused()` (`firmware/board/src/pins.rs`) parks them like every
  free pin; the app's `brain` feature then configures them (`firmware/board/src/brain_link.rs`). Without `brain` they
  stay parked and R400 holds EN low: the brain stays off.

## Reset, boot and recovery (F723 side)

| Want | Sequence |
|---|---|
| Brain off (default) | `BRAIN_EN` low or floating (R400 holds CHIP_PU low; the F723 in reset, ROM DFU or the bootloader never starts the brain: no brain current before USB enumeration) |
| Normal boot | `BRAIN_BOOT` high or released (R402), then `BRAIN_EN` high. Rails are up long before (tSTBL ≥ 50 µs) |
| ROM download (UART0) | `BRAIN_EN` low ≥ 50 µs (tRST), `BRAIN_BOOT` low, `BRAIN_EN` high, keep `BRAIN_BOOT` low ≥ 3 ms (tH), release; then the ESP ROM loader protocol on USART2 (115200 8N1 auto-baud) |
| Reset | `BRAIN_EN` low ≥ 50 µs, then high |

CHIP_PU is driven straight by PD14 (no RC: the F723 sets the timing, and R400 keeps it from floating, as the HW guide
requires). Keep the GPIO speed low on PD14.

## Brain straps and fixed pins

| ESP32-S3 pin | Net / part | Why |
|---|---|---|
| 51 GPIO45 | R403 10 k to GND | VDD_SPI = 3.3 V (datasheet Table 3-4): the R8's octal PSRAM and the W25Q512JV are 3.3 V parts |
| 52 GPIO46 | NC (internal pull-down) | 0 with GPIO0 = 0 → joint download boot (Table 3-3) |
| 8 GPIO3 | NC | JTAG source strap, only read with an eFuse set |
| 28 SPICS1, 38-42 GPIO33-37 | NC | used inside the package by the octal PSRAM |
| 1 LNA_IN | NC | radio unused; "the RF pin can be left floating" if the RF stack is never initialised (HW guide RF note) |
| 25 / 26 GPIO19 / 20 | `BRAIN_USB_DM` / `BRAIN_USB_DP`, test pads only | USB Serial/JTAG for bring-up with a cut cable |
| 53 / 54 XTAL_N / XTAL_P | Y400 40 MHz ±10 ppm, C430 / C431 22 pF | the ESP32-S3 firmware supports only 40 MHz |

## QSPI flash U401 (W25Q512JVEIQ, 64 MB, 3.3 V)

| ESP32-S3 pin | Net | Flash pin |
|---|---|---|
| 32 SPICS0 | `QSPI_CS` | 1 /CS |
| 34 SPIQ | `QSPI_IO1` | 2 DO (IO1) |
| 31 SPIWP | `QSPI_IO2` | 3 /WP (IO2) |
| 35 SPID | `QSPI_IO0` | 5 DI (IO0) |
| 33 SPICLK | `QSPI_CLK` | 6 CLK |
| 30 SPIHD | `QSPI_IO3` | 7 /HOLD (IO3) |
| 29 VDD_SPI | `BRAIN_VSPI` (C404 100 nF + C403 1 µF at pin 29, C410 100 nF 1.1 mm from flash pin 8) | 8 VCC |

64 MB because the lexicon (37.7 MB flat) + packed dictionary (8.0 MB) + A/B app images do not fit 32 MB. **Over 16 MB
the flash needs 4-byte addressing** (the ESP32-S3 supports it; the MMU maps the flash into the address space in windows,
not all 64 MB at once: ARCHITECTURE 5.5 check #3). Same footprint and pinout as the W25Q256JV (fallback, 32 MB).

## Power

`+3V3B` from its own LDO U402 (AP2114H-3.3, VBUS in). The F723 and its VDDA stay on U301 / +3V3 / +3V3A (DS11853:
VDD and VDDA from the same source). The two 3.3 V rails come up together from VBUS; the link pins are only driven after
the F723 firmware starts, which is milliseconds after both rails are up.

## Test access (bottom side)

- **J400** (not fitted, pads only): a column of 10 SMD pads, 1.2 mm pitch, west of the ESP32-S3, that every link net
  passes through (pad order in the table above, pad 1 north). De-risk path: leave U400 (and U401, U402) unfitted and
  wire an ESP32-S3 dev board to J400 plus a GND pad (TP4, TP5 or TP12).
- **TP17 / TP18**: `BRAIN_USB_DM` / `BRAIN_USB_DP` (GPIO19 / 20, USB Serial/JTAG) south-east of the ESP.
- **+3V3B**: probe C421 (LDO output cap).
