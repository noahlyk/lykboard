/* The image header (radio_link::image::ImageMeta) sits right behind the vector table, where the updater and the
   bootloader look for it (within the first 2 KB). */
SECTIONS
{
  .lykmeta : ALIGN(4)
  {
    KEEP(*(.lykmeta))
  } > FLASH
} INSERT AFTER .vector_table;

