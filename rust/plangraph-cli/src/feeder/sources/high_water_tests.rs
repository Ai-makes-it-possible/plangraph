//! The dispatcher gives no new placement to a host above its high-water mark.
use super::*;
use pg_worker_core::disk_runtime::DiskSpace;

#[test]
fn a_host_above_its_high_water_mark_gets_no_new_placement() {
    let env = Env::from([(work_disks::WORKTREE_MOUNTS.to_owned(), "/drive".to_owned())]);
    // Both samples pass the free-space floor; only the high-water mark tells them apart.
    let offered = |free_percent: u64| {
        placeable_disk(&env, 100 << 30, |_| {
            Ok(DiskSpace {
                free: free_percent << 30,
                total: 100 << 30,
            })
        })
    };
    let refusal = offered(14).unwrap_err();
    assert!(refusal.contains("high-water"), "{refusal}");
    assert_eq!(offered(15), Ok(15 << 30));
}
