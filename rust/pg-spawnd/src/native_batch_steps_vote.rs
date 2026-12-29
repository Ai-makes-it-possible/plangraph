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
        record_file::{read_bytes, read_json, ReadError},
    },
    writer_families::{keeper_family_table, python_command, writer_families},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    process::Command,
};

/// Keep cancellation and detached supervisor reconciliation on the same projection path.
pub(crate) fn reconcile_terminal_vote(path: &Path) {
    let Ok(path) = path.canonicalize() else {
        return;
    };
    let Ok(record) = commands::read_record(&path) else {
        return;
    };
    if !terminal(&record)
        || record["origin_receipt"] == true
        || record["overflow_remote"] == true
        || terminal_vote_current(&path, &record)
    {
        return;
    }
    let Some(steps) = record["batch_steps_file"].as_str() else {
        return;
    };
    let Ok(steps) = Path::new(steps).canonicalize() else {
        return;
    };
    if steps.parent() != path.parent() {
        return;
    }
    let Ok((steps, request)) = pg_spawnd::batch_steps_cli::read_bound_checkpoint(&steps, &record)
    else {
        return;
    };
    if request["card"]["batch_steps"]["publish_review_vote"] != true {
        return;
    }
    if let Ok(host) = Host::from_request(&request, &record, path) {
        if let Err(error) = project(&host, &record, &steps) {
            warn(&host, &error);
        }
    }
}

fn terminal_reason(record: &Value) -> &str {
    record["reason"]
        .as_str()
        .or(record["status"].as_str())
        .unwrap_or("batch ended")
}

/// Settled runs need repair only when the terminal copy or its notification is outstanding.
fn terminal_vote_current(path: &Path, record: &Value) -> bool {
    let chain = path.with_file_name("chain");
    chain
        .join("vote.json.notify-pending")
        .try_exists()
        .is_ok_and(|pending| !pending)
        && read_json(&chain.join("vote.json")).is_ok_and(|vote| {
            vote["state"] == "refused"
                && vote["basis"] == record["review_base"]
                && vote["reason"] == short_reason(terminal_reason(record))
        })
}

/// Attempt one publication on each supervisor pass, including a replay of a saved checkpoint.
pub(super) fn reconcile(host: &Host, steps: &BatchSteps) -> Option<Value> {
    let row = commands::read_record(&host.record_path);
    row.and_then(|row| project(host, &row, steps))
        .err()
        .map(|e| warn(host, &e))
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

/// Preserve a bounded reference to an exact-head result, including a bound split seat.
pub(super) fn refusal(host: &Host, basis: &Value, run: &Value, reason: &str) -> Value {
    let head = run["head"].as_str().unwrap_or_default();
    let id = review_id(run).or_else(|| {
        run["seats"]
            .as_array()?
            .iter()
            .filter(|seat| seat["head"] == head)
            .find_map(review_id)
    });
    let totals = id.and_then(|_| readers(host, head, run).ok());
    json!({"head":head,"basis":basis,"reason":short_reason(reason),"run_id":id,
        "sha":id.map(|_| digest(run.to_string().as_bytes())),"readers":totals})
}

fn review_id(run: &Value) -> Option<&str> {
    run["run_id"].as_str().filter(|id| valid_run_id(id))
}

/// Project only the latest saved review step and its exact basis.
pub(super) fn project(host: &Host, record: &Value, steps: &BatchSteps) -> Result<(), String> {
    let Some((head, result, ended)) = steps.rows.iter().rev().find_map(|row| {
        if let Step::Review { head, result, .. } = &row.step {
            Some((head, result, row.stage.ended_at_ms))
        } else {
            None
        }
    }) else {
        return Ok(());
    };
    let Some(Receipt { mut common, .. }) =
        chain_record::read::<Admission>(&host.state, &host.run_id)
            .map_err(|error| error.to_string())?
            .filter(|receipt| launch_owned(&receipt.detail))
    else {
        return Ok(());
    };
    let ended_run = terminal(record);
    let previous =
        chain_record::read::<Vote>(&host.state, &host.run_id).map_err(|error| error.to_string())?;
    let (basis, run, state, reason) = match result {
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
            let (state, reason, verdict) = if matches!(output.verdict, Verdict::Accept) {
                ("accepted", "review accepted", "ACCEPT")
            } else {
                ("refused", "review requested changes", "REQUEST_CHANGES")
            };
            if run["run_id"] != output.review || run["head"] != *head || run["verdict"] != verdict {
                return Err("stored review differs from the checkpoint".into());
            }
            (basis, run, state, reason)
        }
        ResultOf::Failed { reason } => {
            let basis = &record["review_base"];
            if basis["head"] != *head {
                return Ok(());
            }
            let refusal = &record["batch_review_refusal"];
            if refusal["basis"] == *basis
                && refusal["head"] == *head
                && refusal["reason"] == short_reason(reason)
            {
                (basis, refusal.clone(), "refused", reason.as_str())
            } else if let Some(run) = if ended_run {
                None
            } else {
                pending_seats(host, basis, head)?
            } {
                let reason = if run["run_id"].is_null() {
                    "review replacement pending"
                } else {
                    "review running"
                };
                (basis, run, "waiting", reason)
            } else {
                (basis, Value::Null, "refused", reason.as_str())
            }
        }
    };
    let (state, reason) = if ended_run {
        ("refused", terminal_reason(record))
    } else {
        (state, reason)
    };
    let base = basis["base"]
        .as_str()
        .ok_or("stored review basis missing")?;
    let review_id = review_id(&run).map(str::to_owned);
    let review_sha256 = review_id.as_ref().map(|_| {
        run["sha"]
            .as_str()
            .map_or_else(|| digest(run.to_string().as_bytes()), str::to_owned)
    });
    let items_sha256 = VoteSummary::items_digest(&common.items);
    let cached = previous
        .as_ref()
        .filter(|vote| vote.detail.head == *head && vote.detail.basis == *basis)
        .and_then(|vote| vote.detail.summary.as_ref())
        .filter(|s| {
            s.items_sha256 == items_sha256
                && (ended_run || !s.writer_families.is_empty())
                && ((s.review_run_id == review_id && s.review_sha256 == review_sha256)
                    || ended_run && run.is_null())
        });
    let summary = if let Some(cached) = cached {
        cached.clone()
    } else {
        // Terminal recovery is part of changed-since and uses only local saved evidence.
        VoteSummary {
            items_sha256,
            writer_families: if ended_run {
                Vec::new()
            } else {
                writer_families(
                    &host.cwd,
                    base,
                    head,
                    &[super::super::WRITER_MODEL],
                    &|| vote_python(host),
                )?
            },
            reader_families: if run.get("readers").is_some() {
                serde_json::from_value(run["readers"].clone()).unwrap_or_default()
            } else if !ended_run && review_id.is_some() {
                readers(host, head, &run)?
            } else {
                BTreeMap::new()
            },
            review_run_id: review_id,
            review_sha256,
        }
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
    if let Some(previous) = previous {
        common.attempt = previous.common.attempt;
        if previous.detail != detail || previous.common != common {
            common.attempt = common
                .attempt
                .checked_add(1)
                .ok_or("vote attempt overflow")?;
        }
    }
    let git_dir = (state == "accepted")
        .then(|| pg_worker_core::host_readiness::writer_git_dirs(&host.cwd, Some(&host.tool_path)))
        .transpose()
        .map_err(|e| e.to_string())?;
    chain_record::write_vote_checked(&host.state, &Receipt { common, detail }, |current| {
        if current != record {
            return Err(io::Error::other(
                "writer record changed before vote publication",
            ));
        }
        if let Some(dirs) = &git_dir {
            let unchanged = basis["observed_main"]
                .as_str()
                .is_some_and(|oid| current_main(&dirs[0], oid));
            if current["review_base"] != *basis || !unchanged {
                return Err(io::Error::other(
                    "base_stale: saved review basis changed before vote publication",
                ));
            }
        }
        if state == "waiting"
            && pending_seats(host, basis, head).ok().flatten().as_ref() != Some(&run)
        {
            return Err(io::Error::other(
                "review seat changed before vote publication",
            ));
        }
        Ok(())
    })
    .map_err(|error| error.to_string())
}

const MAIN_REF: &str = "refs/remotes/origin/main";

/// Recheck the loose or packed tracking ref using bounded local reads only.
fn current_main(dir: &Path, oid: &str) -> bool {
    match read_bytes(&dir.join(MAIN_REF)) {
        Ok(raw) => raw.strip_suffix(b"\n").unwrap_or(&raw) == oid.as_bytes(),
        Err(ReadError::Missing) => read_bytes(&dir.join("packed-refs")).is_ok_and(|raw| {
            let row = format!("{oid} {MAIN_REF}");
            raw.split(|b| *b == b'\n')
                .any(|line| line == row.as_bytes())
        }),
        Err(ReadError::Invalid) => false,
    }
}

/// Read the current seats without consuming review evidence or refreshing remote state.
fn pending_seats(host: &Host, basis: &Value, head: &str) -> Result<Option<Value>, String> {
    let request = match read_json(&host.basis_pending_path(basis, head)) {
        Ok(request) if request["head"] == head => request,
        Err(ReadError::Missing) => return Ok(None),
        _ => return Err("pending review record unreadable or for another head".into()),
    };
    let group = if request["group"].is_null() {
        let single = request["run_id"].as_str().and_then(|id| {
            let row = read_json(&run_dir(&host.state, id).ok()?.join("record.json")).ok()?;
            (row["run_id"] == id).then_some(row)
        });
        json!({"seats":single.into_iter().collect::<Vec<_>>()})
    } else {
        review_group::reload(&host.state, &request["group"], head, None, true)?
    };
    let seats: Vec<_> = group["seats"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|seat| {
            seat["head_sha"] == head && seat["ended"].is_null() && crate::late_review::live(seat)
        })
        .map(|seat| json!({"run_id":seat["run_id"],"served_family": local_identity(seat)}))
        .collect();
    Ok((!seats.is_empty() || group["pending_replacement"] == true).then(|| json!({
        "run_id":seats.first().map(|seat| &seat["run_id"]),
        "group":request["group"]["seat_group"], "ticket":request["run_id"],
        "members":group["seats"].as_array().into_iter().flatten().map(|row| &row["run_id"]).collect::<Vec<_>>(),
        "seats":seats
    })))
}

fn vote_python(host: &Host) -> Command {
    let mut command = python_command(host.python_src.as_deref());
    command.env("PATH", &host.tool_path);
    command
}

/// Count effective seat verdicts and existing finding tokens by canonical reader family.
fn readers(host: &Host, head: &str, run: &Value) -> Result<BTreeMap<String, ReaderFamily>, String> {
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
        .collect::<Vec<_>>();
    let table = keeper_family_table(&names, &|| vote_python(host))?;
    let mut readers = BTreeMap::<String, ReaderFamily>::new();
    for (seat, name) in seats {
        let family = table
            .canonical
            .get(&name)
            .filter(|family| table.registered.contains(*family))
            .map_or("unknown", String::as_str);
        let total = readers.entry(family.into()).or_default();
        total.seats += 1;
        total.accepted += u64::from(seat["verdict"] == "ACCEPT");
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
    local_identity(seat)
        .map(str::to_owned)
        .or_else(|| {
            let dir = run_dir(&host.state, seat["run_id"].as_str()?).ok()?;
            let raw = crate::records::read_record_file(&dir.join("record.json")).ok()?;
            if raw["run_id"] != seat["run_id"] || raw["head_sha"] != head {
                return None;
            }
            local_identity(&raw).map(str::to_owned)
        })
        .unwrap_or_default()
}

fn local_identity(seat: &Value) -> Option<&str> {
    stated_identity(&seat["served_family"])
        .or_else(|| stated_identity(&seat["served_model"]))
        .or_else(|| stated_identity(&seat["chosen_leg"]["family"]))
}
