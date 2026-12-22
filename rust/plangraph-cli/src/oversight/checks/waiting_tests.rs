use super::*;
use crate::oversight::config::{self, Check};
use crate::oversight::probe::{CommandOutput, Disk, FileRead, Metadata, Probe};
use crate::oversight::probe_fake::FakeProbe;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const NOW: i64 = 1_800_000_000;

/// Format a stamp `seconds` before the fixture clock.
fn ago(seconds: i64) -> String {
    DateTime::from_timestamp(NOW - seconds, 0)
        .unwrap()
        .to_rfc3339()
}

/// Serve empty views, a fresh watermark and no lanes.
fn quiet(probe: &mut FakeProbe) {
    let burn = "v1/metrics?day=2027-01-15&metric=claude_burn_index";
    for (path, body) in [
        (ALARMS, json!({"alarms":[]})),
        (QUESTIONS, json!({"questions":[]})),
        (SNAPSHOT, json!({"items":[],"activity":[]})),
        (
            WATERMARK,
            json!({"global":{"updated_at":ago(60),"age_s":60}}),
        ),
        (burn, json!({"rows":[]})),
    ] {
        probe
            .http
            .insert(path.into(), body.to_string().into_bytes());
    }
    probe.commands.insert(LANES.into(), (0, String::new()));
}

/// Serve the item view naming the item's newest event.
fn show(probe: &mut FakeProbe, key: &str, seconds: i64) {
    let body = json!({"last_activity":{"at":ago(seconds)}});
    probe.http.insert(
        format!("v1/show?key={key}&fmt=json"),
        body.to_string().into_bytes(),
    );
}

const LANES: &str = "git -C /fixture/code/plangraph for-each-ref --format=%(refname) %(committerdate:unix) refs/remotes/origin/lane/";

/// Run the check over a fixture keeper.
fn run(probe: &dyn Probe) -> Observation {
    let ctx = Context {
        check: &Check::test(ID, 1800),
        config: &config::Config::parse(config::BUILTIN).unwrap(),
        probe,
        env: &Default::default(),
        home: std::path::Path::new("/fixture"),
        host: "fixture",
        roles: &Default::default(),
        prior: Value::Null,
        now: NOW,
        heartbeat_age: None,
    };
    evaluate(&ctx).unwrap()
}

/// Keeper alarms, overdue questions and operator steps become one finding each.
#[test]
fn waiting_work_is_reported_and_proven_steps_are_quiet() {
    let guarded = "host: ws\ntested: ws probe\n```sh\nif [ \"$(hostname -s)\" != \"ws\" ]; then\n  echo \"WRONG HOST: run this on ws\"\nelse\ntrue\nfi\n```";
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    let mut serve = |path: &str, body: Value| {
        probe
            .http
            .insert(path.into(), body.to_string().into_bytes());
    };
    serve(
        "v1/alarms",
        json!({"alarms":[
            {"kind":"stall_no_event","key":"p:A","detail":"claimed","workflow_id":null},
            {"kind":"old","key":"p:O","detail":"digest row","workflow_id":"oversight"}
        ]}),
    );
    serve(
        "v1/questions?state=open",
        json!({"questions":[
            {"id":1,"key":"p:Q","deadline":ago(60)},
            {"id":2,"key":"p:Q","deadline":ago(30)},
            {"id":3,"key":"p:LATER","deadline":ago(-60)}
        ]}),
    );
    serve(
        SNAPSHOT,
        json!({"items":[
            {"key":"p:STEP","kind":"operator_task","state":"open","operator":0,"priority":1,
             "description":"host: ws\n$ true","updated_at":ago(90_000)},
            {"key":"p:GOOD","kind":"lane","state":"open","operator":true,"priority":1,
             "description":guarded,"updated_at":ago(10)},
            {"key":"p:TOP","kind":"lane","state":"open","priority":9,"owner":"o",
             "depends_on":["p:STEP"],"updated_at":ago(10)},
            {"key":"p:OLD","kind":"decision","state":"open","priority":1,
             "updated_at":ago(73 * 3600)},
            {"key":"p:DROPPED","kind":"operator_task","state":"cancelled","operator":1,
             "description":"host: ws\n$ true","updated_at":ago(90_000)},
            {"key":"p:PROVEN","kind":"operator_task","state":"open","priority":1,
             "updated_at":ago(90_000),"evidence":[{"at":ago(60)}]},
            {"key":"p:AFTER","kind":"lane","state":"open","priority":9,
             "depends_on":["p:PROVEN"],"updated_at":ago(10)}
        ],"activity":[]}),
    );
    show(&mut probe, "p:STEP", 90_000);
    let observation = run(&probe);
    assert!(observation.complete, "{:?}", observation.blind);
    let subjects: BTreeSet<_> = observation
        .signals
        .iter()
        .map(|signal| signal.subject.as_str())
        .collect();
    assert_eq!(
        subjects,
        BTreeSet::from([
            "stall_no_event:p:A",
            "question_overdue:p:Q:1",
            "question_overdue:p:Q:2",
            "inbox_overdue:p:OLD",
            "operator_step_untested:p:STEP",
            "operator_step_no_guard:p:STEP",
            "operator_step_stale:p:STEP",
        ])
    );
}

/// A view that cannot be read leaves the check blind and incomplete.
#[test]
fn an_unreadable_view_is_named() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    probe.http.remove(QUESTIONS);
    probe.http.insert(
        "v1/alarms".into(),
        br#"{"alarms":[],"error":"alarms unreadable"}"#.to_vec(),
    );
    let observation = run(&probe);
    assert!(!observation.complete);
    let blind = observation.blind.unwrap();
    assert!(blind.contains("alarms unreadable"), "{blind}");
    assert!(blind.contains("questions:"), "{blind}");
}

/// A stopped projector, a high burn index, idle gate work and a quiet lane are each reported.
#[test]
fn scheduled_rules_of_the_retired_check_are_kept() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    let mut serve = |path: &str, body: Value| {
        probe
            .http
            .insert(path.into(), body.to_string().into_bytes());
    };
    serve(
        WATERMARK,
        json!({"global":{"updated_at":ago(1801),"age_s":1801}}),
    );
    serve(
        "v1/metrics?day=2027-01-15&metric=claude_burn_index",
        json!({"rows":[{"value":1.5}]}),
    );
    serve(
        SNAPSHOT,
        json!({"items":[
            {"key":"p:DONE","state":"done"},
            {"key":"p:NEXT","state":"open","depends_on":["p:DONE"],"updated_at":ago(7201)},
            {"key":"p:BUSY","state":"open","depends_on":["p:DONE"],"updated_at":ago(7201)},
            {"key":"p:MID","state":"done","depends_on":["p:NEXT"]},
            {"key":"p:GATE","kind":"gate","state":"open","depends_on":["p:MID","p:BUSY"],
             "updated_at":ago(10)}
        ],"activity":[{"key":"p:BUSY","ts":ago(60)}]}),
    );
    probe.commands.insert(
        LANES.into(),
        (
            0,
            format!(
                "refs/remotes/origin/lane/p-next {}\nrefs/remotes/origin/lane/p-busy {0}\n",
                NOW - 90_000
            ),
        ),
    );
    for lane in ["p-next", "p-busy"] {
        let query = format!(
            "git -C /fixture/code/plangraph rev-list --count origin/main..origin/lane/{lane}"
        );
        probe.commands.insert(query, (0, "2\n".into()));
    }
    show(&mut probe, "p:NEXT", 90_000);
    let observation = run(&probe);
    assert!(observation.complete, "{:?}", observation.blind);
    let subjects: BTreeSet<_> = observation
        .signals
        .iter()
        .map(|signal| signal.subject.as_str())
        .collect();
    assert_eq!(
        subjects,
        BTreeSet::from([
            "watermark_stale:global",
            "burn_over:2027-01-15",
            "critical_idle:p:NEXT",
            "lane_idle:p:NEXT",
        ])
    );
}

/// A run the snapshot feed omits silences the idle claim; an unreadable item or question
/// view makes none, and a lane that cannot be counted hides no other.
#[test]
fn an_item_is_called_idle_only_when_the_keeper_confirms_it() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    probe.http.insert(
        SNAPSHOT.into(),
        json!({"items":[
            {"key":"p:RAN","state":"open","updated_at":ago(90_000)},
            {"key":"p:DARK","state":"open","updated_at":ago(90_000)},
            {"key":"p:STILL","state":"open","updated_at":ago(90_000)},
            {"key":"p:GATE","kind":"gate","state":"open","updated_at":ago(10),
             "depends_on":["p:RAN","p:DARK","p:STILL"]}
        ],"activity":[]})
        .to_string()
        .into_bytes(),
    );
    show(&mut probe, "p:RAN", 60);
    show(&mut probe, "p:STILL", 90_000);
    let refs = format!(
        "refs/remotes/origin/lane/gone {}\nrefs/remotes/origin/lane/left {0}\n",
        NOW - 90_000
    );
    probe.commands.insert(LANES.into(), (0, refs));
    probe.commands.insert(
        "git -C /fixture/code/plangraph rev-list --count origin/main..origin/lane/left".into(),
        (0, "1\n".into()),
    );
    let subjects = |observation: &Observation| -> BTreeSet<String> {
        let signals = observation.signals.iter();
        signals.map(|signal| signal.subject.clone()).collect()
    };
    let observation = run(&probe);
    assert!(!observation.complete);
    assert_eq!(
        subjects(&observation),
        BTreeSet::from(["critical_idle:p:STILL".into(), "lane_idle:lane:left".into()])
    );
    let blind = observation.blind.unwrap();
    assert!(blind.contains("not checked ("), "{blind}");
    assert!(blind.ends_with("): p:DARK"), "{blind}");
    // Without the questions no item is idle; a lane that names no item needs none.
    probe.http.remove(QUESTIONS);
    let observation = run(&probe);
    assert_eq!(
        subjects(&observation),
        BTreeSet::from(["lane_idle:lane:left".into()])
    );
    let blind = observation.blind.unwrap();
    let unread = "not checked (open questions not read): p:DARK, p:RAN, p:STILL";
    assert!(blind.contains(unread), "{blind}");
}

/// An answer without a readable newest event counts as not read.
#[test]
fn an_item_view_without_a_time_is_not_read() {
    for body in [json!({}), json!({"last_activity":{"at":"yesterday"}})] {
        let mut probe = FakeProbe::default();
        quiet(&mut probe);
        probe.http.insert(SNAPSHOT.into(), idle_gate());
        probe
            .http
            .insert(view("p:GATE"), body.to_string().into_bytes());
        let observation = run(&probe);
        assert!(observation.signals.is_empty(), "{body}");
        assert_eq!(
            observation.blind.as_deref(),
            Some("not checked (no readable last_activity): p:GATE")
        );
    }
}

/// The stored alarm stands in while the watermark is unread and yields to a fresh reading.
#[test]
fn a_stored_watermark_alarm_is_dropped_only_by_a_fresh_reading() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    let stored = json!({"alarms":[
        {"kind":"watermark_stale","key":"","detail":"stored","workflow_id":""}
    ]});
    probe
        .http
        .insert(ALARMS.into(), stored.to_string().into_bytes());
    let subjects = |probe: &FakeProbe| {
        let signals = run(probe).signals.into_iter();
        signals.map(|signal| signal.subject).collect::<Vec<_>>()
    };
    assert!(subjects(&probe).is_empty());
    let stale = json!({"global":{"updated_at":ago(1801),"age_s":1801}});
    probe
        .http
        .insert(WATERMARK.into(), stale.to_string().into_bytes());
    assert_eq!(subjects(&probe), ["watermark_stale:global"]);
    probe.http.remove(WATERMARK);
    assert_eq!(subjects(&probe), ["watermark_stale:global"]);
}

/// The item view is asked while an unrelated read and the lane scan still run.
#[test]
fn a_slow_source_does_not_delay_the_item_views() {
    let mut inner = FakeProbe::default();
    quiet(&mut inner);
    inner.http.insert(SNAPSHOT.into(), idle_gate());
    show(&mut inner, "p:GATE", 90_000);
    let probe = Held {
        inner,
        asked: (Mutex::new(false), Condvar::new()),
    };
    let observation = run(&probe);
    assert!(observation.complete, "{:?}", observation.blind);
    assert_eq!(observation.signals[0].subject, "critical_idle:p:GATE");
}

/// One idle gate with nothing to wait for.
fn idle_gate() -> Vec<u8> {
    let items = json!([{"key":"p:GATE","kind":"gate","state":"open","updated_at":ago(90_000)}]);
    let body = json!({"items":items,"activity":[]});
    body.to_string().into_bytes()
}

/// The path of one item view.
fn view(key: &str) -> String {
    format!("v1/show?key={key}&fmt=json")
}

/// Answers the metrics read and the lane listing only once an item view was asked.
struct Held {
    inner: FakeProbe,
    asked: (Mutex<bool>, Condvar),
}

impl Held {
    fn wait(&self) -> Result<(), String> {
        let asked = self.asked.0.lock().unwrap();
        let limit = Duration::from_secs(5);
        let (asked, _) = self
            .asked
            .1
            .wait_timeout_while(asked, limit, |asked| !*asked)
            .unwrap();
        asked
            .then_some(())
            .ok_or_else(|| "held back the item view".into())
    }
}

impl Probe for Held {
    fn file_chunk(
        &self,
        path: &Path,
        expected: Option<(u64, u64)>,
        offset: u64,
    ) -> Result<Option<FileRead>, String> {
        self.inner.file_chunk(path, expected, offset)
    }
    fn stat(&self, path: &Path) -> Result<Option<Metadata>, String> {
        self.inner.stat(path)
    }
    fn list_dir(&self, path: &Path) -> Result<Vec<PathBuf>, String> {
        self.inner.list_dir(path)
    }
    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, String> {
        self.wait()?;
        self.inner.run(program, args)
    }
    fn statvfs(&self, path: &Path) -> Result<Disk, String> {
        self.inner.statvfs(path)
    }
    fn http_get(&self, path: &str, authenticated: bool) -> Result<Vec<u8>, String> {
        if path.starts_with("v1/metrics") {
            self.wait()?;
        }
        if path.starts_with("v1/show") {
            *self.asked.0.lock().unwrap() = true;
            self.asked.1.notify_all();
        }
        self.inner.http_get(path, authenticated)
    }
}
