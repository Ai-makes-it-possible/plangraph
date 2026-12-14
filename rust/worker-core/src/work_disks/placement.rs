//! High-water admission on host-profile work drives.

use super::{worktree_disk_with_policy, DiskSpace};
use std::{
    ffi::OsStr,
    io,
    path::{Path, PathBuf},
};

pub const HIGH_WATER_FREE_PERCENT: u8 = 15;

/// Determine whether a filesystem has reached the placement high-water mark.
pub fn below_high_water(space: DiskSpace) -> bool {
    space.meets_floor(0, HIGH_WATER_FREE_PERCENT)
}

/// Apply the high-water mark before the profile selects an eligible drive.
pub fn placement_disk_with_policy(
    configured: Option<&OsStr>,
    percent: Option<&OsStr>,
    policy: Option<&OsStr>,
    sample: impl Fn(&Path) -> io::Result<DiskSpace>,
) -> io::Result<Option<(PathBuf, DiskSpace)>> {
    worktree_disk_with_policy(configured, percent, policy, |mount| {
        let space = sample(mount)?;
        if !below_high_water(space) {
            return Err(io::Error::other("work drive is above the high-water mark"));
        }
        Ok(space)
    })
}
