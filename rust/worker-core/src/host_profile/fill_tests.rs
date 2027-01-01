//! A start uses the first drive of the profile's order until it is down to its `min_free_gb`,
//! then the next one, and the first again once it has room; no percentage applies to a listed
//! drive.
use crate::{disk_runtime::DiskSpace, work_disks};
use std::cell::Cell;
use std::ffi::OsStr;
use std::path::Path;

fn start(fast_free: u64, slow_free: u64, percent: Option<&str>) -> Option<String> {
    let mounts = std::env::join_paths(["/fast", "/slow"]).unwrap();
    let sample = |path: &Path| {
        Ok(DiskSpace {
            free: (if path.ends_with("fast") {
                fast_free
            } else {
                slow_free
            }) << 30,
            total: 1000 << 30,
        })
    };
    let percent = percent.map(OsStr::new);
    work_disks::worktree_disk_with_policy(
        Some(&mounts),
        percent,
        Some(OsStr::new("ordered:50:30")),
        sample,
    )
    .ok()?
    .map(|(path, _)| path.to_string_lossy().into_owned())
}

#[test]
fn the_first_drive_is_filled_to_its_floor_then_the_next_and_the_first_again_after_cleanup() {
    let fast = Cell::new(200_u64);
    let mut used = Vec::new();
    for _ in 0..4 {
        used.push(start(fast.get(), 400, None).unwrap());
        fast.set(fast.get() - 60);
    }
    let names: Vec<_> = used
        .iter()
        .map(|p| p.rsplit('/').next().unwrap().to_owned())
        .collect();
    assert_eq!(
        names,
        ["fast", "fast", "fast", "slow"],
        "free on fast: 200, 140, 80, 20"
    );
    assert!(
        start(90, 400, None).unwrap().ends_with("fast"),
        "cleaned up: back to the fast one"
    );
    assert!(
        start(49, 400, None).unwrap().ends_with("slow"),
        "one GiB under the floor"
    );
    assert!(
        start(50, 400, None).unwrap().ends_with("fast"),
        "exactly at the floor"
    );
    assert!(
        start(10, 29, None).is_none(),
        "both under their floors refuse the start"
    );
}

#[test]
fn no_percentage_applies_to_a_listed_drive_unless_one_is_set_explicitly() {
    // 1000 GiB total: a 10 percent rule would ask for 100 GiB, the listed floors ask for 50 and 30.
    assert!(start(60, 400, None).unwrap().ends_with("fast"));
    assert!(start(60, 400, Some("10")).unwrap().ends_with("slow"));
}
