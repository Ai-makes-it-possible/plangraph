//! One computer that does not answer: told once per outage, never taken for absence, and a
//! fault of this computer still fails the pass.

use super::{
    pass,
    tests::{apply, row, Fleet, Site, NEW, OLD},
    Opts,
};
use serde_json::json;
use std::{cell::RefCell, collections::BTreeMap, fs};

/// A fleet with one host that does not answer.
fn silent() -> Fleet {
    Fleet {
        others: vec![("box-b", Err((false, "ssh failed")))],
        clock: RefCell::new(3000.0),
        ..Fleet::default()
    }
}

/// The outage alerts raised so far.
fn outage_lines(fleet: &Fleet) -> usize {
    let alerts = fleet.alerts.borrow();
    alerts.iter().filter(|a| a.contains("box-b")).count()
}

/// One alert per host and outage.
#[test]
fn a_new_outage_is_told_again_only_after_the_host_answered_with_its_sessions() {
    let site = Site::new();
    let watch = site.watch(&[]);
    let mut fleet = silent();
    pass(&fleet, &watch, &apply());
    pass(&fleet, &watch, &apply());
    assert_eq!(outage_lines(&fleet), 1);
    fleet.others = vec![("box-b", Ok(Vec::new()))];
    pass(&fleet, &watch, &apply());
    fleet.others = vec![("box-b", Err((false, "ssh failed")))];
    pass(&fleet, &watch, &apply());
    assert_eq!(outage_lines(&fleet), 2);
}

/// A lost alert is not counted as told.
#[test]
fn an_alert_the_inbox_did_not_take_is_tried_again() {
    let site = Site::new();
    let watch = site.watch(&[]);
    let mut fleet = silent();
    fleet.silent_inbox = true;
    pass(&fleet, &watch, &apply());
    fleet.silent_inbox = false;
    pass(&fleet, &watch, &apply());
    pass(&fleet, &watch, &apply());
    assert_eq!(outage_lines(&fleet), 1);
}

/// An unreadable answer is tolerated twice.
#[test]
fn a_host_that_answers_without_a_session_list_is_told_on_the_third_pass() {
    let site = Site::new();
    let watch = site.watch(&[]);
    let mut fleet = silent();
    fleet.others = vec![("box-b", Err((true, "no session list in the answer")))];
    for passes in 1..=4 {
        assert_eq!(pass(&fleet, &watch, &apply()).code, 0);
        assert_eq!(
            outage_lines(&fleet),
            usize::from(passes >= 3),
            "pass {passes}"
        );
    }
}

/// A local fault is exit 1.
#[test]
fn a_fault_of_this_computer_fails_the_pass_and_starts_nothing() {
    let site = Site::new();
    site.spec("build", json!({}));
    fs::write(site.ctx.state.join("launch/build.restart.md"), "x").unwrap();
    let mut fleet = silent();
    fleet.roster_fault = true;
    let report = pass(&fleet, &site.watch(&["build"]), &apply());
    assert_eq!(report.code, 1, "{:?}", report.lines);
    assert!(fleet.calls.borrow().is_empty() && fleet.alerts.borrow().is_empty());
}

/// Without apply nothing is written or started.
#[test]
fn a_dry_run_prints_the_recycle_and_changes_nothing() {
    let site = Site::new();
    site.spec("build", json!({}));
    site.ready(OLD);
    let mut fleet = silent();
    fleet.rows = RefCell::new(vec![row(OLD, "build-0001")]);
    fleet.tokens = BTreeMap::from([(OLD, 310_000)]);
    let before = files(site.dir.path());
    let report = pass(&fleet, &site.watch(&["build"]), &Opts::default());
    assert!(
        report
            .lines
            .iter()
            .any(|l| l.starts_with("build-0001: RECYCLE (ctx 310k") && l.ends_with("[dry-run]")),
        "{:?}",
        report.lines
    );
    assert!(fleet.calls.borrow().is_empty() && fleet.alerts.borrow().is_empty());
    assert_eq!(files(site.dir.path()), before);
}

/// No second session for a role that may still run elsewhere.
#[test]
fn a_role_last_seen_on_a_host_that_went_silent_is_not_started_here() {
    let site = Site::new();
    site.spec("build", json!({"handoff": site.ready(OLD)}));
    fs::write(site.ctx.state.join("launch/build.restart.md"), "x").unwrap();
    let watch = site.watch(&["build"]);
    let mut fleet = silent();
    fleet.others = vec![("box-b", Ok(vec![row(NEW, "build-0007")]))];
    pass(&fleet, &watch, &apply());
    fleet.others = vec![("box-b", Err((false, "ssh failed")))];
    pass(&fleet, &watch, &apply());
    assert_eq!(fleet.launches(), 0, "{:?}", fleet.calls.borrow());
}

/// A failed stop is retried, not relaunched.
#[test]
fn a_session_that_will_not_stop_is_told_once_and_gets_no_second_successor() {
    let site = Site::new();
    site.spec("build", json!({}));
    site.ready(OLD);
    let mut fleet = silent();
    fleet.others = Vec::new();
    fleet.rows = RefCell::new(vec![row(OLD, "build-0001")]);
    fleet.tokens = BTreeMap::from([(OLD, 310_000)]);
    fleet.unstoppable = true;
    let watch = site.watch(&["build"]);
    for _ in 0..3 {
        pass(&fleet, &watch, &apply());
        *fleet.clock.borrow_mut() += 300.0;
    }
    let calls = fleet.calls.borrow();
    let tried = calls
        .iter()
        .filter(|c| c.starts_with("claude stop"))
        .count();
    assert_eq!(tried, 3, "{calls:?}");
    drop(calls);
    assert_eq!(fleet.launches(), 1, "{:?}", fleet.calls.borrow());
    let alerts: Vec<String> = fleet.alerts.borrow().clone();
    let stop = alerts.iter().filter(|a| a.contains("stop")).count();
    assert_eq!(stop, 1, "{alerts:?}");
}

/// Every file below `dir` with its bytes.
fn files(dir: &std::path::Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_owned()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap().flatten() {
            if entry.path().is_dir() {
                stack.push(entry.path());
            } else {
                let name = entry.path().display().to_string();
                out.insert(name, fs::read(entry.path()).unwrap());
            }
        }
    }
    out
}
