//! Process protection for the disposable work-copy reaper.
use pg_worker_core::disk_hygiene::{Guards, HygieneInventory};
use std::{io, path::Path, time::Instant};

/// Refresh pins, live ownership and process evidence for each removal.
pub(super) fn guard<'a>(
    end: Instant,
    clock: &'a dyn Fn() -> Instant,
    pins: &'a Path,
    state: &'a Path,
    inventory: impl Fn(Instant) -> io::Result<HygieneInventory> + 'a,
) -> impl Fn(&Path) -> io::Result<bool> + 'a {
    move |path| {
        if clock() >= end {
            return Ok(false);
        }
        let inventory = inventory(end)?;
        let guards = Guards::load(pins, state)?;
        Ok(clock() < end && !inventory.blocks(path) && !guards.protects(path))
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
    let state = tempfile::tempdir().unwrap();
    let pins = state.path().join("pins.json");
    std::fs::write(&pins, "[]").unwrap();
    let check = guard(end, &clock, &pins, state.path(), |_| {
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
    let state = tempfile::tempdir().unwrap();
    let pins = state.path().join("pins.json");
    std::fs::write(&pins, "[]").unwrap();
    let check = guard(end, &clock_read, &pins, state.path(), |_| {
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

/// A pin written after discovery protects the checkout at removal time.
#[test]
fn round3_copy_cleanup_rereads_pins() {
    let state = tempfile::tempdir().unwrap();
    let pins = state.path().join("pins.json");
    let checkout = state.path().join("checkout");
    let now = Instant::now();
    let clock = || now;
    std::fs::write(&pins, "[]").unwrap();
    let check = guard(
        now + std::time::Duration::from_secs(1),
        &clock,
        &pins,
        state.path(),
        |_| Ok(HygieneInventory::default()),
    );
    assert!(check(&checkout).unwrap());
    std::fs::write(&pins, serde_json::to_vec(&[&checkout]).unwrap()).unwrap();
    assert!(!check(&checkout).unwrap());
    std::fs::write(&pins, "[]").unwrap();
    let run = state.path().join("runs/run-fixture");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::write(
        run.join("record.json"),
        serde_json::to_vec(&serde_json::json!({"status":"running","cwd":checkout})).unwrap(),
    )
    .unwrap();
    assert!(!check(&checkout).unwrap());
}

/// A registry outage leaves the pressure pass and its filesystem measurements intact.
#[test]
fn round3_copy_registry_outage_preserves_disk_report() {
    use super::{execute_with, Budget};
    use std::{fs, process::Command, time::Duration};

    const CHILD: &str = "PLANGRAPH_TEST_COPY_REGISTRY_OUTAGE";
    if std::env::var_os(CHILD).is_none() {
        let result = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "copies::round3_copy_registry_outage_preserves_disk_report",
            ])
            .env(CHILD, "1")
            .env("PLANGRAPH_WORK_COPY_DSN", "invalid registry fixture")
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path();
    let repo = root.join("repo");
    let pins = root.join("pins.json");
    fs::create_dir(&repo).unwrap();
    fs::write(&pins, "[]").unwrap();
    assert!(pg_worker_core::git_test_support::command(&repo)
        .args(["init", "--quiet"])
        .status()
        .unwrap()
        .success());
    let args = [
        "--repo",
        repo.to_str().unwrap(),
        "--root",
        root.to_str().unwrap(),
        "--pins",
        pins.to_str().unwrap(),
        "--dry-run",
    ]
    .map(str::to_owned);
    let report = execute_with(
        &args,
        crate::release::ReleasePolicy::Unrestricted,
        root,
        root,
        &root.join("units"),
        vec![],
        (&[], true),
        &Budget::new(Instant::now(), &Instant::now),
        Duration::ZERO,
        |_| Ok(HygieneInventory::default()),
        |_| {
            Ok(pg_worker_core::disk_runtime::DiskSpace {
                free: 100 << 30,
                total: 200 << 30,
            })
        },
        || Ok((vec![], vec![], None)),
        Default::default(),
    )
    .unwrap();
    assert!(!report.devices.is_empty());
    assert!(report
        .summary
        .skipped
        .iter()
        .any(|reason| reason.contains("invalid work-copy registry DSN")));
}
