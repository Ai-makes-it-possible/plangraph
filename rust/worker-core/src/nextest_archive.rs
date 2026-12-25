//! One nextest archive per build key: the key says which builds are interchangeable, and the
//! store builds each key once and publishes the whole archive atomically.
//!
//! Only the producer holds the key's lock, and only while it builds; running tests from a
//! published archive takes no lock. The store never evicts.

use crate::run::record_io::ensure_private_dir;
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Everything that changes what a test build produces. The checkout's path is deliberately
/// absent, so that checkouts of one head share an archive.
#[derive(Clone, Copy, Debug)]
pub struct Inputs<'a> {
    /// Which Cargo workspace, for example its manifest path relative to the repository.
    pub workspace: &'a str,
    /// Digest of the Rust sources, for example the Git tree id of the workspace directory.
    pub rust_tree: &'a str,
    /// The exact compiler, as `rustc -vV` prints it.
    pub toolchain: &'a str,
    pub target: &'a str,
    pub profile: &'a str,
    /// Enabled features; their order and repeats do not matter.
    pub features: &'a [&'a str],
    /// The effective Rust flags.
    pub rust_flags: &'a str,
}

impl Inputs<'_> {
    /// The hex digest naming the archive of these inputs.
    pub fn key(&self) -> String {
        let mut features = self.features.to_vec();
        features.sort_unstable();
        features.dedup();
        let features = features.join(",");
        let mut hasher = Sha256::new();
        for field in [
            self.workspace,
            self.rust_tree,
            self.toolchain,
            self.target,
            self.profile,
            &features,
            self.rust_flags,
        ] {
            // The length keeps neighbouring fields from running into each other.
            hasher.update((field.len() as u64).to_le_bytes());
            hasher.update(field);
        }
        format!("{:x}", hasher.finalize())
    }
}

/// A complete archive in the store.
#[derive(Debug)]
pub struct Published {
    pub archive: PathBuf,
    pub bytes: u64,
    /// How long this call's build took; zero when the archive was already there.
    pub build_time: Duration,
    pub reused: bool,
}

/// Return the archive of `inputs` from `store`, calling `build` only if there is none.
///
/// `build` writes a new archive at the path it is given. Concurrent callers of one key wait for
/// the producer and then use its archive. A failed build, or one that leaves no bytes, publishes
/// nothing, so the next caller builds again.
pub fn ensure(
    store: &Path,
    inputs: &Inputs,
    build: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<Published> {
    ensure_private_dir(store)?;
    let key = inputs.key();
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(store.join(format!("{key}.lock")))?;
    // The kernel releases the lock when its holder dies, so a killed producer blocks nobody.
    lock.lock()?;
    // nextest reads the archive format from this suffix.
    let archive = store.join(format!("{key}.tar.zst"));
    if let Ok(found) = fs::metadata(&archive) {
        return Ok(Published {
            archive,
            bytes: found.len(),
            build_time: Duration::ZERO,
            reused: true,
        });
    }
    let prefix = format!("{key}.building-");
    remove_leftovers(store, &prefix)?;
    let staging = tempfile::Builder::new().prefix(&prefix).tempdir_in(store)?;
    let staged = staging.path().join("archive.tar.zst");
    let started = Instant::now();
    build(&staged)?;
    let build_time = started.elapsed();
    let file = OpenOptions::new().read(true).write(true).open(&staged)?;
    let bytes = file.metadata()?.len();
    if bytes == 0 {
        return Err(io::Error::other("the build left an empty nextest archive"));
    }
    file.sync_all()?;
    fs::rename(&staged, &archive)?;
    Ok(Published {
        archive,
        bytes,
        build_time,
        reused: false,
    })
}

/// Remove what a killed producer of this key left behind. The caller holds the key's lock, so
/// no live producer owns a directory with this prefix.
fn remove_leftovers(store: &Path, prefix: &str) -> io::Result<()> {
    for entry in fs::read_dir(store)? {
        let entry = entry?;
        if entry.file_name().to_string_lossy().starts_with(prefix) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}
