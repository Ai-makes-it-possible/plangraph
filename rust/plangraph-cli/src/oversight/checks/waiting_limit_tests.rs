//! The time limits of the waiting check and what it says when a read does not answer.
use super::*;
use crate::oversight::probe::{CommandOutput, Disk, FileRead, Metadata};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

/// Every keeper read is given the check's limit, item views included.
#[test]
fn every_keeper_read_is_given_its_limit() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    probe.http.insert(SNAPSHOT.into(), idle_gate());
    show(&mut probe, "p:GATE", 90_000);
    run(&probe);
    let limits = probe.limits.lock().unwrap();
    let keeper: Vec<_> = limits
        .iter()
        .filter(|(path, _)| path.starts_with("v1/"))
        .collect();
    assert_eq!(keeper.len(), 6, "{keeper:?}");
    assert!(keeper.iter().all(|(_, limit)| *limit == READ_LIMIT));
}

/// Serve quiet lanes with one commit each; return the query that counts each one.
fn lanes_ahead(probe: &mut FakeProbe, names: &[String]) -> Vec<String> {
    let refs: String = names
        .iter()
        .map(|lane| format!("refs/remotes/origin/lane/{lane} {}\n", NOW - 90_000))
        .collect();
    probe.commands.insert(LANES.into(), (0, refs));
    names
        .iter()
        .map(|lane| {
            let query = format!(
                "git -C /fixture/code/plangraph rev-list --count origin/main..origin/lane/{lane}"
            );
            probe.commands.insert(query.clone(), (0, "1\n".into()));
            query
        })
        .collect()
}

/// Each slow lane is ended at its own limit; the scan goes on, and a command that starts with
/// less than that limit left of the scan gets only the rest.
#[test]
fn slow_lanes_are_named_and_hide_no_later_lane() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    let names = ["a", "b", "c", "d", "e"].map(str::to_owned);
    let queries = lanes_ahead(&mut probe, &names);
    for query in &queries[..3] {
        probe.slow.insert(query.clone(), Duration::from_secs(60));
    }
    probe
        .slow
        .insert(queries[3].clone(), Duration::from_secs(1));
    let observation = run(&probe);
    let subjects: Vec<_> = observation
        .signals
        .iter()
        .map(|signal| signal.subject.as_str())
        .collect();
    assert_eq!(subjects, ["lane_idle:lane:d", "lane_idle:lane:e"]);
    let blind = observation.blind.unwrap();
    assert_eq!(blind, "3 lanes not checked: a, b, c");
    let limits = probe.limits.lock().unwrap();
    let limit = |asked: &str| limits.iter().find(|(query, _)| query == asked).unwrap().1;
    assert_eq!(limit(&queries[0]), Duration::from_secs(3));
    assert!(limit(&queries[4]) <= Duration::from_secs(2), "{limits:?}");
}

/// Long lane names still fit the finding line; the run's log record holds all of them.
#[test]
fn many_unchecked_lanes_are_counted_and_the_log_holds_every_name() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    let names: Vec<String> = (0..10)
        .map(|lane| format!("{lane}-{}", "long-lane-name-".repeat(6)))
        .collect();
    for query in lanes_ahead(&mut probe, &names) {
        probe.commands.insert(query, (1, String::new()));
    }
    let observation = run(&probe);
    let blind = observation.blind.unwrap();
    assert_eq!(blind, format!("10 lanes not checked: {} +9", names[0]));
    assert!(blind.chars().count() <= 150);
    let logged = observation.data["not_checked"]["lanes"].as_array().unwrap();
    assert_eq!(logged.len(), 10);
    for (name, row) in names.iter().zip(logged) {
        let row = row.as_str().unwrap();
        assert_eq!(row, format!("{name} (git rev-list did not succeed)"));
    }
}

/// A failed read, unchecked lanes and unread items share the one line: every count first, then
/// whole names only, the rest as "+N"; the run's log record holds them all.
#[test]
fn several_gaps_share_the_line_without_losing_a_count() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    probe.http.remove(QUESTIONS);
    let keys = [1, 2, 3].map(|n| format!("plangraph:ITEM-NUMBER-{n}"));
    let mut items: Vec<_> = keys
        .iter()
        .map(|key| json!({"key":key,"state":"open","updated_at":ago(90_000)}))
        .collect();
    items.push(
        json!({"key":"p:GATE","kind":"gate","state":"open","updated_at":ago(10),
        "depends_on":keys}),
    );
    probe.http.insert(
        SNAPSHOT.into(),
        json!({"items":items,"activity":[]})
            .to_string()
            .into_bytes(),
    );
    let lanes = ["a".repeat(40), "b".repeat(40)];
    for query in lanes_ahead(&mut probe, &lanes) {
        probe.commands.insert(query, (1, String::new()));
    }
    let observation = run(&probe);
    let line = format!(
        "3 items not checked: {} +2; 1 read failed: questions; 2 lanes not checked: {} +1",
        keys[0], lanes[0]
    );
    assert_eq!(observation.blind, Some(line));
    assert!(observation.blind.unwrap().chars().count() <= 150);
    let log = &observation.data["not_checked"];
    assert_eq!(log["items"], json!(keys));
    assert_eq!(log["why"], "open questions not read");
    assert_eq!(
        log["reads"],
        json!(["questions: HTTP request has no fixture"])
    );
    assert_eq!(log["lanes"].as_array().unwrap().len(), 2);
}

/// An item read is not started once the check has no time left for it.
#[test]
fn no_item_is_read_after_the_last_start() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    show(&mut probe, "p:GATE", 90_000);
    let check = Check::test(ID, 1800);
    let config = config::Config::parse(config::BUILTIN).unwrap();
    let ctx = Context {
        check: &check,
        config: &config,
        probe: &probe,
        env: &Default::default(),
        home: Path::new("/fixture"),
        host: "fixture",
        roles: &Default::default(),
        prior: Value::Null,
        now: NOW,
        heartbeat_age: None,
    };
    let began = Instant::now() - Duration::from_secs(22);
    let snapshot = serde_json::from_slice(&idle_gate()).map_err(|_| "snapshot".to_owned());
    let scan = || Ok((Vec::new(), Vec::new()));
    let (found, gaps) = confirm::judge(&ctx, snapshot, &Ok(Vec::new()), scan, began);
    assert!(found.is_empty());
    let line = "1 item not checked (not read in time): p:GATE";
    assert_eq!(gaps.line().as_deref(), Some(line));
    assert!(probe.limits.lock().unwrap().is_empty());
}

/// Without the questions the quiet lane of a finished item is not confirmed, so not reported.
#[test]
fn an_unconfirmed_lane_of_a_finished_item_is_not_reported() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    probe.http.insert(
        SNAPSHOT.into(),
        json!({"items":[{"key":"p:OVER","state":"cancelled"}],"activity":[]})
            .to_string()
            .into_bytes(),
    );
    let refs = format!("refs/remotes/origin/lane/p-over {}\n", NOW - 90_000);
    probe.commands.insert(LANES.into(), (0, refs));
    probe.commands.insert(
        "git -C /fixture/code/plangraph rev-list --count origin/main..origin/lane/p-over".into(),
        (0, "1\n".into()),
    );
    assert_eq!(run(&probe).signals[0].subject, "lane_idle:p:OVER");
    probe.http.remove(QUESTIONS);
    let observation = run(&probe);
    assert!(observation.signals.is_empty());
    let blind = observation.blind.unwrap();
    let unread = "not checked (open questions not read): p:OVER";
    assert!(blind.contains(unread), "{blind}");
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
    fn run_within(
        &self,
        program: &str,
        args: &[&str],
        limit: Duration,
    ) -> Result<CommandOutput, String> {
        self.wait()?;
        self.inner.run_within(program, args, limit)
    }
    fn statvfs(&self, path: &Path) -> Result<Disk, String> {
        self.inner.statvfs(path)
    }
    fn keeper_view(&self, path: &str, _: Duration) -> Result<Vec<u8>, String> {
        self.http_get(path, true)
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
