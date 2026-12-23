//! Which dumps stay: 14 daily and 8 weekly, and none go without a passed restore test.

use pg_keeper_backup::{names, retention};
use std::process::Command;

const NOW: u64 = 1_794_000_000; // Friday 2026-11-06T21:20Z

/// One name per day for `days` days back from `NOW`.
fn daily(days: u64) -> Vec<String> {
    (0..days)
        .map(|back| names::dump_name(19200, NOW - back * 86_400))
        .collect()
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
    let run = |verify: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_pg-keeper-backup"))
            .arg("dump")
            .args(verify)
            .arg("--dir")
            .arg(&dir)
            .args(["--docker", env!("CARGO_BIN_EXE_fake-docker")])
            .env("FAKE_DOCKER_LOG", tmp.path().join("calls.log"))
            .env_remove("PG_KEEPER_BACKUP_COPY_HOSTS")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    assert!(run(&[]).contains("\npruned 0"));
    // another minute, so that the second run has a name of its own
    for name in std::fs::read_dir(&dir).unwrap() {
        let path = name.unwrap().path();
        let name = path.file_name().unwrap().to_str().unwrap();
        if names::parse(name).is_some() && std::fs::read(&path).unwrap() != b"old" {
            std::fs::remove_file(path).unwrap();
        }
    }
    assert!(!run(&["--verify"]).contains("\npruned 0"));
}
