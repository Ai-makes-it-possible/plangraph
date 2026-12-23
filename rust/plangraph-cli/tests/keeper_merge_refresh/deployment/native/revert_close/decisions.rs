//! The reads a reversal makes, and what a lost database connection turns into.
use super::*;
use pg_worker_core::executable_test_support::write_executable;

/// `db_pg._WRITE_LOCK`, the Keeper's writer lock.
const WRITE_LOCK: u32 = 0x706701;

impl Fixture {
    /// Give the daemon a decisions clone of its own, so that the merge scans of the other mirror
    /// are not counted. Each fetch of it appends a line to the returned log and runs `during`.
    fn recorded_decisions(&mut self, during: &str) -> (PathBuf, PathBuf) {
        let root = self.keeper.root.path().to_path_buf();
        let (log, script) = (root.join("fetches"), root.join("upload-pack"));
        let clone = root.join("decisions-only");
        let source = self.source.to_str().unwrap();
        git(&root, &["clone", "-q", source, clone.to_str().unwrap()]);
        self.keeper.stop();
        let file = clone.join("DECISIONS.md");
        self.keeper.configure(json!({"decisions_file":file}));
        self.keeper.start();
        write_executable(
            &script,
            format!(
                "#!/bin/sh\necho fetched >>'{}'\n{during}\nexec git-upload-pack \"$@\"\n",
                log.display()
            ),
        );
        let setting = [
            "config",
            "remote.origin.uploadpack",
            script.to_str().unwrap(),
        ];
        git(&clone, &setting);
        (clone, log)
    }

    /// Revert `key` while the test holds the writer lock, and run `meanwhile` once the decisions
    /// are read and the request waits for that lock.
    fn revert_behind_writer_lock(
        &mut self,
        key: &str,
        log: &std::path::Path,
        meanwhile: impl FnOnce(&mut Self),
    ) -> (u16, Value) {
        let lock = format!("{WRITE_LOCK}, hashtext(current_schema())");
        self.keeper
            .db
            .batch_execute(&format!("SELECT pg_advisory_lock({lock})"))
            .unwrap();
        // The read before the lock can take long on a loaded host; only the wait for it is bounded.
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(60)))
            .proxy(None)
            .build()
            .into();
        let url = format!("{}/v1/revert_close", self.keeper.base);
        let token = format!("Bearer {}", self.keeper.router);
        let body = json!({"key":key,"decision_id":"D-44","reason":"only the spec landed"});
        let request = thread::spawn(move || {
            let mut response = agent
                .post(&url)
                .header("Authorization", token)
                .send_json(body)
                .unwrap();
            let reply: Value = response.body_mut().read_json().unwrap();
            (response.status().as_u16(), reply)
        });
        let waiting = format!(
            "SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND NOT granted
             AND classid={WRITE_LOCK}::oid AND objid=hashtext(current_schema())::oid"
        );
        let deadline = Instant::now() + Duration::from_secs(30);
        while !(log.exists() && self.scalar(&waiting) > 0) {
            assert!(Instant::now() < deadline, "no read before the writer lock");
            thread::sleep(Duration::from_millis(20));
        }
        meanwhile(self);
        self.keeper
            .db
            .batch_execute(&format!("SELECT pg_advisory_unlock({lock})"))
            .unwrap();
        request.join().unwrap()
    }
}

#[test]
fn a_reversal_reads_the_decisions_once_and_is_stamped_under_the_writer_lock() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    fixture.close_by_answer();
    let (_, log) = fixture.recorded_decisions("");
    let mut released = 0;
    let (status, reply) = fixture.revert_behind_writer_lock("demo:ASK", &log, |fixture| {
        // Event times have whole seconds.
        thread::sleep(Duration::from_millis(1100));
        released = fixture.scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint");
    });
    assert_eq!(status, 200, "{reply}");
    let fetches = fs::read_to_string(log).unwrap();
    assert_eq!(fetches.lines().count(), 1, "{fetches}");
    let stamped = fixture.scalar(
        "SELECT floor(extract(epoch FROM ts::timestamptz))::bigint FROM events
         WHERE type='close_reverted'",
    );
    assert!(
        stamped >= released,
        "{stamped} is before the release at {released}"
    );
}

#[test]
fn a_go_row_that_arrives_before_the_writer_lock_belongs_to_the_reversal() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "closed", "{report}");
    let (clone, log) = fixture.recorded_decisions("");
    let head = fixture.delivery.clone();
    let (status, reply) = fixture.revert_behind_writer_lock("demo:MERGED", &log, |fixture| {
        fixture.record(&format!("| D-99 | operator | GO #1 GO-HEAD {head} |\n"));
        // Another reader of the same clone brings the row in.
        git(&clone, &["fetch", "-q", "origin"]);
    });
    assert_eq!(status, 200, "{reply}");
    let floor = fixture.scalar(
        "SELECT (payload::jsonb->>'decision_floor')::bigint FROM events
         WHERE type='close_reverted'",
    );
    assert_eq!(floor, 99);
    let report = fixture.named_merge_close();
    assert_eq!(report["rows"][0]["action"], "refused", "{report}");
    assert!(report.to_string().contains("close_reverted"), "{report}");
}

#[test]
fn a_decisions_file_that_keeps_changing_is_read_four_times_and_nothing_is_written() {
    let Some(mut fixture) = Fixture::new() else {
        return;
    };
    fixture.close_by_answer();
    // Every read finds the configured file touched by the time the writer lock is held.
    let file = fixture
        .keeper
        .root
        .path()
        .join("decisions-only/DECISIONS.md");
    let (_, log) = fixture.recorded_decisions(&format!("touch '{}'", file.display()));
    let events = "SELECT count(*) FROM events";
    let written = fixture.scalar(events);
    let (status, refusal) = fixture.revert("demo:ASK", "only the spec landed");
    assert_eq!(status, 503, "{refusal}");
    assert_eq!(refusal["msg"], "the decisions file does not hold still");
    let fetches = fs::read_to_string(log).unwrap();
    assert_eq!(fetches.lines().count(), 4, "{fetches}");
    // The refusal itself is audited; no event follows it.
    assert_eq!(fixture.scalar(events), written);
    assert_eq!(fixture.state("demo:ASK"), "done");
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
