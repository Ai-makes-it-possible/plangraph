//! The system mount and directory probes used for Cargo admission.
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub(crate) struct BuildMountProbe;

/// Names the isolated filesystem fixture of integration-test binaries.
#[cfg(all(target_os = "linux", debug_assertions, feature = "test-support"))]
pub(crate) const TEST_BUILD_MOUNT: &str = "PG_TEST_BUILD_MOUNT";

/// Use an isolated filesystem fixture when compiling integration-test binaries.
#[cfg(all(target_os = "linux", debug_assertions, feature = "test-support"))]
pub(crate) fn test_build_mount() -> Option<PathBuf> {
    let mount = PathBuf::from(std::env::var_os(TEST_BUILD_MOUNT)?);
    mount.is_dir().then_some(mount)
}

impl crate::cargo_build_target::MountProbe for BuildMountProbe {
    /// Read real headroom, with fixed readings for the isolated publication test mount.
    #[cfg(all(
        target_os = "linux",
        any(test, all(debug_assertions, feature = "test-support"))
    ))]
    fn sample(&self, path: &Path) -> io::Result<crate::disk_runtime::DiskSpace> {
        #[cfg(all(debug_assertions, feature = "test-support"))]
        if test_build_mount().is_some_and(|mount| {
            path == mount
                || (path.starts_with("/proc/self/fd")
                    && path
                        .canonicalize()
                        .is_ok_and(|target| target == mount.join(super::PRIMARY)))
        }) {
            if let Ok(space) = std::env::var("PG_TEST_BUILD_SPACE") {
                let invalid = || io::Error::other("invalid fixture build space");
                let (free, total) = space.split_once(':').ok_or_else(invalid)?;
                return crate::disk_runtime::DiskSpace {
                    free: free.parse().map_err(|_| invalid())?,
                    total: total.parse().map_err(|_| invalid())?,
                }
                .validate();
            }
        }
        #[cfg(test)]
        if std::env::var_os("PG_TEST_POLICY_FLOOR_MOUNT").as_deref() == Some(path.as_os_str()) {
            return Ok(crate::disk_runtime::DiskSpace {
                free: 100_000_000_000,
                total: 2_000_000_000_000,
            });
        }
        crate::disk_runtime::disk_space(path)
    }

    #[cfg(target_os = "linux")]
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        #[cfg(all(debug_assertions, feature = "test-support"))]
        if let Some(mount) = test_build_mount() {
            return Ok(vec![mount]);
        }
        crate::reap_journal::mount_points()
    }
    #[cfg(not(target_os = "linux"))]
    fn mount_points(&self) -> io::Result<Vec<PathBuf>> {
        Err(io::Error::other(crate::cargo_build_target::UNAVAILABLE))
    }
    #[cfg(unix)]
    fn identity(&self, path: &Path) -> io::Result<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        let meta = fs::symlink_metadata(path)?;
        #[cfg(all(target_os = "linux", debug_assertions, feature = "test-support"))]
        if test_build_mount().as_deref().and_then(Path::parent) == Some(path) {
            return Ok((meta.dev() ^ 1, meta.ino()));
        }
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    fn identity(&self, _: &Path) -> io::Result<(u64, u64)> {
        Err(io::Error::other(crate::cargo_build_target::UNAVAILABLE))
    }
    #[cfg(target_os = "linux")]
    fn writable(&self, path: &Path, directory: bool) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
            return false;
        };
        let mode = libc::W_OK | if directory { libc::X_OK } else { 0 };
        let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: path is NUL-terminated, and stat is initialized by a successful statvfs.
        unsafe {
            libc::faccessat(libc::AT_FDCWD, path.as_ptr(), mode, libc::AT_EACCESS) == 0
                && libc::statvfs(path.as_ptr(), stat.as_mut_ptr()) == 0
                && stat.assume_init().f_flag & libc::ST_RDONLY == 0
        }
    }
    #[cfg(not(target_os = "linux"))]
    fn writable(&self, _: &Path, _: bool) -> bool {
        false
    }
}
