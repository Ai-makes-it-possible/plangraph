//! What a recycle, a stop and a respawn must not do: restart from another pair than the one
//! judged, stop a session they were not shown, or act on a roster that cannot be read.

use super::{
    decide::{decide, Action},
    pass,
    tests::{apply, row, Fleet, Site, NEW, OLD},
};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, collections::BTreeSet, fs};

const OTHER: &str = "33333333-3333-3333-3333-333333333333";

/// One ready `build` session at the hard cap.
fn ready_build(site: &Site) -> Fleet {
    site.spec("build", json!({}));
    site.ready(OLD);
    Fleet {
        rows: RefCell::new(vec![row(OLD, "build-0001")]),
        tokens: BTreeMap::from([(OLD, 310_000)]),
        clock: RefCell::new(3000.0),
        ..Fleet::default()
    }
}

/// How often the session was told to stop.
fn stops(fleet: &Fleet, sid: &str) -> usize {
    let call = format!("claude stop {}", &sid[..8]);
    fleet.calls.borrow().iter().filter(|c| **c == call).count()
}

/// The launcher is given the judged card, so it cannot pick a newer one.
#[test]
fn a_recycle_hands_the_launcher_the_pair_it_judged() {
    let site = Site::new();
    let fleet = ready_build(&site);
    let report = pass(&fleet, &site.watch(&[]), &apply());
    assert_eq!(report.code, 0, "{:?}", report.lines);
    let card = site.dir.path().join(format!("{OLD}-handoff.card.md"));
    let want = format!("--card {} --checked-pair", card.display());
    let calls = fleet.calls.borrow();
    assert!(calls.iter().any(|c| c.contains(&want)), "{calls:?}");
}

/// A session of the same role in another checkout is not part of a duplicate.
#[test]
fn stopping_an_older_duplicate_leaves_a_session_of_another_checkout_alone() {
    let site = Site::new();
    site.spec("build", json!({}));
    let at = |id: &str, name: &str, started: u64, cwd: &str| {
        let mut row = row(id, name);
        row["startedAt"] = json!(started);
        row["cwd"] = json!(cwd);
        row
    };
    let here = site.dir.path().to_str().unwrap();
    let fleet = Fleet {
        rows: RefCell::new(vec![
            at(OTHER, "build-0001", 1_000_000, "/elsewhere"),
            at(OLD, "build-0002", 2_000_000, here),
            at(NEW, "build-0003", 3_000_000, here),
        ]),
        clock: RefCell::new(5000.0),
        ..Fleet::default()
    };
    let report = pass(&fleet, &site.watch(&[]), &apply());
    assert_eq!(stops(&fleet, OLD), 1, "{:?}", report.lines);
    assert_eq!(stops(&fleet, OTHER), 0, "{:?}", fleet.calls.borrow());
}

/// The retry looks at the roster again and leaves an attended session alone; once the
/// replacement is gone, a new ready marker starts a new recycle.
#[test]
fn a_stop_is_retried_only_beside_a_live_replacement_and_an_unattended_session() {
    let site = Site::new();
    let mut fleet = ready_build(&site);
    fleet.unstoppable = true;
    let watch = site.watch(&[]);
    pass(&fleet, &watch, &apply());
    assert_eq!((fleet.launches(), stops(&fleet, OLD)), (1, 1));
    fleet.attended = true;
    pass(&fleet, &watch, &apply());
    assert_eq!(stops(&fleet, OLD), 1, "attended: no second stop");
    fleet.attended = false;
    pass(&fleet, &watch, &apply());
    assert_eq!(stops(&fleet, OLD), 2);
    // The replacement exits: nothing is stopped, and a fresh marker is served again.
    fleet.rows.borrow_mut().retain(|r| r["sessionId"] != NEW);
    pass(&fleet, &watch, &apply());
    assert_eq!((fleet.launches(), stops(&fleet, OLD)), (1, 2));
    let marker = site.guard().join(format!("{OLD}.ready.json"));
    let mut doc: Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    doc["ts"] = json!(4000.0);
    fs::write(&marker, doc.to_string()).unwrap();
    *fleet.clock.borrow_mut() += 600.0;
    pass(&fleet, &watch, &apply());
    assert_eq!(fleet.launches(), 2, "{:?}", fleet.calls.borrow());
}

/// A roster that fails after the stop proves nothing: the pass fails and the stop stays due.
#[test]
fn an_unreadable_roster_after_a_launch_keeps_the_stop_pending() {
    let site = Site::new();
    let mut fleet = ready_build(&site);
    fleet.fail_after_stop = true;
    let watch = site.watch(&[]);
    let report = pass(&fleet, &watch, &apply());
    assert_eq!(report.code, 1, "{:?}", report.lines);
    let record = site.ctx.state.join(format!("recycle/{OLD}.json"));
    let record: Value = serde_json::from_slice(&fs::read(record).unwrap()).unwrap();
    assert_eq!(record["stop_status"], "failed");
}

/// The confirmation read before a respawn is as fatal as the first one.
#[test]
fn a_roster_that_fails_at_the_confirmation_read_fails_the_pass_without_a_launch() {
    let site = Site::new();
    site.spec("build", json!({"handoff": site.ready(OLD)}));
    fs::write(site.ctx.state.join("launch/build.restart.md"), "x").unwrap();
    let fleet = Fleet {
        roster_reads_left: Some(RefCell::new(1)),
        clock: RefCell::new(3000.0),
        ..Fleet::default()
    };
    let report = pass(&fleet, &site.watch(&["build"]), &apply());
    assert_eq!(
        (report.code, fleet.launches()),
        (1, 0),
        "{:?}",
        report.lines
    );
}

/// The record of another writer of the role neither dates nor caps this session.
#[test]
fn a_session_is_judged_on_its_own_record_and_its_launch_caps() {
    let site = Site::new();
    // The role's record is the later writer's.
    site.spec("writer", json!({"session_id": NEW, "ts": 9000}));
    site.ready(OLD);
    let fleet = Fleet {
        tokens: BTreeMap::from([(OLD, 310_000)]),
        clock: RefCell::new(9500.0),
        ..Fleet::default()
    };
    let watch = site.watch(&[]);
    let names = BTreeSet::new();
    let writer = row(OLD, "writer-0001");
    let decided = decide(&fleet, &watch, &writer, &names);
    assert_eq!(decided.action, Action::Recycle, "{}", decided.why);

    // A lower cap given at launch binds, although the policy default is higher.
    fs::remove_file(site.guard().join(format!("{OLD}.ready.json"))).unwrap();
    site.spec(
        "build",
        json!({"launched_caps": {"handoff": 90000, "hard": 100000}}),
    );
    let low = Fleet {
        tokens: BTreeMap::from([(OLD, 150_000)]),
        ..Fleet::default()
    };
    let decided = decide(&low, &watch, &row(OLD, "build-0001"), &names);
    assert_eq!(decided.level, "hard", "{}", decided.why);
}

/// A host left out of one pass keeps its outage, so it is not told a second time.
#[test]
fn an_outage_outlives_a_pass_that_does_not_list_the_host() {
    let site = Site::new();
    let watch = site.watch(&[]);
    let mut fleet = Fleet {
        others: vec![("box-b", Err((false, "ssh failed")))],
        clock: RefCell::new(3000.0),
        ..Fleet::default()
    };
    pass(&fleet, &watch, &apply());
    fleet.others = Vec::new();
    pass(&fleet, &watch, &apply());
    fleet.others = vec![("box-b", Err((false, "ssh failed")))];
    pass(&fleet, &watch, &apply());
    let alerts = fleet.alerts.borrow();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
}
