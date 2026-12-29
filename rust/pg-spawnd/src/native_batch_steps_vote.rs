//! Publish a bounded projection of the review that the native step just evaluated.
use super::{Host, Verdict};
use pg_worker_core::{
    review_split::digest,
    review_text::{finding_head, stated_identity},
    run::{
        chain_record::{self, Common, ReaderFamily, Receipt, Vote, VoteSummary},
        record::run_dir,
        record_io::atomic_write_private,
    },
    writer_families::{keeper_family_table, python_command, writer_families},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    process::Command,
};

/// Publish only for a launcher admission, using the already evaluated result.
pub(super) fn publish(
    host: &Host,
    mut common: Common,
    basis: &Value,
    run: &Value,
    verdict: Option<Verdict>,
) -> Result<(), String> {
    let (state, reason) = match verdict {
        Some(Verdict::Accept) => ("accepted", "review accepted"),
        Some(Verdict::RequestChanges) => ("refused", "review requested changes"),
        None if run["status"] == "review_running" => ("waiting", "review running"),
        None => ("refused", "review has no actionable verdict"),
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
        reader_families: readers(host, basis, head, state == "waiting", run, &python)?,
        review_run_id: run["run_id"].as_str().ok_or("review run missing")?.into(),
        review_sha256,
    };
    let artifact = host
        .reviews
        .join(format!("vote-{}.json", summary.review_sha256));
    common.state = state.into();
    common.reason = Some(reason.into());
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
        common.attempt = previous
            .common
            .attempt
            .checked_add(1)
            .ok_or("vote attempt overflow")?;
        if previous.detail == detail && previous.common.state == state {
            common.attempt = previous.common.attempt;
            common.time = previous.common.time;
        }
    }

    atomic_write_private(&artifact, &result).map_err(|error| error.to_string())?;
    if basis["observed_main"] != host.git(&["rev-parse", "--verify", "refs/remotes/origin/main"])? {
        return Err("review basis moved before vote publication".into());
    }
    chain_record::write(&host.state, &Receipt { common, detail }).map_err(|error| error.to_string())
}

/// Count effective seat verdicts and existing finding tokens by canonical reader family.
fn readers(
    host: &Host,
    basis: &Value,
    head: &str,
    waiting: bool,
    run: &Value,
    python: &dyn Fn() -> Command,
) -> Result<BTreeMap<String, ReaderFamily>, String> {
    let pending = if waiting {
        crate::records::read_record_file(&host.basis_pending_path(basis, head)).unwrap_or_default()
    } else {
        Value::Null
    };
    let rows = run["seats"].as_array().or_else(|| {
        pending["group"]["seats"]
            .as_array()
            .filter(|_| pending["head"] == head && pending["run_id"] == run["run_id"])
    });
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
        for (severity, _) in seat["text"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .filter_map(finding_head)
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
