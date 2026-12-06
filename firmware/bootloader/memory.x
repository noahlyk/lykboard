/* STM32F723VE, DFU bootloader. Must match common/src/flash_layout.rs (checked by common/tests/flash_layout.rs).
 * Flash: sectors 0-1 (0x0800_0000, 32 KB). The link fails if the bootloader outgrows them.
 * RAM: as the app; the top 16 bytes carry the boot request word across a reset. */
MEMORY
{
  FLASH : ORIGIN = 0x08000000, LENGTH = 32768
  RAM   : ORIGIN = 0x20000000, LENGTH = 262128
}
