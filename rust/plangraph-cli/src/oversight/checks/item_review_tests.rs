use super::*;
use crate::oversight::{
    config::{Config, BUILTIN},
    probe::{CommandOutput, Disk, FileRead, Metadata, Probe},
    probe_fake::FakeProbe,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Answers git and records every review unit that would start.
struct Recorder {
    files: FakeProbe,
    started: Mutex<Vec<Vec<String>>>,
}

impl Probe for Recorder {
    fn file_chunk(
        &self,
        path: &Path,
        expected: Option<(u64, u64)>,
        offset: u64,
    ) -> std::io::Result<Option<FileRead>> {
        self.files.file_chunk(path, expected, offset)
    }
    fn stat(&self, path: &Path) -> Result<Option<Metadata>, String> {
        self.files.stat(path)
    }
    fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, String> {
        self.files.list_dir(path)
    }
    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, String> {
        if program == "systemd-run" {
            let args = args.iter().map(|arg| (*arg).to_owned()).collect();
            self.started.lock().unwrap().push(args);
        }
        Ok(CommandOutput {
            code: Some(0),
            stdout: format!("{}\n", "b".repeat(40)),
        })
    }
    fn statvfs(&self, path: &Path) -> Result<Disk, String> {
        self.files.statvfs(path)
    }
    fn http_get(&self, path: &str, authenticated: bool) -> Result<Vec<u8>, String> {
        self.files.http_get(path, authenticated)
    }
}

struct Keeper {
    items: Vec<Value>,
    returned: Mutex<Vec<Value>>,
}

impl Transport for Keeper {
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        if verb.starts_with("snapshot?") {
            return Ok(json!({"items":self.items}));
        }
        assert_eq!(verb, "review_return?fmt=json");
        self.returned.lock().unwrap().push(body.unwrap());
        Ok(json!({"state":"open"}))
    }
}

struct World {
    state: tempfile::TempDir,
    probe: Recorder,
    keeper: Keeper,
    ledger: Value,
}

fn item(key: &str, head: Option<char>, kind: &str) -> Value {
    let evidence: Vec<Value> = head
        .into_iter()
        .map(|head| json!({"kind":kind,"epoch":2,"ref":{"commit":head.to_string().repeat(40)}}))
        .collect();
    json!({"key":key,"state":"in_review","kind":"lane","review_tier":"standard","epoch":2,
        "evidence":evidence,"reviews":[]})
}

impl World {
    fn new(items: Vec<Value>) -> Self {
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(state.path().join("runs")).unwrap();
        let mut files = FakeProbe::default();
        files.file(
            Path::new("/fixture").join(CONFIG),
            1,
            0,
            r#"{"repos":{"demo":{"path":"/srv/demo","ref":"main"}}}"#,
        );
        Self {
            state,
            probe: Recorder {
                files,
                started: Mutex::default(),
            },
            keeper: Keeper {
                items,
                returned: Mutex::default(),
            },
            ledger: Value::Null,
        }
    }

    fn run_record(&self, id: &str, key: &str, head: char, status: &str) {
        let dir = self.state.path().join("runs").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let record = json!({"run_id":id,"role":"review","status":status,"item_key":key,
            "head_sha":head.to_string().repeat(40)});
        std::fs::write(dir.join("record.json"), record.to_string()).unwrap();
    }

    fn pass(&mut self, now: i64) -> Observation {
        let config = Config::parse(BUILTIN).unwrap();
        let env = BTreeMap::from([(
            "PLANGRAPH_STATE_DIR".to_owned(),
            self.state.path().display().to_string(),
        )]);
        let context = Context {
            check: config.check.iter().find(|row| row.id == ID).unwrap(),
            config: &config,
            probe: &self.probe,
            env: &env,
            home: Path::new("/fixture"),
            host: "fixture",
            roles: &Default::default(),
            prior: self.ledger.clone(),
            now,
            heartbeat_age: None,
        };
        let observation = observe(&context, &self.keeper).unwrap();
        assert!(observation.complete, "{:?}", observation.blind);
        self.ledger = observation.data.clone();
        observation
    }

    /// The item key, head and base of every started review.
    fn started(&self) -> Vec<[String; 3]> {
        let after = |args: &[String], flag: &str| {
            let at = args.iter().position(|arg| arg == flag).unwrap();
            args[at + 1].clone()
        };
        let started = self.probe.started.lock().unwrap();
        started
            .iter()
            .map(|args| ["--item", "--head", "--base"].map(|flag| after(args, flag)))
            .collect()
    }
}

#[test]
fn every_way_into_review_starts_one_review_per_head() {
    // A decision row and a batch record `commit`; a submit records `commit+ci`.
    let mut world = World::new(vec![
        item("demo:DECIDED", Some('a'), "commit"),
        item("demo:SUBMITTED", Some('c'), "commit+ci"),
        item("demo:BATCHED", Some('d'), "commit"),
    ]);
    world.pass(1_000);
    world.pass(1_600);
    let base = "b".repeat(40);
    let expected = [
        ("demo:DECIDED", 'a'),
        ("demo:SUBMITTED", 'c'),
        ("demo:BATCHED", 'd'),
    ]
    .map(|(key, head)| [key.to_owned(), head.to_string().repeat(40), base.clone()]);
    assert_eq!(world.started(), expected);

    // A new head is a new review.
    world.keeper.items[0] = item("demo:DECIDED", Some('e'), "commit");
    world.pass(2_200);
    assert_eq!(world.started().len(), 4);
    assert!(world.keeper.returned.lock().unwrap().is_empty());
}

#[test]
fn an_item_without_a_head_goes_back_to_open_with_the_missing_point() {
    let mut world = World::new(vec![item("demo:BARE", None, "commit")]);
    let observation = world.pass(1_000);
    assert!(world.started().is_empty());
    assert_eq!(
        *world.keeper.returned.lock().unwrap(),
        [json!({"key":"demo:BARE","epoch":2,"reason":"it has no commit evidence to review"})]
    );
    assert_eq!(observation.signals.len(), 1);
}

#[test]
fn thirty_one_minutes_without_a_run_returns_the_item_and_a_live_run_keeps_it() {
    let mut world = World::new(vec![
        item("demo:DEAD", Some('a'), "commit"),
        item("demo:LIVE", Some('c'), "commit"),
    ]);
    world.pass(1_000);
    world.run_record("review-dead", "demo:DEAD", 'a', "failed");
    world.run_record("review-live", "demo:LIVE", 'c', "running");

    let before = world.pass(1_000 + 29 * 60);
    assert!(before.signals.is_empty());

    let after = world.pass(1_000 + 31 * 60);
    let returned = world.keeper.returned.lock().unwrap().clone();
    assert_eq!(returned.len(), 1, "{returned:?}");
    assert_eq!(returned[0]["key"], "demo:DEAD");
    assert_eq!(
        returned[0]["reason"],
        "no review of aaaaaaaaaaaa ran within 30 minutes"
    );
    assert_eq!(after.signals.len(), 1);
    assert_eq!(world.started().len(), 2);
}
