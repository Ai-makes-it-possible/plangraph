//! A home with two invented computers, a site table and fake Keeper answers.
use super::super::sessions_waiting::{evaluate, ID};
use super::super::{Context, Observation};
use crate::oversight::config::{self, Check};
use crate::oversight::probe_fake::FakeProbe;
use chrono::DateTime;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// 2027-01-15T08:00:00Z.
pub(super) const NOW: i64 = 1_800_000_000;
pub(super) const REMOTE: &str =
    "ssh -o BatchMode=yes -o ConnectTimeout=5 -- beta-route ~/.local/bin/plangraph oversight writers";

pub(super) fn stamp(at: i64) -> String {
    DateTime::from_timestamp(at, 0)
        .unwrap()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

pub(super) fn minute(at: i64) -> String {
    stamp(at).replace(":00Z", "Z")
}

pub(super) fn ago(minutes: i64) -> i64 {
    NOW - minutes * 60
}

/// One home with two computers, two site projects and one state file.
pub(super) struct Fleet {
    pub home: tempfile::TempDir,
    pub probe: FakeProbe,
    /// Ready items of the Keeper answer, by project.
    pub ready: Vec<(String, usize)>,
    /// Snapshot items: project, state and time of the last change.
    pub items: Vec<(String, String, i64)>,
    pub state: PathBuf,
    pub keeper_down: bool,
}

impl Fleet {
    pub fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join(".config/plangraph");
        std::fs::create_dir_all(&config).unwrap();
        let host = |id: &str, route: Value| {
            json!({"id":id,"aliases":[],"class":"workstation","transport":route,"os":"linux",
                   "repos":{},"roles":["implement"],"state_dir":"/srv/state",
                   "caps":{"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":0},
                   "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1})
        };
        let mut beta = host("beta-box", json!("ssh"));
        beta["ssh_target"] = json!("beta-route");
        let registry = json!({"version":1,"self":"alpha-box",
            "hosts":[host("alpha-box", json!("local")), beta]});
        std::fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
        let state = home.path().join("notes/STATE.md");
        let site = format!(
            "[projects.demo]\nrepository = \"acme/demo\"\n\
             [projects.parked]\nrepository = \"acme/parked\"\npaused = true\n\
             [sessions_waiting]\nstate_files = [\"{}\"]\n",
            state.display()
        );
        std::fs::write(config.join("site.toml"), site).unwrap();
        let mut fleet = Self {
            home,
            probe: FakeProbe::default(),
            ready: vec![("demo".into(), 2)],
            items: Vec::new(),
            state,
            keeper_down: false,
        };
        fleet.state_file("# State\n");
        fleet.here(json!([]), json!([]));
        fleet.there(json!([]), json!([]));
        fleet
    }

    pub fn state_file(&mut self, text: &str) {
        self.probe.file(self.state.clone(), 7, NOW, text);
    }

    pub fn local(&self) -> String {
        let bin = self.home.path().join(".local/bin/plangraph");
        format!("{} oversight writers", bin.display())
    }

    fn census(writers: Value, activity: Value) -> String {
        json!({"schema":1,"writers":writers,"activity":activity,"note":null}).to_string()
    }

    pub fn here(&mut self, writers: Value, activity: Value) {
        let key = self.local();
        let answer = (0, Self::census(writers, activity));
        self.probe.commands.insert(key, answer);
    }

    pub fn there(&mut self, writers: Value, activity: Value) {
        let answer = (0, Self::census(writers, activity));
        self.probe.commands.insert(REMOTE.into(), answer);
    }

    pub(super) fn keeper(&mut self) {
        let ready: Vec<_> = self
            .ready
            .iter()
            .flat_map(|(project, count)| {
                (0..*count).map(move |n| json!({"key":format!("{project}:R{n}"),"project":project}))
            })
            .collect();
        let items: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .map(|(n, (project, state, at))| {
                json!({"key":format!("{project}:S{n}"),"project":project,
                       "state":state,"updated_at":stamp(*at)})
            })
            .collect();
        let answers = [
            ("v1/ready?fmt=json&agent=1&all=1", json!({"items":ready})),
            (
                "v1/snapshot?fmt=json&fields=project,state,updated_at&blocks=items",
                json!({"items":items}),
            ),
        ];
        self.probe.http.clear();
        for (path, body) in answers.into_iter().filter(|_| !self.keeper_down) {
            self.probe
                .http
                .insert(path.into(), body.to_string().into_bytes());
        }
    }

    pub fn run(&mut self, now: i64, prior: Value) -> Observation {
        self.keeper();
        let ctx = Context {
            check: &Check::test(ID, 600),
            config: &config::Config::parse(config::BUILTIN).unwrap(),
            probe: &self.probe,
            env: &BTreeMap::new(),
            home: self.home.path(),
            host: "alpha-box",
            roles: &Default::default(),
            prior,
            now,
            heartbeat_age: None,
        };
        evaluate(&ctx).unwrap()
    }

    /// Judge `NOW` after a reading `minutes` ago that had the same computers and Keeper.
    pub fn idle_for(&mut self, minutes: i64) -> Observation {
        let first = self.run(ago(minutes), Value::Null);
        self.run(NOW, first.data)
    }
}

pub(super) fn subjects(seen: &Observation) -> Vec<&str> {
    seen.signals.iter().map(|s| s.subject.as_str()).collect()
}

pub(super) fn since(project: &str, at: i64) -> Value {
    json!({"since":{project:at}})
}
