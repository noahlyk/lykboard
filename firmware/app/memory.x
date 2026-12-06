/* STM32F723VE, application image. Must match common/src/flash_layout.rs (checked by common/tests/flash_layout.rs).
 * Flash: sectors 4-7 (0x0801_0000, 448 KB); sectors 0-1 hold the bootloader, sectors 2-3 the settings store
 * (calibration, profiles, keymaps; two copies).
 * RAM: DTCM 64 KB + SRAM1/SRAM2 192 KB, contiguous from 0x2000_0000; the top 16 bytes carry the boot request word
 * across a reset and are left out here. */
MEMORY
{
  FLASH : ORIGIN = 0x08010000, LENGTH = 458752
  RAM   : ORIGIN = 0x20000000, LENGTH = 262128
  /* SRAM1 (176 KB from 0x2001_0000, RM0431 memory map). Overlaps RAM on purpose: only .dma goes here, which the
   * ADC DMA buffer needs outside the CPU-only DTCM (0x2000_0000-0x2000_FFFF). */
  SRAM1 : ORIGIN = 0x20010000, LENGTH = 180224
}

SECTIONS
{
  .dma (NOLOAD) : ALIGN(4)
  {
    *(.dma .dma.*)
    . = ALIGN(4);
  } > SRAM1
} INSERT AFTER .bss;
