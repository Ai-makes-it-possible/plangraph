use super::{fast_checks_through_infra, Driver};
use serde_json::{json, Value};

/// Milestones verified by the native writer supervisor for one candidate head.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Reached {
    Admitted,
    Writing,
    Committed,
    GatesPassed,
    Reviewed,
    Pushed,
}

/// Preserve the furthest verified milestone on this head, starting afresh on a new head.
pub(crate) fn reached(record: &mut Value, stage: Reached, head: &str) {
    let previous = &record["pipeline_progress"];
    if previous["head"] == head
        && serde_json::from_value::<Reached>(previous["stage"].clone())
            .is_ok_and(|previous| previous >= stage)
    {
        return;
    }
    record["pipeline_progress"] = json!({"stage":stage, "head":head});
}

pub(super) fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub(super) fn record(record: &mut Value, stage: &str, head: &str, started: i64) {
    let Some(batch) = record["item_key"].as_str() else {
        return;
    };
    let ended = now().max(started);
    let row = json!({
        "action": "stage", "batch_key": batch, "stage": stage, "head": head,
        "attempt": started.max(1), "started_at_ms": started, "ended_at_ms": ended,
    });
    if !record["stage_timings"].is_array() {
        record["stage_timings"] = json!([]);
    }
    record["stage_timings"]
        .as_array_mut()
        .unwrap()
        .push(row.clone());
    if record["batch_steps_file"].is_string() {
        return;
    }
    let Ok(repo) = std::env::var("PG_LANDING_REPO") else {
        return;
    };
    let mut row = row;
    row["repo"] = json!(repo);
    let result = pg_spawnd::landing_journal::deliver(&row);
    if result.is_err() {
        eprintln!("landing stage {stage} pending keeper delivery");
    }
}

/// Run the exact-head affected checks after review and retain the full failure output for repairs.
pub(super) fn run_checked_head(
    driver: &mut impl Driver,
    record: &mut Value,
    head: &str,
) -> Result<Result<(), String>, (i32, String)> {
    // Restore the previous red list from older run records before replacing their output.
    if record["previous_fast_check_failures"].is_null() {
        record["previous_fast_check_failures"] = json!(named_fast_check_failures(
            record["fast_checks"]["output"].as_str().unwrap_or_default()
        ));
    }
    pg_worker_core::writer_start::keep_built(record);
    record["fast_checks"] = json!({"head":head, "status":"running"});
    driver.save(record).map_err(|e| (6, e))?;
    let started = now();
    let checked = fast_checks_through_infra(driver, record, head);
    let stamp_failure = (matches!(&checked, Ok(Ok(()))) && !driver.stamped(head))
        .then(|| format!("fast checks exited successfully without a green stamp for {head}"));
    self::record(record, "fast_checks", head, started);
    // The writer stays unbuilt until a check program was launched over its change and ended.
    if driver.check_ended(head) {
        record["first_check_ended"] = json!(true);
    }
    let checked = checked?;
    let failure = checked.as_ref().err().or(stamp_failure.as_ref());
    record["previous_fast_check_failures"] = json!(named_fast_check_failures(
        failure.map_or("", String::as_str)
    ));
    record["fast_checks"] = match failure {
        None => json!({"head":head, "status":"passed", "started_at":started as f64 / 1000.0}),
        Some(failure) => json!({"head":head, "status":"failed", "output":failure}),
    };
    if failure.is_none()
        && record["review_base"]["head"] == head
        && record["review_base"]["upstream_floor"].is_string()
    {
        record["fast_checks"]["review_base"] = record["review_base"].clone();
    }
    driver.save(record).map_err(|e| (6, e))?;
    if let Some(failure) = stamp_failure {
        return Err((7, failure));
    }
    Ok(checked)
}

/// Recover the gate's distinct named failures from its final report, for the next check host.
pub(super) fn named_fast_check_failures(output: &str) -> std::collections::BTreeSet<&str> {
    output
        .rsplit_once("fast-checks red tests:\n")
        .map(|(_, rows)| {
            rows.lines()
                .take_while(|row| {
                    row.starts_with("pytest ")
                        || row.starts_with("rust ")
                        || row.starts_with("pytest-timeout ")
                })
                .filter(|row| !row.starts_with("pytest-timeout ") && row.len() <= 512)
                .collect()
        })
        .unwrap_or_default()
}
