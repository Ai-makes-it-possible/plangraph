use super::*;
use crate::oversight::{
    config::{Config, BUILTIN},
    probe::{CommandOutput, Disk, FileRead, Metadata, Probe},
    probe_fake::FakeProbe,
};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// Answers git and records every review unit that would start.
struct Recorder {
    files: FakeProbe,
    started: Mutex<Vec<Vec<String>>>,
    /// Checkouts that do not hold any head.
    empty: Vec<&'static str>,
}

fn full(head: &str) -> String {
    let last = head.chars().last().unwrap().to_string();
    format!("{head}{}", last.repeat(40 - head.len()))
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
    fn run_within(
        &self,
        program: &str,
        args: &[&str],
        _: Duration,
    ) -> Result<CommandOutput, String> {
        if program == "systemd-run" {
            let args = args.iter().map(|arg| (*arg).to_owned()).collect();
            self.started.lock().unwrap().push(args);
        }
        let head = args.iter().find_map(|arg| arg.strip_suffix("^{commit}"));
        let absent = program == "git" && self.empty.contains(&args[1]);
        Ok(CommandOutput {
            code: Some(i32::from(absent)),
            stdout: format!("{}\n", head.map_or_else(|| full("b"), full)),
        })
    }
    fn statvfs(&self, path: &Path) -> Result<Disk, String> {
        self.files.statvfs(path)
    }
    fn http_get(&self, path: &str, authenticated: bool) -> Result<Vec<u8>, String> {
        self.files.http_get(path, authenticated)
    }
    fn keeper_view(&self, path: &str, limit: Duration) -> Result<Vec<u8>, String> {
        self.files.keeper_view(path, limit)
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
    home: tempfile::TempDir,
    probe: Recorder,
    keeper: Keeper,
    ledger: Value,
}

fn at(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0)
        .unwrap()
        .to_rfc3339()
}

/// An item that entered review at second 1000 with this commit evidence.
fn item(key: &str, head: Option<char>, kind: &str) -> Value {
    let evidence: Vec<Value> = head
        .into_iter()
        .map(|head| json!({"kind":kind,"epoch":2,"ref":{"commit":head.to_string().repeat(40)}}))
        .collect();
    json!({"key":key,"state":"in_review","kind":"lane","review_tier":"standard","epoch":2,
        "evidence":evidence,"reviews":[],"note":"","updated_at":at(1_000)})
}

impl World {
    fn new(items: Vec<Value>) -> Self {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(home.path().join("runs")).unwrap();
        let mut files = FakeProbe::default();
        files.file(
            home.path().join(CONFIG),
            1,
            0,
            r#"{"repos":{"demo":{"path":"/srv/demo","ref":"main"},
                "demo/side":{"path":"/srv/side","ref":"main"}}}"#,
        );
        Self {
            home,
            probe: Recorder {
                files,
                started: Mutex::default(),
                empty: Vec::new(),
            },
            keeper: Keeper {
                items,
                returned: Mutex::default(),
            },
            ledger: Value::Null,
        }
    }

    fn run_record(&self, id: &str, key: Option<&str>, head: char, status: &str) {
        let dir = self.home.path().join("runs").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let record = json!({"run_id":id,"role":"review","status":status,"item_key":key,
            "head_sha":head.to_string().repeat(40)});
        std::fs::write(dir.join("record.json"), record.to_string()).unwrap();
    }

    fn pass(&mut self, now: i64) -> Observation {
        let config = Config::parse(BUILTIN).unwrap();
        let env = BTreeMap::from([(
            "PLANGRAPH_STATE_DIR".to_owned(),
            self.home.path().display().to_string(),
        )]);
        let context = Context {
            check: config.check.iter().find(|row| row.id == ID).unwrap(),
            config: &config,
            probe: &self.probe,
            env: &env,
            home: self.home.path(),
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

    fn flag(&self, flag: &str) -> Vec<String> {
        let started = self.probe.started.lock().unwrap();
        started
            .iter()
            .map(|args| {
                let at = args.iter().position(|arg| arg == flag).unwrap();
                args[at + 1].clone()
            })
            .collect()
    }

    fn started_count(&self) -> usize {
        self.probe.started.lock().unwrap().len()
    }

    fn returned(&self) -> Vec<(String, String)> {
        let returned = self.keeper.returned.lock().unwrap();
        returned
            .iter()
            .map(|body| {
                let text = |name: &str| body[name].as_str().unwrap().to_owned();
                (text("key"), text("reason"))
            })
            .collect()
    }
}

#[test]
fn every_way_into_review_starts_one_review_per_head() {
    // An imported decision records `ref.sha` or names the commit only in the note, a submit
    // records `commit+ci` and a batch records `commit`.
    let mut decided = item("demo:DECIDED", None, "commit");
    decided["evidence"] = json!([{"kind":"commit","epoch":2,"ref":{"sha":"a".repeat(40)}}]);
    let mut noted = item("demo:NOTED", None, "commit");
    noted["evidence"] = json!([{"kind":"decision","epoch":2,"ref":{"id":"D-1"}}]);
    noted["note"] = json!("Imported.\nCloses demo:NOTED@eeeeeee");
    let mut world = World::new(vec![
        decided,
        item("demo:SUBMITTED", Some('c'), "commit+ci"),
        item("demo:BATCHED", Some('d'), "commit"),
        noted,
    ]);
    world.pass(1_000);
    world.pass(1_600);
    assert_eq!(
        world.flag("--item"),
        [
            "demo:DECIDED",
            "demo:SUBMITTED",
            "demo:BATCHED",
            "demo:NOTED"
        ]
    );
    assert_eq!(world.flag("--head"), ["a", "c", "d", "e"].map(full));
    assert_eq!(world.flag("--base"), vec![full("b"); 4]);

    // A killed pass loses its ledger; the start marker still prevents a second review.
    world.ledger = Value::Null;
    world.pass(1_700);
    assert_eq!(world.started_count(), 4);

    // A new head is a new review.
    world.keeper.items[1] = item("demo:SUBMITTED", Some('f'), "commit+ci");
    world.pass(2_200);
    assert_eq!(world.started_count(), 5);
    assert!(world.returned().is_empty());
}

#[test]
fn an_item_without_a_head_goes_back_to_open_with_the_missing_point() {
    let mut earlier = item("demo:EARLIER", None, "commit");
    earlier["note"] = json!("Closes demo:EARLIER@aaaaaaa\nBack to open (epoch 1): no review");
    let mut world = World::new(vec![item("demo:BARE", None, "commit"), earlier]);
    let observation = world.pass(1_000);
    assert_eq!(world.started_count(), 0);
    assert_eq!(
        world.keeper.returned.lock().unwrap()[0],
        json!({"key":"demo:BARE","epoch":2,"updated_at":at(1_000),"head":null,
            "reason":"it has no commit evidence to review"})
    );
    // A commit named before an earlier return is not the head of this review.
    assert_eq!(world.returned().len(), 2);
    assert_eq!(observation.signals.len(), 2);
    assert_eq!(observation.signals[0].severity, Severity::Urgent);
}

#[test]
fn a_return_is_alarmed_from_the_item_when_its_answer_was_lost() {
    let mut item = item("demo:GONE", None, "commit");
    item["state"] = json!("open");
    item["note"] = json!("Old.\nBack to open (epoch 2): no review ran");
    let mut claimed = item.clone();
    claimed["key"] = json!("demo:AGAIN");
    claimed["epoch"] = json!(3);
    let mut world = World::new(vec![item, claimed]);
    let observation = world.pass(1_000);
    let [alarm] = observation.signals.as_slice() else {
        panic!("{}", observation.signals.len());
    };
    assert_eq!(alarm.subject, "demo:GONE@2");
    assert_eq!(alarm.severity, Severity::Urgent);
    assert!(world.returned().is_empty());
}

#[test]
fn thirty_one_minutes_without_a_run_returns_the_item_and_a_live_run_keeps_it() {
    let mut world = World::new(vec![
        item("demo:DEAD", Some('a'), "commit"),
        item("demo:LIVE", Some('c'), "commit"),
        item("demo:ORPHAN", Some('d'), "commit"),
        item("demo:ADVISED", Some('e'), "commit"),
    ]);
    world.pass(1_000);
    world.run_record("review-dead", Some("demo:DEAD"), 'a', "failed");
    world.run_record("review-live", Some("demo:LIVE"), 'c', "running");
    world.run_record("review-orphan", Some("demo:ORPHAN"), 'd', "orphaned");
    world.run_record("review-advice", None, 'e', "completed");

    let before = world.pass(1_000 + 29 * 60);
    assert!(before.signals.is_empty());

    let after = world.pass(1_000 + 31 * 60);
    let returned = world.returned();
    assert_eq!(
        returned.iter().map(|(key, _)| key).collect::<Vec<_>>(),
        ["demo:DEAD", "demo:ORPHAN", "demo:ADVISED"]
    );
    assert_eq!(
        returned[0].1,
        "no review of aaaaaaaaaaaa ran within 30 minutes"
    );
    assert_eq!(after.signals.len(), 3);
    assert_eq!(world.started_count(), 4);
}

#[test]
fn an_item_already_overdue_returns_on_the_first_pass_unless_its_review_starts() {
    let mut side = item("demo:SIDE", Some('a'), "commit");
    side["track"] = json!("side");
    let mut world = World::new(vec![item("other:OLD", Some('a'), "commit"), side]);
    world.probe.empty = vec!["/srv/demo"];
    world.pass(1_000 + 31 * 60);
    assert_eq!(
        world.returned(),
        [(
            "other:OLD".to_owned(),
            "no review of aaaaaaaaaaaa could start: no repository is registered for other"
                .to_owned()
        )]
    );
    // The head exists only in the checkout of the item's track.
    assert_eq!(world.flag("--repo"), ["/srv/side"]);
}

#[test]
fn an_item_that_waits_for_a_free_start_is_not_overdue() {
    let items = "abcdef1"
        .chars()
        .map(|head| item(&format!("demo:K{head}"), Some(head), "commit"));
    let mut world = World::new(items.collect());
    world.pass(1_000 + 31 * 60);
    assert_eq!(world.started_count(), STARTS);
    assert!(world.returned().is_empty());
    world.pass(1_000 + 41 * 60);
    assert_eq!(world.started_count(), 7);
}
