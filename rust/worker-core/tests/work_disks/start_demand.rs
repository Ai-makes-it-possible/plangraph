/// The free space a drive must have for new work; sizes below are decimal GB.
mod start_demand {
    use pg_worker_core::disk_runtime::DiskSpace;
    use pg_worker_core::work_disks::{start_demand, worktree_disk_with_policy, WORKTREE_MOUNTS};
    use pg_worker_core::writer_start::{next_work_drive, Intent, Unbuilt};
    use std::{ffi::OsStr, io, path::Path};

    const GB: u64 = 1_000_000_000;

    /// One mounted drive of `total` GB with `free` GB.
    fn drive(total: u64, free: u64) -> impl Fn(&Path) -> io::Result<DiskSpace> {
        move |_| {
            Ok(DiskSpace {
                free: free * GB,
                total: total * GB,
            })
        }
    }

    /// The refusal of a start on that drive beside `unbuilt` writers, `None` when it is taken.
    fn refusal(total: u64, free: u64, unbuilt: usize, percent: Option<&str>) -> Option<String> {
        let lookup = |key: &str| match key {
            WORKTREE_MOUNTS => Some("/work-a".into()),
            "PLANGRAPH_DISK_MIN_FREE_PERCENT" => percent.map(Into::into),
            _ => None,
        };
        let unbuilt = vec![Unbuilt::default(); unbuilt];
        next_work_drive(&lookup, &unbuilt, Intent::Ask, drive(total, free))
            .err()
            .map(|error| error.to_string())
    }

    #[test]
    fn a_large_drive_takes_a_start_while_the_floor_stays_free_after_it() {
        assert_eq!(refusal(1800, 195, 0, None), None);
        assert_eq!(refusal(1800, 60, 0, None), None);
        let full = refusal(1800, 55, 0, None).expect("55 GB free");
        assert!(full.starts_with("disk_low:"), "{full}");
        for part in ["/work-a", "55 GB free", "60 GB asked"] {
            assert!(full.contains(part), "{full}");
        }
    }

    #[test]
    fn each_writer_that_has_not_built_adds_to_the_demand() {
        assert_eq!(refusal(1800, 195, 6, None), None);
        let full = refusal(1800, 195, 7, None).expect("seven writers to build");
        assert!(full.contains("195 GB free, 200 GB asked"), "{full}");
    }

    #[test]
    fn a_small_drive_is_never_asked_for_more_than_fifteen_percent() {
        assert_eq!(refusal(109, 22, 0, None), None);
        assert_eq!(refusal(109, 22, 9, None), None);
        let full = refusal(109, 16, 0, None).expect("below 15 percent");
        assert!(full.contains("16 GB free, 17 GB asked"), "{full}");
        assert!(refusal(109, 0, 0, None).is_some());
        assert!(refusal(399, 59, 0, None).is_some());
        assert_eq!(refusal(399, 60, 0, None), None);
    }

    #[test]
    fn a_set_percentage_still_counts_and_an_unset_one_follows_the_demand() {
        let set = refusal(1800, 150, 0, Some("10")).expect("10 percent of 1800 GB");
        assert!(set.contains("10% free"), "{set}");
        assert_eq!(refusal(1800, 150, 0, None), None);
        let admit = |free| {
            worktree_disk_with_policy(Some(OsStr::new("/work-a")), None, None, drive(1800, free))
        };
        assert!(admit(70).is_ok());
        let low = admit(55).unwrap_err().to_string();
        assert!(low.contains("55 GB free, 60 GB asked"), "{low}");
    }

    /// Neither the start demand nor the floor of running builds jumps with the drive's size.
    #[test]
    fn a_slightly_larger_drive_is_never_asked_for_much_more() {
        let asked = |total| start_demand(total * GB, 3, 15);
        assert_eq!(asked(410) - asked(390), 3 * GB);
        assert_eq!(refusal(390, 59, 3, None), None);
        assert_eq!(refusal(410, 62, 3, None), None);
        assert!(refusal(410, 61, 3, None).is_some());
        // The floor of running builds is 10 percent, at most 60 GB, on every size.
        for (total, floor) in [(390, 39), (410, 41), (500, 50), (600, 60), (1800, 60)] {
            let admit = |free| {
                let mounts = Some(OsStr::new("/work-a"));
                worktree_disk_with_policy(mounts, None, None, drive(total, free))
            };
            assert!(admit(floor).is_ok(), "{total}");
            assert!(admit(floor - 1).is_err(), "{total}");
        }
    }
}
