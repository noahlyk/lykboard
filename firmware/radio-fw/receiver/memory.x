/* nRF52840: 1 MB flash, 256 KB RAM. The app runs from the ACTIVE partition behind the bootloader (radio_link::layout);
   the last two 4 KB pages are the settings (lykboard_nrf::store), the staging partition sits below them. */
MEMORY
{
  FLASH : ORIGIN = 0x00007000, LENGTH = 0x0007B000
  RAM   : ORIGIN = 0x20000000, LENGTH = 0x00040000
}

/* embassy-boot partitions (radio_link::layout; a test keeps these in step). */
__bootloader_state_start = 0x00006000;
__bootloader_state_end = 0x00007000;
__bootloader_active_start = 0x00007000;
__bootloader_active_end = 0x00082000;
__bootloader_dfu_start = 0x00082000;
__bootloader_dfu_end = 0x000FE000;

/* The image header (meta.x, 16 bytes) sits behind the vector table; cortex-m-rt starts .text there otherwise. */
_stext = ADDR(.vector_table) + SIZEOF(.vector_table) + 16;
