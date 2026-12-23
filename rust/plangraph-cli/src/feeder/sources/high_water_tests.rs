//! The dispatcher gives no new placement to a host above its high-water mark.
use super::*;
use pg_worker_core::disk_runtime::DiskSpace;

const GIB: u64 = 1 << 30;

/// Both samples pass the free-space floor; only the high-water mark tells them apart.
fn pressured(_: &Env, _: &Path) -> std::io::Result<DiskSpace> {
    Ok(DiskSpace {
        free: 14 * GIB,
        total: 100 * GIB,
    })
}

fn healthy(_: &Env, _: &Path) -> std::io::Result<DiskSpace> {
    Ok(DiskSpace {
        free: 15 * GIB,
        total: 100 * GIB,
    })
}

#[test]
fn a_host_above_its_high_water_mark_gets_no_new_placement() {
    let home = tempfile::tempdir().unwrap();
    let env = Env::from([(work_disks::WORKTREE_MOUNTS.to_owned(), "/drive".to_owned())]);
    // The disk the dispatcher may count on for one tick.
    let tick = |sample: DiskSample| {
        let host: HostFacts = serde_json::from_value(serde_json::json!({
            "host":"fixture","free_ram_bytes":GIB,"free_disk_bytes":100 * GIB,"observed_at":1000
        }))
        .unwrap();
        facts(
            &env,
            home.path(),
            host,
            &[],
            home.path(),
            &Policy::default(),
            None,
            1000,
            false,
            |_, _| Err("no local quota".into()),
            sample,
        )
        .map(|facts| match facts.outcome {
            FactsOutcome::Ready(facts) | FactsOutcome::QuotaStale { facts, .. } => {
                facts.free_disk_bytes
            }
        })
    };
    let refusal = tick(pressured).unwrap_err();
    assert!(refusal.contains("high-water"), "{refusal}");
    assert_eq!(tick(healthy), Ok(15 * GIB));
    // Every tick samples again: nothing carries over from the healthy one.
    assert!(tick(pressured).is_err());
    assert_eq!(tick(healthy), Ok(15 * GIB));
}
