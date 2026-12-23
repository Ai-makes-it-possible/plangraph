//! The runtime safety net: a required role with no live session is started once from its
//! restart record; a live one is left alone; without a record there is an alert.

use super::{
    pass,
    tests::{apply, row, Fleet, Site, NEW, OLD},
};
use serde_json::json;
use std::{cell::RefCell, fs};

/// Leave the required role without a live session.
fn lost(site: &Site) {
    let handoff = site.ready(OLD);
    fs::remove_file(site.guard().join(format!("{OLD}.ready.json"))).unwrap();
    site.spec("routing", json!({"handoff": handoff}));
}

/// Write the role's restart record and handoff.
fn restart_record(site: &Site) {
    let record = site.ctx.state.join("launch/routing.restart.md");
    fs::write(record, "Restart from handoff /nowhere.md. Brief.\n").unwrap();
}

/// One respawn inside the window.
#[test]
fn a_required_role_with_a_restart_record_is_respawned_once() {
    let site = Site::new();
    lost(&site);
    restart_record(&site);
    let fleet = Fleet {
        clock: RefCell::new(3000.0),
        ..Fleet::default()
    };
    let watch = site.watch(&["routing"]);
    pass(&fleet, &watch, &apply());
    assert_eq!(fleet.launches(), 1, "{:?}", fleet.calls.borrow());
    // It dies again at once: no second launch inside the window.
    fleet.rows.borrow_mut().clear();
    *fleet.clock.borrow_mut() += 600.0;
    let report = pass(&fleet, &watch, &apply());
    assert_eq!(fleet.launches(), 1, "{:?}", report.lines);
    *fleet.clock.borrow_mut() += 1800.0;
    pass(&fleet, &watch, &apply());
    assert_eq!(fleet.launches(), 2);
}

/// Neither gets a launch.
#[test]
fn a_live_role_and_a_role_stopped_on_purpose_are_left_alone() {
    let site = Site::new();
    lost(&site);
    restart_record(&site);
    let fleet = Fleet {
        rows: RefCell::new(vec![row(NEW, "routing-0004")]),
        ..Fleet::default()
    };
    let watch = site.watch(&["routing"]);
    pass(&fleet, &watch, &apply());
    fleet.rows.borrow_mut().clear();
    fs::create_dir_all(site.ctx.state.join("stopped-roles")).unwrap();
    fs::write(site.ctx.state.join("stopped-roles/routing.json"), "{}").unwrap();
    pass(&fleet, &watch, &apply());
    assert_eq!(fleet.launches(), 0, "{:?}", fleet.calls.borrow());
    assert!(fleet.alerts.borrow().is_empty());
}

/// No record, no launch.
#[test]
fn a_missing_restart_record_raises_one_alert_and_no_launch() {
    let site = Site::new();
    lost(&site);
    let fleet = Fleet::default();
    let watch = site.watch(&["routing"]);
    pass(&fleet, &watch, &apply());
    pass(&fleet, &watch, &apply());
    assert_eq!(fleet.launches(), 0);
    let alerts = fleet.alerts.borrow();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("routing") && alerts[0].contains("no restart record"));
}
