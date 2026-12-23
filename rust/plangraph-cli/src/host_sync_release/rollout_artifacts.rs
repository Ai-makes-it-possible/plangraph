//! Verify and hold a compatible build host's installed release for local publication.
use super::{object_id, stamp_path, verify_installed, ReleaseReceipt, ReleaseStamp};
use serde::Deserialize;
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct BuildHost {
    pub(super) state_dir: PathBuf,
    pub(super) bin_dir: PathBuf,
}

pub(super) struct BuildRelease<'a> {
    pub(super) bin: &'a Path,
    pub(super) receipt: ReleaseReceipt,
    _lock: Option<File>,
}

impl<'a> BuildRelease<'a> {
    /// Use an already verified set held in the activation's private staging directory.
    pub(super) fn staged(bin: &'a Path, receipt: ReleaseReceipt) -> Self {
        Self {
            bin,
            receipt,
            _lock: None,
        }
    }
}

impl BuildHost {
    /// Select the exact activated SHA under the builder's install lock.
    /// An unreadable or corrupt matching release must fail closed.
    pub(super) fn release(
        &self,
        repo: &Path,
        sha: &str,
        keeper: bool,
    ) -> io::Result<Option<BuildRelease<'_>>> {
        if !self.state_dir.is_dir() || !self.bin_dir.is_dir() {
            return Err(io::Error::other(
                "configured build host directories are unavailable",
            ));
        }
        let stamp = stamp_path(&self.state_dir, keeper);
        let record = stamp.with_extension("json");
        let lock = match File::open(self.state_dir.join("release-install.lock")) {
            Ok(lock) => lock,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !record.try_exists()? => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        lock.try_lock_shared().map_err(|error| {
            io::Error::other(format!("build host release install lock: {error}"))
        })?;
        let receipt = match ReleaseReceipt::read(&stamp) {
            Ok(receipt) => receipt,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        if !object_id(receipt.activated_head()) {
            return Err(io::Error::other(
                "build host receipt has an invalid activated revision",
            ));
        }
        if receipt.activated_head() != sha {
            return Ok(None);
        }
        receipt.verify(&ReleaseStamp::from_revision(repo, sha)?)?;
        verify_installed(&self.bin_dir, &receipt)?;
        Ok(Some(BuildRelease {
            bin: &self.bin_dir,
            receipt,
            _lock: Some(lock),
        }))
    }
}
