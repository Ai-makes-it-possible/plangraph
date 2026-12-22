//! A hygiene pass makes progress on a slow host and leaves small records.
#![cfg(target_os = "linux")]
#[path = "support/disk_hygiene.rs"]
#[allow(dead_code)]
mod support;
use pg_worker_core::{
    disk_hygiene::{
        reclaim_with_final_protection, Budget, Candidate, Device, HygieneInventory, HygieneReport,
        ReclaimChecks, Thresholds,
    },
    disk_runtime::write_hygiene_report,
};
use serde_json::{json, Value};
use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

/// Which of the two candidate checks fails for the larger candidate.
#[derive(Clone, Copy, PartialEq)]
enum At {
    FirstCheck,
    Removal,
}

/// Run one pass over two idle directories whose larger one fails a check with `kind`.
fn pass(at: At, kind: io::ErrorKind) -> (bool, HygieneReport, [PathBuf; 2], tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let cutoff = SystemTime::now();
    let candidates = [("slow", 65536), ("next", 4096)].map(|(name, size)| {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        fs::write(path.join("data"), vec![0u8; size]).unwrap();
        for entry in [path.join("data"), path.clone()] {
            let file = fs::File::open(entry).unwrap();
            file.set_modified(cutoff - Duration::from_secs(3600))
                .unwrap();
        }
        Candidate::new(path, root.clone(), cutoff).unwrap()
    });
    let paths = candidates.each_ref().map(|item| item.path.clone());
    let mut report = HygieneReport::new(Duration::ZERO, false);
    let id = root.metadata().unwrap().dev();
    let mut device = Device::new(id, root.clone(), Some(150), Thresholds::default());
    device.cleanup_floor_bytes = 200;
    report.devices.insert(id, device);
    let start = Instant::now();
    let clock = || start;
    let budget = Budget::new(start, &clock);
    let check = |now: At, item: &Candidate| {
        if now == at && item.path == paths[0] {
            Err(io::Error::from(kind))
        } else {
            Ok(None)
        }
    };
    let usable = reclaim_with_final_protection(
        &mut report,
        candidates.into(),
        &budget,
        &ReclaimChecks {
            protection: &|item, _| check(At::FirstCheck, item),
            inventory: &|_| Ok(HygieneInventory::default()),
            space: &|_| Ok(150),
        },
        &|item, _| check(At::Removal, item),
        Some(&root),
    );
    (usable, report, paths, tmp)
}

#[test]
fn a_timed_out_check_keeps_only_that_candidate() {
    for at in [At::FirstCheck, At::Removal] {
        let (usable, report, [slow, next], _tmp) = pass(at, io::ErrorKind::TimedOut);
        assert!(usable, "{report:?}");
        assert_eq!(report.summary.error, None);
        assert!(slow.exists() && !next.exists(), "{report:?}");
        let kept: Vec<_> = report.kept.iter().map(|r| (&r.path, r.reason)).collect();
        assert_eq!(kept, [(&slow, "run_budget")]);
        assert!(report.budget_exhausted);
    }
}

#[test]
fn another_check_error_still_stops_the_pass() {
    for at in [At::FirstCheck, At::Removal] {
        let (usable, report, paths, _tmp) = pass(at, io::ErrorKind::PermissionDenied);
        assert!(!usable);
        assert!(report.summary.error.is_some());
        assert!(paths.iter().all(|path| path.exists()));
        assert!(report.kept.iter().all(|r| r.reason == "probe_unavailable"));
    }
}

#[test]
fn a_pass_has_time_for_slow_discovery_and_ends_before_the_next_timer_tick() {
    let start = Instant::now();
    let budget = Budget::new(start, &Instant::now);
    let limits = [budget.rank_for, budget.first_for, budget.pass_for];
    assert_eq!(limits.map(|limit| limit.as_secs()), [180, 240, 900]);
}

#[test]
fn the_journal_keeps_the_newest_whole_rows_that_fit_into_fifty_megabytes() {
    let tmp = tempfile::tempdir().unwrap();
    let journal = tmp.path().join("disk-hygiene.ndjson");
    let row = |n: usize| format!("{{\"n\":{n},\"pad\":\"{}\"}}\n", "x".repeat(999_980));
    let old: String = (10..70).map(row).collect();
    fs::write(&journal, &old).unwrap();
    let next = write_hygiene_report(tmp.path(), &json!({"ts": 1})).unwrap();
    let kept = fs::read_to_string(&journal).unwrap();
    let fit = (50_000_000 - next.len() - 1) / row(10).len();
    let expected: String = (70 - fit..70).map(row).collect();
    let next = String::from_utf8(next).unwrap();
    assert!(
        kept == format!("{expected}{next}\n"),
        "{} bytes",
        kept.len()
    );
    let mode = fs::metadata(&journal).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);

    // A journal that fits exactly with the next row is not cut.
    let exact = format!("{}\n", "x".repeat(50_000_000 - next.len() - 2));
    fs::write(&journal, &exact).unwrap();
    write_hygiene_report(tmp.path(), &json!({"ts": 1})).unwrap();
    let kept = fs::read_to_string(&journal).unwrap();
    assert!(kept == format!("{exact}{next}\n"), "{} bytes", kept.len());
}

#[test]
fn the_printed_line_counts_and_names_the_report_without_path_lists() {
    let (tmp, repo, root) = support::fixture();
    support::aged_rust_target(&root.join("clean"), 8192);
    let pins = tmp.path().join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let state = tmp.path().join("state");
    let mut command = support::hygiene_command(env!("CARGO_BIN_EXE_pg-disk-hygiene"), tmp.path());
    command.args(["--dry-run", "--repo"]).arg(&repo);
    command.arg("--root").arg(&root).arg("--pins").arg(pins);
    command.arg("--tmp-root").arg(tmp.path().join("scratch"));
    command.arg("--state").arg(&state);
    let output = support::capture(&mut command);
    let printed = String::from_utf8(output.stdout).unwrap();
    assert_eq!(printed.lines().count(), 1, "{printed}");
    let line: Value = serde_json::from_str(&printed).unwrap();
    let path = state.join("disk-hygiene.json");
    assert_eq!(line["report"], path.to_str().unwrap());
    let report: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for key in ["actions", "skipped", "kept"] {
        assert_eq!(line[key], report[key].as_array().unwrap().len(), "{key}");
    }
    for key in [
        "started_at",
        "dry_run",
        "freed_bytes",
        "would_free_bytes",
        "error",
    ] {
        assert_eq!(line[key], report[key], "{key}");
    }
    assert_eq!(line.as_object().unwrap().len(), 9, "{printed}");
    let target = root.join("clean/rust/target");
    assert!(report.to_string().contains(target.to_str().unwrap()));
    assert!(!printed.contains(root.to_str().unwrap()), "{printed}");
}

/// A 7.6 GB tmpfs with 17 percent used is healthy; a floor stated by the operator stands.
#[test]
fn a_small_mount_caps_the_built_in_floors_at_a_tenth_of_its_size() {
    let total = 7_600_000_000;
    let small = Thresholds::default().for_filesystem(total);
    assert_eq!(small.alarm_free_bytes, total / 4 + 1);
    assert_eq!(small.cleanup_free_bytes, total / 5 + 1);
    assert!(total * 83 / 100 >= small.alarm_free_bytes.max(small.cleanup_free_bytes));
    let stated = Thresholds {
        alarm_free_bytes: 3_000_000_000,
        cleanup_free_bytes: u64::MAX,
    };
    let kept = stated.for_filesystem(total);
    assert_eq!(kept.alarm_free_bytes, stated.alarm_free_bytes);
    assert_eq!(kept.cleanup_free_bytes, stated.cleanup_free_bytes);
}
