//! Publish a bounded projection of the review that the native step just evaluated.
use super::{Host, Verdict};
use crate::late_review;
use pg_worker_core::{
    review_split::{digest, unquoted_lines},
    review_text::{finding_head, stated_identity},
    run::{
        chain_record::{self, Common, ReaderFamily, Receipt, Vote, VoteSummary},
        lifecycle::durable_write,
        record::run_dir,
    },
    writer_families::{keeper_family_table, python_command, writer_families},
};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    io,
    process::Command,
};

/// Keep one exact-basis result and retry publication within the same review attempt.
pub(super) fn review(
    host: &mut Host,
    common: Common,
    basis: &Value,
    head: &str,
    previous: Option<&Value>,
) -> Result<Value, String> {
    let path = host.reviews.join("vote-pending.json");
    let saved = retry(|| late_review::read_pending(&path))?;
    let kept = Cell::new(false);
    let keep = |run: &Value| {
        let bytes = json!({"basis":basis,"run":run}).to_string();
        let saved = retry(|| durable_write(&path, bytes.as_bytes()));
        kept.set(saved.is_ok());
        saved
    };
    let run = if let Some(saved) =
        saved.filter(|saved| saved["basis"] == *basis && saved["run"]["head"] == head)
    {
        let pending = host.basis_pending_path(basis, head);
        retry(|| late_review::consume_kept(&pending, &saved["run"]))?;
        kept.set(true);
        saved["run"].clone()
    } else {
        host.review_run(head, previous, Some(&|run: &Value| {
            let _ = keep(run);
        }))?
    };
    if run["status"] == "base_stale" || run["head"] != head {
        return Ok(run);
    }
    if !kept.get() {
        keep(&run)?;
    }
    // A permanent failure leaves the kept result in place for the next resume.
    let live = retry(|| publish(host, common.clone(), basis, &run))
        .map_err(|error| format!("vote publication failed; result kept: {error}"))?;
    retry(|| durable_write(&path, b"null"))?;
    if live {
        Ok(run)
    } else {
        Ok(json!({"head":head,"status":"base_stale",
            "reason":"base_stale: review basis moved before vote publication"}))
    }
}

/// Derive the same actionable verdict used by the native batch step.
pub(super) fn verdict(run: &Value) -> Option<Verdict> {
    match run["verdict"].as_str() {
        Some("ACCEPT") => Some(Verdict::Accept),
        Some("REQUEST_CHANGES")
            if run["text"]
                .as_str()
                .is_some_and(|text| !text.trim().is_empty()) =>
        {
            Some(Verdict::RequestChanges)
        }
        _ => None,
    }
}

/// How long a persistent write fault is retried before it is returned.
const RETRY_FOR: std::time::Duration = std::time::Duration::from_secs(120);
#[cfg(not(test))]
const PAUSE: std::time::Duration = std::time::Duration::from_secs(1);
#[cfg(test)]
const PAUSE: std::time::Duration = std::time::Duration::from_millis(10);

/// Retry durable publication without spending a seat; a persistent fault is returned.
fn retry<T, E: std::fmt::Display>(mut operation: impl FnMut() -> Result<T, E>) -> Result<T, String> {
    let deadline = std::time::Instant::now() + RETRY_FOR;
    loop {
        match operation() {
            Ok(result) => return Ok(result),
            Err(error) if std::time::Instant::now() >= deadline => return Err(error.to_string()),
            Err(error) => eprintln!("vote_write: {error}"),
        }
        std::thread::sleep(PAUSE);
    }
}

/// Bound refusals carried on the wire, using the evaluator's reason when present.
fn short_reason(reason: &str) -> String {
    reason
        .trim()
        .chars()
        .take(128)
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect()
}

/// Replace a still-live review's public waiting state when the batch records its outcome.
pub(super) fn refuse_waiting(host: &Host, reason: &str) {
    let Some(mut vote) = retry(|| chain_record::read::<Vote>(&host.state, &host.run_id))
        .ok()
        .flatten()
        .filter(|vote| vote.detail.summary.is_some())
    else {
        return;
    };
    let reason = Some(short_reason(reason));
    if vote.common.state == "waiting" {
        vote.common.attempt += 1;
        vote.common.time = chrono::Utc::now();
        vote.common.state = "refused".into();
        vote.common.reason = reason.clone();
    }
    if vote.common.state == "refused" && vote.common.reason == reason {
        if let Err(error) = retry(|| chain_record::write(&host.state, &vote)) {
            eprintln!("vote_write: refusal not published: {error}");
        }
    }
}

/// Publish a bounded receipt or report a stale basis to the native review loop.
fn publish(host: &Host, mut common: Common, basis: &Value, run: &Value) -> Result<bool, String> {
    let review_id = run["run_id"]
        .as_str()
        .filter(|id| pg_worker_core::run::record::valid_run_id(id));
    let (state, reason) = match verdict(run).filter(|_| review_id.is_some()) {
        Some(Verdict::Accept) => ("accepted", "review accepted"),
        Some(Verdict::RequestChanges) => ("refused", "review requested changes"),
        None if run["status"] == "review_running" => ("waiting", "review running"),
        None => (
            "refused",
            run["reason"]
                .as_str()
                .filter(|reason| !reason.trim().is_empty())
                .unwrap_or("review has no actionable verdict"),
        ),
    };
    let head = run["head"].as_str().ok_or("review head missing")?;
    let base = basis["base"].as_str().ok_or("review basis missing")?;
    let python = || {
        let mut command = python_command(host.python_src.as_deref());
        command.env("PATH", &host.tool_path);
        command
    };
    let result = serde_json::to_vec(run).map_err(|error| error.to_string())?;
    let review_sha256 = digest(&result);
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
            readers(host, head, state == "waiting", run, &python)?
        } else {
            BTreeMap::new()
        },
        review_run_id: review_id.map(str::to_owned),
        review_sha256,
    };
    let artifact = host
        .reviews
        .join(format!("vote-{}.json", summary.review_sha256));
    common.state = state.into();
    common.reason = Some(short_reason(reason));
    common.items.clear();
    let detail = Vote {
        head: head.into(),
        basis: basis.clone(),
        seats: Vec::new(),
        waiting: Vec::new(),
        summary: Some(summary),
    };
    let previous =
        chain_record::read::<Vote>(&host.state, &host.run_id).map_err(|error| error.to_string())?;
    common.attempt = 1;
    common.time = chrono::Utc::now();
    if let Some(previous) = previous {
        if previous.detail == detail
            && previous.common.state == state
            && previous.common.reason == common.reason
        {
            common.attempt = previous.common.attempt;
            common.time = previous.common.time;
        } else {
            common.attempt = previous
                .common
                .attempt
                .checked_add(1)
                .ok_or("vote attempt overflow")?;
        }
    }

    durable_write(&artifact, &result).map_err(|error| error.to_string())?;
    let stale = Cell::new(false);
    let written =
        chain_record::write_vote_checked(&host.state, &Receipt { common, detail }, || {
            let current = host
                .git(&["rev-parse", "--verify", "refs/remotes/origin/main"])
                .map_err(io::Error::other)?;
            if basis["observed_main"] != current {
                stale.set(true);
                return Err(io::Error::other(
                    "review basis moved before vote publication",
                ));
            }
            Ok(())
        });
    if stale.get() {
        Ok(false)
    } else {
        written.map(|()| true).map_err(|error| error.to_string())
    }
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
