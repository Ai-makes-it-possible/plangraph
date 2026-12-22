//! Fast-check failures caused only by the build infrastructure rerun the gate on the same head.
use super::*;
use pg_worker_core::fast_check_stamp::refusal::Refusal;
use serde_json::json;

#[path = "native_writer_check_outcome_tests.rs"]
mod outcomes;

/// Writer turns up to `commit_turns` each commit `head-<turn>`; fast checks answer from
/// `checks` in order, then pass.
struct Fake {
    turns: usize,
    commit_turns: usize,
    prompts: Vec<String>,
    checks: Vec<String>,
    checked: Vec<String>,
    stamped: Vec<String>,
    waits: Vec<u32>,
    last_saved: Value,
    parked: Vec<Value>,
    selected_hosts: Vec<String>,
    reclaims: Vec<bool>,
    no_replacement: bool,
    stop_wait_after: Option<usize>,
    shared_build: Option<(std::sync::Arc<std::sync::atomic::AtomicUsize>, usize)>,
    shared_review: Option<(std::sync::Arc<std::sync::atomic::AtomicUsize>, usize)>,
    review_busy: usize,
    pre_review_failure: Option<&'static str>,
    disk_error: Option<&'static str>,
    park_checks_until: usize,
}
fn fake(checks: Vec<String>) -> Fake {
    Fake {
        turns: 0,
        commit_turns: usize::MAX,
        prompts: vec![],
        checks,
        checked: vec![],
        stamped: vec![],
        waits: vec![],
        last_saved: Value::Null,
        parked: vec![],
        selected_hosts: vec![],
        reclaims: vec![],
        no_replacement: false,
        stop_wait_after: None,
        shared_build: None,
        shared_review: None,
        review_busy: 0,
        pre_review_failure: None,
        disk_error: None,
        park_checks_until: 0,
    }
}
impl Driver for Fake {
    fn supports_capacity_wait(&self) -> bool {
        self.shared_build.is_some()
            || self.checked.len() <= self.park_checks_until && self.park_checks_until > 0
    }

    fn end_cargo_target(&mut self, reclaim: bool) {
        self.reclaims.push(reclaim);
    }

    fn prepare(&mut self) -> Result<String, String> {
        Ok("base".into())
    }
    fn refresh_base(&mut self) -> Result<String, String> {
        Ok("base".into())
    }
    fn disk_free(&mut self) -> Result<crate::native_writer::DiskSample, String> {
        self.disk_error.map_or_else(
            || Ok(crate::native_writer::DiskSample::fixture(50)),
            |reason| Err(reason.into()),
        )
    }
    fn execute(&mut self, _: Option<&str>, prompt: &str) -> Result<String, String> {
        self.turns += 1;
        self.prompts.push(prompt.into());
        Ok("session".into())
    }
    fn head(&mut self) -> Result<String, String> {
        let turn = self.turns.min(self.commit_turns);
        Ok(if turn == 0 {
            "base".into()
        } else {
            format!("head-{turn}")
        })
    }
    fn has_commits_beyond(&mut self, base: &str, head: &str) -> Result<bool, String> {
        Ok(base != head)
    }
    fn fast_checks(&mut self, head: &str) -> Result<(), String> {
        self.checked.push(head.into());
        if !self.checks.is_empty() {
            return Err(self.checks.remove(0));
        }
        if let Some((slot, id)) = &self.shared_build {
            if slot
                .compare_exchange(
                    *id,
                    id + 1,
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                )
                .is_err()
            {
                return Err(wrapped(
                    &Refusal::PoolBusy.diagnostic("fixture slot is occupied"),
                ));
            }
        }
        self.stamped.push(head.into());
        Ok(())
    }
    fn place_fast_checks(&mut self, record: &Value) -> Option<Value> {
        let remote = (record["host"] != "idle").then_some("idle");
        Some(json!({"host":"idle","remote":remote,"reason":"spare capacity"}))
    }
    fn replace_fast_check_host(&mut self, _: &Value, busy_host: &str) -> Option<Value> {
        assert_eq!(busy_host, "idle");
        (!self.no_replacement)
            .then(|| json!({"host":"alternate","remote":"alternate","reason":"spare capacity"}))
    }
    fn fast_checks_at(&mut self, head: &str, placement: &Value) -> Result<(), String> {
        assert_ne!(self.last_saved["writer_place_released"], true);
        self.selected_hosts
            .push(placement["host"].as_str().unwrap().into());
        self.fast_checks(head)
    }
    fn stamped(&mut self, head: &str) -> bool {
        self.stamped.iter().any(|h| h == head)
    }
    fn review(&mut self, head: &str, _: Option<&Value>) -> Result<Value, String> {
        assert!(self.last_saved["review_wait_started"].is_number());
        if self.review_busy > 0 {
            self.review_busy -= 1;
            return Err("seat_queue_timeout: fixture review seat is busy".into());
        }
        if let Some((slot, id)) = &self.shared_review {
            if slot
                .compare_exchange(
                    *id,
                    id + 1,
                    std::sync::atomic::Ordering::SeqCst,
                    std::sync::atomic::Ordering::SeqCst,
                )
                .is_err()
            {
                return Err("seat_queue_timeout: fixture review seat is busy".into());
            }
        }
        Ok(json!({"verdict":"ACCEPT","head":head,"run_id":"run-review","text":"VERDICT: ACCEPT\n"}))
    }
    fn gates(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// Supply an infrastructure failure only to the gate before review.
    fn pre_review_gates(&mut self) -> Result<(), String> {
        self.pre_review_failure
            .map_or(Ok(()), |why| Err(why.into()))
    }
    fn infra_wait(&mut self, attempt: u32) {
        self.waits.push(attempt);
    }
    /// Let the preceding fixture owner release its slot during a simulated park.
    fn capacity_wait(&mut self, attempt: u32) -> Result<(), String> {
        use std::sync::atomic::Ordering;
        use std::time::{Duration, Instant};

        self.infra_wait(attempt);
        if self.stop_wait_after == Some(self.waits.len()) {
            return Err(STOPPED.into());
        }
        let shared = match self.last_saved["capacity_wait"]["phase"].as_str() {
            Some("review") if self.review_busy == 0 => self.shared_review.as_ref(),
            Some("fast-checks") if self.checks.is_empty() => self.shared_build.as_ref(),
            _ => None,
        };
        if let Some((slot, id)) = shared {
            let deadline = Instant::now() + Duration::from_secs(2);
            while slot.load(Ordering::SeqCst) < *id {
                if Instant::now() >= deadline {
                    return Err("the preceding fixture owner did not release its slot".into());
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(())
    }
    /// Capture the first wait for each phase.
    fn save(&mut self, record: &Value) -> Result<(), String> {
        if !record["capacity_wait"].is_null()
            && !self
                .parked
                .iter()
                .any(|prior| prior["capacity_wait"]["phase"] == record["capacity_wait"]["phase"])
        {
            self.parked.push(record.clone());
        }
        self.last_saved = record.clone();
        Ok(())
    }
}

#[test]
fn terminal_failure_reclaims_the_writer_target() {
    let mut driver = Fake {
        commit_turns: 0,
        ..fake(vec![])
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["status"], "failed");
    assert_eq!(driver.reclaims, [true]);
}

/// A pre-review timeout leaves the current commit available for a gate-only recheck.
#[test]
fn a_pre_review_timeout_blocks_without_asking_for_a_commit() {
    for failure in [
        "route adapter timed out",
        "rust/fmt: cargo fmt -- --check timed out after 120 seconds",
        "rust/clippy: cargo clippy -p pg-spawnd timed out after 540 seconds",
    ] {
        let mut driver = Fake {
            commit_turns: 1,
            pre_review_failure: Some(failure),
            ..fake(vec![])
        };
        let record = run(&mut driver, json!({}), "brief");
        assert_eq!(record["result"], "BLOCKED", "{record}");
        assert_eq!(record["exit_code"], 4, "{record}");
        assert!(record["reason"]
            .as_str()
            .unwrap()
            .starts_with("gate_unavailable:"));
        assert_eq!(record["pre_review_gate_failure"]["output"], failure);
        assert_eq!(record["pre_review_gate_failure"]["status"], "unavailable");
        assert_eq!(record["final_head"], "head-1");
        assert_eq!(driver.turns, 1, "{:?}", driver.prompts);

        driver.pre_review_failure = None;
        let rechecked = run_recheck(&mut driver, record);
        assert_eq!(rechecked["status"], "completed", "{rechecked}");
        assert_eq!(rechecked["final_head"], "head-1");
        assert_eq!(driver.turns, 1);
    }
}

/// Feed the check transport the producer's status and diagnostic.
fn wrapped(error: &str) -> String {
    let code = Refusal::classify(error).map_or(1, Refusal::exit_code);
    wrapped_output(code, &Refusal::cli_report(error))
}

/// Reproduce the local check wrapper using the reported process disposition.
fn wrapped_output(code: i32, output: &str) -> String {
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;
    use std::process::ExitStatus;
    #[cfg(unix)]
    let status = ExitStatus::from_raw(code << 8);
    #[cfg(windows)]
    let status = ExitStatus::from_raw(code as u32);
    crate::native_writer_host::check_host::shared_check_error(&status, None, output).unwrap()
}

/// Use a real Cargo pool contention error rather than an invented runner summary.
fn full_pool() -> String {
    let temp = tempfile::tempdir().unwrap();
    let target = temp.path().join("target");
    let _held =
        pg_worker_core::cargo_pool::acquire_slot(&target, 1, "fixture-owner", None).unwrap();
    let error =
        pg_worker_core::cargo_pool::acquire_slot(&target, 1, "fixture-next", None).unwrap_err();
    wrapped(&Refusal::PoolBusy.diagnostic(error))
}

/// Build placement reports an unavailable mount before tests.
fn missing_build_mount() -> String {
    let temp = tempfile::tempdir().unwrap();
    let mount = temp.path().join("missing");
    let result = pg_worker_core::cargo_build_target::resolve_requested_mounts(
        mount.to_str().unwrap(),
        |_| None,
    );
    let error = match result {
        Ok(_) => panic!("unavailable build mount admitted"),
        Err(error) => error,
    };
    assert_eq!(
        Refusal::classify(&error.to_string()),
        Some(Refusal::TargetInvalid)
    );
    wrapped(&error.to_string())
}

/// A measured disk floor refusal crosses the same wrapper as a CLI build refusal.
fn measured_disk_refusal() -> String {
    wrapped(&DiskSample::fixture(1).require(2).unwrap_err())
}

/// Permanent admission errors exit before a turn without parking the owner's claims.
#[test]
fn permanent_target_errors_exit_eight_without_waiting() {
    for reason in [
        "disk_low: invalid admitted cargo target",
        "disk_low: native writer has no admitted cargo target",
        "disk_low: host fixture: missing build drives in host profile",
    ] {
        let mut driver = Fake {
            disk_error: Some(reason),
            park_checks_until: usize::MAX,
            stop_wait_after: Some(1),
            ..fake(vec![])
        };
        let record = run(&mut driver, json!({}), "brief");
        assert_eq!(record["exit_code"], 8, "{record}");
        assert_eq!(record["reason"], reason);
        assert!(driver.waits.is_empty());
        assert_eq!(driver.turns, 0);
    }
    let mut driver = Fake {
        pre_review_failure: Some("disk_low: invalid admitted cargo target"),
        ..fake(vec![])
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 8, "{record}");
    assert_eq!(driver.turns, 1);
    assert!(driver.checked.is_empty());

    let mut driver = fake(vec![missing_build_mount()]);
    let record = run(&mut driver, json!({"host":"writer"}), "brief");
    assert_eq!(record["exit_code"], 8, "{record}");
    assert!(record["reason"]
        .as_str()
        .unwrap()
        .contains("work mount unavailable"));
    assert_eq!(driver.selected_hosts, ["idle"]);
    assert_eq!(driver.turns, 1);
}

/// Full pools, disk pressure and held targets keep the exact accepted head beyond eight polls.
#[test]
fn transient_check_capacity_preserves_the_head_beyond_eight_polls() {
    let target = tempfile::tempdir().unwrap();
    let primary = target.path().join("primary");
    let _held =
        pg_worker_core::cargo_run_target::acquire_run_target(&primary, "run-fixture", 0).unwrap();
    let held = pg_worker_core::cargo_run_target::acquire_run_target(&primary, "run-fixture", 0)
        .unwrap_err();
    for refusal in [
        full_pool(),
        measured_disk_refusal(),
        wrapped(&held.to_string()),
    ] {
        let mut driver = Fake {
            park_checks_until: usize::MAX,
            ..fake(vec![refusal; 10])
        };
        let record = run(&mut driver, json!({"host":"idle"}), "brief");
        assert_eq!(record["exit_code"], 0, "{record}");
        assert_eq!(record["last_capacity_wait"]["attempt"], 10);
        assert_eq!(driver.checked, vec!["head-1"; 11]);
        assert_eq!(driver.turns, 1);
    }
}

/// A remote capacity refusal gives the same head one fallback to the writer host.
#[test]
fn remote_capacity_refusals_fall_back_once() {
    let temp = tempfile::tempdir().unwrap();
    let primary = temp.path().join("target");
    let _held =
        pg_worker_core::cargo_run_target::acquire_run_target(&primary, "run-fixture", 0).unwrap();
    let held = pg_worker_core::cargo_run_target::acquire_run_target(&primary, "run-fixture", 0)
        .unwrap_err();
    for failure in [
        full_pool(),
        measured_disk_refusal(),
        wrapped(&held.to_string()),
        wrapped(&Refusal::LeaseBusy.diagnostic("an exclusive lease is held")),
        wrapped_output(
            75,
            "fast-checks: cargo pool busy: nothing checked; no receipt",
        ),
        wrapped_output(
            75,
            "fast-checks: cargo pool busy: none is reserved for checks",
        ),
    ] {
        let mut driver = fake(vec![failure]);
        let result = run(&mut driver, json!({"host":"writer"}), "brief");
        assert_eq!(result["exit_code"], 0, "{result}");
        assert_eq!(driver.selected_hosts, ["idle", "writer"]);
        assert_eq!(driver.checked, ["head-1", "head-1"]);
        assert!(driver.waits.is_empty());
    }
}

/// Review and exact-head CI waits remain cancellable and can outlast a normal backoff window.
#[test]
fn review_and_ci_pending_outlast_eight_polls() {
    let mut driver = Fake {
        review_busy: 10,
        park_checks_until: usize::MAX,
        ..fake(vec![])
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 0, "{record}");
    assert_eq!(record["last_capacity_wait"]["phase"], "review");
    assert_eq!(record["last_capacity_wait"]["attempt"], 10);
    let mut record = json!({});
    let mut remaining = 10;
    wait::ci(&mut driver, &mut record, |_| {
        if remaining == 0 {
            return Ok(());
        }
        remaining -= 1;
        Err("ci_pending: fixture".into())
    })
    .unwrap();
    assert_eq!(record["last_capacity_wait"]["attempt"], 10);
}

/// Genuine failures keep their exit disposition regardless of the text printed by a test.
#[test]
fn affected_test_failures_with_capacity_text_get_the_writer_fix_turn() {
    const MARKER: &str = "PG_SPAWND_FIXTURE_CAPACITY_TEXT";
    if let Ok(marker) = std::env::var(MARKER) {
        println!("{marker}");
        panic!("fixture test failed");
    }
    let test = std::thread::current();
    for marker in [
        "cargo_lease_timeout",
        "the run's cargo target is held by another process",
        "fast-checks: disk_low: fixture",
    ] {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test.name().unwrap()])
            .env(MARKER, marker)
            .output()
            .unwrap();
        assert!(!child.status.success());
        let diagnostic = format!(
            "{}\n{}",
            String::from_utf8_lossy(&child.stdout),
            String::from_utf8_lossy(&child.stderr)
        );
        assert!(diagnostic.lines().any(|line| line == marker));
        let failure = crate::native_writer_host::check_host::shared_check_error(
            &child.status,
            None,
            &diagnostic,
        )
        .unwrap();
        let mut driver = Fake {
            park_checks_until: usize::MAX,
            ..fake(vec![failure.clone()])
        };
        let record = run(&mut driver, json!({}), "brief");
        assert_eq!(record["exit_code"], 0, "{record}");
        assert_eq!(driver.checked, ["head-1", "head-2"]);
        assert!(driver.prompts[1].contains(&failure));
        assert!(driver.parked.is_empty());
    }
}

/// A busy host is replaced once, excluding it from later fallback.
#[test]
fn host_busy_and_fixed_slot_configuration_preserve_writer_eligibility() {
    let busy = wrapped(&Refusal::HostBusy.diagnostic("fixture timeout"));
    let no_slot =
        wrapped(&Refusal::NoCheckSlot.diagnostic("fixture pool has only the writer slot"));
    let mut driver = fake(vec![busy.clone(), no_slot.clone()]);
    let result = run(&mut driver, json!({"host":"writer"}), "brief");
    assert_eq!(result["exit_code"], 0, "{result}");
    assert_eq!(driver.selected_hosts, ["idle", "alternate", "writer"]);

    let mut driver = Fake {
        park_checks_until: usize::MAX,
        ..fake(vec![busy.clone(), no_slot])
    };
    let result = run(&mut driver, json!({"host":"idle"}), "brief");
    assert_eq!(result["exit_code"], 4, "{result}");
    assert_eq!(driver.selected_hosts, ["idle", "alternate"]);
    assert!(driver.waits.is_empty());
    driver.commit_turns = 1;
    let rechecked = run_resume(&mut driver, result, "session", "recheck the admitted head");
    assert_eq!(rechecked["exit_code"], 0, "{rechecked}");
    assert_eq!(driver.checked, ["head-1"; 3]);
    assert_eq!(driver.stamped, ["head-1"]);
    assert_eq!(driver.turns, 2);

    let mut driver = fake(vec![busy.clone(), busy]);
    let result = run(&mut driver, json!({"host":"writer"}), "brief");
    assert_eq!(result["exit_code"], 4, "{result}");
    assert_eq!(driver.selected_hosts, ["idle", "alternate"]);
}

/// An execution timeout with no eligible replacement ends without polling the same host.
#[test]
fn unavailable_replacement_never_runs_the_excluded_host_again() {
    let mut driver = Fake {
        park_checks_until: usize::MAX,
        no_replacement: true,
        ..fake(vec![wrapped(
            &Refusal::HostBusy.diagnostic("fixture timeout"),
        )])
    };
    let record = run(&mut driver, json!({}), "brief");
    assert_eq!(record["exit_code"], 4, "{record}");
    assert!(driver.waits.is_empty());
    assert_eq!(driver.selected_hosts, ["idle"]);
}

include!("native_writer_capacity_tests.rs");
