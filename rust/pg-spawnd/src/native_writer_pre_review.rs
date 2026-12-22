//! Check the head before review and distinguish gate unavailability from a change failure.
use super::{stage, Driver};
use serde_json::{json, Value};

/// Recognize legacy adapter and current Cargo lint deadlines at the pre-review boundary.
pub(crate) fn pre_review_timeout(failure: &str) -> bool {
    matches!(
        failure,
        "route adapter timed out" | "check_new_code_lang.py: build pg-policy: command timed out"
    ) || failure
        .strip_prefix("cargo ")
        .or_else(|| {
            let (label, diagnostic) = failure.split_once(": ")?;
            let (_, step) = label.rsplit_once('/')?;
            let command = diagnostic.strip_prefix("cargo ")?;
            (command.split_ascii_whitespace().next() == Some(step)).then_some(command)
        })
        .filter(|command| !command.contains(['\n', '\r']))
        .and_then(|command| command.rsplit_once(" timed out after "))
        .is_some_and(|(args, duration)| {
            matches!(args.split_ascii_whitespace().next(), Some("fmt" | "clippy"))
                && duration
                    .strip_suffix(" seconds")
                    .is_some_and(|seconds| seconds.parse::<u64>().is_ok())
        })
}

/// Preserve legacy deadlines while distinguishing labeled timeouts from tool failures.
#[cfg(test)]
#[test]
fn pre_review_timeout_requires_a_matching_cargo_lint_deadline() {
    for failure in [
        "cargo fmt -- --check timed out after 120 seconds",
        "rust/pg-spawnd/clippy: cargo clippy -p pg-spawnd timed out after 540 seconds",
        "check_new_code_lang.py: build pg-policy: command timed out",
    ] {
        assert!(pre_review_timeout(failure), "{failure}");
    }
    for failure in [
        "rust/fmt: cargo clippy -p pg-spawnd timed out after 540 seconds",
        "rust/test: cargo test -p pg-spawnd timed out after 540 seconds",
        "rust/clippy: cargo clippy -p pg-spawnd timed out after unknown seconds",
        "rust/clippy: cargo clippy -p pg-spawnd exited exit status: 101: \nerror: timed out after 540 seconds",
    ] {
        assert!(!pre_review_timeout(failure), "{failure}");
    }
}

/// Record the same gate result both before review and after an accepted-head steer.
pub(super) fn final_gates(
    driver: &mut impl Driver,
    record: &mut Value,
    base: &str,
    head: &str,
) -> Result<(), (i32, String)> {
    let started = stage::now();
    let gates = super::wait::retry(
        driver,
        record,
        "pre-review-checks",
        super::wait::check_capacity,
        |driver| driver.pre_review_gates(),
    );
    stage::record(record, "final_gates", head, started);
    gates
        .and_then(|()| {
            if driver.head()? == head {
                Ok(())
            } else {
                Err("HEAD changed during final gates".into())
            }
        })
        .map_err(|failure| {
            record["pre_review_gate_failure"] = json!({"head":head, "output":failure});
            record["head_gate"] = pg_spawnd::head_gate::diagnostic(base, head, false, &failure);
            if failure.starts_with("capacity_wait_exhausted:") {
                record["pre_review_gate_failure"]["status"] = json!("unavailable");
                (
                    4,
                    format!("gate_unavailable: pre-review capacity on {head}: {failure}"),
                )
            } else if pre_review_timeout(&failure) {
                record["pre_review_gate_failure"]["status"] = json!("unavailable");
                (
                    4,
                    format!("gate_unavailable: pre-review timeout on {head}: {failure}"),
                )
            } else {
                (7, failure)
            }
        })
}
