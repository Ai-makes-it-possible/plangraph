use super::{pass, Background, HostView, Watch, WatchHost};
use crate::session::restart::{lifecycle::row_is_live, successor::Outcome};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, fs, io, path::PathBuf};

pub(super) const OLD: &str = "11111111-1111-1111-1111-111111111111";
pub(super) const NEW: &str = "22222222-2222-2222-2222-222222222222";

/// The rows of a made-up host, or whether it was unreachable and why it gave none.
pub(super) type Answer = Result<Vec<Value>, (bool, &'static str)>;

/// A scripted fleet: local rows, other computers, context fills and the alerts raised.
#[derive(Default)]
pub(super) struct Fleet {
    pub rows: Vec<Value>,
    pub others: Vec<(&'static str, Answer)>,
    pub tokens: BTreeMap<&'static str, u64>,
    pub idle: BTreeMap<&'static str, f64>,
    pub silent_inbox: bool,
    pub roster_fault: bool,
    pub alerts: RefCell<Vec<String>>,
    pub clock: f64,
    pub background: Background,
    pub recycle_fails: bool,
    pub recycle_skips: bool,
    pub recycled: RefCell<Vec<PathBuf>>,
}

impl WatchHost for Fleet {
    /// The made-up rows of this computer.
    fn sessions(&self) -> io::Result<Vec<Value>> {
        if self.roster_fault {
            return Err(io::Error::other("no roster"));
        }
        Ok(self.rows.clone())
    }
    /// What the made-up daemon says about background rows.
    fn background(&self) -> Background {
        self.background.clone()
    }
    /// Keep the marker and answer as scripted.
    fn recycle(&self, marker: &std::path::Path) -> Outcome {
        self.recycled.borrow_mut().push(marker.to_owned());
        if self.recycle_skips {
            return Outcome::Skipped("another launcher holds the role lock".into());
        }
        if self.recycle_fails {
            return Outcome::Failed("launcher exit 2".into());
        }
        Outcome::Started(NEW.to_owned())
    }
    /// A row that is not done is live, unless the script says its worker is gone.
    fn is_running(&self, row: &Value) -> bool {
        if row["gone"] == true {
            return false;
        }
        let workers = json!({"w": {"pid": 1, "procStart": "7", "sessionId": row["sessionId"]}});
        row_is_live(row, &workers, &|_| Some("7".to_owned()))
    }
    /// The made-up clock.
    fn unix_time(&self) -> f64 {
        self.clock
    }
    /// The made-up hosts.
    fn other_hosts(&self) -> Result<Vec<(String, HostView)>, String> {
        let view = |answer: &Answer| match answer {
            Ok(rows) => HostView::Rows(rows.clone()),
            Err((false, why)) => HostView::Unreachable((*why).to_owned()),
            Err((true, why)) => HostView::Unverifiable((*why).to_owned()),
        };
        Ok(self
            .others
            .iter()
            .map(|(n, a)| ((*n).to_owned(), view(a)))
            .collect())
    }
    /// The made-up context fill.
    fn context_tokens(&self, id: &str) -> Option<u64> {
        self.tokens.get(id).copied()
    }
    /// The made-up idle time.
    fn idle_s(&self, id: &str) -> Option<f64> {
        self.idle.get(id).copied()
    }
    /// Keep the line, unless the inbox is made to refuse.
    fn deliver(&self, line: &str) -> bool {
        if !self.silent_inbox {
            self.alerts.borrow_mut().push(line.to_owned());
        }
        !self.silent_inbox
    }
}

/// A made-up fleet directory: launch records and the guard state.
pub(super) struct Site {
    pub dir: tempfile::TempDir,
}

impl Site {
    /// A state and guard folder in a temporary home.
    pub(super) fn new() -> Self {
        let site = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(site.state().join("launch")).unwrap();
        fs::create_dir_all(site.guard()).unwrap();
        site
    }

    /// The routing state folder.
    pub(super) fn state(&self) -> PathBuf {
        self.dir.path().join("state")
    }

    /// The guard folder.
    pub(super) fn guard(&self) -> PathBuf {
        self.dir.path().join("guard")
    }

    /// Write a complete launch record of a role.
    pub(super) fn spec(&self, role: &str, extra: Value) {
        let prompt = self.dir.path().join(format!("{role}.md"));
        fs::write(&prompt, "Brief.\n").unwrap();
        let mut spec = json!({"model": "sonnet", "effort": "high", "prompt_file": prompt,
            "cwd": self.dir.path(), "ts": 1});
        for (key, value) in extra.as_object().unwrap() {
            spec[key] = value.clone();
        }
        let path = self.state().join(format!("launch/{role}.json"));
        fs::write(path, spec.to_string()).unwrap();
    }

    /// The ready marker of `session`, naming a handoff.
    pub(super) fn ready(&self, session: &str) {
        let handoff = self.dir.path().join(format!("{session}-handoff.md"));
        let marker = json!({"session_id": session, "handoff": handoff, "cwd": self.dir.path(), "ts": 2000.0});
        fs::write(
            self.guard().join(format!("{session}.ready.json")),
            marker.to_string(),
        )
        .unwrap();
    }

    /// The pass inputs.
    pub(super) fn watch(&self) -> Watch {
        Watch {
            state: self.state(),
            guard: self.guard(),
            policy: None,
        }
    }
}

/// One live background session.
pub(super) fn row(id: &str, name: &str) -> Value {
    json!({"sessionId": id, "id": &id[..8], "name": name, "kind": "background",
        "state": "working", "startedAt": 1_000_000.0, "cwd": "/"})
}

/// The done criterion with a stubbed unreachable host.
#[test]
fn an_unreachable_host_does_not_stop_the_care_of_the_reachable_sessions() {
    let site = Site::new();
    let fleet = Fleet {
        rows: vec![row(OLD, "build-0001")],
        others: vec![("box-b", Err((false, "connection timed out")))],
        tokens: BTreeMap::from([(OLD, 310_000)]),
        clock: 3000.0,
        ..Fleet::default()
    };

    let watch = site.watch();
    let first = pass(&fleet, &watch, true);
    let second = pass(&fleet, &watch, true);

    assert_eq!((first.code, second.code), (0, 0), "{:?}", first.lines);
    assert!(
        first
            .lines
            .iter()
            .any(|l| l == "build-0001: ALERT (ctx 310k, no launch spec)"),
        "{:?}",
        first.lines
    );
    let alerts = fleet.alerts.borrow();
    assert_eq!(alerts.len(), 2, "one per host and session: {alerts:?}");
    assert!(alerts[0].contains("host box-b unreachable"), "{alerts:?}");
    assert!(alerts[1].starts_with("build-0001: "), "{alerts:?}");
}

/// A ready handoff is served by the successor step, which the pass calls.
#[test]
fn a_session_with_a_ready_handoff_is_recycled() {
    let site = Site::new();
    site.spec("build", json!({}));
    site.ready(OLD);
    let fleet = Fleet {
        rows: vec![row(OLD, "build-0001")],
        tokens: BTreeMap::from([(OLD, 310_000)]),
        clock: 3000.0,
        ..Fleet::default()
    };
    let report = pass(&fleet, &site.watch(), true);
    assert_eq!(report.code, 0, "{:?}", report.lines);
    assert_eq!(
        report.lines,
        [format!("build-0001: recycled, successor {NEW}")]
    );
    assert_eq!(fleet.recycled.borrow().len(), 1);
    assert!(fleet.alerts.borrow().is_empty());
}
