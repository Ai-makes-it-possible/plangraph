//! Regression fixtures for scheduled inventory and receipt races.
use super::super::{cargo::Scan, Cleanup, Pass};
use super::{inventory, park_intact, Fixture};
use crate::{
    disk_hygiene::{file_identity, Guards, HygieneInventory, Report},
    hand_writer_output,
};
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};

/// Argument overflow leaves Cargo output alone and still evaluates legacy cleanup.
#[test]
fn scheduled_overflow_still_evaluates_legacy_cleanup() {
    let fixture = Fixture::new();
    let cargo = fixture.target("with-cargo");
    let clone = cargo.parent().unwrap();
    let modules = clone.join("node_modules");
    fs::create_dir(&modules).unwrap();
    fs::write(modules.join("artifact"), b"keep").unwrap();
    fs::write(clone.join(".gitignore"), "/target/\n/node_modules/\n").unwrap();
    let no_cargo = fixture.target("without-cargo");
    fs::remove_dir_all(&no_cargo).unwrap();

    let mut rows = inventory(&fixture.state);
    rows["version"] = serde_json::json!(1);
    rows["argument_overflow"] = serde_json::json!(true);
    let (status, report) = fixture.run(&rows, true);
    assert!(status.success(), "{report}");
    let kept = report["kept"].as_array().unwrap();
    for expected in [
        format!("{}: dirty checkout", modules.display()),
        format!("{}: open PR", no_cargo.parent().unwrap().display()),
    ] {
        assert!(
            kept.iter()
                .any(|row| row.as_str() == Some(expected.as_str())),
            "{report}"
        );
    }
    assert!(cargo.join("debug/artifact").is_file());
    assert!(modules.is_dir());
}

/// A file removed during the final scan leaves its tree for a later pass and siblings proceed.
#[test]
fn scheduled_cargo_skips_an_entry_vanishing_during_recheck() {
    let fixture = Fixture::new();
    let target = fixture.target("cleaning");
    let sibling = fixture.target("sibling");
    let changed = fixture.target("changed");
    let artifact = target.join("debug/artifact");
    let roots = [fixture.state.join("writers")];
    let reply = inventory(&fixture.state).to_string();
    let read = |_: Instant, scopes: &[PathBuf]| {
        if scopes.contains(&target) {
            fs::remove_file(&artifact).unwrap();
        } else if scopes.contains(&changed) {
            fs::write(changed.join("debug/artifact"), b"replacement").unwrap();
        }
        HygieneInventory::decode(reply.as_bytes())
    };
    let cleanup = Cleanup {
        state: &fixture.state,
        guards: Guards::default(),
        units: Vec::new(),
        refresh_guards: None,
        end: Instant::now() + Duration::from_secs(30),
        in_use: &|_, _| panic!("Cargo uses the scheduled inventory"),
    };
    let config = fixture.state.join("plangraph/protected-projects.json");
    let pass = Pass {
        cleanup: &cleanup,
        pulls: &|_, _, _| panic!("Cargo output requires no pull lookup"),
        config: Some(&config),
        apply: false,
        allow_local_origins: false,
        now: SystemTime::now() + Duration::from_secs(7 * 3600),
    };
    let mut report = Report::default();
    let scan = Scan::new(&pass, &roots, &mut report, &read);
    for candidate in [&target, &sibling] {
        assert!(scan
            .inspect(
                &pass,
                &roots[0],
                candidate.parent().unwrap(),
                None,
                &mut report,
            )
            .unwrap());
    }
    assert!(!artifact.exists());
    assert!(report.error.is_none(), "{:?}", report.error);
    assert!(!report.projected.covers(&target));
    assert!(report.projected.covers(&sibling));
    scan.inspect(
        &pass,
        &roots[0],
        changed.parent().unwrap(),
        None,
        &mut report,
    )
    .unwrap();
    assert!(report
        .error
        .as_deref()
        .is_some_and(|error| error.contains("Cargo output changed during inspection")));
    assert!(!report.projected.covers(&changed));
}

/// A build can recreate the original after inspection and before consuming an intact receipt.
#[test]
fn scheduled_receipt_rechecks_occupancy_at_consumption() {
    const FIXTURE: &str = "PG_TEST_SCHEDULED_RECEIPT_TARGET";
    let Some(target) = std::env::var_os(FIXTURE).map(PathBuf::from) else {
        let fixture = Fixture::new();
        let target = fixture.target("recovering");
        park_intact(&target);
        let output = fixture
            .command("races::scheduled_receipt_rechecks_occupancy_at_consumption")
            .env(FIXTURE, &target)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed;"),
            "{output:?}"
        );
        return;
    };
    let clone = target.parent().unwrap();
    let (_, parked) = hand_writer_output::pending(clone).unwrap().unwrap();
    let identity = file_identity(&parked.metadata().unwrap());
    let error = hand_writer_output::reclaim(
        clone,
        &target,
        identity,
        true,
        None,
        || panic!("recovery does not park again"),
        |_| {
            fs::create_dir(&target)?;
            fs::write(target.join("replacement"), b"new")
        },
    )
    .unwrap_err();
    assert!(
        error.to_string().contains("original name occupied"),
        "{error}"
    );
    assert_eq!(fs::read(target.join("replacement")).unwrap(), b"new");
    assert!(parked.join("debug/artifact").is_file());
    assert!(!hand_writer_output::deletion_started(clone, &target, identity).unwrap());
}
