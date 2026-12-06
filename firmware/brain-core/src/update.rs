//! Writing an image or a partition from link chunks (ARCHITECTURE.md 5.4): the host streams it through the F723,
//! the brain erases the target as it goes, writes the pieces in order, checks the CRC of the whole at commit and
//! only then makes it live (an image: the next boot slot; the dictionary or lexicon: reopened). A write cut off
//! half way leaves the old data in use, and the next begin starts over.

use steno_protocol::link::{Part, ack};

/// The flash under a partition, as the brain's glue gives it (offsets within the partition).
pub trait Flash {
    /// Erase granularity (4096 on the ESP32-S3's SPI flash).
    const SECTOR: u32;
    fn capacity(&self, part: Part) -> u32;
    fn erase(&mut self, part: Part, offset: u32) -> Result<(), ()>;
    fn write(&mut self, part: Part, offset: u32, data: &[u8]) -> Result<(), ()>;
    /// Read back for the CRC at commit.
    fn read(&self, part: Part, offset: u32, out: &mut [u8]) -> Result<(), ()>;
    /// Make a checked partition live: an image becomes the next boot slot, data is reopened.
    fn activate(&mut self, part: Part, version: u32) -> Result<(), ()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Job {
    part: Part,
    size: u32,
    crc: u32,
    version: u32,
    written: u32,
    erased: u32,
}

/// One partition write at a time.
#[derive(Default)]
pub struct Updater {
    job: Option<Job>,
}

impl Updater {
    pub const fn new() -> Self {
        Self { job: None }
    }

    /// Whether a write is in progress (the brain reports `Updating`).
    pub const fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn begin<F: Flash>(
        &mut self,
        flash: &F,
        part: Part,
        size: u32,
        crc: u32,
        version: u32,
    ) -> u8 {
        if size > flash.capacity(part) {
            self.job = None;
            return ack::TOO_BIG;
        }
        self.job = Some(Job {
            part,
            size,
            crc,
            version,
            written: 0,
            erased: 0,
        });
        ack::OK
    }

    pub fn chunk<F: Flash>(&mut self, flash: &mut F, part: Part, offset: u32, data: &[u8]) -> u8 {
        let Some(job) = self.job.as_mut() else {
            return ack::OUT_OF_ORDER;
        };
        if job.part != part || offset != job.written || offset + data.len() as u32 > job.size {
            return ack::OUT_OF_ORDER;
        }
        let end = offset + data.len() as u32;
        while job.erased < end {
            if flash.erase(part, job.erased).is_err() {
                return ack::FLASH_ERROR;
            }
            job.erased += F::SECTOR;
        }
        if flash.write(part, offset, data).is_err() {
            return ack::FLASH_ERROR;
        }
        job.written = end;
        ack::OK
    }

    pub fn commit<F: Flash>(&mut self, flash: &mut F, part: Part) -> u8 {
        let Some(job) = self.job.take() else {
            return ack::OUT_OF_ORDER;
        };
        if job.part != part || job.written != job.size {
            return ack::OUT_OF_ORDER;
        }
        let mut crc = steno_protocol::crc::Crc32::new();
        let mut buf = [0u8; 256];
        let mut at = 0;
        while at < job.size {
            let n = (job.size - at).min(buf.len() as u32) as usize;
            if flash.read(part, at, &mut buf[..n]).is_err() {
                return ack::FLASH_ERROR;
            }
            crc.update(&buf[..n]);
            at += n as u32;
        }
        if crc.finish() != job.crc {
            return ack::BAD_CRC;
        }
        if flash.activate(part, job.version).is_err() {
            return ack::REJECTED;
        }
        ack::OK
    }

    pub fn abort(&mut self, part: Part) -> u8 {
        if self.job.is_some_and(|j| j.part == part) {
            self.job = None;
        }
        ack::OK
    }
}
