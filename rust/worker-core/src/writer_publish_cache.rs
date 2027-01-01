//! Programs built from one protected commit, kept for the next publication of the same commit.
//!
//! An entry is used only when every check holds on this reuse: the folders and files are the
//! user's own, private, not links, and the file hashes to the digest stored beside it. Anything
//! else is no entry, and the program is built anew.
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::{
    fs,
    time::{Duration, SystemTime},
};
#[cfg(unix)]
use std::{
    fs::Metadata,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
};

/// The folder beside the writer build target that holds every entry.
const FOLDER: &str = "writer-publication-programs";
/// Commits whose programs are kept, the newest used first.
#[cfg(unix)]
pub(super) const KEEP: usize = 6;
/// An entry unused for this long is removed, whatever the number.
#[cfg(unix)]
const MAX_AGE: Duration = Duration::from_secs(14 * 86_400);

pub(super) struct Cache {
    root: PathBuf,
    dir: PathBuf,
}

impl Cache {
    /// The entries of one protected commit built by one toolchain, under `parent`. `toolchain`
    /// is whatever names the toolchain and its target: a program of another one is no match.
    pub(super) fn new(parent: &Path, commit: &str, toolchain: &[u8]) -> Self {
        let hash = format!("{:x}", Sha256::digest(toolchain));
        let root = parent.join(FOLDER);
        let dir = root.join(format!("{commit}-{}", &hash[..16]));
        Self { root, dir }
    }

    /// A private copy of the program kept for this commit, or `None` when there is none that
    /// passes every check.
    #[cfg(unix)]
    pub(super) fn take(&self, name: &str, stage: Option<&Path>) -> Option<tempfile::TempPath> {
        let private_dir = |path: &Path| fs::symlink_metadata(path).ok().filter(own_folder);
        private_dir(&self.root)?;
        let folder = private_dir(&self.dir)?;
        if !self.within_limits(folder.modified().ok()?) {
            return None;
        }
        let file = self.dir.join(name);
        let listed = fs::symlink_metadata(&file).ok().filter(own_file)?;
        let side = self.dir.join(format!("{name}.sha256"));
        fs::symlink_metadata(&side).ok().filter(own_file)?;
        let expected = fs::read_to_string(&side).ok()?.trim().to_owned();
        let mut input = fs::File::open(&file).ok()?;
        let opened = input.metadata().ok()?;
        if (opened.dev(), opened.ino()) != (listed.dev(), listed.ino()) {
            return None;
        }
        let mut builder = tempfile::Builder::new();
        builder
            .prefix("pg-executable-")
            .suffix(std::env::consts::EXE_SUFFIX);
        let mut staged = stage
            .map_or_else(|| builder.tempfile(), |dir| builder.tempfile_in(dir))
            .ok()?;
        let mut hash = Sha256::new();
        let mut bytes = [0; 64 * 1024];
        loop {
            let count = input.read(&mut bytes).ok()?;
            if count == 0 {
                break;
            }
            hash.update(&bytes[..count]);
            staged.write_all(&bytes[..count]).ok()?;
        }
        if format!("{:x}", hash.finalize()) != expected {
            return None;
        }
        staged.flush().ok()?;
        fs::set_permissions(staged.path(), fs::Permissions::from_mode(0o700)).ok()?;
        if let Ok(folder) = fs::File::open(&self.dir) {
            let _ = folder.set_modified(SystemTime::now());
        }
        // A warm key is reused again and again: the limits hold on a reuse as on a build.
        self.prune();
        Some(staged.into_temp_path())
    }

    /// Whether this entry, last used at `used`, is young enough and among the `KEEP` most recently
    /// used: the limits `prune` applies, checked on every reuse too.
    #[cfg(unix)]
    fn within_limits(&self, used: SystemTime) -> bool {
        if SystemTime::now()
            .duration_since(used)
            .is_ok_and(|age| age > MAX_AGE)
        {
            return false;
        }
        let newer = fs::read_dir(&self.root).map_or(0, |entries| {
            entries
                .flatten()
                .filter(|entry| entry.path() != self.dir)
                .filter_map(|entry| fs::symlink_metadata(entry.path()).ok().filter(own_folder))
                .filter(|meta| meta.modified().is_ok_and(|other| other > used))
                .count()
        });
        newer < KEEP
    }

    /// Keep a copy of a program just built from this commit, and remove the entries past the
    /// number and the age. A copy that cannot be kept safely is not kept.
    #[cfg(unix)]
    pub(super) fn keep(&self, name: &str, program: &Path) {
        let _ = self.store(name, program);
        self.prune();
    }

    #[cfg(unix)]
    fn store(&self, name: &str, program: &Path) -> Option<()> {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&self.dir)
            .ok()?;
        for folder in [&self.root, &self.dir] {
            fs::symlink_metadata(folder).ok().filter(own_folder)?;
        }
        let pid = std::process::id();
        let staged = self.dir.join(format!(".{name}.{pid}.tmp"));
        let side = self.dir.join(format!(".{name}.sha256.{pid}.tmp"));
        let result = (|| {
            let mut input = fs::File::open(program).ok()?;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o700)
                .open(&staged)
                .ok()?;
            let mut hash = Sha256::new();
            let mut bytes = [0; 64 * 1024];
            loop {
                let count = input.read(&mut bytes).ok()?;
                if count == 0 {
                    break;
                }
                hash.update(&bytes[..count]);
                output.write_all(&bytes[..count]).ok()?;
            }
            drop(output);
            fs::write(&side, format!("{:x}\n", hash.finalize())).ok()?;
            fs::set_permissions(&side, fs::Permissions::from_mode(0o600)).ok()?;
            fs::rename(&staged, self.dir.join(name)).ok()?;
            fs::rename(&side, self.dir.join(format!("{name}.sha256"))).ok()
        })();
        let _ = fs::remove_file(&staged);
        let _ = fs::remove_file(&side);
        result
    }

    /// Remove every entry of another commit or toolchain beyond the `KEEP` most recently used
    /// (this one counts) and every one not used within `MAX_AGE`.
    #[cfg(unix)]
    fn prune(&self) {
        // Nothing is listed or removed below a root that is a link, another user's or open.
        if fs::symlink_metadata(&self.root)
            .ok()
            .filter(own_folder)
            .is_none()
        {
            return;
        }
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        let mut others: Vec<(SystemTime, PathBuf)> = entries
            .flatten()
            .filter(|entry| entry.path() != self.dir)
            .filter(|entry| entry.file_name().to_str().is_some_and(is_entry_name))
            .filter_map(|entry| {
                let meta = fs::symlink_metadata(entry.path()).ok().filter(own_folder)?;
                Some((meta.modified().ok()?, entry.path()))
            })
            .collect();
        others.sort_by_key(|entry| std::cmp::Reverse(entry.0));
        let now = SystemTime::now();
        for (index, (used, path)) in others.into_iter().enumerate() {
            let old = now.duration_since(used).is_ok_and(|age| age > MAX_AGE);
            if old || index + 1 >= KEEP {
                let _ = fs::remove_dir_all(path);
            }
        }
    }

    #[cfg(not(unix))]
    pub(super) fn take(&self, _name: &str, _stage: Option<&Path>) -> Option<tempfile::TempPath> {
        None
    }

    #[cfg(not(unix))]
    pub(super) fn keep(&self, _name: &str, _program: &Path) {}
}

/// The name of an entry this cache made: a commit, a dash and 16 hexadecimal digits of the
/// toolchain hash. Anything else in the folder is not ours to remove.
#[cfg(unix)]
fn is_entry_name(name: &str) -> bool {
    let hex = |text: &str| text.bytes().all(|b| b.is_ascii_hexdigit());
    name.split_once('-').is_some_and(|(commit, toolchain)| {
        matches!(commit.len(), 40 | 64) && hex(commit) && toolchain.len() == 16 && hex(toolchain)
    })
}

/// A real folder (no link) of this user that nobody else can enter or change.
#[cfg(unix)]
fn own_folder(meta: &Metadata) -> bool {
    // SAFETY: `geteuid` only reads the process's credentials.
    meta.is_dir() && meta.uid() == unsafe { libc::geteuid() } && meta.mode() & 0o777 == 0o700
}

/// A plain file (no link, no second name) of this user that nobody else can read or change.
#[cfg(unix)]
fn own_file(meta: &Metadata) -> bool {
    // SAFETY: `geteuid` only reads the process's credentials.
    meta.is_file()
        && meta.nlink() == 1
        && meta.uid() == unsafe { libc::geteuid() }
        && meta.mode() & 0o077 == 0
}

#[cfg(all(test, unix))]
#[path = "writer_publish_cache_tests.rs"]
mod tests;
