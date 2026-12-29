use super::*;
use serde_json::json;

#[derive(Default)]
struct Forge {
    reads: usize,
    rows: Vec<Value>,
    fail: bool,
    read_delay: Duration,
}

impl Github for Forge {
    fn pages(&mut self, _: &str, _: Option<&str>) -> Result<Vec<Value>, String> {
        unreachable!()
    }

    fn inventory(&mut self, _: &str, field: &str) -> Result<Vec<Value>, String> {
        assert_eq!(field, "jobs");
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
        unreachable!()
    }

    fn rerun(&mut self, _: u64) -> Result<(), String> {
        unreachable!()
    }
}

/// Supply a completed job from the pinned endpoint without a redundant attempt number.
fn job(id: u64) -> Value {
    json!({"id":id,"run_id":7,"name":"Tests","status":"completed","conclusion":"failure"})
}

/// A reader with no wait budget can still obtain the pinned jobs live.
#[test]
fn busy_attempt_fill_falls_back_to_live_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let mut store = Store::new(dir.path(), "example/repo");
    store.fill_wait = Duration::ZERO;
    fs::create_dir_all(&store.dir).unwrap();
    let path = store.path("jobs/7/1");
    let _fill = crate::atomic::lock_for(&store.stripe(&path), Duration::ZERO).unwrap();
    let mut row = job(9);
    row["run_attempt"] = json!(1);
    let mut gh = Forge {
        rows: vec![row],
        ..Forge::default()
    };

    assert_eq!(
        store.completed_attempt_jobs(&mut gh, 7, 1).unwrap(),
        gh.rows
    );
    assert_eq!(gh.reads, 1);
    assert!(!path.exists());
}

/// Concurrent readers of one attempt share the upstream read.
#[test]
fn concurrent_misses_for_one_attempt_read_once() {
    let dir = tempfile::tempdir().unwrap();
    let start = std::sync::Barrier::new(2);
    let read = || {
        let store = Store::new(dir.path(), "example/repo");
        let mut gh = Forge {
            rows: vec![job(9)],
            read_delay: Duration::from_millis(200),
            ..Forge::default()
        };
        start.wait();
        assert_eq!(
            store.completed_attempt_jobs(&mut gh, 7, 1).unwrap(),
            gh.rows
        );
        gh.reads
    };
    std::thread::scope(|scope| {
        let first = scope.spawn(read);
        let second = scope.spawn(read);
        assert_eq!(first.join().unwrap() + second.join().unwrap(), 1);
    });
}

/// Only complete, matching inventories are reused, including jobs that omit the attempt.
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
    gh.rows = vec![job(9)];
    gh.rows[0]["status"] = json!("in_progress");
    for _ in 0..2 {
        read(&mut gh, 1).unwrap();
    }
    assert_eq!(gh.reads, 5);
    gh.rows[0]["status"] = json!("completed");
    for _ in 0..2 {
        read(&mut gh, 1).unwrap();
    }
    assert_eq!(gh.reads, 6);
    gh.rows[0]["run_attempt"] = json!(1);
    for _ in 0..2 {
        assert!(read(&mut gh, 2).is_err());
    }
    assert_eq!(gh.reads, 8);
    gh.rows[0]["run_attempt"] = json!(2);
    for _ in 0..2 {
        read(&mut gh, 2).unwrap();
    }
    assert_eq!(gh.reads, 9);
}

/// Independent attempt fills survive concurrent publication and a damaged file is refetched.
#[test]
fn concurrent_attempt_fills_and_damaged_files() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::new(dir.path(), "example/repo");
    let read = |gh: &mut Forge, attempt| store.completed_attempt_jobs(gh, 7, attempt).unwrap();
    std::thread::scope(|scope| {
        for attempt in [1, 2] {
            scope.spawn(move || {
                let mut gh = Forge {
                    rows: vec![job(attempt)],
                    ..Forge::default()
                };
                assert_eq!(read(&mut gh, attempt), gh.rows);
            });
        }
    });
    let mut gh = Forge {
        rows: vec![job(9)],
        ..Forge::default()
    };
    assert_eq!(
        [read(&mut gh, 1), read(&mut gh, 2)],
        [vec![job(1)], vec![job(2)]]
    );
    assert_eq!(gh.reads, 0);
    fs::write(store.path("jobs/7/1"), b"{").unwrap();
    assert_eq!(
        [read(&mut gh, 1), read(&mut gh, 1)],
        [vec![job(9)], vec![job(9)]]
    );
    assert_eq!(gh.reads, 1);
}
