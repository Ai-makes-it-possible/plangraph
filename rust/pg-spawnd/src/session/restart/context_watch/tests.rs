use super::{pass, HostView, Opts, Watch, WatchHost};
use crate::session::restart::lifecycle::{row_is_live, Ctx, Host};
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, VecDeque},
    fs, io,
    path::{Path, PathBuf},
};

pub(super) const OLD: &str = "11111111-1111-1111-1111-111111111111";
pub(super) const NEW: &str = "22222222-2222-2222-2222-222222222222";

/// The rows of a made-up host, or whether it was unreachable and why it gave none.
pub(super) type Answer = Result<Vec<Value>, (bool, &'static str)>;

/// A scripted fleet: local rows, other computers, context fills and what was done.
#[derive(Default)]
pub(super) struct Fleet {
    pub rows: RefCell<Vec<Value>>,
    pub others: Vec<(&'static str, Answer)>,
    /// Answers of the other computers for the next looks, ahead of `others`.
    pub later: RefCell<VecDeque<Vec<(&'static str, Answer)>>>,
    pub tokens: BTreeMap<&'static str, u64>,
    pub idle: BTreeMap<&'static str, f64>,
    pub card_refusal: Option<&'static str>,
    pub silent_inbox: bool,
    pub roster_fault: bool,
    pub unstoppable: bool,
    pub attended: bool,
    /// The roster fails once a session was told to stop.
    pub fail_after_stop: bool,
    /// When set, how many more roster reads answer.
    pub roster_reads_left: Option<RefCell<usize>>,
    pub calls: RefCell<Vec<String>>,
    pub alerts: RefCell<Vec<String>>,
    pub told: RefCell<Vec<String>>,
    pub clock: RefCell<f64>,
}

impl Fleet {
    /// The launches asked for.
    pub(super) fn launches(&self) -> usize {
        let calls = self.calls.borrow();
        calls.iter().filter(|c| c.contains("--respawn")).count()
    }
}

impl Host for Fleet {
    /// The made-up rows of this computer.
    fn roster(&self) -> io::Result<Vec<Value>> {
        let spent = self.roster_reads_left.as_ref().is_some_and(|left| {
            let mut left = left.borrow_mut();
            let spent = *left == 0;
            *left = left.saturating_sub(1);
            spent
        });
        let stopped = self
            .calls
            .borrow()
            .iter()
            .any(|c| c.starts_with("claude stop"));
        if self.roster_fault || spent || self.fail_after_stop && stopped {
            return Err(io::Error::other("no roster"));
        }
        Ok(self.rows.borrow().clone())
    }
    /// A row that is not done is live.
    fn live(&self, row: &Value) -> bool {
        let workers = json!({"w": {"pid": 1, "procStart": "7", "sessionId": row["sessionId"]}});
        row_is_live(row, &workers, &|_| Some("7".to_owned()))
    }
    /// Record the call and play a launcher.
    fn run(&self, argv: &[String]) -> io::Result<(i32, String)> {
        self.calls.borrow_mut().push(argv.join(" "));
        if let Some(at) = argv.iter().position(|a| a == "session") {
            let role = argv[at + 1].clone();
            self.rows
                .borrow_mut()
                .push(json!({"sessionId": NEW, "name": format!("{role}-0002"),
                "state": "working", "kind": "background", "startedAt": 5_000_000.0}));
            return Ok((0, format!("fleet-launch: started {NEW}\n")));
        }
        if argv.get(1).map(String::as_str) == Some("stop") && !self.unstoppable {
            for row in self.rows.borrow_mut().iter_mut() {
                if row["sessionId"]
                    .as_str()
                    .unwrap()
                    .starts_with(argv[2].as_str())
                {
                    row["state"] = json!("stopped");
                }
            }
        }
        Ok((0, String::new()))
    }
    /// The made-up attended mark.
    fn attended(&self, _id: &str, _window_s: u64) -> bool {
        self.attended
    }
    /// Every successor shows a turn.
    fn assistant_turn(&self, _id: &str) -> bool {
        true
    }
    /// The made-up handoff check passes.
    fn handoff_check(&self) -> Result<(), String> {
        Ok(())
    }
    /// Keep the alert.
    fn alert(&self, line: &str) {
        self.alerts.borrow_mut().push(line.to_owned());
    }
    /// The made-up clock.
    fn now(&self) -> f64 {
        *self.clock.borrow()
    }
    /// Waiting moves the clock.
    fn wait(&self, seconds: f64) {
        *self.clock.borrow_mut() += seconds;
    }
}

impl WatchHost for Fleet {
    /// The made-up hosts, or a policy fault.
    fn other_hosts(&self) -> Result<Vec<(String, HostView)>, String> {
        let view = |answer: &Result<Vec<Value>, (bool, &'static str)>| match answer {
            Ok(rows) => HostView::Rows(rows.clone()),
            Err((false, why)) => HostView::Unreachable((*why).to_owned()),
            Err((true, why)) => HostView::Unverifiable((*why).to_owned()),
        };
        let next = self.later.borrow_mut().pop_front();
        Ok(next
            .as_ref()
            .unwrap_or(&self.others)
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
    /// The made-up card refusal.
    fn card_problem(&self, _card: &Path) -> Option<String> {
        self.card_refusal.map(str::to_owned)
    }
    /// Keep what a session was told.
    fn tell_session(&self, role: &str, _id: &str, line: &str) -> io::Result<()> {
        self.told.borrow_mut().push(format!("{role}: {line}"));
        Ok(())
    }
    /// Keep the line, unless the inbox is made to refuse.
    fn deliver(&self, line: &str) -> bool {
        if !self.silent_inbox {
            self.alert(line);
        }
        !self.silent_inbox
    }
}

/// A made-up fleet directory: launch records, a handoff with its card and the guard state.
pub(super) struct Site {
    pub dir: tempfile::TempDir,
    pub ctx: Ctx,
}

impl Site {
    /// A state and guard folder in a temporary home.
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx {
            state: dir.path().join("state"),
            launcher: vec!["pg-spawnd".into(), "session".into()],
            confirm_s: 10.0,
            step_s: 5.0,
            host: "box-a".into(),
        };
        fs::create_dir_all(ctx.state.join("launch")).unwrap();
        fs::create_dir_all(dir.path().join("guard")).unwrap();
        Self { dir, ctx }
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
        let path = self.ctx.state.join(format!("launch/{role}.json"));
        fs::write(path, spec.to_string()).unwrap();
    }

    /// A handoff, its card and the ready marker of `session`; returns the handoff.
    pub(super) fn ready(&self, session: &str) -> PathBuf {
        let handoff = self.dir.path().join(format!("{session}-handoff.md"));
        fs::write(&handoff, "# handoff\n").unwrap();
        fs::write(handoff.with_extension("card.md"), "# card\n").unwrap();
        let marker = json!({"session_id": session, "handoff": handoff, "cwd": self.dir.path(), "ts": 2000.0});
        fs::write(
            self.guard().join(format!("{session}.ready.json")),
            marker.to_string(),
        )
        .unwrap();
        handoff
    }

    /// The pass inputs with these required roles.
    pub(super) fn watch(&self, roles: &[&str]) -> Watch<'_> {
        Watch {
            ctx: &self.ctx,
            guard: self.guard(),
            router: self.dir.path().join("router"),
            policy: None,
            roles: roles.iter().map(|r| (*r).to_owned()).collect(),
        }
    }
}

/// One live background session.
pub(super) fn row(id: &str, name: &str) -> Value {
    json!({"sessionId": id, "id": &id[..8], "name": name, "kind": "background",
        "state": "working", "startedAt": 1_000_000.0, "cwd": "/"})
}

/// A pass that acts.
pub(super) fn apply() -> Opts {
    Opts {
        apply: true,
        only_session: None,
    }
}

/// The done criterion with a stubbed unreachable host.
#[test]
fn an_unreachable_host_does_not_stop_the_care_of_the_reachable_sessions() {
    let site = Site::new();
    site.spec("build", json!({}));
    site.spec("remote-role", json!({"host": "box-b"}));
    site.ready(OLD);
    let fleet = Fleet {
        rows: RefCell::new(vec![row(OLD, "build-0001")]),
        others: vec![("box-b", Err((false, "connection timed out")))],
        tokens: BTreeMap::from([(OLD, 310_000)]),
        clock: RefCell::new(3000.0),
        ..Fleet::default()
    };

    let watch = site.watch(&["build", "remote-role"]);
    let first = pass(&fleet, &watch, &apply());
    let second = pass(&fleet, &watch, &apply());

    assert_eq!((first.code, second.code), (0, 0), "{:?}", first.lines);
    assert_eq!(fleet.launches(), 1, "{:?}", fleet.calls.borrow());
    assert!(fleet
        .calls
        .borrow()
        .iter()
        .any(|c| c == "claude stop 11111111"));
    assert!(
        !fleet
            .calls
            .borrow()
            .iter()
            .any(|c| c.contains("remote-role")),
        "a role of the unknown host is neither recovered nor listed dead"
    );
    let alerts = fleet.alerts.borrow();
    let outage: Vec<_> = alerts.iter().filter(|a| a.contains("box-b")).collect();
    assert_eq!(outage.len(), 1, "{alerts:?}");
    assert!(
        !first.lines.iter().any(|l| l.contains("remote-role")),
        "{:?}",
        first.lines
    );
}
