use super::{prompt_text, Driver};
use serde_json::{json, Value};
use std::{io::Read, path::Path};

/// The slice identities created by the worker, including a saved registration receipt.
pub(crate) fn writer_slice_keys(record: &Value) -> Vec<Value> {
    record["writer_slice_keys"]
        .as_array()
        .cloned()
        .unwrap_or_else(|| {
            registered_keys(&record["writer_slices"]["report"])
                .cloned()
                .collect()
        })
}

/// Read keys the run submitted and the keeper confirmed, including after a lost reply.
fn registered_keys(report: &Value) -> impl Iterator<Item = &Value> {
    ["created", "reconciled"]
        .into_iter()
        .flat_map(move |field| report[field].as_array().into_iter().flatten())
}

/// Resume the same writer when the commit hook refused a Python addition.
pub(crate) fn execute_turn(
    driver: &mut impl Driver,
    record: &mut Value,
    session: Option<&str>,
    prompt: &str,
) -> Result<String, (i32, String)> {
    let mut session = session.map(str::to_owned);
    let mut prompt = prompt.to_owned();
    loop {
        let actual = execute_one_turn(driver, record, session.as_deref(), &prompt)?;
        let Some(refusal) = driver.language_refusal().map_err(|error| (6, error))? else {
            if record["batch_turn_intent"].is_object() {
                record["batch_turn_intent"]["completed_session"] = json!(actual);
                driver.save(record).map_err(|error| (6, error))?;
            }
            return Ok(actual);
        };
        prompt = python_port_prompt(driver, record, &refusal)?;
        record["resumes"] = json!(record["resumes"].as_u64().unwrap_or(0) + 1);
        if record["batch_turn_intent"].is_object() {
            record["batch_turn_intent"]["follow_up"] = json!(prompt);
            record["batch_turn_intent"]["follow_up_turn"] =
                json!(record["writer_turns"].as_array().map_or(0, Vec::len));
            record["batch_turn_intent"]["session"] = json!(actual);
            driver.save(record).map_err(|error| (6, error))?;
        }
        session = Some(actual);
    }
}

/// Record the diagnostic and give the writer at most two turns to complete the Rust port.
pub(super) fn python_port_prompt(
    driver: &mut impl Driver,
    record: &mut Value,
    refusal: &str,
) -> Result<String, (i32, String)> {
    let count = record["python_port_resumes"].as_u64().unwrap_or(0);
    record["python_port_refusal"] = json!({
        "head": record["final_head"], "output": refusal, "at": chrono::Utc::now().to_rfc3339(),
    });
    if count >= 2 {
        driver.save(record).map_err(|error| (6, error))?;
        return Err((7, refusal.to_owned()));
    }
    record["python_port_resumes"] = json!(count + 1);
    driver.save(record).map_err(|error| (6, error))?;
    Ok(format!(
        "Port the affected Python capability and its tests to Rust in this turn. Switch callers, delete the old implementation and tests, and declare the single replacement caller line with Python-Edit: port <capability> when needed. Correct your own unpushed batch commits if needed and finish the turn.\n{}",
        prompt_text::quote("LANGUAGE REFUSAL", refusal)
    ))
}

/// Persist the interval even on error and save the session before registering slices.
fn execute_one_turn(
    driver: &mut impl Driver,
    record: &mut Value,
    session: Option<&str>,
    prompt: &str,
) -> Result<String, (i32, String)> {
    if let Some(failure) = record["gitconfig_gate_failure"].as_str() {
        return Err((7, failure.into()));
    }
    driver
        .prepare_turn(record)
        .map_err(|e| (super::exit_of(6, &e), e))?;
    let values = record.as_object_mut().unwrap();
    let turns = values.entry("writer_turns").or_insert_with(|| json!([]));
    let turns = turns
        .as_array_mut()
        .ok_or((6, "invalid writer turn history".into()))?;
    let index = turns.len();
    turns.push(json!({"started": chrono::Utc::now().to_rfc3339()}));
    if record["batch_turn_intent"].is_object() {
        record["batch_turn_intent"]["writer_turn"] = json!(index);
    }
    let prior_head = record["final_head"]
        .as_str()
        .or_else(|| record["base_sha"].as_str())
        .map(str::to_owned);
    if let Some(head) = prior_head.as_deref() {
        super::stage::reached(record, super::stage::Reached::Writing, head);
    }
    driver.save(record).map_err(|e| (6, e))?;
    let started = super::stage::now();
    #[cfg(unix)]
    let leg_boundary = pg_worker_core::run::finalize::now();
    let result = driver.execute(session, prompt);
    #[cfg(unix)]
    if result.is_ok() && record["first_turn_leg_evidence_at"].is_null() {
        book_first_turn(driver, record, leg_boundary);
    }
    if let Err(failure) = &result {
        if failure.starts_with(crate::gitconfig_guard::turn::FAILURE) {
            record["result"] = json!("GATEFAIL");
            record["reason"] = json!(failure);
            record["gitconfig_gate_failure"] = json!(failure);
        }
    }
    record["writer_turns"][index]["ended"] = json!(chrono::Utc::now().to_rfc3339());
    if record["batch_turn_intent"].is_object() {
        record["writer_turns"][index]["guard_passed"] = json!(result.is_ok());
    }
    if let (None, Ok(session_id)) = (session, &result) {
        record["session_id"] = json!(session_id);
        record["resumes"] = json!(0);
    }
    if let Ok(head) = driver.head() {
        super::stage::record(record, "writing", &head, started);
        let committed = record["base_sha"].as_str().is_some_and(|base| {
            base != head && driver.has_commits_beyond(base, &head).unwrap_or(false)
        });
        let stage = if committed {
            super::stage::Reached::Committed
        } else {
            super::stage::Reached::Writing
        };
        super::stage::reached(record, stage, &head);
        record["final_head"] = json!(head);
        let owned = writer_slice_keys(record);
        if !owned.is_empty() {
            record["writer_slice_keys"] = json!(owned);
        }
        driver.save(record).map_err(|e| (6, e))?;
        if result.is_ok() {
            let receipt = match driver.define_writer_slices(record, &head) {
                Ok(Some(report)) => {
                    let mut owned = writer_slice_keys(record);
                    for key in registered_keys(&report) {
                        if !owned.contains(key) {
                            owned.push(key.clone());
                        }
                    }
                    record["writer_slice_keys"] = json!(owned);
                    Some(json!({"head": head, "report": report}))
                }
                Ok(None) => None,
                Err(error) => Some(json!({"head": head, "error": error})),
            };
            if let Some(receipt) = receipt {
                record["writer_turns"][index]["slices"] = receipt.clone();
                record["writer_slices"] = receipt;
            }
        }
    }
    driver.save(record).map_err(|e| (6, e))?;
    result.map_err(|e| {
        let code = if e.starts_with(pg_worker_core::host_readiness::SANDBOX_UNAVAILABLE) {
            2
        } else if e.starts_with(super::quota::PREFIX) {
            super::quota::EXIT
        } else if e.starts_with("cargo_lease_timeout") {
            // The writer's own wait; the same words inside a turn's output stay retryable.
            super::LEASE_SPENT
        } else if e.starts_with(crate::gitconfig_guard::turn::FAILURE) {
            7
        } else {
            6
        };
        (code, e)
    })
}

/// Record the first successful turn at its start so concurrent bookings remain visible.
#[cfg(unix)]
fn book_first_turn(driver: &impl Driver, record: &mut Value, started: f64) {
    let Some(model) = record["requested_model"].as_str() else {
        return;
    };
    let booked = driver.leg_state_path().and_then(|path| {
        let Some(path) = path else {
            return Ok(false);
        };
        crate::leg_state::writer_success(
            &path,
            model,
            record["account"].as_str(),
            record["combo"].as_str(),
            started,
        )?;
        Ok(true)
    });
    match booked {
        Ok(true) => {
            record["first_turn_leg_evidence_at"] = json!(started);
            record
                .as_object_mut()
                .unwrap()
                .remove("first_turn_leg_evidence_error");
        }
        Ok(false) => (),
        Err(error) => record["first_turn_leg_evidence_error"] = json!(error),
    }
}

/// Require the quiescent writer worktree to match the review or publication receipt.
pub(crate) fn verify_round_head(
    driver: &mut impl Driver,
    record: &Value,
    session: &str,
    expected: &str,
) -> Result<(), (i32, String)> {
    let actual = driver.head().map_err(|e| (7, e))?;
    let dirty = driver.tracked_changes().map_err(|e| (7, e))?;
    if actual == expected && !dirty {
        return Ok(());
    }
    let lane = record["batch_key"]
        .as_str()
        .or(record["item_key"].as_str())
        .or(record["run_id"].as_str())
        .unwrap_or("unknown lane");
    Err((7, format!(
        "writer worktree refused for {lane}, session {session}: expected head {expected}, actual head {actual}, tracked changes {dirty}"
    )))
}

/// Pin a fix receipt before the writer process starts.
pub(crate) fn begin_fix_round(record: &mut Value, session: &str, reviewed: &str) {
    let round = record["reviews"].as_array().map_or(0, Vec::len);
    let text = record["review"]["text"].as_str().unwrap_or_default();
    let brief = record["manifest"]["brief"].as_str().unwrap_or_default();
    let batch = record["batch_steps_file"].is_string()
        || crate::role_header::skill_name(brief) == "batch-writer";
    let class_findings = if batch { super::high_med(text) } else { 0 };
    record["writer_fix_round"] = json!({
        "round":round, "reviewed_head":reviewed, "session_id":session, "status":"running",
        "class_findings":class_findings
    });
}

/// Describe the same status format in both fix drivers, binding each response to one verdict.
pub(crate) fn class_instructions(reviewed: &str) -> String {
    format!("For each HIGH or MED finding (a P1 finding counts as HIGH and a P2 finding as MED) in review order, write one line in the writer status file before returning: CLASS {reviewed}/N | class of defect | searched: file and symbol list | none or N more fixed. Number the findings from 1; include class searches for refutations.")
}

/// Build the native batch-step fix prompt with the same evidence format as the session driver.
#[cfg(target_os = "linux")]
pub(crate) fn fix_prompt(reviewed: &str, text: &str) -> String {
    let classes = class_instructions(reviewed);
    let findings = super::prompt_text::quote("REVIEW", text);
    format!("Open findings for {reviewed}; fix them in this writer session:\n{classes}\n{findings}")
}

/// Read one bounded status report and require one complete declaration per finding.
fn check_classes(path: &Path, reviewed: &str, findings: u64) -> Result<(), String> {
    use pg_spawnd::record_file::{open_record, MAX_RECORD_BYTES};
    let mut status = String::new();
    open_record(path)
        .and_then(|file| file.take(MAX_RECORD_BYTES + 1).read_to_string(&mut status))
        .map_err(|error| format!("review fix class report for {reviewed}: {error}"))?;
    if status.len() as u64 > MAX_RECORD_BYTES {
        return Err("review fix class report exceeds the file size limit".into());
    }
    let prefix = format!("CLASS {reviewed}/");
    let mut found = std::collections::BTreeSet::new();
    for line in status.lines().filter_map(|row| row.strip_prefix(&prefix)) {
        let fields: Vec<_> = line.split('|').map(str::trim).collect();
        let [number, class, searched, result] = fields.as_slice() else {
            return Err(format!("invalid CLASS row for {reviewed}"));
        };
        let number = number
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=findings).contains(n));
        let outcome = *result == "none"
            || result
                .strip_suffix(" more fixed")
                .and_then(|n| n.parse::<u64>().ok())
                .is_some_and(|n| n > 0);
        if class.is_empty()
            || !outcome
            || !searched
                .strip_prefix("searched: ")
                .is_some_and(|paths| !paths.trim().is_empty())
            || !number.is_some_and(|n| found.insert(n))
        {
            return Err(format!("invalid or duplicate CLASS row for {reviewed}"));
        }
    }
    if let Some(missing) = (1..=findings).find(|n| !found.contains(n)) {
        return Err(format!(
            "missing CLASS {reviewed}/{missing} in writer status"
        ));
    }
    Ok(())
}

/// Release the exact output of a fix turn that returned with a clean worktree.
pub(crate) fn complete_fix_round(record: &mut Value, head: &str) -> Result<(), String> {
    let receipt = &record["writer_fix_round"];
    if let Some(count) = receipt["class_findings"]
        .as_u64()
        .filter(|&count| count > 0)
    {
        let path = record["writer_status_path"]
            .as_str()
            .ok_or("review fix class report has no writer status path")?;
        let reviewed = receipt["reviewed_head"]
            .as_str()
            .ok_or("fix receipt missing reviewed head")?;
        check_classes(Path::new(path), reviewed, count)?;
    }
    record["writer_fix_round"]["status"] = json!("completed");
    record["writer_fix_round"]["head"] = json!(head);
    Ok(())
}

/// Bind a fix to the reviewed head and release its output only after the turn returns cleanly.
pub(super) fn resume_review_fix(
    driver: &mut impl Driver,
    record: &mut Value,
    session: &str,
    reviewed: &str,
    prompt: &str,
) -> Result<(), (i32, String)> {
    verify_round_head(driver, record, session, reviewed)?;
    begin_fix_round(record, session, reviewed);
    let instructions = record["writer_fix_round"]["class_findings"]
        .as_u64()
        .filter(|&count| count > 0)
        .map(|_| format!("{}\n\n{prompt}", class_instructions(reviewed)));
    super::resume(
        driver,
        record,
        session,
        instructions.as_deref().unwrap_or(prompt),
    )?;
    let head = driver.head().map_err(|e| (7, e))?;
    verify_round_head(driver, record, session, &head)?;
    complete_fix_round(record, &head).map_err(|reason| (7, reason))?;
    driver.save(record).map_err(|e| (6, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reconciled_create_receipt_owns_only_the_keys_this_run_submitted() {
        let record = json!({"writer_slices":{"report":{
            "created":["demo:CREATED"],
            "reconciled":["demo:RECONCILED"],
            "existing":["demo:EXISTING", "demo:RECONCILED"],
        }}});
        assert_eq!(
            writer_slice_keys(&record),
            [json!("demo:CREATED"), json!("demo:RECONCILED")]
        );
    }

    #[test]
    fn the_class_prompt_names_every_severity_the_row_count_takes() {
        let prompt = class_instructions("abc");
        assert!(prompt.contains("P1 finding counts as HIGH"));
        assert!(prompt.contains("P2 finding as MED"));
        assert_eq!(
            crate::native_writer::high_med("P1 a.rs:1 - x\nP2 b.rs:2 - y\nLOW c.rs:3 - z"),
            2
        );
    }
}
