/* nRF52840: 1 MB flash, 256 KB RAM. The last two 4 KB pages are the settings (lykboard_nrf::store). */
MEMORY
{
  FLASH : ORIGIN = 0x00000000, LENGTH = 1024K - 8K
  RAM   : ORIGIN = 0x20000000, LENGTH = 256K
}
