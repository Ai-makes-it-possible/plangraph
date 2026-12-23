//! The ready pair at cutover: nothing is started and the predecessor stays when it does not
//! hold.

use super::*;

fn old_session() -> Vec<Value> {
    vec![row(OLD, "routing-0001", Some("working"), 1)]
}

fn refused(dir: &Path, marker: &Path, host: &Fake, expected: &str) {
    let outcome = successor::run(host, &ctx(dir), marker);
    let Outcome::Failed(why) = outcome else {
        panic!("{expected}: {outcome:?}");
    };
    assert!(why.contains(expected), "{why}");
    assert_eq!(host.launches(), 0, "{expected}");
    assert!(
        !host
            .calls
            .borrow()
            .iter()
            .any(|c| c.contains("claude stop")),
        "{expected}"
    );
}

#[test]
fn snapshot_pair_blocks_launch_on_tamper_or_partial_marker() {
    // Only the card snapshot is corrupt, and then missing: the originals still match.
    for text in [Some("card bo"), None] {
        let dir = tempfile::tempdir().unwrap();
        let marker = setup(dir.path());
        let snapshot = dir.path().join("work/h.card.ready-snapshot.md");
        match text {
            Some(text) => fs::write(&snapshot, text).unwrap(),
            None => fs::remove_file(&snapshot).unwrap(),
        }
        let host = Fake::new(old_session(), vec![NEW1], vec![]);
        refused(dir.path(), &marker, &host, "h.card.ready-snapshot.md");
    }
    // A marker with one snapshot field commits to the whole pair.
    let dir = tempfile::tempdir().unwrap();
    let marker = setup(dir.path());
    let mut doc: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    doc.as_object_mut().unwrap().remove("card_snapshot");
    fs::write(&marker, doc.to_string()).unwrap();
    let host = Fake::new(old_session(), vec![NEW1], vec![]);
    refused(dir.path(), &marker, &host, "partial snapshot pair");
    // Intact snapshots start the successor although both originals are gone.
    let dir = tempfile::tempdir().unwrap();
    let marker = setup(dir.path());
    for original in ["work/h.md", "work/h.card.md"] {
        fs::remove_file(dir.path().join(original)).unwrap();
    }
    let host = Fake::new(old_session(), vec![NEW1], vec![]);
    assert_eq!(
        successor::run(&host, &ctx(dir.path()), &marker),
        Outcome::Started(NEW1.to_owned())
    );
    // The launcher is told which marker was checked.
    let sha = pg_worker_core::ready_pair::Marker::read(&marker)
        .unwrap()
        .sha256;
    let named = format!("--ready-marker {sha}");
    assert!(
        host.calls.borrow().iter().any(|call| call.contains(&named)),
        "{:?}",
        host.calls.borrow()
    );
}

#[test]
fn a_marker_replaced_during_the_step_is_left_to_its_own_step() {
    let dir = tempfile::tempdir().unwrap();
    let marker = setup(dir.path());
    let mut host = Fake::new(old_session(), vec![NEW1], vec![]);
    host.rewrite_on_check = Some(marker.clone());
    let outcome = successor::run(&host, &ctx(dir.path()), &marker);
    assert!(
        matches!(&outcome, Outcome::Skipped(why) if why.contains("ready marker changed")),
        "{outcome:?}"
    );
    assert_eq!(host.launches(), 0);
}

#[test]
fn late_notes_that_cannot_be_written_stop_the_launch_until_a_retry_writes_them() {
    let dir = tempfile::tempdir().unwrap();
    let marker = setup(dir.path());
    let work = dir.path().join("work");
    fs::write(work.join("h.md"), "snapshot body\nedited after ready\n").unwrap();
    fs::create_dir(work.join("h.late-notes.md")).unwrap();
    let host = Fake::new(old_session(), vec![NEW1], vec![]);
    refused(dir.path(), &marker, &host, "late notes not written");
    fs::remove_dir(work.join("h.late-notes.md")).unwrap();
    assert_eq!(
        successor::run(&host, &ctx(dir.path()), &marker),
        Outcome::Started(NEW1.to_owned())
    );
    let notes = fs::read_to_string(work.join("h.late-notes.md")).unwrap();
    assert!(notes.contains("+ edited after ready"), "{notes}");
}

#[test]
fn a_named_prompt_file_that_cannot_be_read_keeps_the_previous_prompt() {
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    let restart = dir.path().join("state/launch/routing.restart.md");
    fs::write(&restart, "the previous prompt\n").unwrap();
    let binary = dir.path().join("work/binary");
    fs::write(&binary, [0xff, 0xfe, 0x00]).unwrap();
    let host = Fake::new(vec![], vec![NEW1], vec![]);
    for (source, kind) in [
        (dir.path().join("work/gone.md"), "original_missing"),
        (binary, "original_unreadable"),
    ] {
        let spec = json!({"model": "m", "effort": "e", "prompt_file": source, "cwd": "/work"});
        let error = super::super::lifecycle::launch(
            &host,
            &ctx(dir.path()),
            "routing",
            &spec,
            Path::new("/b.md"),
            false,
        )
        .unwrap_err();
        assert!(error.starts_with(kind), "{error}");
    }
    assert_eq!(host.launches(), 0);
    assert_eq!(
        fs::read_to_string(&restart).unwrap(),
        "the previous prompt\n"
    );
}
