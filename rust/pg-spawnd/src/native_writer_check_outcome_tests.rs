//! Verify what the writer does after a host refusal crosses the check boundary.
use super::*;

/// An exhausted local preparation deadline leaves the head eligible for a gate-only recheck.
#[test]
fn local_preparation_timeout_does_not_give_the_writer_a_fix_turn() {
    let failure = wrapped(&Refusal::PrepareTimeout.diagnostic("nothing checked; no receipt"));
    assert_local_timeout_blocks(failure);
}

/// A local check subprocess killed by its supervisor deadline never requests a code fix.
#[cfg(unix)]
#[test]
fn local_check_deadline_does_not_give_the_writer_a_fix_turn() {
    use std::{process::Command, time::Duration};
    let temp = tempfile::tempdir().unwrap();
    let log = temp.path().join("check.log");
    let failure = crate::native_writer_host::check_host::run_local_check(
        Command::new("sh").args(["-c", "exec sleep 5"]),
        Duration::from_millis(100),
        "",
        &log,
    )
    .unwrap_err();
    assert!(std::fs::read_to_string(log).unwrap().contains(&failure));
    assert_local_timeout_blocks(failure);
}

/// Both local timeout producers terminate the check without waiting or changing the head.
fn assert_local_timeout_blocks(failure: String) {
    let mut driver = fake(vec![failure]);
    let record = run(&mut driver, json!({"host":"idle"}), "brief");
    assert_eq!(record["exit_code"], 4, "{record}");
    assert_eq!(record["fast_checks"]["status"], "unavailable");
    assert_eq!(record["final_head"], "head-1");
    assert_eq!(driver.checked, ["head-1"]);
    assert_eq!(driver.turns, 1);
    assert!(driver.waits.is_empty());
}

/// When the writer is excluded, a temporary shortage parks on its replacement.
#[test]
fn replacement_host_waits_for_capacity_without_returning_to_excluded_writer() {
    let busy = wrapped(&Refusal::HostBusy.diagnostic("fixture timeout"));
    for shortage in [full_pool(), measured_disk_refusal()] {
        let mut driver = Fake {
            park_checks_until: usize::MAX,
            ..fake(vec![busy.clone(), shortage])
        };
        let record = run(&mut driver, json!({"host":"idle"}), "brief");
        assert_eq!(record["exit_code"], 0, "{record}");
        assert_eq!(driver.selected_hosts, ["idle", "alternate", "alternate"]);
        assert_eq!(driver.checked, ["head-1"; 3]);
        assert_eq!(driver.waits, [1]);
        assert_eq!(driver.turns, 1);
    }
}

/// The batch runner may retry disk admission without inheriting a terminal reason.
#[test]
fn retrying_disk_admission_does_not_leave_a_terminal_reason() {
    let mut driver = Fake {
        disk_error: Some("disk probe at fixture unavailable"),
        ..fake(vec![])
    };
    let mut record = json!({});
    assert_eq!(
        admit_disk(&mut driver, &mut record).unwrap_err(),
        (8, "disk probe at fixture unavailable".into())
    );
    driver.disk_error = None;
    admit_disk(&mut driver, &mut record).unwrap();
    assert!(record["reason"].is_null(), "{record}");
}
