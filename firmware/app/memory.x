/* STM32F723VE, application image. Must match common/src/flash_layout.rs (checked by common/tests/flash_layout.rs).
 * Flash: sectors 4-7 (0x0801_0000, 448 KB); sectors 0-1 hold the bootloader, sectors 2-3 the settings store
 * (calibration, profiles, keymaps; two copies).
 * RAM: DTCM 64 KB at 0x2000_0000 then SRAM1 + SRAM2 192 KB, contiguous; the top 16 bytes carry the boot request
 * word across a reset and are left out here.
 *
 * ITCM: 16 KB at 0x0000_0000, CPU only, zero wait states, no cache in between: the scan's hot code (section .itcm,
 *   loaded in flash after .data and copied there at boot by app/src/itcm.rs before anything calls it). The first
 *   32 bytes are left out so that no code or copy ever works with address 0.
 * - RAM (the DTCM, CPU only, zero wait states): .data and .bss, the hot state. The link fails if they outgrow it.
 * - SRAM (SRAM1 + SRAM2): .dma first (what DMA1 and DMA2 move: the ADC buffer, the brain's SPI and UART buffers;
 *   DMA1 cannot reach the DTCM), then .sram (big buffers used rarely, the settings pages read at boot), then the
 *   stack, from the top down. Both sections are NOLOAD: their statics are `MaybeUninit`, written before use. */
MEMORY
{
  FLASH : ORIGIN = 0x08010000, LENGTH = 458752
  ITCM  : ORIGIN = 0x00000020, LENGTH = 16352
  RAM   : ORIGIN = 0x20000000, LENGTH = 65536
  SRAM  : ORIGIN = 0x20010000, LENGTH = 196592
}

/* The stack at the top of SRAM (cortex-m-rt would put it at the end of RAM, the DTCM). */
_stack_start = ORIGIN(SRAM) + LENGTH(SRAM);

SECTIONS
{
  .dma (NOLOAD) : ALIGN(4)
  {
    __sdma = .;
    *(.dma .dma.*)
    /* padded to the MPU region that keeps it out of the data cache (board/src/cache.rs, DMA_REGION_SIZE) */
    . = ALIGN(4096);
    __edma = .;
  } > SRAM
  .sram (NOLOAD) : ALIGN(4)
  {
    *(.sram .sram.*)
    . = ALIGN(4);
    __esram = .;
  } > SRAM
} INSERT AFTER .uninit;

/* The scan's hot code, run from the ITCM (app/src/itcm.rs copies it from __siitcm at boot and checks the copy).
 * Empty in the one-key image (lykboard-poc), which leaves its scan in flash and copies nothing. What is in it:
 * arm-none-eabi-nm -n -S -C <ELF> | awk '$1 < "00004000"'; lykboard-calib diag prints its size (rest pass lines). */
SECTIONS
{
  .itcm : ALIGN(4)
  {
    __sitcm = .;
    *(.itcm .itcm.*);
    . = ALIGN(4);
    __eitcm = .;
  } > ITCM AT>FLASH
  __siitcm = LOADADDR(.itcm);
} INSERT AFTER .rodata;
/* The ITCM keeps 256 bytes free: the link fails while there is still room to merge another branch's few bytes, and
 * says what to do, instead of at the last byte ("will not fit in region 'ITCM'"). Table and headroom of a built ELF:
 * tools/itcm-budget.sh (it fails under 512 free, as common/tests/flash_layout.rs does for an ELF it finds). */
ASSERT(__eitcm - __sitcm <= LENGTH(ITCM) - 256, "lykboard-app: under 256 bytes free in the ITCM: move what a rest pass does not run out of scan_pass / the engine into #[cold] #[inline(never)] functions (tools/itcm-budget.sh)");
/* After .rodata, not after .data: cortex-m-rt's link.x sets __edata behind whatever is inserted after .data (for
 * more initialised RAM), which here would end .data in the ITCM and leave it uncopied at reset. */
ASSERT(__edata >= __sdata && __edata < ORIGIN(RAM) + LENGTH(RAM), "lykboard-app: .data no longer ends in RAM (see .itcm)");

/* The DMA buffers' MPU region (board/src/cache.rs): 4 KB at the start of SRAM, nothing else in it. */
ASSERT(__sdma == ORIGIN(SRAM), "lykboard-app: .dma must start SRAM (its MPU region's base)");
ASSERT(__edma - __sdma == 4096, "lykboard-app: .dma outgrew its 4 KB MPU region: raise DMA_REGION_SIZE in board/src/cache.rs and here");

/* At least 128 KB of stack between the SRAM statics and the top. The deepest chain measured in the release ELF is
 * about 102 KB (the vendor task's poll frame, 76 KB with the request handler inlined, plus save_pages and
 * Store::save at 13 KB each, or plan_keymap_save at 23 KB); the headroom is 179 KB today. common/tests/flash_layout.rs
 * checks this number against that measurement. */
ASSERT(_stack_start - __esram >= 131072, "lykboard-app: less than 128 KB of stack left in SRAM");

/* The DTCM is for the scan, filter, rapid trigger and keyboard state only (app/src/sram.rs). It holds .data and .bss
 * (DMA buffers and everything big and cold are in SRAM). 90 % of 64 KB is the ceiling: growing past it fails the link
 * rather than quietly crowding the hot state. Report and per-symbol table: tools/dtcm-budget.sh. */
ASSERT(__ebss - ORIGIN(RAM) <= 58982, "lykboard-app: DTCM (.data + .bss) over 90 % of 64 KB: move cold state to .sram");
