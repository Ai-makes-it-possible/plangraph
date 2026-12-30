use super::*;
use crate::session::restart::lifecycle::ReadyProcess;

struct DuringScan {
    host: Fake,
    changed: std::path::PathBuf,
    content: String,
}

impl Host for DuringScan {
    fn ready_process(&self, row: &Value) -> io::Result<Option<ReadyProcess>> {
        if row["sessionId"] == NEW2 {
            fs::write(&self.changed, &self.content)?;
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
    fn handoff_check(&self) -> Result<(), String> {
        self.host.handoff_check()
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
