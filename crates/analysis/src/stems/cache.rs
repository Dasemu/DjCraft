//! On-disk cache of separated stems, keyed by the source file's content hash, the
//! separator id and version, and the sample rate, with a size limit and
//! least-recently-used eviction.
//!
//! File format (little endian): magic `DJCSTEMS`, `u32` format version, `u32` sample
//! rate, `u64` frames, `u32` block frames, then for vocals, drums and bass: the block
//! scales (`f32`, `ceil(frames / block)` of them) followed by the interleaved `i16`
//! samples (`frames × 2`). Files are written to a temporary name and renamed, so a
//! crash never leaves a truncated file under a valid name; a file that does not
//! match the expected layout exactly is ignored and deleted.

use super::{Stems, STEM_BLOCK_FRAMES, STORED};
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

const MAGIC: &[u8; 8] = b"DJCSTEMS";
const FORMAT: u32 = 1;
const EXT: &str = "stems";

/// 128-bit FNV-1a hash of a file's bytes (a cache key, not a security measure).
pub fn content_hash(path: &Path) -> io::Result<u128> {
    const OFFSET: u128 = 0x6c62272e07bb014262b821756295c58d;
    const PRIME: u128 = 0x0000000001000000000000000000013B;
    let mut f = File::open(path)?;
    let mut buf = vec![0u8; 1 << 20];
    let mut h = OFFSET;
    loop {
        let n = match f.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        for &b in &buf[..n] {
            h ^= b as u128;
            h = h.wrapping_mul(PRIME);
        }
    }
    Ok(h)
}

/// What identifies one cached separation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheKey {
    /// [`content_hash`] of the source file.
    pub content_hash: u128,
    /// Separator id ([`super::StemSeparator::id`]).
    pub separator: &'static str,
    /// Separator version.
    pub version: u32,
    /// Sample rate of the stems.
    pub sample_rate: u32,
}

impl CacheKey {
    fn file_name(&self) -> String {
        format!("{:032x}-{}-v{}-{}.{EXT}", self.content_hash, self.separator, self.version, self.sample_rate)
    }
}

/// A directory of cached stems with a byte limit.
#[derive(Debug, Clone)]
pub struct StemCache {
    dir: PathBuf,
    limit_bytes: u64,
}

impl StemCache {
    /// Cache in `dir` holding at most `limit_bytes` (0 disables storing).
    pub fn new(dir: PathBuf, limit_bytes: u64) -> Self {
        Self { dir, limit_bytes }
    }

    /// The cache directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, key: &CacheKey) -> PathBuf {
        self.dir.join(key.file_name())
    }

    /// Load cached stems for `key`, expecting exactly `frames` frames. Marks the entry
    /// as recently used. Returns `None` when missing or invalid (invalid files are removed).
    pub fn load(&self, key: &CacheKey, frames: usize) -> Option<Stems> {
        let path = self.path(key);
        let file = File::open(&path).ok()?;
        match read_stems(file, key.sample_rate, frames) {
            Ok(stems) => {
                // Touch for LRU eviction; failure only affects eviction order.
                if let Ok(f) = File::options().write(true).open(&path) {
                    let _ = f.set_modified(SystemTime::now());
                }
                Some(stems)
            }
            Err(_) => {
                let _ = fs::remove_file(&path);
                None
            }
        }
    }

    /// Store stems under `key`, then evict old entries beyond the limit. Does nothing
    /// when the stems alone exceed the limit.
    pub fn store(&self, key: &CacheKey, stems: &Stems) -> io::Result<()> {
        if self.limit_bytes == 0 || stems.memory_bytes() as u64 + 64 > self.limit_bytes {
            return Ok(());
        }
        fs::create_dir_all(&self.dir)?;
        let path = self.path(key);
        let tmp = path.with_extension("tmp");
        {
            let mut w = BufWriter::new(File::create(&tmp)?);
            write_stems(&mut w, stems)?;
            w.flush()?;
        }
        fs::rename(&tmp, &path)?;
        self.evict(Some(&path))
    }

    /// Total bytes of cache entries.
    pub fn size_bytes(&self) -> u64 {
        self.entries().iter().map(|e| e.1).sum()
    }

    fn entries(&self) -> Vec<(PathBuf, u64, SystemTime)> {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        rd.filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|x| x == EXT))
            .filter_map(|e| {
                let md = e.metadata().ok()?;
                md.is_file().then(|| (e.path(), md.len(), md.modified().unwrap_or(SystemTime::UNIX_EPOCH)))
            })
            .collect()
    }

    /// Delete least recently used entries until the cache fits its limit (`keep` is
    /// never deleted).
    pub fn evict(&self, keep: Option<&Path>) -> io::Result<()> {
        let mut entries = self.entries();
        let mut total: u64 = entries.iter().map(|e| e.1).sum();
        entries.sort_by_key(|e| e.2);
        for (path, size, _) in entries {
            if total <= self.limit_bytes {
                break;
            }
            if keep.is_some_and(|k| k == path) {
                continue;
            }
            fs::remove_file(&path)?;
            total = total.saturating_sub(size);
        }
        Ok(())
    }

    /// Delete every entry.
    pub fn clear(&self) -> io::Result<()> {
        for (path, _, _) in self.entries() {
            fs::remove_file(path)?;
        }
        Ok(())
    }
}

fn write_stems(w: &mut impl Write, s: &Stems) -> io::Result<()> {
    w.write_all(MAGIC)?;
    w.write_all(&FORMAT.to_le_bytes())?;
    w.write_all(&s.sample_rate.to_le_bytes())?;
    w.write_all(&(s.frames as u64).to_le_bytes())?;
    w.write_all(&(STEM_BLOCK_FRAMES as u32).to_le_bytes())?;
    let mut buf = Vec::with_capacity(1 << 16);
    for i in 0..STORED {
        for sc in &s.scales[i] {
            w.write_all(&sc.to_le_bytes())?;
        }
        for chunk in s.data[i].chunks(1 << 15) {
            buf.clear();
            for v in chunk {
                buf.extend_from_slice(&v.to_le_bytes());
            }
            w.write_all(&buf)?;
        }
    }
    Ok(())
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

/// Read and validate a cache file. Sizes are checked against the file length
/// before anything is allocated.
fn read_stems(file: File, sample_rate: u32, frames: usize) -> io::Result<Stems> {
    let file_len = file.metadata()?.len();
    let mut r = BufReader::new(file);
    let mut magic = [0u8; 8];
    r.read_exact(&mut magic)?;
    if &magic != MAGIC || read_u32(&mut r)? != FORMAT {
        return Err(invalid("not a stem cache file"));
    }
    if read_u32(&mut r)? != sample_rate {
        return Err(invalid("sample rate mismatch"));
    }
    let mut b8 = [0u8; 8];
    r.read_exact(&mut b8)?;
    if u64::from_le_bytes(b8) != frames as u64 {
        return Err(invalid("length mismatch"));
    }
    if read_u32(&mut r)? != STEM_BLOCK_FRAMES as u32 {
        return Err(invalid("block size mismatch"));
    }
    let blocks = frames.div_ceil(STEM_BLOCK_FRAMES);
    let per_stem = (blocks as u64).checked_mul(4).zip((frames as u64).checked_mul(4));
    let expected = per_stem
        .and_then(|(a, b)| a.checked_add(b))
        .and_then(|x| x.checked_mul(STORED as u64))
        .and_then(|x| x.checked_add(8 + 4 + 4 + 8 + 4));
    if expected != Some(file_len) {
        return Err(invalid("file size does not match the header"));
    }
    let mut data: [Vec<i16>; STORED] = Default::default();
    let mut scales: [Vec<f32>; STORED] = Default::default();
    let mut buf = vec![0u8; 1 << 16];
    for i in 0..STORED {
        let mut sc = Vec::with_capacity(blocks);
        for _ in 0..blocks {
            let v = f32::from_bits(read_u32(&mut r)?);
            sc.push(if v.is_finite() && v >= 0.0 { v } else { 0.0 });
        }
        scales[i] = sc;
        let samples = frames * 2;
        let mut d = Vec::with_capacity(samples);
        while d.len() < samples {
            let want = ((samples - d.len()) * 2).min(buf.len());
            r.read_exact(&mut buf[..want])?;
            d.extend(buf[..want].as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c)));
        }
        data[i] = d;
    }
    Ok(Stems { sample_rate, frames, data, scales })
}
