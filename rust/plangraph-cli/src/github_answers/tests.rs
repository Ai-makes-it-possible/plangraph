use super::*;
use serde_json::json;

#[derive(Default)]
struct Forge {
    reads: usize,
    rows: Vec<Value>,
    fail: bool,
    output: String,
    status: &'static str,
}

impl Github for Forge {
    fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        self.reads += 1;
        Ok(self.rows.clone())
    }

    fn inventory(&mut self, _: &str, _: &str) -> Result<Vec<Value>, String> {
        self.reads += 1;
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
        Ok(self.output.clone())
    }

    fn value(&mut self, endpoint: &str) -> Result<Value, String> {
        let attempt: u64 = endpoint.rsplit('/').next().unwrap().parse().unwrap();
        Ok(json!({"id":7,"run_attempt":attempt,"status":self.status}))
    }

    fn rerun(&mut self, _: u64) -> Result<(), String> {
        unreachable!()
    }
}

/// Run separate observations of a pinned attempt, including misses.
#[test]
fn only_complete_finished_attempts_survive_the_next_tick() {
    let dir = tempfile::tempdir().unwrap();
    let mut gh = Forge::default();
    let read = |gh: &mut Forge, attempt, completed: bool| {
        gh.status = if completed {
            "completed"
        } else {
            "in_progress"
        };
        let mut cached = Cached::new(gh, "example/repo", dir.path());
        let pinned = format!("actions/runs/7/attempts/{attempt}");
        cached.value(&pinned).unwrap();
        cached.pages(&format!("{pinned}/jobs?per_page=100"), Some("jobs"))
    };
    for _ in 0..2 {
        assert!(read(&mut gh, 1, true).unwrap().is_empty());
    }
    assert_eq!(gh.reads, 2);
    gh.fail = true;
    assert!(read(&mut gh, 1, true).is_err());
    gh.fail = false;
    gh.rows =
        vec![json!({"id":9,"run_id":7,"run_attempt":1,"name":"Tests","status":"in_progress"})];
    for _ in 0..2 {
        read(&mut gh, 1, false).unwrap();
    }
    assert_eq!(gh.reads, 5);
    gh.rows[0]["status"] = json!("completed");
    gh.rows[0]["conclusion"] = json!("success");
    for _ in 0..2 {
        read(&mut gh, 1, true).unwrap();
    }
    assert_eq!(gh.reads, 6);
    gh.rows[0]["run_attempt"] = json!(2);
    read(&mut gh, 2, true).unwrap();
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
    let mut store = Store::new(dir.path(), "example/repo");
    for _ in 0..2 {
        store
            .checks(&mut gh, &head, &json!([[1, 1, "completed"]]))
            .unwrap();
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
        store.checks(&mut gh, &head, &mark).unwrap()[0]["conclusion"],
        "failure"
    );
    assert_eq!(gh.reads, 3);
    store.now += 600;
    store.checks(&mut gh, &head, &mark).unwrap();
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
