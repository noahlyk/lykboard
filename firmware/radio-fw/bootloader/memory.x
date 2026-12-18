/* nRF52840 bootloader: the first 48 KB of the 1 MB flash (radio_link::layout). */
MEMORY
{
  FLASH : ORIGIN = 0x00000000, LENGTH = 0x0000C000
  RAM   : ORIGIN = 0x20000000, LENGTH = 0x00040000
}

/* embassy-boot partitions (radio_link::layout; a test keeps these in step). */
__bootloader_state_start = 0x0000C000;
__bootloader_state_end = 0x0000D000;
__bootloader_active_start = 0x0000D000;
__bootloader_active_end = 0x00085000;
__bootloader_dfu_start = 0x00085000;
__bootloader_dfu_end = 0x000FE000;
