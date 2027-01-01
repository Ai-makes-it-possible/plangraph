//! A short, bounded speed test of one drive: a sequential write and a sequential read of one small
//! file, so setup can order the drives fastest first.
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

/// The file a test writes: large enough to get past a write cache, small enough to take seconds.
pub const TEST_BYTES: u64 = 128 << 20;
/// The longest the write and the read each may run.
pub const TEST_LIMIT: Duration = Duration::from_secs(4);
const CHUNK: usize = 1 << 20;

/// MiB per second of one drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Speed {
    pub write_mib_s: u64,
    pub read_mib_s: u64,
}

impl Speed {
    /// The one number drives are ordered by: the mean of the write and the read speed.
    pub fn score(self) -> u64 {
        (self.write_mib_s + self.read_mib_s) / 2
    }
}

fn mib_per_second(bytes: u64, taken: Duration) -> u64 {
    let seconds = taken.as_secs_f64().max(0.000_001);
    (((bytes >> 20) as f64 / seconds) as u64).max(1)
}

/// Incompressible filler, so a drive that compresses is not flattered.
fn filler() -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    (0..CHUNK)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

#[cfg(target_os = "linux")]
fn forget_cached_pages(file: &File) {
    use std::os::fd::AsRawFd;
    // SAFETY: the descriptor is open for the whole call and the advice changes no data.
    unsafe {
        libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED);
    }
}

#[cfg(not(target_os = "linux"))]
fn forget_cached_pages(_file: &File) {}

/// Write up to `bytes` into a new file in `dir` for at most `limit`, flush it, read it back and
/// remove it. At least one chunk is written. The file never outlives the call.
pub fn measure(dir: &Path, bytes: u64, limit: Duration) -> io::Result<Speed> {
    let path = dir.join(format!(".plangraph-speed-{}", std::process::id()));
    let file = File::create_new(&path)?;
    let result = run(file, &path, bytes, limit);
    let _ = fs::remove_file(&path);
    result
}

fn run(mut file: File, path: &Path, bytes: u64, limit: Duration) -> io::Result<Speed> {
    let chunk = filler();
    let started = Instant::now();
    let mut written = 0_u64;
    loop {
        file.write_all(&chunk)?;
        written += CHUNK as u64;
        if written >= bytes || started.elapsed() >= limit {
            break;
        }
    }
    file.sync_all()?;
    let write_time = started.elapsed();
    forget_cached_pages(&file);
    drop(file);
    let mut buffer = vec![0_u8; CHUNK];
    let mut reader = File::open(path)?;
    let started = Instant::now();
    let mut read = 0_u64;
    while read < written && started.elapsed() < limit {
        let got = reader.read(&mut buffer)?;
        if got == 0 {
            break;
        }
        read += got as u64;
    }
    Ok(Speed {
        write_mib_s: mib_per_second(written, write_time),
        read_mib_s: mib_per_second(read.max(CHUNK as u64), started.elapsed()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_reports_both_speeds_and_leaves_no_file() {
        let dir = tempfile::tempdir().unwrap();
        let speed = measure(dir.path(), 8 << 20, TEST_LIMIT).unwrap();
        assert!(speed.write_mib_s > 0 && speed.read_mib_s > 0, "{speed:?}");
        assert_eq!(speed.score(), (speed.write_mib_s + speed.read_mib_s) / 2);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_zero_limit_still_writes_one_chunk_and_an_existing_name_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert!(measure(dir.path(), 64 << 20, Duration::ZERO).is_ok());
        let taken = dir
            .path()
            .join(format!(".plangraph-speed-{}", std::process::id()));
        fs::write(&taken, b"mine").unwrap();
        assert!(measure(dir.path(), 1 << 20, TEST_LIMIT).is_err());
        assert_eq!(fs::read(&taken).unwrap(), b"mine");
    }
}
