/* STM32F723VE, application image. Must match common/src/flash_layout.rs (checked by common/tests/flash_layout.rs).
 * Flash: sectors 4-7 (0x0801_0000, 448 KB); sectors 0-2 hold the bootloader, sector 3 the calibration page.
 * RAM: DTCM 64 KB + SRAM1/SRAM2 192 KB, contiguous from 0x2000_0000; the top 16 bytes carry the boot request word
 * across a reset and are left out here. */
MEMORY
{
  FLASH : ORIGIN = 0x08010000, LENGTH = 458752
  RAM   : ORIGIN = 0x20000000, LENGTH = 262128
}
