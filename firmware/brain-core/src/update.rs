//! Writing an image or a partition from link chunks (ARCHITECTURE.md 5.4): the host streams it through the F723,
//! the brain erases the target as it goes, writes the pieces in order, checks the CRC of the whole at commit and
//! only then makes it live (an image: the next boot slot; the dictionary or lexicon: reopened). A write cut off
//! half way leaves the old data in use, and the next begin starts over.
//!
//! One job at a time, and a job never outlives what it needs: a chunk that fails (flash error, out of order)
//! drops it, so does a begin that does not fit, an abort, a new hello from the F723 ([`Updater::reset`]) and a link
//! that went silent (the session's `service`). Otherwise the brain would stay "updating" for good.
//!
//! The commit's CRC pass reads up to the whole 37.7 MB partition. [`Updater::commit_begin`] starts it and
//! [`Updater::verify_step`] does a bounded piece of it per call, so the brain's loop keeps clocking the link between
//! pieces ([`Updater::commit`] runs it to the end, for tests and tools).

use steno_protocol::crc::Crc32;
use steno_protocol::link::{Part, ack};

/// The flash under a partition, as the brain's glue gives it (offsets within the partition).
pub trait Flash {
    /// Erase granularity (4096 on the ESP32-S3's SPI flash).
    const SECTOR: u32;
    /// A bigger erase unit ([`Flash::erase_block`]): 64 KB on the brain (one block erase takes about 150 ms where 16
    /// sector erases take about 720 ms). The sector when there is none.
    const BLOCK: u32 = Self::SECTOR;
    fn capacity(&self, part: Part) -> u32;
    /// Whether this firmware can write `part` (the lexicon lies above 16 MB: 4-byte flash commands).
    fn writable(&self, _part: Part) -> bool {
        true
    }
    fn erase(&mut self, part: Part, offset: u32) -> Result<(), ()>;
    /// Erase the [`Flash::BLOCK`] at `offset` (block aligned). By default, sector by sector.
    fn erase_block(&mut self, part: Part, offset: u32) -> Result<(), ()> {
        let mut at = offset;
        while at < offset + Self::BLOCK {
            self.erase(part, at)?;
            at += Self::SECTOR;
        }
        Ok(())
    }
    fn write(&mut self, part: Part, offset: u32, data: &[u8]) -> Result<(), ()>;
    /// Read back for the CRC at commit.
    fn read(&self, part: Part, offset: u32, out: &mut [u8]) -> Result<(), ()>;
    /// Make a checked partition live: an image becomes the next boot slot, data is reopened.
    fn activate(&mut self, part: Part, version: u32) -> Result<(), ()>;
    /// The dictionary overlay's region (`crate::overlay`), offsets within it: its length (0: none) ...
    fn overlay_len(&self) -> u32 {
        0
    }
    /// ... reads ...
    fn overlay_read(&self, _offset: u32, _out: &mut [u8]) -> Result<(), ()> {
        Err(())
    }
    /// ... programs (4-aligned, a multiple of 4 bytes) ...
    fn overlay_write(&mut self, _offset: u32, _data: &[u8]) -> Result<(), ()> {
        Err(())
    }
    /// ... and sector erases.
    fn overlay_erase(&mut self, _offset: u32) -> Result<(), ()> {
        Err(())
    }
}

#[derive(Clone, Copy, Debug)]
struct Job {
    part: Part,
    size: u32,
    crc: u32,
    version: u32,
    written: u32,
    erased: u32,
    /// The commit's CRC pass, once it has begun: bytes checked so far and the running CRC
    verify: Option<(u32, Crc32)>,
}

/// What a [`Updater::verify_step`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verify {
    /// No commit is being checked.
    Idle,
    /// More to read: call again.
    Working,
    /// Done: the ack code for the commit (the job is over).
    Done(u8),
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

    /// The partition being written, if any.
    pub fn part(&self) -> Option<Part> {
        self.job.map(|j| j.part)
    }

    /// Whether a commit's CRC pass is running.
    pub fn verifying(&self) -> bool {
        self.job.is_some_and(|j| j.verify.is_some())
    }

    /// Drop whatever is in progress (a new hello, a silent link, an abort).
    pub const fn reset(&mut self) {
        self.job = None;
    }

    pub fn begin<F: Flash>(
        &mut self,
        flash: &F,
        part: Part,
        size: u32,
        crc: u32,
        version: u32,
    ) -> u8 {
        self.job = None;
        if !flash.writable(part) {
            return ack::UNSUPPORTED;
        }
        if size > flash.capacity(part) {
            return ack::TOO_BIG;
        }
        self.job = Some(Job {
            part,
            size,
            crc,
            version,
            written: 0,
            erased: 0,
            verify: None,
        });
        ack::OK
    }

    /// One piece. Any failure ends the job (the F723 gives up on a step that is not acknowledged OK, so a half
    /// written job would only keep the brain busy).
    pub fn chunk<F: Flash>(&mut self, flash: &mut F, part: Part, offset: u32, data: &[u8]) -> u8 {
        let code = self.write_chunk(flash, part, offset, data);
        if code != ack::OK {
            self.job = None;
        }
        code
    }

    fn write_chunk<F: Flash>(&mut self, flash: &mut F, part: Part, offset: u32, data: &[u8]) -> u8 {
        let Some(job) = self.job.as_mut() else {
            return ack::OUT_OF_ORDER;
        };
        if job.part != part
            || job.verify.is_some()
            || offset != job.written
            || u64::from(offset) + data.len() as u64 > u64::from(job.size)
        {
            return ack::OUT_OF_ORDER;
        }
        let end = offset + data.len() as u32;
        while job.erased < end {
            // A whole block where the image covers all of it (one erase instead of 16), else a sector
            let block = F::BLOCK > F::SECTOR
                && job.erased.is_multiple_of(F::BLOCK)
                && u64::from(job.erased) + u64::from(F::BLOCK) <= u64::from(job.size);
            let (done, step) = if block {
                (flash.erase_block(part, job.erased), F::BLOCK)
            } else {
                (flash.erase(part, job.erased), F::SECTOR)
            };
            if done.is_err() {
                return ack::FLASH_ERROR;
            }
            job.erased += step;
        }
        if flash.write(part, offset, data).is_err() {
            return ack::FLASH_ERROR;
        }
        job.written = end;
        ack::OK
    }

    /// Start checking the written partition. `Some(code)`: refused or empty, the job is over; `None`: the CRC pass
    /// is running, feed it with [`Self::verify_step`].
    pub fn commit_begin(&mut self, part: Part) -> Option<u8> {
        let Some(job) = self.job.as_mut() else {
            return Some(ack::OUT_OF_ORDER);
        };
        if job.part != part || job.written != job.size || job.verify.is_some() {
            // Not a commit this job can take: the job ends with it
            self.job = None;
            return Some(ack::OUT_OF_ORDER);
        }
        job.verify = Some((0, Crc32::new()));
        None
    }

    /// Read up to `max_bytes` more for the CRC; at the end, check it and make the partition live.
    pub fn verify_step<F: Flash>(&mut self, flash: &mut F, max_bytes: u32) -> Verify {
        let Some(mut job) = self.job else {
            return Verify::Idle;
        };
        let Some((mut at, mut crc)) = job.verify else {
            return Verify::Idle;
        };
        let mut buf = [0u8; 256];
        let stop = job.size.min(at.saturating_add(max_bytes));
        while at < stop {
            let n = (stop - at).min(buf.len() as u32) as usize;
            if flash.read(job.part, at, &mut buf[..n]).is_err() {
                self.job = None;
                return Verify::Done(ack::FLASH_ERROR);
            }
            crc.update(&buf[..n]);
            at += n as u32;
        }
        if at < job.size {
            job.verify = Some((at, crc));
            self.job = Some(job);
            return Verify::Working;
        }
        self.job = None;
        if crc.finish() != job.crc {
            return Verify::Done(ack::BAD_CRC);
        }
        if flash.activate(job.part, job.version).is_err() {
            return Verify::Done(ack::REJECTED);
        }
        Verify::Done(ack::OK)
    }

    /// Commit and check in one go (the whole CRC pass before it returns).
    pub fn commit<F: Flash>(&mut self, flash: &mut F, part: Part) -> u8 {
        if let Some(code) = self.commit_begin(part) {
            return code;
        }
        loop {
            match self.verify_step(flash, u32::MAX) {
                Verify::Working => {}
                Verify::Done(code) => return code,
                Verify::Idle => return ack::OUT_OF_ORDER,
            }
        }
    }

    /// Drop the write in progress.
    pub const fn abort(&mut self, _part: Part) -> u8 {
        self.job = None;
        ack::OK
    }
}
