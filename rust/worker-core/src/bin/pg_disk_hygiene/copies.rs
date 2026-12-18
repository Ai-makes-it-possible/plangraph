//! Process protection for the disposable work-copy reaper.
use pg_worker_core::disk_hygiene::HygieneInventory;
use std::{io, path::Path, time::Instant};

/// Refresh process evidence for each removal while the hygiene budget permits it.
pub(super) fn guard<'a>(
    end: Instant,
    clock: &'a dyn Fn() -> Instant,
    inventory: impl Fn(Instant) -> io::Result<HygieneInventory> + 'a,
) -> impl Fn(&Path) -> io::Result<bool> + 'a {
    move |path| {
        if clock() >= end {
            return Ok(false);
        }
        let inventory = inventory(end)?;
        Ok(clock() < end && !inventory.blocks(path))
    }
}

/// A process entering a later checkout before its removal keeps that checkout live.
#[test]
fn follow_up_work_copy_cleanup_protects_new_process_references() {
    let now = Instant::now();
    let end = now + std::time::Duration::from_secs(1);
    let late = Path::new("/fixture/later");
    let busy = std::cell::Cell::new(false);
    let clock = || now;
    let check = guard(end, &clock, |_| {
        let cwds = if busy.get() {
            vec![late.as_os_str().as_encoded_bytes()]
        } else {
            vec![]
        };
        HygieneInventory::decode(&serde_json::to_vec(&serde_json::json!({
            "version": 1, "cwds": cwds, "open_paths": [], "cargo_targets": [],
        }))?)
    });
    assert!(check(Path::new("/fixture/first")).unwrap());
    busy.set(true);
    assert!(!check(late).unwrap());
}

/// The reaper checks each candidate and stops collecting evidence at the deadline.
#[test]
fn work_copy_cleanup_refreshes_the_snapshot_for_each_removal() {
    let now = Instant::now();
    let end = now + std::time::Duration::from_secs(1);
    let clock = std::cell::Cell::new(now);
    let reads = std::cell::Cell::new(0);
    let clock_read = || clock.get();
    let check = guard(end, &clock_read, |_| {
        reads.set(reads.get() + 1);
        Ok(HygieneInventory::default())
    });
    let path = Path::new("fixture-checkout");
    assert!(check(path).unwrap());
    assert!(check(path).unwrap());
    assert_eq!(reads.get(), 2);
    clock.set(end);
    assert!(!check(path).unwrap());
    assert_eq!(reads.get(), 2);
}
