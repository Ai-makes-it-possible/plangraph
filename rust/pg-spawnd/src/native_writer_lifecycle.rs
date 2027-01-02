//! Admission, terminal publication and run records.
use super::{
    checks::{latest_push_failure, push_failure},
    flow::writer_attempt,
    nav, prompt_text, push, quota, stage, Driver, DISK_FLOOR_GB, FAST_CHECKS_BUSY, LEASE_SPENT,
    REVIEW_SETUP_GAP, STOPPED,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// A push queued by a record from before the review order: its ACCEPT or its green run has no
/// time. The order is unknown, so the same head is reviewed again, then tested, then pushed.
fn old_pending_push(record: &Value) -> bool {
    record["push_pending"].as_str().is_some_and(|head| {
        pg_worker_core::review_order::accept_covers(record, head)
            && pg_worker_core::review_order::evidence_unknown(record, head)
    })
}

/// Admit a native writer and drive its run to a terminal record.
pub(crate) fn run(driver: &mut impl Driver, mut record: Value, brief: &str) -> Value {
    if old_pending_push(&record) {
        return run_recheck(driver, record);
    }
    if let Some(result) = push::retry(driver, &mut record) {
        return finish(driver, record, result);
    }
    record["manifest"] = json!({
        "name":record["run_id"], "host":record["host"], "worktree":record["cwd"],
        "brief":brief, "effort":record["effort"].as_str().unwrap_or("medium"), "try_count":0
    });
    record["review_rounds"] = json!(0);
    let result = lifecycle(driver, &mut record, brief)
        .or_else(|failure| quota_stop(driver, &mut record, failure));
    finish(driver, record, result)
}

/// Resume a saved session and record the resulting terminal outcome.
pub(crate) fn run_resume(
    driver: &mut impl Driver,
    mut record: Value,
    session: &str,
    prompt: &str,
) -> Value {
    if old_pending_push(&record) {
        return run_recheck(driver, record);
    }
    let result = push::retry(driver, &mut record).unwrap_or_else(|| {
        writer_attempt(driver, &mut record, prompt, Some(session), false)
            .or_else(|failure| quota_stop(driver, &mut record, failure))
    });
    finish(driver, record, result)
}

/// Revalidate the saved head through review, checks and publication without executing Codex.
pub(crate) fn run_recheck(driver: &mut impl Driver, mut record: Value) -> Value {
    if record["writer_fix_round"]["status"] == "running" {
        return finish(
            driver,
            record,
            Err((7, "review fix turn has not completed".into())),
        );
    }
    if let Some(queued) = record["push_pending"].as_str() {
        if driver.head().as_deref() != Ok(queued) {
            return finish(
                driver,
                record,
                Err((
                    7,
                    "queued head is not the checkout head; nothing revalidated".into(),
                )),
            );
        }
    }
    pg_worker_core::writer_start::keep_built(&mut record);
    let fields = record.as_object_mut().unwrap();
    for name in [
        "review",
        "fast_checks",
        "review_ready",
        "check_fix_from",
        "accepted_check_fix",
        "push_pending",
    ] {
        fields.remove(name);
    }
    let result = writer_attempt(driver, &mut record, "", None, true);
    finish(driver, record, result)
}

/// Preserve the terminal head, record the outcome, and release its build target.
pub(super) fn finish(
    driver: &mut impl Driver,
    mut record: Value,
    result: Result<i32, (i32, String)>,
) -> Value {
    let (mut exit, mut reason) = match result {
        Ok(code) => (code, None),
        Err((code, why)) => (code, Some(why)),
    };
    // Even a failed writer may have committed; retain the last observable head.
    let observed_head = driver.head();
    if record["terminal_outcome"] == "blocked_no_diff"
        && (reason.as_deref() != Some("blocked_no_diff")
            || !observed_head
                .as_ref()
                .is_ok_and(|head| record["base_sha"] == *head))
    {
        let fields = record.as_object_mut().unwrap();
        fields.remove("terminal_outcome");
        fields.remove("blocked_inputs");
        fields.remove("result");
        if reason.as_deref() == Some("blocked_no_diff") {
            reason = Some("could not confirm the blocked reply stayed at its base".into());
        }
    }
    if let Ok(head) = observed_head {
        if exit == 0 && record["final_head"] != head {
            exit = 7;
            reason = Some("HEAD changed after review".into());
        }
        record["final_head"] = json!(head);
    }
    record["exit_code"] = json!(exit);
    record["status"] = json!(if reason.as_deref() == Some(STOPPED) {
        "stopped"
    } else if exit == 2 {
        "refused"
    } else if exit == 0 {
        "completed"
    } else {
        "failed"
    });
    if exit == 4
        && reason
            .as_deref()
            .and_then(|why| why.split_once(':'))
            .is_some_and(|(kind, _)| kind == REVIEW_SETUP_GAP)
    {
        record["terminal_outcome"] = json!(REVIEW_SETUP_GAP);
    }
    record["reason"] = json!(reason);
    if let Some(reason) = reason.as_deref() {
        record["error"] = json!(reason);
    } else if let Some(fields) = record.as_object_mut() {
        fields.remove("error");
    }
    if exit == 0 && record["status_line"] == "DONE" && record["review"]["verdict"] == "ACCEPT" {
        record["review_test_status"] = json!(if record["review"]["tested"] == true {
            "reported"
        } else {
            "untested"
        });
    }
    if matches!(exit, 4 | 9 | LEASE_SPENT)
        || (exit == 7
            && reason
                .as_deref()
                .is_some_and(|why| why.starts_with(FAST_CHECKS_BUSY)))
    {
        record["result"] = json!("BLOCKED");
    }
    if exit == quota::EXIT {
        record["result"] = json!("QUOTA");
    }
    record["ended"] = json!(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64());
    if let Err(error) = driver.save(&record) {
        eprintln!("native writer record save failed: {error}");
    }
    driver.end_cargo_target(record["ended"].is_number());
    record
}

/// Available filesystem bytes and the path where they were measured.
pub(crate) struct DiskSample {
    pub path: PathBuf,
    pub bytes: u64,
}

impl DiskSample {
    /// Refuse below the specified GiB floor and retain the limiting sample in the reason.
    pub(crate) fn require(&self, floor_gib: u64) -> Result<(), String> {
        if self.bytes < floor_gib << 30 {
            return Err(format!(
                "disk_low: need {floor_gib} GiB free at {}; available_bytes={}{}",
                self.path.display(),
                self.bytes,
                device_of(&self.path)
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn fixture(gib: u64) -> Self {
        Self {
            path: PathBuf::from("fixture-worktree"),
            bytes: gib << 30,
        }
    }
}

/// The filesystem of the measured path, so that a later reading of another one is told apart.
fn device_of(path: &Path) -> String {
    #[cfg(unix)]
    // Like the oversight probe, do not follow a link.
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        use std::os::unix::fs::MetadataExt;
        return format!("; device={}", meta.dev());
    }
    let _ = path;
    String::new()
}

/// Apply the start floor to the writer's limiting filesystem.
pub(crate) fn admit_disk(driver: &mut impl Driver) -> Result<(), (i32, String)> {
    driver
        .disk_free()
        .and_then(|sample| sample.require(DISK_FLOOR_GB))
        .map_err(|e| (8, e))
}
/// Admit the pinned base before provisioning the checkout for the first writer turn.
fn lifecycle(
    driver: &mut impl Driver,
    record: &mut Value,
    brief: &str,
) -> Result<i32, (i32, String)> {
    admit_disk(driver)?;
    let mut saved_session = if record["landing_resume"] == true {
        Some(
            record["session_id"]
                .as_str()
                .ok_or((5, "saved writer session unavailable".to_owned()))?
                .to_owned(),
        )
    } else {
        record["base_sha"] = json!(driver.prepare().map_err(|e| (5, e))?);
        record["admitted_base_sha"] = record["base_sha"].clone();
        None
    };
    // Worktree creation can consume disk after placement admitted this host.
    admit_disk(driver)?;
    record["base_admitted"] = json!(true);
    if let Some(base) = record["base_sha"]
        .as_str()
        .filter(|_| saved_session.is_none())
        .map(str::to_owned)
    {
        stage::reached(record, stage::Reached::Admitted, &base);
    }
    driver.save(record).map_err(|e| (6, e))?;
    if saved_session.is_none() {
        driver.prepare_hooks().map_err(|error| (5, error))?;
        admit_disk(driver)?;
        nav::admit(driver, record, 5)?;
    }
    let skill = driver.skill(crate::role_header::skill_name(brief)).ok();
    let prompt = crate::role_header::compose("codex", brief, skill.as_deref());
    for attempt in 1..=3 {
        record["manifest"]["try_count"] = json!(attempt);
        driver.save(record).map_err(|e| (6, e))?;
        // A relaunched session inherits the open findings of the last review.
        let open = (record["review"]["verdict"] == "REQUEST_CHANGES")
            .then(|| record["review"]["text"].as_str().unwrap_or("").to_owned());
        let launch = match open {
            Some(text) => format!(
                "{prompt}\nOpen findings of the last review on this worktree; evaluate them:\n{}\n",
                prompt_text::quote("REVIEW", &text)
            ),
            None => match latest_push_failure(record) {
                Some(failure) => {
                    format!("{prompt}\nUnresolved push failure on this worktree:\n{failure}\n")
                }
                None => prompt.clone(),
            },
        };
        match writer_attempt(
            driver,
            record,
            &launch,
            saved_session.take().as_deref(),
            false,
        ) {
            Err((_, error)) if error == STOPPED => return Err((10, error)),
            Err((quota::EXIT, error)) => return Err((quota::EXIT, error)),
            Err((6, error)) => {
                record["last_writer_failure"] = json!(error);
                driver.save(record).map_err(|e| (9, e))?;
                if attempt == 3 {
                    return Err((
                        9,
                        "writer failed three times; relaunch budget exhausted".into(),
                    ));
                }
                admit_disk(driver).map_err(|(_, e)| (9, e))?;
                let base = driver
                    .refresh_base()
                    .map_err(|e| (if e == STOPPED { 10 } else { 9 }, e))?;
                record["base_sha"] = json!(base);
                for key in ["session_id", "final_head", "resumes"] {
                    record.as_object_mut().unwrap().remove(key);
                }
                // Refresh merges the new base into the checkout and can leave its HEAD unchanged.
                let head = driver.head().map_err(|e| (9, e))?;
                let reached = if head == base {
                    stage::Reached::Admitted
                } else {
                    stage::Reached::Committed
                };
                stage::reached(record, reached, &head);
                record["final_head"] = json!(head);
                // The relaunched turn works on the refreshed base: its index is rebuilt first.
                nav::admit(driver, record, 9)?;
            }
            result => return result,
        }
    }
    unreachable!()
}
/// Fields of an ended run that `writer-resume` of a saved request drops before it restarts.
pub(crate) const SAVED_REOPEN_FIELDS: &[&str] =
    &["ended", "exit_code", "reason", "result", "status_line"];
/// Fields of an ended run that `pg-spawnd resume` drops before it restarts.
pub(crate) const RESUME_REOPEN_FIELDS: &[&str] = &[
    "ended",
    "exit_code",
    "reason",
    "result",
    "round_stop",
    "round_counts",
    "status_line",
    "review_test_status",
    "push_retry_count",
    "pushed",
    "ledger_error",
];
/// Reopen an ended run by clearing the previous outcome, including any supervisor error.
pub(crate) fn clear_ended(record: &mut Value, fields: &[&str]) {
    if let Some(map) = record.as_object_mut() {
        for field in ["error", "terminal_outcome", "blocked_inputs"] {
            map.remove(field);
        }
        for key in fields {
            map.remove(*key);
        }
    }
    quota::clear(record);
}
/// A writer turn that hit the usage limit ends the run at once: relaunching or resuming
/// spends turns on a known quota state. The limit is booked in the leg state, the committed
/// head is pushed through the push gate, and the status line names the reset time.
fn quota_stop(
    driver: &mut impl Driver,
    record: &mut Value,
    failure: (i32, String),
) -> Result<i32, (i32, String)> {
    let Some(limit) = (failure.0 == quota::EXIT)
        .then(|| quota::from_error(&failure.1))
        .flatten()
    else {
        return Err(failure);
    };
    record["quota_limited"] =
        json!({"line":limit.line, "reset":limit.reset, "reset_epoch":limit.reset_epoch});
    record["status_line"] = json!(format!("QUOTA {}", limit.label()));
    if driver.record_quota(&limit).is_err() {
        record["quota_record_error"] = json!(true);
    }
    let Ok(head) = driver.head() else {
        return Err(failure);
    };
    record["final_head"] = json!(head);
    if record["writer_fix_round"]["status"] == "running" {
        // An interrupted review fix can leave commits without completing its turn.
        return Err(failure);
    }
    let base = record["base_sha"].as_str().unwrap_or("").to_owned();
    if !driver.has_commits_beyond(&base, &head).unwrap_or(false) {
        return Err(failure);
    }
    match driver.push(&head) {
        Ok(target) => {
            // Quota publication preserves work outside the reviewed pipeline.
            record["pushed"] = json!(target);
            Err(failure)
        }
        Err(refusal) => {
            push_failure(record, &head, &refusal);
            Err((
                quota::EXIT,
                format!("{} (push of {head} refused: {refusal})", failure.1),
            ))
        }
    }
}
