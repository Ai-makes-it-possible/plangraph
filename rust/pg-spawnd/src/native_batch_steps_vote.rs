//! Project the native runner's durable evidence into one bounded owner vote.
use super::Host;
use crate::native_writer_host::{batch_services::launch_owned, commands, review_group};
use pg_worker_core::{
    batch_steps::{BatchSteps, ResultOf, Step, Verdict},
    review_split::{digest, unquoted_lines},
    review_text::{finding_head, stated_identity},
    run::{
        chain_record::{self, Admission, ReaderFamily, Receipt, Vote, VoteSummary},
        lifecycle,
        record::{is_terminal_status, run_dir, valid_run_id},
        record_file::{read_json, ReadError},
    },
    writer_families::{keeper_family_table, python_command, writer_families},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    process::Command,
};

/// Keep cancellation and detached supervisor reconciliation on the same projection path.
pub(crate) fn reconcile_terminal_vote(path: &Path) {
    let Ok(record) = commands::read_record(path) else {
        return;
    };
    if record["batch_steps_file"].is_null()
        || !terminal(&record)
        || record["origin_receipt"] == true
        || record["overflow_remote"] == true
    {
        return;
    }
    let request = path.with_file_name("native-request.json");
    if let Ok(request) = crate::native_writer_scope::read_verified_request(&record, &request) {
        if request["card"]["batch_steps"]["publish_review_vote"] == true {
            if let Ok(host) = Host::from_request(&request, &record, path.to_owned()) {
                reconcile_file(&host);
            }
        }
    }
}

/// Use the checkpoint already on disk when the batch publishes its terminal record.
pub(super) fn reconcile_file(host: &Host) {
    let attempt = || {
        let record = commands::read_record(&host.record_path)?;
        let Some(steps) = record["batch_steps_file"].as_str().map(Path::new) else {
            return Ok(());
        };
        if steps.parent() != host.record_path.parent() || !terminal(&record) {
            return Ok(());
        }
        let value = read_json(steps).map_err(|_| "batch checkpoint unreadable")?;
        let steps: BatchSteps = serde_json::from_value(value).map_err(|e| e.to_string())?;
        steps.validate()?;
        project(host, &record, &steps)
    };
    if let Err(error) = attempt() {
        warn(host, &error);
    }
}

/// Attempt one publication on each supervisor pass, including a replay of a saved checkpoint.
pub(super) fn reconcile(host: &Host, steps: &BatchSteps) -> Option<Value> {
    let result =
        commands::read_record(&host.record_path).and_then(|row| project(host, &row, steps));
    result.err().map(|error| warn(host, &error))
}

/// Record a bounded journal warning once per distinct write error.
fn warn(host: &Host, error: &str) -> Value {
    let warning = json!(short_reason(&format!("vote_write: {error}")));
    if let Err(error) = lifecycle::try_update(&host.state, &host.record_path, |row| {
        Ok((row["vote_write_warning"] != warning).then(|| {
            let mut next = row.clone();
            next["vote_write_warning"] = warning.clone();
            next
        }))
    }) {
        eprintln!("{}: {warning} (journal: {error})", host.run_id);
    }
    warning
}

/// Classify the durable run snapshot, including legacy terminal status spellings.
fn terminal(record: &Value) -> bool {
    record["ended"].is_number() || record["status"].as_str().is_some_and(is_terminal_status)
}

/// Bound the reason carried by the vote or journal.
fn short_reason(reason: &str) -> String {
    reason
        .trim()
        .chars()
        .take(128)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

/// Project only the latest saved review step and its exact basis.
fn project(host: &Host, record: &Value, steps: &BatchSteps) -> Result<(), String> {
    let Some((head, result, ended)) = steps.rows.iter().rev().find_map(|row| {
        if let Step::Review { head, result, .. } = &row.step {
            Some((head, result, row.stage.ended_at_ms))
        } else {
            None
        }
    }) else {
        return Ok(());
    };
    let Some(mut common) = chain_record::read::<Admission>(&host.state, &host.run_id)
        .map_err(|error| error.to_string())?
        .filter(|receipt| launch_owned(&receipt.detail))
        .map(|receipt| receipt.common)
    else {
        return Ok(());
    };
    let (basis, run, state, reason, sealed) = match result {
        ResultOf::Completed { output } => {
            let run = record["batch_review_receipts"][&output.review].clone();
            let basis = record["reviews"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .find(|row| row["head"] == *head && row["run_id"] == output.review)
                .map(|row| &row["review_base"])
                .ok_or("stored review basis missing")?;
            let (state, reason, verdict) = match output.verdict {
                Verdict::Accept => ("accepted", "review accepted", "ACCEPT"),
                Verdict::RequestChanges => {
                    ("refused", "review requested changes", "REQUEST_CHANGES")
                }
            };
            if run["run_id"] != output.review || run["head"] != *head || run["verdict"] != verdict {
                return Err("stored review differs from the checkpoint".into());
            }
            (basis, run, state, reason, true)
        }
        ResultOf::Failed { reason } => {
            let basis = &record["review_base"];
            if basis["head"] != *head {
                return Ok(());
            }
            match pending_seats(host, basis, head)? {
                Some(run) => (basis, run, "waiting", "review running", false),
                None => (basis, Value::Null, "refused", reason.as_str(), false),
            }
        }
    };
    let (state, reason) = if terminal(record) {
        (
            "refused",
            record["reason"]
                .as_str()
                .or(record["status"].as_str())
                .unwrap_or("batch ended"),
        )
    } else {
        (state, reason)
    };
    let base = basis["base"]
        .as_str()
        .ok_or("stored review basis missing")?;
    let python = || {
        let mut command = python_command(host.python_src.as_deref());
        command.env("PATH", &host.tool_path);
        command
    };
    let review_id = run["run_id"].as_str().filter(|id| valid_run_id(id));
    let summary = VoteSummary {
        items_sha256: VoteSummary::items_digest(&common.items),
        writer_families: writer_families(
            &host.cwd,
            base,
            head,
            &[super::super::WRITER_MODEL],
            &python,
        )?,
        reader_families: if review_id.is_some() {
            readers(host, head, !sealed, &run, &python)?
        } else {
            BTreeMap::new()
        },
        review_run_id: review_id.map(str::to_owned),
        review_sha256: sealed.then(|| digest(run.to_string().as_bytes())),
    };
    common.state = state.into();
    common.reason = Some(short_reason(reason));
    common.items.clear();
    common.time =
        chrono::DateTime::from_timestamp_millis(ended).ok_or("invalid review checkpoint time")?;
    let detail = Vote {
        head: head.clone(),
        basis: basis.clone(),
        seats: Vec::new(),
        waiting: Vec::new(),
        summary: Some(summary),
    };
    common.attempt = 1;
    if let Some(previous) =
        chain_record::read::<Vote>(&host.state, &host.run_id).map_err(|error| error.to_string())?
    {
        common.attempt = previous.common.attempt;
        if previous.detail != detail || previous.common != common {
            common.attempt = common
                .attempt
                .checked_add(1)
                .ok_or("vote attempt overflow")?;
        }
    }
    chain_record::write(&host.state, &Receipt { common, detail }).map_err(|error| error.to_string())
}

/// Read the current seats without consuming review evidence or refreshing remote state.
fn pending_seats(host: &Host, basis: &Value, head: &str) -> Result<Option<Value>, String> {
    let request = match read_json(&host.basis_pending_path(basis, head)) {
        Ok(request) if request["head"] == head => request,
        Err(ReadError::Missing) => return Ok(None),
        _ => return Err("pending review record unreadable or for another head".into()),
    };
    if request["group"].is_null() {
        return Ok(Some(request));
    }
    let group = review_group::reload_local(&host.state, &request["group"], head)?;
    let seats = review_group::seats(&group)?;
    Ok(Some(json!({"run_id": seats[0]["run_id"], "seats": seats})))
}

/// Count effective seat verdicts and existing finding tokens by canonical reader family.
fn readers(
    host: &Host,
    head: &str,
    waiting: bool,
    run: &Value,
    python: &dyn Fn() -> Command,
) -> Result<BTreeMap<String, ReaderFamily>, String> {
    let rows = run["seats"].as_array();
    let mut seen = BTreeSet::new();
    let seats = rows
        .map_or(std::slice::from_ref(run), Vec::as_slice)
        .iter()
        .filter(|seat| seat["run_id"].as_str().is_none_or(|id| seen.insert(id)))
        .map(|seat| (seat, identity(host, head, seat)))
        .collect::<Vec<_>>();
    let names = seats
        .iter()
        .map(|(_, name)| name.clone())
        .collect::<BTreeSet<_>>();
    let table = keeper_family_table(&names.into_iter().collect::<Vec<_>>(), python)?;
    let mut readers = BTreeMap::<String, ReaderFamily>::new();
    for (seat, name) in seats {
        let family = table
            .canonical
            .get(&name)
            .filter(|family| table.registered.contains(*family))
            .map_or("unknown", String::as_str);
        let total = readers.entry(family.into()).or_default();
        total.seats += 1;
        total.accepted += u64::from(!waiting && seat["verdict"] == "ACCEPT");
        for (severity, _) in
            unquoted_lines(seat["text"].as_str().unwrap_or_default()).filter_map(finding_head)
        {
            match severity {
                "HIGH" | "P1" => total.high += 1,
                "MED" | "P2" => total.med += 1,
                "LOW" => total.low += 1,
                _ => {}
            }
        }
    }
    Ok(readers)
}

/// Prefer the evaluated serving identity; a stored assignment can account for an unwitnessed seat.
fn identity(host: &Host, head: &str, seat: &Value) -> String {
    stated_identity(&seat["served_family"])
        .or_else(|| stated_identity(&seat["served_model"]))
        .map(str::to_owned)
        .or_else(|| {
            let dir = run_dir(&host.state, seat["run_id"].as_str()?).ok()?;
            let raw = crate::records::read_record_file(&dir.join("record.json")).ok()?;
            if raw["run_id"] != seat["run_id"] || raw["head_sha"] != head {
                return None;
            }
            stated_identity(&raw["served_family"])
                .or_else(|| stated_identity(&raw["served_model"]))
                .or_else(|| stated_identity(&raw["chosen_leg"]["family"]))
                .map(str::to_owned)
        })
        .unwrap_or_default()
}
