use super::*;
use crate::session::restart::lifecycle::ReadyProcess;

struct DuringScan {
    host: Fake,
    changed: std::path::PathBuf,
    content: String,
    process: Option<ReadyProcess>,
    change_on: usize,
    scans: std::cell::Cell<usize>,
}

impl Host for DuringScan {
    fn ready_process(&self, row: &Value) -> io::Result<Option<ReadyProcess>> {
        if row["sessionId"] == NEW2 {
            let scan = self.scans.get() + 1;
            self.scans.set(scan);
            if scan == self.change_on {
                fs::write(&self.changed, &self.content)?;
            }
        }
        if row["sessionId"] == NEW1 && self.process.is_some() {
            return Ok(self.process.clone());
        }
        self.host.ready_process(row)
    }
    fn roster(&self) -> io::Result<Vec<Value>> {
        self.host.roster()
    }
    fn live(&self, row: &Value) -> bool {
        self.host.live(row)
    }
    fn run(&self, argv: &[String]) -> io::Result<(i32, String)> {
        self.host.run(argv)
    }
    fn assistant_turn(&self, id: &str) -> bool {
        self.host.assistant_turn(id)
    }
    fn handoff_check(&self, sid: &str, role: &str) -> Result<(), String> {
        self.host.handoff_check(sid, role)
    }
    fn alert(&self, line: &str) {
        self.host.alert(line);
    }
    fn now(&self) -> f64 {
        self.host.now()
    }
    fn wait(&self, seconds: f64) {
        self.host.wait(seconds);
    }
}

#[test]
fn ready_rechecks_a_lease_renewed_during_the_peer_scan() {
    assert_ready_refuses_when_a_peer_changes_during_the_scan(true);
}

#[test]
fn ready_rechecks_a_peer_that_resumes_during_the_scan() {
    assert_ready_refuses_when_a_peer_changes_during_the_scan(false);
}

fn assert_ready_refuses_when_a_peer_changes_during_the_scan(renew: bool) {
    use crate::session::restart::ready::{Check, Guard};
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    let ctx = ctx(dir.path());
    let projects = dir.path().join("projects/work");
    fs::create_dir_all(&projects).unwrap();
    for id in [NEW1, NEW2] {
        let file = fs::File::create(projects.join(format!("{id}.jsonl"))).unwrap();
        file.set_modified(std::time::UNIX_EPOCH).unwrap();
    }
    let rows = vec![
        row(OLD, "routing-0003", None, 3),
        row(NEW1, "routing-0001", None, 1),
        row(NEW2, "routing-0002", None, 2),
    ];
    let (changed, content) = if renew {
        let until = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs_f64()
            + 60.0;
        (
            dir.path().join(format!("{NEW1}.attended.json")),
            json!({"until":until}).to_string(),
        )
    } else {
        (
            projects.join(format!("{NEW1}.jsonl")),
            r#"{"type":"assistant"}"#.to_owned(),
        )
    };
    let host = DuringScan {
        host: Fake::new(rows.clone(), vec![], vec![]),
        changed,
        content,
        process: None,
        change_on: 1,
        scans: Default::default(),
    };
    let check = Check {
        host: &host,
        state: &ctx.state,
        config: dir.path(),
        attendance: dir.path(),
        local: "box",
        role: "routing",
    };
    let result = Guard::new(OLD, 10.0, 11.0).unwrap().check(&check, &rows);
    assert!(result.err().is_some_and(|why| why.contains(NEW1)));
}

#[test]
fn ready_rediscovers_a_job_link_changed_during_the_peer_scan() {
    for scan in [1, 2] {
        assert_link_change_blocks(scan, Some(NEW1));
    }
}

/// A previously unrelated job can acquire a link after the first peer's final scan.
#[test]
fn ready_refuses_new_associations_during_the_final_peer_scan() {
    for prior in [Some(OLD), None] {
        assert_link_change_blocks(2, prior);
    }
}

/// Rewrite the same job directory during the second peer's scan.
fn assert_link_change_blocks(scan: usize, prior: Option<&str>) {
    use crate::session::restart::ready::{Check, Guard};
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    let ctx = ctx(dir.path());
    let projects = dir.path().join("projects/work");
    let job = dir.path().join(if prior == Some(NEW1) {
        "jobs/22222222"
    } else {
        "jobs/aaaaaaaa"
    });
    fs::create_dir_all(&projects).unwrap();
    fs::create_dir_all(&job).unwrap();
    let quiet = projects.join(format!("{NEW1}.jsonl"));
    for path in [&quiet, &projects.join(format!("{NEW2}.jsonl"))] {
        fs::File::create(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
    }
    let active = dir.path().join("active.jsonl");
    fs::write(&active, "new activity").unwrap();
    let changed = job.join("state.json");
    if let Some(prior) = prior {
        fs::write(
            &changed,
            json!({"sessionId":prior, "linkScanPath":quiet}).to_string(),
        )
        .unwrap();
    }
    let rows = vec![
        row(OLD, "routing-0003", None, 3),
        row(NEW1, "routing-0001", None, 1),
        row(NEW2, "routing-0002", None, 2),
    ];
    let host = DuringScan {
        host: Fake::new(rows.clone(), vec![], vec![]),
        changed,
        content: json!({"sessionId":NEW1, "linkScanPath":active}).to_string(),
        process: None,
        change_on: scan,
        scans: Default::default(),
    };
    let check = Check {
        host: &host,
        state: &ctx.state,
        config: dir.path(),
        attendance: dir.path(),
        local: "box",
        role: "routing",
    };
    let result = Guard::new(OLD, 10.0, 11.0).unwrap().check(&check, &rows);
    assert!(result.err().is_some_and(|why| why.contains(NEW1)));
}

#[test]
fn ready_refuses_a_replacement_process_with_the_same_idle_roster_row() {
    use crate::session::restart::ready::{Check, Guard};
    let dir = tempfile::tempdir().unwrap();
    setup(dir.path());
    let ctx = ctx(dir.path());
    let projects = dir.path().join("projects/work");
    fs::create_dir_all(&projects).unwrap();
    fs::File::create(projects.join(format!("{NEW1}.jsonl")))
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH)
        .unwrap();
    let rows = vec![
        row(OLD, "routing-0003", None, 3),
        row(NEW1, "routing-0001", None, 1),
    ];
    let mut guard = Guard::new(OLD, 10.0, 11.0).unwrap();
    for (pid, admitted) in [(i32::MAX, true), (i32::MAX - 1, false)] {
        let host = DuringScan {
            host: Fake::new(rows.clone(), vec![], vec![]),
            changed: dir.path().join("unused"),
            content: String::new(),
            process: Some(ReadyProcess::Verified {
                pid: i64::from(pid),
                start: "7".into(),
            }),
            change_on: 1,
            scans: Default::default(),
        };
        let check = Check {
            host: &host,
            state: &ctx.state,
            config: dir.path(),
            attendance: dir.path(),
            local: "box",
            role: "routing",
        };
        let result = guard.check(&check, &rows);
        assert_eq!(result.is_ok(), admitted, "{:?}", result.err());
    }
}

#[path = "guarded_retry.rs"]
mod guarded_retry;
