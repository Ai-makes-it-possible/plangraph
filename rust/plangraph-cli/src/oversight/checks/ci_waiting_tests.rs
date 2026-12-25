//! The hourly check: a case is a finding from the second run that sees it.
use super::{ci_waiting, Context};
use crate::oversight::config::{Config, BUILTIN};
use crate::oversight::probe::SystemProbe;
use crate::runner::waiting_tests::{actions, Stored, NOW};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One run of the check over `github` after a run that stored `prior`.
fn run(home: &std::path::Path, github: &Stored, prior: Value) -> super::Observation {
    let config = Config::parse(BUILTIN).unwrap();
    let check = config
        .check
        .iter()
        .find(|row| row.id == ci_waiting::ID)
        .unwrap();
    let env = BTreeMap::new();
    let roles = BTreeSet::new();
    let probe = SystemProbe {
        env: BTreeMap::new(),
    };
    let context = Context {
        check,
        config: &config,
        probe: &probe,
        env: &env,
        home,
        host: "keeper",
        roles: &roles,
        prior,
        now: NOW,
        heartbeat_age: None,
    };
    ci_waiting::evaluate_with(&context, github).unwrap()
}

#[test]
fn a_case_seen_twice_is_one_finding() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".config/plangraph");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("site.toml"),
        "[ci_waiting]\nowners = [\"example-org\"]\n",
    )
    .unwrap();
    let mut github = Stored::new(&["site"]);
    github.queued("site", "fleet-ci", "2026-01-01T00:30:00Z");

    let first = run(home.path(), &github, Value::Null);
    assert!(first.signals.is_empty() && first.complete);
    let second = run(home.path(), &github, first.data);
    assert_eq!(second.signals.len(), 1);
    let third = run(home.path(), &github, second.data);
    assert_eq!(third.signals.len(), 1);
    assert_eq!(third.signals[0].subject, second.signals[0].subject);
    assert!(third.signals[0].summary.contains("example-org/site ci.yml"));

    // An unreadable repository clears nothing and keeps the case seen.
    let queued = actions("site", "runs?status=queued");
    let answer = github.rest.remove(&queued).unwrap();
    let blind = run(home.path(), &github, third.data);
    assert!(!blind.complete && blind.signals.is_empty());
    assert!(blind.blind.unwrap().contains("example-org/site"));
    github.rest.insert(queued, answer);
    assert_eq!(run(home.path(), &github, blind.data).signals.len(), 1);
}
