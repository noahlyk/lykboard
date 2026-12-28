//! A full push erases 64 KB blocks where the image covers a whole block, sectors for the rest
//! (`update::Flash::BLOCK`, `docs/board-sync.md` "Full pushes faster").

#![allow(clippy::cast_possible_truncation)]

use steno_brain_core::update::{Flash, Updater};
use steno_protocol::link::{Part, ack};

struct Mem {
    data: Vec<u8>,
    blocks: Vec<u32>,
    sectors: Vec<u32>,
}

impl Flash for Mem {
    const SECTOR: u32 = 4096;
    const BLOCK: u32 = 0x1_0000;
    fn capacity(&self, _: Part) -> u32 {
        self.data.len() as u32
    }
    fn erase(&mut self, _: Part, offset: u32) -> Result<(), ()> {
        self.sectors.push(offset);
        self.data[offset as usize..(offset + Self::SECTOR) as usize].fill(0xFF);
        Ok(())
    }
    fn erase_block(&mut self, _: Part, offset: u32) -> Result<(), ()> {
        assert_eq!(offset % Self::BLOCK, 0);
        self.blocks.push(offset);
        self.data[offset as usize..(offset + Self::BLOCK) as usize].fill(0xFF);
        Ok(())
    }
    fn write(&mut self, _: Part, offset: u32, data: &[u8]) -> Result<(), ()> {
        for (i, &b) in data.iter().enumerate() {
            // Only erased flash is programmed
            assert_eq!(self.data[offset as usize + i], 0xFF);
            self.data[offset as usize + i] = b;
        }
        Ok(())
    }
    fn read(&self, _: Part, offset: u32, out: &mut [u8]) -> Result<(), ()> {
        out.copy_from_slice(&self.data[offset as usize..offset as usize + out.len()]);
        Ok(())
    }
    fn activate(&mut self, _: Part, _: u32) -> Result<(), ()> {
        Ok(())
    }
}

#[test]
fn whole_blocks_are_erased_as_blocks_and_the_tail_by_sectors() {
    let image: Vec<u8> = (0..300_000u32).map(|i| (i * 7 + i / 255) as u8).collect();
    let mut m = Mem {
        data: vec![0; 1 << 20],
        blocks: Vec::new(),
        sectors: Vec::new(),
    };
    let mut u = Updater::new();
    let crc = steno_protocol::crc::crc32(&image);
    assert_eq!(u.begin(&m, Part::Dict, image.len() as u32, crc, 1), ack::OK);
    let mut at = 0;
    for c in image.chunks(224) {
        assert_eq!(u.chunk(&mut m, Part::Dict, at, c), ack::OK);
        at += c.len() as u32;
    }
    assert_eq!(u.commit(&mut m, Part::Dict), ack::OK);
    assert_eq!(&m.data[..image.len()], &image[..]);
    // 300,000 bytes: 4 whole blocks (262,144), then 10 sectors for the 37,856 after them
    assert_eq!(m.blocks, vec![0, 0x1_0000, 0x2_0000, 0x3_0000]);
    assert_eq!(m.sectors.len(), 10);
    assert_eq!(m.sectors[0], 0x4_0000);
}
