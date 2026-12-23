//! Which dumps stay: 14 daily and 8 weekly, and none go without a passed restore test.

use pg_keeper_backup::{names, retention};
use std::path::Path;
use std::process::Command;
use std::sync::Barrier;

const NOW: u64 = 1_794_000_000; // Friday 2026-11-06T21:20Z

/// One name per day for `days` days back from `NOW`.
fn daily(days: u64) -> Vec<String> {
    (0..days)
        .map(|back| names::dump_name(19200, NOW - back * 86_400))
        .collect()
}

/// Run the real command line against the fake `docker` and return its report.
fn run(tmp: &Path, args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_pg-keeper-backup"))
        .args(args)
        .args(["--docker", env!("CARGO_BIN_EXE_fake-docker")])
        .env("FAKE_DOCKER_LOG", tmp.join("calls.log"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn retention_keeps_fourteen_daily_and_eight_weekly_dumps_and_other_names() {
    let mut all = daily(100);
    let earlier_today = names::dump_name(19199, NOW - 3_600);
    all.push(earlier_today.clone());
    for other in [
        "notes.txt",
        "other.dump",
        "keeper-schema-seq1-20261399T0000Z.dump",
    ] {
        all.push(other.to_owned());
    }
    let doomed = retention::plan(&all, 14);
    let kept: Vec<&String> = all[..101]
        .iter()
        .filter(|name| !doomed.contains(name))
        .collect();
    // 14 days back, then the Sundays of the weeks among the newest 8 that they do not cover.
    let want: Vec<String> = (0..14u64)
        .chain([19, 26, 33, 40, 47])
        .map(|back| names::dump_name(19200, NOW - back * 86_400))
        .collect();
    assert_eq!(kept, want.iter().collect::<Vec<_>>());
    assert!(doomed.contains(&earlier_today));
    assert!(
        doomed.iter().all(|name| all[..101].contains(name)),
        "{doomed:?}"
    );
}

#[test]
fn a_run_without_a_passed_restore_test_removes_no_dump() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("backups");
    std::fs::create_dir(&dir).unwrap();
    for name in daily(100) {
        std::fs::write(dir.join(name), "old").unwrap();
    }
    let at = dir.to_str().unwrap();
    assert!(run(tmp.path(), &["dump", "--dir", at]).contains("\npruned 0"));
    assert!(!run(tmp.path(), &["dump", "--verify", "--dir", at]).contains("\npruned 0"));
}

#[test]
fn a_dump_without_the_restore_test_is_never_counted_and_can_be_tested_by_hand() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("backups");
    let at = dir.to_str().unwrap();
    run(tmp.path(), &["dump", "--verify", "--dir", at]);
    run(tmp.path(), &["dump", "--dir", at]);
    let all: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    let counted = all.iter().filter(|n| names::parse(n).is_some()).count();
    assert_eq!(counted, 1, "{all:?}");
    assert!(retention::plan(&all, 14).is_empty(), "{all:?}");
    let skipped = all
        .iter()
        .find(|n| n.ends_with(".skipped.dump"))
        .expect("the dump without a restore test");
    let file = dir.join(skipped);
    run(
        tmp.path(),
        &["restore-test", "--file", file.to_str().unwrap()],
    );
}

#[test]
fn an_untested_dump_under_a_plain_name_neither_counts_nor_goes() {
    let tmp = tempfile::tempdir().unwrap();
    let tested = names::dump_name(19200, NOW - 3_600);
    let untested = names::dump_name(19201, NOW);
    let mut ledger = String::new();
    for (name, verified) in [(&tested, "yes"), (&untested, "skipped")] {
        std::fs::write(tmp.path().join(name), "old").unwrap();
        ledger += &format!(
            "{} seq=1 size=3 sha256=0 verified={verified} file={name}\n",
            names::stamp(NOW)
        );
    }
    let path = tmp.path().join("keeper-schema-ledger.txt");
    std::fs::write(&path, ledger).unwrap();
    assert!(retention::prune(tmp.path(), 14).unwrap().is_empty());
    assert!(tmp.path().join(&tested).exists() && tmp.path().join(&untested).exists());
    // a ledger that cannot be read is not an empty one
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(retention::prune(tmp.path(), 14).is_err());
    assert!(tmp.path().join(&tested).exists());
}

#[test]
fn two_runs_that_prune_at_once_both_succeed() {
    for _ in 0..5 {
        let tmp = tempfile::tempdir().unwrap();
        for name in daily(600) {
            std::fs::write(tmp.path().join(name), "old").unwrap();
        }
        let start = Barrier::new(2);
        std::thread::scope(|scope| {
            let runs = [(); 2].map(|()| {
                scope.spawn(|| {
                    start.wait();
                    retention::prune(tmp.path(), 14)
                })
            });
            for run in runs {
                run.join().unwrap().unwrap();
            }
        });
    }
}
