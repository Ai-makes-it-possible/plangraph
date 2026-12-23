//! One computer that does not answer: told once per outage, never taken for absence, and a
//! fault of this computer still fails the pass.

use super::{
    pass,
    tests::{row, Fleet, Site, OLD},
};
use std::{collections::BTreeMap, fs};

/// A fleet with one host that does not answer.
fn silent() -> Fleet {
    Fleet {
        others: vec![("box-b", Err((false, "ssh failed")))],
        clock: 3000.0,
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
    let watch = site.watch();
    let mut fleet = silent();
    pass(&fleet, &watch, true);
    pass(&fleet, &watch, true);
    assert_eq!(outage_lines(&fleet), 1);
    fleet.others = vec![("box-b", Ok(Vec::new()))];
    pass(&fleet, &watch, true);
    fleet.others = vec![("box-b", Err((false, "ssh failed")))];
    pass(&fleet, &watch, true);
    assert_eq!(outage_lines(&fleet), 2);
}

/// A lost alert is not counted as told.
#[test]
fn an_alert_the_inbox_did_not_take_is_tried_again() {
    let site = Site::new();
    let watch = site.watch();
    let mut fleet = silent();
    fleet.silent_inbox = true;
    pass(&fleet, &watch, true);
    fleet.silent_inbox = false;
    pass(&fleet, &watch, true);
    pass(&fleet, &watch, true);
    assert_eq!(outage_lines(&fleet), 1);
}

/// An unreadable answer is tolerated twice.
#[test]
fn a_host_that_answers_without_a_session_list_is_told_on_the_third_pass() {
    let site = Site::new();
    let watch = site.watch();
    let mut fleet = silent();
    fleet.others = vec![("box-b", Err((true, "no session list in the answer")))];
    for passes in 1..=4 {
        assert_eq!(pass(&fleet, &watch, true).code, 0);
        assert_eq!(
            outage_lines(&fleet),
            usize::from(passes >= 3),
            "pass {passes}"
        );
    }
}

/// A local fault is exit 1.
#[test]
fn a_fault_of_this_computer_fails_the_pass_and_tells_nothing() {
    let site = Site::new();
    let mut fleet = silent();
    fleet.roster_fault = true;
    let report = pass(&fleet, &site.watch(), true);
    assert_eq!(report.code, 1, "{:?}", report.lines);
    assert!(fleet.alerts.borrow().is_empty());
}

/// Without apply nothing is written or told.
#[test]
fn a_dry_run_prints_the_alert_and_changes_nothing() {
    let site = Site::new();
    let mut fleet = silent();
    fleet.rows = vec![row(OLD, "build-0001")];
    fleet.tokens = BTreeMap::from([(OLD, 310_000)]);
    let before = files(site.dir.path());
    let report = pass(&fleet, &site.watch(), false);
    assert!(
        report
            .lines
            .iter()
            .any(|l| l == "build-0001: ALERT (ctx 310k, no launch spec) [dry-run]"),
        "{:?}",
        report.lines
    );
    assert!(fleet.alerts.borrow().is_empty());
    assert_eq!(files(site.dir.path()), before);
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
