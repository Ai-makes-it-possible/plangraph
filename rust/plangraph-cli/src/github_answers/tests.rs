use super::*;
use serde_json::json;

#[derive(Default)]
struct Forge {
    reads: usize,
    rows: Vec<Value>,
    fail: bool,
    output: String,
    read_delay: std::time::Duration,
}

impl Github for Forge {
    fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        self.reads += 1;
        Ok(self.rows.clone())
    }

    fn inventory(&mut self, _: &str, _: &str) -> Result<Vec<Value>, String> {
        self.reads += 1;
        std::thread::sleep(self.read_delay);
        if self.fail {
            return Err("incomplete listing".into());
        }
        Ok(self.rows.clone())
    }

    fn page(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        unreachable!()
    }

    fn log(&mut self, _: u64) -> Result<String, String> {
        self.reads += 1;
        std::thread::sleep(self.read_delay);
        Ok(self.output.clone())
    }

    fn rerun(&mut self, _: u64) -> Result<(), String> {
        unreachable!()
    }
}

/// Persist only scrubbed log text in a private file.
#[test]
fn cached_log_is_scrubbed_before_it_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path(), "example/repo");
    let credential = "CI_PASSWORD=fixture-only";
    let mut gh = Forge {
        output: format!("{credential}\ntest example ... FAILED"),
        ..Forge::default()
    };
    let job = json!({"id":9,"status":"completed"});
    store.log(&mut gh, &job, 9).unwrap();

    let path = store.path("log/9");
    let saved = fs::read_to_string(&path).unwrap();
    assert!(!saved.contains("fixture-only"));
    assert!(saved.contains("[REDACTED]"));
    assert!(saved.contains("test example ... FAILED"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(
        store.log(&mut gh, &job, 9).unwrap(),
        "[REDACTED]\ntest example ... FAILED"
    );
    assert_eq!(gh.reads, 1);
}

/// Concurrent readers of the same log or attempt share the upstream read.
#[test]
fn concurrent_misses_for_one_log_or_attempt_read_once() {
    for log in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let start = std::sync::Barrier::new(2);
        let read = || {
            let store = Store::new(dir.path(), "example/repo");
            let mut gh = Forge {
                output: "shared log".into(),
                rows: vec![json!({"id":9,"run_id":7,"run_attempt":1,
                    "name":"Tests","status":"completed","conclusion":"success"})],
                read_delay: std::time::Duration::from_millis(200),
                ..Forge::default()
            };
            start.wait();
            if log {
                let job = json!({"id":9,"status":"completed"});
                assert_eq!(store.log(&mut gh, &job, 9).unwrap(), "shared log");
            } else {
                assert_eq!(
                    store.completed_attempt_jobs(&mut gh, 7, 1).unwrap(),
                    gh.rows
                );
            }
            gh.reads
        };
        std::thread::scope(|scope| {
            let first = scope.spawn(read);
            let second = scope.spawn(read);
            assert_eq!(first.join().unwrap() + second.join().unwrap(), 1);
        });
    }
}

/// Run separate observations of a pinned attempt, including misses.
#[test]
fn only_complete_pinned_job_lists_survive_the_next_read() {
    let dir = tempfile::tempdir().unwrap();
    let mut gh = Forge::default();
    let read = |gh: &mut Forge, attempt| {
        Store::new(dir.path(), "example/repo").completed_attempt_jobs(gh, 7, attempt)
    };
    for _ in 0..2 {
        assert!(read(&mut gh, 1).unwrap().is_empty());
    }
    assert_eq!(gh.reads, 2);
    gh.fail = true;
    assert!(read(&mut gh, 1).is_err());
    gh.fail = false;
    gh.rows =
        vec![json!({"id":9,"run_id":7,"run_attempt":1,"name":"Tests","status":"in_progress"})];
    for _ in 0..2 {
        read(&mut gh, 1).unwrap();
    }
    assert_eq!(gh.reads, 5);
    gh.rows[0]["status"] = json!("completed");
    gh.rows[0]["conclusion"] = json!("success");
    for _ in 0..2 {
        read(&mut gh, 1).unwrap();
    }
    assert_eq!(gh.reads, 6);
    gh.rows[0]["run_attempt"] = json!(2);
    read(&mut gh, 2).unwrap();
    assert_eq!(gh.reads, 7);
}

/// A rerun marker or expiry forces a diagnostic refresh, and gates always read live.
#[test]
fn check_reruns_expire_and_gate_reads_are_live() {
    let dir = tempfile::tempdir().unwrap();
    let head = "a".repeat(40);
    let mut gh = Forge {
        rows: vec![json!({"id":9,"head_sha":head,"name":"Tests","app":{"id":1},
            "status":"completed","conclusion":"success","completed_at":"2026-01-01T00:00:00Z"})],
        ..Forge::default()
    };
    let store = Store::new(dir.path(), "example/repo");
    let first = json!([[1, 1, "completed"]]);
    for _ in 0..2 {
        store.checks(&mut gh, &head, Some(&first)).unwrap();
    }
    assert_eq!(gh.reads, 1);
    gh.rows[0]["conclusion"] = json!("failure");
    assert!(matches!(
        crate::oversight::checks::ready::gates(&mut gh, &head, &[("Tests".into(), Some(1))])
            .unwrap(),
        crate::oversight::checks::ready::Gate::Red(_)
    ));
    assert_eq!(gh.reads, 2);
    let mark = json!([[1, 2, "completed"]]);
    assert_eq!(
        store.checks(&mut gh, &head, Some(&mark)).unwrap()[0]["conclusion"],
        "failure"
    );
    assert_eq!(gh.reads, 3);
    let expired = chrono::Utc::now().timestamp() - 600;
    let bytes = serde_json::to_vec(&(expired, &mark, &gh.rows)).unwrap();
    fs::write(store.path(&format!("checks/{head}")), bytes).unwrap();
    store.checks(&mut gh, &head, Some(&mark)).unwrap();
    assert_eq!(gh.reads, 4);
}

/// Private atomic files survive overlapping job writers and recover from damage.
#[test]
fn concurrent_logs_and_damaged_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path(), "example/repo");
    let read = |gh: &mut Forge, id| {
        store
            .log(gh, &json!({"id":id,"status":"completed"}), id)
            .unwrap()
    };
    std::thread::scope(|scope| {
        for id in [1, 2] {
            scope.spawn(move || {
                let mut gh = Forge {
                    output: format!("job {id}"),
                    ..Forge::default()
                };
                assert_eq!(read(&mut gh, id), gh.output);
            });
        }
    });
    let mut gh = Forge {
        output: "recovered log".into(),
        ..Forge::default()
    };
    assert_eq!([read(&mut gh, 1), read(&mut gh, 2)], ["job 1", "job 2"]);
    assert_eq!(gh.reads, 0);
    fs::write(store.path("log/1"), b"{").unwrap();
    assert_eq!(
        [read(&mut gh, 1), read(&mut gh, 1)],
        ["recovered log", "recovered log"]
    );
    assert_eq!(gh.reads, 1);
}
