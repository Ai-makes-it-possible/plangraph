//! The reads a reversal makes, and what a lost database connection turns into.
use super::*;
use pg_worker_core::executable_test_support::write_executable;

#[test]
fn a_reversal_reads_the_decisions_once_and_is_stamped_after_that_read() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    fixture.close_by_answer();
    let root = fixture.keeper.root.path().to_path_buf();
    let (log, slow) = (root.join("fetches"), root.join("upload-pack"));
    // A clone of its own, so that the merge scans of the other mirror are not counted.
    let clone = root.join("decisions-only");
    let source = fixture.source.to_str().unwrap();
    git(&root, &["clone", "-q", source, clone.to_str().unwrap()]);
    fixture.keeper.stop();
    let file = clone.join("DECISIONS.md");
    fixture.keeper.configure(json!({"decisions_file":file}));
    fixture.keeper.start();
    // Each fetch of the decisions takes two seconds and records when it went on.
    write_executable(
        &slow,
        format!(
            "#!/bin/sh\nsleep 2\ndate +%s >>'{}'\nexec git-upload-pack \"$@\"\n",
            log.display()
        ),
    );
    let setting = ["config", "remote.origin.uploadpack", slow.to_str().unwrap()];
    git(&clone, &setting);
    fixture.reverted("demo:ASK");
    let fetches = fs::read_to_string(log).unwrap();
    assert_eq!(fetches.lines().count(), 1, "{fetches}");
    let fetched: i64 = fetches.trim().parse().unwrap();
    let stamped = fixture.scalar(
        "SELECT floor(extract(epoch FROM ts::timestamptz))::bigint FROM events
         WHERE type='close_reverted'",
    );
    assert!(
        stamped >= fetched,
        "{stamped} is before the read at {fetched}"
    );
}

#[test]
fn a_claim_answers_503_when_the_connection_is_lost_in_the_lock_check() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    // The reversal lookup ends its own session, as a dropped connection does.
    fixture
        .keeper
        .db
        .batch_execute(
            "CREATE FUNCTION fixture_drop() RETURNS boolean LANGUAGE plpgsql VOLATILE AS $f$
             BEGIN
                 IF current_query() LIKE '%r.type=''close_reverted'' ORDER BY r.seq DESC%' THEN
                     PERFORM pg_terminate_backend(pg_backend_pid());
                 END IF;
                 RETURN true;
             END $f$;
             ALTER TABLE events RENAME TO events_held;
             CREATE VIEW events AS SELECT * FROM events_held WHERE (SELECT fixture_drop());",
        )
        .unwrap();
    let (status, refusal) = fixture.keeper.request(
        "POST",
        "/v1/claim",
        Some(&fixture.writer),
        json!({"key":"demo:NEXT"}),
    );
    assert_eq!(
        (status, refusal["error"].as_str()),
        (503, Some("unavailable")),
        "{refusal}"
    );
}
