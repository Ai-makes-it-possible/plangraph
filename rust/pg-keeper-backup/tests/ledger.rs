//! The ledger stays one record per line, and only whole records are read.

use pg_keeper_backup::{docker::Docker, ledger, names, publish_dump};
use std::process::Command;

#[test]
fn a_line_that_an_interrupted_run_left_open_is_ended_first() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("backups");
    std::fs::create_dir(&dir).unwrap();
    // cut in the middle of the file name
    let open = "20261106T2000Z seq=19200 size=4 sha256=0 verified=yes file=keeper-schema-se";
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
    assert_eq!(ledger::passed(&text).count(), 1, "{text}");
}

#[test]
fn only_a_whole_line_with_one_record_counts_as_a_passed_restore_test() {
    let name = names::dump_name(1, 1_700_000_000);
    let record = |day: u32, verified: &str| {
        format!("202611{day:02}T2000Z seq=1 size=4 sha256=0 verified={verified} file={name}")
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
    let copies = format!("20261107T2000Z seq=1 sha256=0 copied=a failed=- file={name}\n");
    assert!(times(&copies).is_empty(), "{copies}");
    // an ended line whose file name was cut off anywhere
    let whole = record(8, "yes");
    let start = whole.len() - name.len();
    for cut in start..whole.len() {
        let line = format!("{}\n", &whole[..cut]);
        assert!(times(&line).is_empty(), "{line}");
    }
    // the file name has to be one that the result can have
    let (skipped, failed) = (names::skipped(&name), format!("{name}.unverified"));
    for (verified, file, counts) in [
        ("yes", &name, 1),
        ("yes", &skipped, 0),
        ("yes", &failed, 0),
        ("skipped", &skipped, 1),
        // an earlier release gave a dump without the test a plain name
        ("skipped", &name, 1),
        ("skipped", &failed, 0),
        ("no", &failed, 1),
        ("no", &name, 0),
        ("ye", &name, 0),
    ] {
        let line = format!("{}\n", record(9, verified).replace(&name, file));
        assert_eq!(ledger::records(&line).count(), counts, "{line}");
    }
}

#[test]
fn the_last_record_of_a_file_says_whether_it_was_tested() {
    let [a, b] = [1, 2].map(|seq| names::dump_name(seq, 1_700_000_000));
    let line = |verified: &str, file: &str| {
        format!("20261101T2000Z seq=1 size=4 sha256=0 verified={verified} file={file}\n")
    };
    // the last line lost the `.unverified` of its name and says nothing about `a`
    let text = [
        line("skipped", &a),
        line("skipped", &b),
        line("yes", &b),
        line("no", &a),
    ]
    .concat();
    assert_eq!(
        ledger::untested(&text).into_iter().collect::<Vec<_>>(),
        [a.as_str()]
    );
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

#[test]
fn a_record_that_lacks_only_its_newline_is_not_written_again_by_a_retry() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("backups");
    let pg = Docker {
        program: env!("CARGO_BIN_EXE_fake-docker").into(),
        image: "postgres:17".into(),
    };
    let run = |at| publish_dump(&pg, &dir, "keeper", at, None, None).unwrap();
    let first = run(1_794_000_000);
    let path = dir.join(ledger::LEDGER_NAME);
    let whole = std::fs::read_to_string(&path).unwrap();
    // the append stopped before the newline
    std::fs::write(&path, whole.trim_end()).unwrap();
    assert_eq!(run(1_794_000_020).file, first.file);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), whole);
    // without the file, the record is not about the archive that the retry publishes
    std::fs::remove_file(dir.join(&first.file)).unwrap();
    let other = whole.trim_end().replace(&first.sha256, "0");
    std::fs::write(&path, other).unwrap();
    run(1_794_000_040);
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(ledger::records(&text).last().unwrap().sha256, first.sha256);
}
