//! The time limits of the waiting check and what it says when a read does not answer.
use super::*;
use crate::oversight::probe::{CommandOutput, Disk, FileRead, Metadata};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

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

/// Each slow lane is ended at its own limit and named; the scan goes on to the next one.
#[test]
fn slow_lanes_are_named_and_hide_no_later_lane() {
    let mut probe = FakeProbe::default();
    quiet(&mut probe);
    let lanes = ["a", "b", "c", "d"];
    let refs: String = lanes
        .iter()
        .map(|lane| format!("refs/remotes/origin/lane/{lane} {}\n", NOW - 90_000))
        .collect();
    probe.commands.insert(LANES.into(), (0, refs));
    for lane in lanes {
        let query = format!(
            "git -C /fixture/code/plangraph rev-list --count origin/main..origin/lane/{lane}"
        );
        probe.commands.insert(query.clone(), (0, "1\n".into()));
        if lane != "d" {
            probe.slow.insert(query, Duration::from_secs(60));
        }
    }
    let observation = run(&probe);
    let subjects: Vec<_> = observation
        .signals
        .iter()
        .map(|signal| signal.subject.as_str())
        .collect();
    assert_eq!(subjects, ["lane_idle:lane:d"]);
    let blind = observation.blind.unwrap();
    for lane in ["a", "b", "c"] {
        assert!(blind.contains(&format!("{lane} not checked (")), "{blind}");
    }
    let limits = probe.limits.lock().unwrap();
    let mut git = limits.iter().filter(|(query, _)| query.starts_with("git "));
    assert!(git.all(|(_, limit)| *limit <= Duration::from_secs(3)));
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
