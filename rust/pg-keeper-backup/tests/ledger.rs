//! The ledger stays one record per line, and only whole records are read.

use pg_keeper_backup::{ledger, names};
use std::process::Command;

#[test]
fn a_line_that_an_interrupted_run_left_open_is_ended_first() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("backups");
    std::fs::create_dir(&dir).unwrap();
    let open = "20261106T2000Z seq=19200 size=4 sha256=0 verified=yes ";
    std::fs::write(dir.join(ledger::LEDGER_NAME), open).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_pg-keeper-backup"))
        .args(["dump", "--verify", "--dir"])
        .arg(&dir)
        .args(["--docker", env!("CARGO_BIN_EXE_fake-docker")])
        .env("FAKE_DOCKER_LOG", tmp.path().join("calls.log"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let text = std::fs::read_to_string(dir.join(ledger::LEDGER_NAME)).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert_eq!(lines[0], open);
    assert!(lines[1].contains(" verified=yes file=keeper-"), "{text}");
}

#[test]
fn only_a_whole_line_with_one_record_counts_as_a_passed_restore_test() {
    let record = |day: u32, verified: &str| {
        format!("202611{day:02}T2000Z seq=1 size=4 sha256=0 verified={verified} file=x")
    };
    let times = |text: &str| ledger::passed(text).collect::<Vec<_>>();
    let at = |day: u32| names::unix_secs(&format!("202611{day:02}T2000Z")).unwrap();
    let good = format!(
        "{}\n{}\n{}\n",
        record(1, "yes"),
        record(2, "skipped"),
        record(3, "yes")
    );
    assert_eq!(times(&good), [at(1), at(3)]);
    // an interrupted line joined with the next one, and one that has no end yet
    let joined = format!(
        "{} {}\n",
        "20261104T2000Z seq=1 size=4 sha256=0 verified=yes",
        record(5, "skipped")
    );
    assert!(times(&joined).is_empty(), "{joined}");
    assert!(times(&record(6, "yes")).is_empty());
    assert!(times("20261107T2000Z seq=1 sha256=0 copied=a failed=- file=x\n").is_empty());
}

#[test]
fn a_date_that_does_not_exist_has_no_time() {
    assert!(names::unix_secs("20280229T0000Z").is_some());
    for bad in ["20260229T0000Z", "20260231T0000Z", "20260431T1200Z"] {
        assert_eq!(names::unix_secs(bad), None, "{bad}");
    }
}

#[test]
fn a_ledger_line_that_cannot_be_written_ends_the_run_and_removes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("backups");
    // A folder where the ledger file should be makes every append fail.
    std::fs::create_dir_all(dir.join(ledger::LEDGER_NAME)).unwrap();
    for day in 0..20 {
        let old = names::dump_name(19200, 1_700_000_000 + day * 86_400);
        std::fs::write(dir.join(old), "old").unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_pg-keeper-backup"))
        .args(["dump", "--verify", "--dir"])
        .arg(&dir)
        .args(["--docker", env!("CARGO_BIN_EXE_fake-docker")])
        .env("FAKE_DOCKER_LOG", tmp.path().join("calls.log"))
        .output()
        .unwrap();
    assert!(!out.status.success(), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("ledger:"),
        "{out:?}"
    );
    // published before its line, under a name that says by itself that it passed
    let dumps = std::fs::read_dir(&dir)
        .unwrap()
        .filter(|e| names::parse(e.as_ref().unwrap().file_name().to_str().unwrap()).is_some())
        .count();
    assert_eq!(dumps, 21);
}
