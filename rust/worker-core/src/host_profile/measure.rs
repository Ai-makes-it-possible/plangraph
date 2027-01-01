//! Measuring this computer's drives for a profile: the writable work mounts and the system disk,
//! their free space, the Windows drive behind each WSL disk, and their speed.
use super::propose::{backing_of, Measured};
use super::speed::{measure, TEST_BYTES, TEST_LIMIT};
use super::HostProfile;
use std::path::{Path, PathBuf};

/// A drive with less room than this is not written to at all.
const MIN_FREE_TO_TEST_GB: u64 = 2;

/// What the measuring may look at and do beyond reading free space.
#[derive(Clone, Copy)]
pub struct Evidence<'a> {
    /// The profile that exists, whose disk files name the Windows drives.
    pub profile: Option<&'a HostProfile>,
    /// Write a file to a WSL disk and see which Windows drive loses the space. Off for checks
    /// that run every pass.
    pub probe: bool,
}

impl<'a> Evidence<'a> {
    /// Read only: the profile's own statements, nothing written.
    pub fn declared(profile: Option<&'a HostProfile>) -> Self {
        Self {
            profile,
            probe: false,
        }
    }

    /// Setup: the profile's statements and the write probe.
    pub fn probing(profile: Option<&'a HostProfile>) -> Self {
        Self {
            profile,
            probe: true,
        }
    }
}

/// The speed of every drive in turn, except those `skip` names (excluded or failing drives are
/// never written to). A drive that cannot be written keeps no speed.
pub fn measure_speeds(drives: &mut [Measured], skip: &dyn Fn(&Path) -> bool) {
    for drive in drives.iter_mut().filter(|drive| !skip(&drive.path)) {
        if drive.free_gb >= MIN_FREE_TO_TEST_GB {
            drive.speed = measure(&drive.path, TEST_BYTES, TEST_LIMIT).ok();
        }
    }
}

/// The disk file a profile names for the drive at `path`.
fn declared_vhdx<'a>(
    profile: Option<&'a HostProfile>,
    home: &Path,
    path: &Path,
) -> Option<&'a str> {
    profile?
        .drives
        .iter()
        .find(|drive| super::propose::listed_path(&drive.path, home) == path)?
        .wsl
        .as_ref()
        .map(|wsl| wsl.vhdx.as_str())
}

/// Every writable work mount of this computer and its system disk, with free space and backing.
#[cfg(target_os = "linux")]
pub fn measure_local(home: &Path, evidence: Evidence<'_>) -> Vec<Measured> {
    use crate::cargo_build_target::{verify, BuildMountProbe};
    use crate::host_profile::wsl_backing::{declared_letter, probe_letter, root_letter};
    const DISKS: [&[u8]; 6] = [b"ext4", b"xfs", b"btrfs", b"f2fs", b"ext3", b"ext2"];
    let Ok(table) = std::fs::read("/proc/self/mountinfo") else {
        return Vec::new();
    };
    let points = crate::reap_journal::mount_points();
    let Ok(rows) = crate::proc_mounts::mount_filesystems(&table) else {
        return Vec::new();
    };
    let wsl = crate::wsl::mount_context().0;
    let letters: Vec<char> = ('a'..='z')
        .filter(|letter| {
            points
                .as_ref()
                .is_ok_and(|points| points.contains(&PathBuf::from(format!("/mnt/{letter}"))))
        })
        .collect();
    let windows_free = |letter: char| {
        let space = crate::disk_runtime::disk_space(Path::new(&format!("/mnt/{letter}"))).ok()?;
        letters.contains(&letter).then_some(space.free)
    };
    let free_gb = |letter: char| windows_free(letter).map(|bytes| bytes >> 30);
    let backing = |dir: &Path, declared: Option<char>| {
        let found = (evidence.probe && wsl)
            .then(|| probe_letter(dir, &letters, &windows_free))
            .flatten();
        backing_of(wsl, declared, found, free_gb)
    };
    let mut found: Vec<Measured> = Vec::new();
    for row in rows {
        let (mount, kind) = (row.mount.point, row.kind.unwrap_or_default());
        if mount == Path::new("/")
            || !DISKS.contains(&kind)
            || found.iter().any(|seen| seen.path == mount)
            || verify(&mount, &points, &BuildMountProbe, true).is_err()
        {
            continue;
        }
        if let Ok(space) = crate::disk_runtime::disk_space(&mount) {
            let declared = declared_letter(declared_vhdx(evidence.profile, home, &mount));
            found.push(Measured::new(
                mount.clone(),
                space.free >> 30,
                backing(&mount, declared),
            ));
        }
    }
    let cache = home.join(".cache");
    if let (true, Ok(space)) = (cache.is_dir(), crate::disk_runtime::disk_space(&cache)) {
        let declared = wsl.then(root_letter).flatten();
        found.push(Measured::new(
            cache.clone(),
            space.free >> 30,
            backing(&cache, declared),
        ));
    }
    found
}

#[cfg(not(target_os = "linux"))]
pub fn measure_local(_home: &Path, _evidence: Evidence<'_>) -> Vec<Measured> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_profile::propose::Backing;

    #[test]
    fn an_excluded_drive_is_never_written_to_and_a_free_one_gets_a_speed() {
        let (open, shut) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut drives = vec![
            Measured::new(open.path(), 100, Backing::Direct),
            Measured::new(shut.path(), 100, Backing::Direct),
        ];
        measure_speeds(&mut drives, &|path| path == shut.path());
        assert!(drives[0].speed.is_some());
        assert!(drives[1].speed.is_none());
        assert_eq!(std::fs::read_dir(shut.path()).unwrap().count(), 0);
        let mut cramped = vec![Measured::new(open.path(), 1, Backing::Direct)];
        measure_speeds(&mut cramped, &|_| false);
        assert!(cramped[0].speed.is_none());
    }
}
