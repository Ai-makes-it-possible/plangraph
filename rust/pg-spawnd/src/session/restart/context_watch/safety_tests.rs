//! What the pass must not take for granted: a roster that says too little, the record of
//! another session, and an outage that one pass did not list.

use super::{
    decide::{decide, Action},
    machine::check_daemon_roster,
    pass,
    tests::{row, Fleet, Site, NEW, OLD},
};
use crate::session::restart::lifecycle::session_rows;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
};

/// A row that does not say whether it runs, and a worker without a process.
#[test]
fn an_incomplete_roster_is_no_roster() {
    let site = Site::new();
    assert!(!session_rows(&[json!({"sessionId": "s", "name": "n"})]));
    let daemon = site.dir.path().join("roster.json");
    for text in [r#"{"workers":{"w":null}}"#, r#"{"workers":{"w":{}}}"#, "{}"] {
        fs::write(&daemon, text).unwrap();
        assert!(check_daemon_roster(&daemon).is_err(), "{text}");
    }
}

/// The record of another writer of the role does not cap this session.
#[test]
fn a_session_is_judged_on_its_own_record_and_its_launch_caps() {
    let site = Site::new();
    let caps = json!({"handoff": 90000, "hard": 100000});
    // The role's record is the later writer's.
    site.spec(
        "writer",
        json!({"session_id": NEW, "launched_caps": caps.clone()}),
    );
    let fleet = Fleet {
        tokens: BTreeMap::from([(OLD, 150_000)]),
        ..Fleet::default()
    };
    let watch = site.watch();
    let names = BTreeSet::new();
    let decided = decide(&fleet, &watch, &row(OLD, "writer-0001"), &names);
    assert_eq!(decided.action, Action::Nothing, "{}", decided.why);
    assert_eq!(decided.level, "", "{}", decided.why);

    // A lower cap given at launch binds, although the policy default is higher.
    site.spec("build", json!({"launched_caps": caps}));
    let decided = decide(&fleet, &watch, &row(OLD, "build-0001"), &names);
    assert_eq!(decided.level, "hard", "{}", decided.why);
}

/// A host left out of one pass keeps its outage, so it is not told a second time.
#[test]
fn an_outage_outlives_a_pass_that_does_not_list_the_host() {
    let site = Site::new();
    let watch = site.watch();
    let mut fleet = Fleet {
        others: vec![("box-b", Err((false, "ssh failed")))],
        clock: 3000.0,
        ..Fleet::default()
    };
    pass(&fleet, &watch, true);
    fleet.others = Vec::new();
    pass(&fleet, &watch, true);
    fleet.others = vec![("box-b", Err((false, "ssh failed")))];
    pass(&fleet, &watch, true);
    let alerts = fleet.alerts.borrow();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
}
