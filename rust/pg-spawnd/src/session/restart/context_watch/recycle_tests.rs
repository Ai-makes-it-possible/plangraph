//! The pass recycles a ready session whatever another computer says, and holds back only what
//! could live where nobody can read.

use super::{
    pass,
    tests::{row, Fleet, Site, NEW, OLD},
    Background, Report,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// A session of `build` at the hard cap whose handoff is ready, beside `others`.
fn ready_fleet(site: &Site, others: Vec<(&'static str, super::tests::Answer)>) -> Fleet {
    site.ready(OLD);
    Fleet {
        rows: vec![row(OLD, "build-0001")],
        others,
        tokens: BTreeMap::from([(OLD, 310_000)]),
        clock: 3000.0,
        ..Fleet::default()
    }
}

/// Whether a printed line holds every part.
fn says(report: &Report, parts: &[&str]) -> bool {
    report
        .lines
        .iter()
        .any(|line| parts.iter().all(|part| line.contains(part)))
}

/// The old background record of another computer whose daemon ended.
fn ended(name: &str) -> Value {
    json!({"sessionId": "629df451-0000-0000-0000-000000000000", "name": name,
        "state": "blocked", "ended_record": true})
}

/// The done criterion: one silent computer, one reachable session at cap.
#[test]
fn an_unreachable_host_does_not_stop_the_recycling_of_a_reachable_session() {
    let site = Site::new();
    site.spec("build", json!({}));
    let fleet = ready_fleet(&site, vec![("box-b", Err((false, "timed out")))]);
    let report = pass(&fleet, &site.watch(), true);
    assert_eq!(report.code, 0, "{:?}", report.lines);
    let marker = site.guard().join(format!("{OLD}.ready.json"));
    assert_eq!(*fleet.recycled.borrow(), [marker]);
    let alerts = fleet.alerts.borrow();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("host box-b unreachable"), "{alerts:?}");
    let text = report.lines.join("\n");
    assert!(
        !text.contains("recover") && !text.contains("dead"),
        "{text}"
    );
}

/// Only what could live on the silent computer waits for it.
#[test]
fn a_role_recorded_on_the_unknown_computer_is_not_recycled() {
    let site = Site::new();
    site.spec("build", json!({"host": "box-b"}));
    let fleet = ready_fleet(&site, vec![("box-b", Err((false, "timed out")))]);
    let report = pass(&fleet, &site.watch(), true);
    assert!(fleet.recycled.borrow().is_empty());
    assert!(
        says(&report, &["build-0001", "box-b", "unknown"]),
        "{:?}",
        report.lines
    );
    // Recorded on a computer that answers: it goes on beside the silent one.
    site.spec("build", json!({"host": "box-c"}));
    let fleet = ready_fleet(
        &site,
        vec![
            ("box-b", Err((false, "timed out"))),
            ("box-c", Ok(Vec::new())),
        ],
    );
    pass(&fleet, &site.watch(), true);
    assert_eq!(fleet.recycled.borrow().len(), 1);
}

/// Only a remote owner holds the watchdog before it can count an attempt.
#[test]
fn a_newer_session_on_another_computer_blocks_the_recycle_and_an_older_one_does_not() {
    for (name, recycled) in [("build-0002", 0), ("build-0000", 1), ("other-0009", 1)] {
        let site = Site::new();
        site.spec("build", json!({}));
        let other = json!({"sessionId": NEW, "name": name, "status": "idle"});
        let fleet = ready_fleet(&site, vec![("box-b", Ok(vec![other]))]);
        let report = pass(&fleet, &site.watch(), true);
        assert_eq!(
            fleet.recycled.borrow().len(),
            recycled,
            "{name}: {:?}",
            report.lines
        );
    }
}

/// A single record without a worker is reported by itself; its computer stays known.
#[test]
fn a_record_without_a_worker_is_reported_by_itself_and_the_ready_session_is_recycled() {
    let site = Site::new();
    site.spec("build", json!({}));
    let fleet = ready_fleet(&site, vec![("box-b", Ok(vec![ended("build-0009")]))]);
    let report = pass(&fleet, &site.watch(), true);
    assert_eq!(report.code, 0);
    assert_eq!(fleet.recycled.borrow().len(), 1, "{:?}", report.lines);
    assert!(
        says(&report, &["box-b", "build-0009", "629df451", "ended"]),
        "{:?}",
        report.lines
    );
    assert!(!says(&report, &["hosts unknown"]), "{:?}", report.lines);
    assert!(fleet.alerts.borrow().is_empty());
}

/// The same record on this computer: without a daemon it has ended.
#[test]
fn a_local_record_without_a_daemon_is_reported_as_ended() {
    let site = Site::new();
    site.spec("build", json!({}));
    let mut fleet = ready_fleet(&site, Vec::new());
    fleet.rows.push(
        json!({"sessionId": NEW, "name": "build-0009", "state": "blocked",
        "gone": true}),
    );
    fleet.background = Background::NoDaemon;
    let report = pass(&fleet, &site.watch(), true);
    assert!(
        says(&report, &["build-0009", "ended"]),
        "{:?}",
        report.lines
    );
    assert_eq!(fleet.recycled.borrow().len(), 1);
}

/// A daemon that runs without a roster: its records are unknown, and only their roles wait.
#[test]
fn records_beside_a_daemon_without_a_roster_block_only_their_role() {
    for (name, recycled) in [("build-0009", 0), ("other-0009", 1)] {
        let site = Site::new();
        site.spec("build", json!({}));
        let mut fleet = ready_fleet(&site, Vec::new());
        fleet
            .rows
            .push(json!({"sessionId": NEW, "name": name, "state": "blocked", "gone": true}));
        fleet.background = Background::Silent("no daemon roster".into());
        let report = pass(&fleet, &site.watch(), true);
        assert!(
            says(&report, &[name, "cannot be judged"]),
            "{:?}",
            report.lines
        );
        assert_eq!(fleet.recycled.borrow().len(), recycled, "{name}");
    }
}

/// A successor that keeps failing is tried three times an hour, then told once.
#[test]
fn a_recycle_that_keeps_failing_stops_after_three_in_an_hour() {
    assert_recycle_retry_limit(Vec::new());
}

/// A failed launch beside an older remote peer still consumes tries and alerts.
#[test]
fn an_older_remote_peer_does_not_suppress_relaunch_alerts() {
    let older = json!({"sessionId": NEW, "name": "build-0000", "status": "idle"});
    assert_recycle_retry_limit(vec![("box-b", Ok(vec![older]))]);
}

/// Check the retry budget and alert with the supplied remote views.
fn assert_recycle_retry_limit(others: Vec<(&'static str, super::tests::Answer)>) {
    let site = Site::new();
    site.spec("build", json!({}));
    let mut fleet = ready_fleet(&site, others);
    fleet.recycle_fails = true;
    for _ in 0..6 {
        assert_eq!(pass(&fleet, &site.watch(), true).code, 0);
        fleet.clock += 300.0;
    }
    assert_eq!(fleet.recycled.borrow().len(), 3);
    assert_eq!(fleet.alerts.borrow().len(), 1);
    assert!(fleet.alerts.borrow()[0].contains("relaunch by hand"));
    fleet.clock += 3600.0;
    pass(&fleet, &site.watch(), true);
    assert_eq!(fleet.recycled.borrow().len(), 4);
}

/// Without apply nothing is started.
#[test]
fn a_dry_run_recycles_nothing() {
    let site = Site::new();
    site.spec("build", json!({}));
    let fleet = ready_fleet(&site, Vec::new());
    let report = pass(&fleet, &site.watch(), false);
    assert!(
        says(&report, &["build-0001", "dry-run"]),
        "{:?}",
        report.lines
    );
    assert!(fleet.recycled.borrow().is_empty());
}

/// The ready session may stay listed for a while after its successor started.
#[test]
fn a_handoff_whose_successor_started_is_not_started_again() {
    let site = Site::new();
    site.spec("build", json!({}));
    let fleet = ready_fleet(&site, Vec::new());
    pass(&fleet, &site.watch(), true);
    pass(&fleet, &site.watch(), true);
    assert_eq!(fleet.recycled.borrow().len(), 1);
}

/// A skip launched nothing, so it uses up no try and raises no alert.
#[test]
fn a_skipped_recycle_does_not_use_up_a_try() {
    let site = Site::new();
    site.spec("build", json!({}));
    let fleet = Fleet {
        recycle_skips: true,
        ..ready_fleet(&site, Vec::new())
    };
    for _ in 0..5 {
        pass(&fleet, &site.watch(), true);
    }
    assert_eq!(fleet.recycled.borrow().len(), 5);
    let alerts = fleet.alerts.borrow();
    assert!(alerts.is_empty(), "{alerts:?}");
}
