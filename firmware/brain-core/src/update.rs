//! Writing an image or a partition from link chunks (ARCHITECTURE.md 5.4): the host streams it through the F723,
//! the brain erases the target as it goes, writes the pieces in order, checks the CRC of the whole at commit and
//! only then makes it live (an image: the next boot slot; the dictionary or lexicon: reopened). A write cut off
//! half way leaves the old data in use (an image) or no data at all (the dictionary and lexicon are erased in place:
//! their first 4 bytes, the magic, are held back and programmed last, so a cut push opens as nothing, never as a
//! half image), and the next begin starts over. The lexicon has two banks (`crate::partitions::Home`): a push that
//! fits one goes to the bank not in use ([`Flash::prepare`]), so a cut one leaves the old lexicon whole and in use.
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
    /// An update of `size` bytes of `part` begins: where it goes is decided now (the lexicon: the bank not in use
    /// when it fits one, `crate::partitions::Home`); [`Flash::capacity`] and the offsets are of that place.
    fn prepare(&self, _part: Part, _size: u32) {}
    /// Whether the update of `part` in progress writes over what the brain is reading (the dictionary, a lexicon
    /// too long for a bank): what was there is gone from its first erase on. False: the old stays whole and in
    /// use until the new one is checked and the brain restarts into it.
    fn in_place(&self, _part: Part) -> bool {
        true
    }
    /// The written partition is checked and its magic comes next: whatever marks it the newest (a lexicon bank's
    /// generation) is written now.
    fn seal(&mut self, _part: Part) -> Result<(), ()> {
        Ok(())
    }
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
    /// The first 4 bytes of a dictionary or lexicon, held back (never written until the commit): without its magic
    /// the partition opens as nothing, so a write cut half way is never taken for a dictionary
    magic: [u8; 4],
}

/// Whether the updater holds back the first 4 bytes (the magic: `SDCT`, `LYKF`) of `part` until the commit.
pub const fn held_magic(part: Part) -> bool {
    matches!(part, Part::Dict | Part::Lexicon)
}

/// Program the held-back magic into its still erased bytes (the last write of a push) and read it back.
fn program_magic<F: Flash>(flash: &mut F, job: &Job) -> bool {
    let n = job.size.min(4) as usize;
    let mut back = [0u8; 4];
    flash.write(job.part, 0, &job.magic[..n]).is_ok()
        && flash.read(job.part, 0, &mut back[..n]).is_ok()
        && back[..n] == job.magic[..n]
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
        flash.prepare(part, size);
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
            magic: [0xFF; 4],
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
        // The magic stays out of the flash (left erased) until the commit has checked the whole
        let (offset, data) = if held_magic(part) && offset < 4 {
            let n = (4 - offset as usize).min(data.len());
            job.magic[offset as usize..offset as usize + n].copy_from_slice(&data[..n]);
            (offset + n as u32, &data[n..])
        } else {
            (offset, data)
        };
        if !data.is_empty() && flash.write(part, offset, data).is_err() {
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
            if held_magic(job.part) {
                // The magic is not in the flash yet: the CRC covers the image as it will be
                for (i, b) in buf[..n].iter_mut().enumerate() {
                    if let Some(m) = job.magic.get(at as usize + i) {
                        *b = *m;
                    }
                }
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
        if held_magic(job.part) && (flash.seal(job.part).is_err() || !program_magic(flash, &job)) {
            return Verify::Done(ack::FLASH_ERROR);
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

    /// Drop the write of `part` in progress. Another partition's is not this abort's to end (a tool tidying up
    /// after its own failed update while another's runs).
    pub fn abort(&mut self, part: Part) -> u8 {
        if self.job.is_some_and(|j| j.part == part) {
            self.job = None;
        }
        ack::OK
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;

    const N: usize = 3 * 65_536 + 1000;

    /// NOR semantics: erase to 0xFF, programming only clears bits.
    struct Nor {
        mem: Vec<u8>,
    }

    impl Flash for Nor {
        const SECTOR: u32 = 4096;
        const BLOCK: u32 = 65_536;
        fn capacity(&self, _: Part) -> u32 {
            self.mem.len() as u32
        }
        fn erase(&mut self, _: Part, o: u32) -> Result<(), ()> {
            self.mem[o as usize..(o + 4096) as usize].fill(0xFF);
            Ok(())
        }
        fn write(&mut self, _: Part, o: u32, d: &[u8]) -> Result<(), ()> {
            for (i, b) in d.iter().enumerate() {
                self.mem[o as usize + i] &= b;
            }
            Ok(())
        }
        fn read(&self, _: Part, o: u32, out: &mut [u8]) -> Result<(), ()> {
            out.copy_from_slice(&self.mem[o as usize..o as usize + out.len()]);
            Ok(())
        }
        fn activate(&mut self, _: Part, _: u32) -> Result<(), ()> {
            Ok(())
        }
    }

    /// What the brain does at boot: no magic, no dictionary.
    fn opens(f: &Nor, magic: [u8; 4]) -> bool {
        f.mem[..4] == magic
    }

    fn image(magic: [u8; 4], seed: u8) -> Vec<u8> {
        let mut v: Vec<u8> = (0..N).map(|i| (i as u8).wrapping_mul(7) ^ seed).collect();
        v[..4].copy_from_slice(&magic);
        v
    }

    fn padded(mut v: Vec<u8>) -> Vec<u8> {
        v.resize(4 * 65_536, 0xFF);
        v
    }

    fn crc(d: &[u8]) -> u32 {
        steno_protocol::crc::crc32(d)
    }

    /// Push `img` in `chunk`-byte pieces, stopping after `stop_at` bytes (None: all, then commit).
    fn push(
        f: &mut Nor,
        part: Part,
        img: &[u8],
        chunk: usize,
        stop_at: Option<usize>,
    ) -> Option<u8> {
        let mut u = Updater::new();
        assert_eq!(u.begin(f, part, img.len() as u32, crc(img), 1), ack::OK);
        let mut at = 0;
        while at < img.len() {
            if stop_at.is_some_and(|s| at >= s) {
                return None; // cut: the updater is dropped, the power is gone
            }
            let end = (at + chunk).min(img.len());
            assert_eq!(u.chunk(f, part, at as u32, &img[at..end]), ack::OK);
            at = end;
        }
        Some(u.commit(f, part))
    }

    #[test]
    fn a_cut_push_opens_nothing_and_a_complete_one_opens() {
        for (part, magic) in [(Part::Dict, b"SDCT"), (Part::Lexicon, b"LYKF")] {
            let img = image(*magic, 3);
            for chunk in [1, 3, 4, 5, 250, 4096] {
                for cut in [0, 1, 4, 5, 100, 65_536, 70_000, N - 5000] {
                    // over an existing good image
                    let mut f = Nor {
                        mem: padded(image(*magic, 9)),
                    };
                    push(&mut f, part, &img, chunk, Some(cut));
                    assert!(!opens(&f, *magic) || cut == 0, "cut {cut} chunk {chunk}");
                }
                let mut f = Nor {
                    mem: vec![0xFF; 4 * 65_536],
                };
                assert_eq!(push(&mut f, part, &img, chunk, None), Some(ack::OK));
                assert!(opens(&f, *magic));
                assert_eq!(f.mem[..N], img[..]);
            }
        }
    }

    #[test]
    fn a_push_cut_before_the_first_erase_keeps_the_old_image() {
        let mut f = Nor {
            mem: padded(image(*b"SDCT", 9)),
        };
        push(&mut f, Part::Dict, &image(*b"SDCT", 3), 4096, Some(0));
        assert!(opens(&f, *b"SDCT"));
    }

    #[test]
    fn a_bad_crc_leaves_no_magic() {
        let mut f = Nor {
            mem: vec![0xFF; 4 * 65_536],
        };
        let mut img = image(*b"SDCT", 3);
        let want = crc(&img);
        img[500] ^= 1;
        let mut u = Updater::new();
        u.begin(&f, Part::Dict, N as u32, want, 1);
        for (i, c) in img.chunks(4096).enumerate() {
            assert_eq!(u.chunk(&mut f, Part::Dict, (i * 4096) as u32, c), ack::OK);
        }
        assert_eq!(u.commit(&mut f, Part::Dict), ack::BAD_CRC);
        assert!(!opens(&f, *b"SDCT"));
    }

    #[test]
    fn an_old_image_with_its_magic_still_opens() {
        // Written by the old code: the magic is simply there, nothing to migrate
        let f = Nor {
            mem: padded(image(*b"LYKF", 1)),
        };
        assert!(opens(&f, *b"LYKF"));
    }
}
