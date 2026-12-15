//! Writer fast checks preserve the tested head while database or build capacity is busy.
use super::{
    infra_cause, wait, Driver, FAST_CHECKS_BUSY, FAST_CHECK_BUSY_TRIES, HOST_BUSY, INFRA_RERUNS,
    STOPPED,
};
use serde_json::{json, Value};

/// Fast checks on `head`, rerun on the same head with backoff while they fail only on an
/// infrastructure refusal; no writer turn runs in between.
pub(super) fn fast_checks_through_infra(
    driver: &mut impl Driver,
    record: &mut Value,
    head: &str,
) -> Result<Result<(), String>, (i32, String)> {
    if record["fast_check_placements"][head].is_null() {
        if let Some(decision) = driver.place_fast_checks(record) {
            record["fast_check_placements"][head] = decision;
            driver.save(record).map_err(|error| (6, error))?;
        }
    }
    let mut placement = record["fast_check_placements"][head].clone();
    let mut attempt = 0;
    let mut busy_runs = 0;
    loop {
        let result = driver.fast_checks_at(head, &placement);
        if let Some(waits) = driver.cargo_check_waits() {
            record["cargo_check_waits"] = waits;
        }
        let Err(failure) = result else {
            wait::clear(driver, record).map_err(wait::driver_error)?;
            return Ok(Ok(()));
        };
        if failure == STOPPED {
            return Err((10, STOPPED.into()));
        }
        if failure
            .strip_prefix(HOST_BUSY)
            .is_some_and(|body| body.starts_with(':'))
        {
            if let Some(busy_host) = placement["host"]
                .as_str()
                .filter(|_| placement["host_busy_retry_from"].is_null())
            {
                if let Some(mut replacement) = driver.replace_fast_check_host(record, busy_host) {
                    replacement["host_busy_retry_from"] = json!(busy_host);
                    placement = replacement;
                    record["fast_check_placements"][head] = placement.clone();
                    driver.save(record).map_err(|error| (6, error))?;
                    continue;
                }
            }
            if wait::park(driver, record, "fast-checks", &failure).map_err(wait::driver_error)? {
                continue;
            }
            record["fast_checks"] =
                json!({"head":head, "status":"unavailable", "cause":HOST_BUSY, "output":failure});
            return Err((4, failure));
        }
        if failure.starts_with(FAST_CHECKS_BUSY) {
            // Older workers can still return a busy outcome. Retry the same head
            // on the writer's host, where checks can allocate an isolated target.
            let no_slot = failure.contains("none is reserved for checks; nothing to wait for");
            let waited = failure.contains(&format!("nothing checked; no receipt for {head}"));
            if let Some(remote) = placement["remote"]
                .as_str()
                .filter(|_| (no_slot || waited) && placement["host_busy_retry_from"].is_null())
            {
                placement = json!({
                    "host": record["host"].as_str().unwrap_or("local"),
                    "remote": null,
                    "reason": if no_slot {
                        "remote pool has no dedicated check slot"
                    } else {
                        "remote check slot wait expired"
                    },
                    "fallback_from": remote,
                });
                record["fast_check_placements"][head] = placement.clone();
                driver.save(record).map_err(|error| (6, error))?;
                continue;
            }
            busy_runs += 1;
            record["fast_checks"] = json!({"head":head, "status":"busy", "output":failure});
            driver.save(record).map_err(|e| (6, e))?;
            if wait::park(driver, record, "fast-checks", &failure).map_err(wait::driver_error)? {
                continue;
            }
            if busy_runs == FAST_CHECK_BUSY_TRIES {
                return Err((7, failure));
            }
        } else {
            if wait::check_capacity(&failure)
                && wait::park(driver, record, "fast-checks", &failure)
                    .map_err(wait::driver_error)?
            {
                continue;
            }
            let Some(cause) = infra_cause(&failure) else {
                wait::clear(driver, record).map_err(wait::driver_error)?;
                return Ok(Err(failure));
            };
            if attempt >= INFRA_RERUNS {
                record["fast_checks"] =
                    json!({"head":head, "status":"unavailable", "cause":cause, "output":failure});
                return Err((
                    4,
                    format!(
                        "gate_unavailable: {cause} on {head} after {attempt} reruns: {failure}"
                    ),
                ));
            }
        }
        attempt += 1;
        record["fast_check_infra_reruns"] =
            json!(record["fast_check_infra_reruns"].as_u64().unwrap_or(0) + 1);
        driver.infra_wait(attempt);
    }
}
