//! Run the registered check over a fixture checkout and a fixture Keeper.
use super::super::{evaluate, Context, Observation};
use crate::keeper_deploy::route_parity::SOURCES;
use crate::oversight::{
    config::{Config, BUILTIN},
    finding::Severity,
    probe_fake::FakeProbe,
};
use serde_json::Value;
use std::{collections::BTreeMap, path::Path};

const HEAD: &str = "0123456789012345678901234567890123456789";

/// Main names `ready` for GET and `claim` for POST; the Keeper answers each as `statuses` says.
fn run(statuses: &[(&str, u16)], fetched: bool) -> Result<Observation, String> {
    let mut probe = FakeProbe::default();
    let git = |args: &str| format!("git -C /srv/fixture/code/plangraph {args}");
    probe.commands.insert(
        git("ls-remote --exit-code origin refs/heads/main"),
        (0, format!("{HEAD}\trefs/heads/main\n")),
    );
    let sources = [
        "READ_VERBS = {\"ready\"}\nWRITE_VERBS = {\"claim\"}\nREAD_VERBS |= _inbox.READ_VERBS\n",
        "",
        "READ_VERBS = {\"questions\"}\nWRITE_VERBS = {\"answer\"}\n",
        "",
    ];
    for (path, source) in SOURCES.iter().zip(sources) {
        let code = if fetched { 0 } else { 128 };
        let command = git(&format!("show {HEAD}:{path}"));
        probe.commands.insert(command, (code, source.to_owned()));
    }
    probe
        .statuses
        .insert("GET v1/health".into(), (200, r#"{"status":"ok"}"#.into()));
    for (asked, status) in statuses {
        let reply = (*status, "no route".to_owned());
        probe.statuses.insert((*asked).to_owned(), reply);
    }
    let config = Config::parse(BUILTIN).unwrap();
    let check = config.check.iter().find(|row| row.id == "keeper.routes");
    let env = BTreeMap::new();
    let roles = ["keeper".to_owned()].into();
    evaluate(&Context {
        check: check.expect("the check is scheduled"),
        config: &config,
        probe: &probe,
        env: &env,
        home: Path::new("/srv/fixture"),
        host: "fixture",
        roles: &roles,
        prior: Value::Null,
        now: 0,
        heartbeat_age: None,
    })
}

#[test]
fn a_missing_route_of_main_alarms_and_a_complete_keeper_does_not() {
    let served = [
        ("POST v1/ready", 405),
        ("GET v1/claim", 405),
        ("POST v1/questions", 405),
    ];
    assert!(run(&served, true).unwrap().signals.is_empty());
    let older = [
        ("POST v1/ready", 405),
        ("GET v1/claim", 404),
        ("POST v1/questions", 405),
    ];
    let found = run(&older, true).unwrap();
    assert_eq!(found.signals[0].severity, Severity::Urgent);
    assert_eq!(found.signals[0].evidence["missing"][0], "POST /claim");
    assert_eq!(found.signals[0].evidence["main"], HEAD);
}

#[test]
fn an_unfetched_main_or_an_unanswered_keeper_is_no_clean_reading() {
    assert!(run(&[], false).is_err());
    assert!(run(&[], true).is_err());
}
