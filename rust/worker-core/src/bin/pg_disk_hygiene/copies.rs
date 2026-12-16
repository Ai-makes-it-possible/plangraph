//! Process protection for the disposable work-copy reaper.
use pg_worker_core::disk_hygiene::HygieneInventory;
use std::{cell::RefCell, io, path::Path, time::Instant};

/// Check whether process evidence protects a scheduled disposable checkout.
pub(super) fn guard<'a>(
    end: Instant,
    clock: &'a dyn Fn() -> Instant,
    inventory: impl Fn(Instant) -> io::Result<HygieneInventory> + 'a,
) -> impl Fn(&Path) -> io::Result<bool> + 'a {
    let snapshot = RefCell::new(None);
    move |path| {
        if clock() >= end {
            return Ok(false);
        }
        let mut snapshot = snapshot.borrow_mut();
        let inventory = snapshot
            .get_or_insert_with(|| inventory(end))
            .as_ref()
            .map_err(|error| io::Error::new(error.kind(), error.to_string()))?;
        Ok(!inventory.blocks(path))
    }
}

/// One snapshot protects the whole reap phase while the deadline still bounds each removal.
#[test]
fn alpha_regression_work_copy_cleanup_reuses_one_snapshot() {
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
    assert_eq!(reads.get(), 1);
    clock.set(end);
    assert!(!check(path).unwrap());
    assert_eq!(reads.get(), 1);
}
