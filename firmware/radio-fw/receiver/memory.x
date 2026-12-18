/* nRF52840: 1 MB flash, 256 KB RAM. The app runs from the ACTIVE partition behind the bootloader (radio_link::layout);
   the last two 4 KB pages are the settings (lykboard_nrf::store), the staging partition sits below them. */
MEMORY
{
  FLASH : ORIGIN = 0x0000D000, LENGTH = 0x00078000
  RAM   : ORIGIN = 0x20000000, LENGTH = 0x00040000
}

/* embassy-boot partitions (radio_link::layout; a test keeps these in step). */
__bootloader_state_start = 0x0000C000;
__bootloader_state_end = 0x0000D000;
__bootloader_active_start = 0x0000D000;
__bootloader_active_end = 0x00085000;
__bootloader_dfu_start = 0x00085000;
__bootloader_dfu_end = 0x000FE000;
