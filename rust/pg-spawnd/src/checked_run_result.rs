//! Seal the supervised review answer and its terminal attempt before publishing a reference.
use crate::evidence::{regular, EvidenceError};
use pg_spawnd::record_file::MAX_RECORD_BYTES;
use pg_worker_core::{
    lockfile::lock_private,
    redact::redact_review_answer,
    run::{
        record::{normalize_item_key, run_dir, valid_item_key, RunRecord},
        record_io::atomic_write_private_in_existing_dir,
    },
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) use pg_worker_core::run::checked_review::{
    scope, sealed_bytes, serving_witness, sha256, verified_answer, REFERENCE, REPOSITORY,
};

/// Locate the Git metadata shared by a registered checkout and its worktrees.
fn common_dir(checkout: &Path) -> Option<PathBuf> {
    let directory = crate::cli_review::git(
        checkout,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .ok()?;
    Path::new(&directory).canonicalize().ok()
}

/// Identify the registered repository from the admitted checkout; a card can narrow the lookup.
pub(crate) fn repository(card: &Value, checkout: &Path) -> Option<String> {
    repository_in(card, checkout, &crate::prompt::repos())
}

/// Match an admitted checkout against one explicit registry.
pub(crate) fn repository_in(
    card: &Value,
    checkout: &Path,
    repos: &std::collections::BTreeMap<String, pg_worker_core::hosts::RepoEntry>,
) -> Option<String> {
    let observed = common_dir(checkout)?;
    let requested = card["diff_ref"]["repo_id"].as_str();
    let mut matching = repos.iter().filter(|(id, entry)| {
        requested.is_none_or(|requested| requested == id.as_str())
            && common_dir(Path::new(&entry.root)).as_ref() == Some(&observed)
    });
    let (repository, _) = matching.next()?;
    matching.next().is_none().then(|| repository.clone())
}

/// Enroll the local result producer when admission has pinned a repository and review scope.
pub(crate) fn admit(record: &mut Value, card: &Value, checkout: &Path) {
    admit_with_repository(record, checkout, || repository(card, checkout));
}

/// Enroll against the repository observed by the attempt's admission check.
pub(crate) fn admit_with_repository(
    record: &mut Value,
    checkout: &Path,
    repository: impl FnOnce() -> Option<String>,
) {
    if scope(record).is_none()
        && (record["review_binding"].is_object() || record["review_group"].is_object())
    {
        record["checked_review_gap"] = json!("scope_unverified");
    }
    if let Some((base, head, _, part)) = scope(record) {
        let paths = part["paths"].as_array().map_or_else(
            || crate::review_citation::diff_paths(checkout, Some(base), head),
            |paths| {
                paths
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            },
        );
        if let Some(repository) = repository() {
            record[REPOSITORY] = json!(repository);
            record["checked_review_paths"] = json!(paths);
        } else {
            record[REPOSITORY] = Value::Null;
            record["checked_review_gap"] = json!("repository_unverified");
        }
    }
}

/// An explicit enrollment marker keeps newly admitted reviews off the legacy tail path.
pub(crate) fn requires_checked(record: &Value) -> bool {
    record[REPOSITORY].is_string()
        || matches!(
            record["checked_review_gap"].as_str(),
            Some("repository_unverified" | "scope_unverified")
        )
}

/// Assemble evidence from the rendered terminal stream and the supervisor's admission record.
fn result(record: &Value, answer: &str, allow_shas: &BTreeSet<String>) -> Option<Value> {
    if record["role"] != "review"
        || record["exit_code"] != 0
        || !record["survivors"].is_null()
        || !record["review_binding_error"].is_null()
    {
        return None;
    }
    let repository = record[REPOSITORY].as_str()?;
    let run = record["run_id"].as_str()?;
    let owner = record["host"].as_str().filter(|owner| !owner.is_empty())?;
    let (base, head, diff, part) = scope(record)?;
    if part.is_null() && record["completion"]["review_binding"] != record["review_binding"] {
        return None;
    }
    let verdict = verified_answer(record, answer, head)?;
    let attempts = record["attempts"].as_array()?;
    let witness = serving_witness(attempts.last()?)?;
    let items = record["item_keys"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(std::iter::once(&record["item_key"]))
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    if items.is_empty()
        || !items
            .iter()
            .all(|item| valid_item_key(item) && normalize_item_key(item) == *item)
    {
        return None;
    }
    let mut allow_shas = allow_shas.clone();
    allow_shas.extend([base.to_owned(), head.to_owned()]);
    let paths: BTreeSet<_> = record["checked_review_paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let answer = redact_review_answer(answer, &allow_shas, &paths);
    if verified_answer(record, &answer, head)? != verdict {
        return None;
    }
    Some(json!({
        "version":1,"run_id":run,"owner":owner,"generation":record["generation"],
        "attempt":attempts.len(),"repository":repository,"item_keys":items,
        "base":base,"head":head,"diff_digest":diff,"part":part,"witness":witness,
        "verdict":verdict.as_str(),"answer_bytes":answer.len(),
        "answer_digest":sha256(answer.as_bytes()),"answer":answer,
    }))
}

/// Commit the immutable result first and read it back before attaching its digest to the run.
fn seal(state: &Path, record: &RunRecord, result: &Value) -> Result<Value, EvidenceError> {
    let run = result["run_id"].as_str().ok_or(EvidenceError::Invalid)?;
    let attempt = result["attempt"].as_u64().ok_or(EvidenceError::Invalid)?;
    let dir = run_dir(state, run).map_err(|_| EvidenceError::Invalid)?;
    if record.path() != dir.join("record.json") {
        return Err(EvidenceError::Invalid);
    }
    regular(&state.join("runs"), true)?;
    regular(&dir, true)?;
    let path = dir.join(format!("checked-review-{attempt}.json"));
    let expected = serde_json::to_vec(result).map_err(|_| EvidenceError::Invalid)?;
    if expected.len() as u64 > MAX_RECORD_BYTES {
        return Err(EvidenceError::Invalid);
    }
    let _lock = lock_private(&dir.join("checked-review.lock"), Duration::from_secs(1))
        .map_err(|_| EvidenceError::Lock)?;
    let saved = match sealed_bytes(&path) {
        Ok(saved) => saved,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            atomic_write_private_in_existing_dir(&path, &expected)?;
            sealed_bytes(&path)?
        }
        Err(error) => return Err(error.into()),
    };
    if saved != expected {
        return Err(EvidenceError::Invalid);
    }
    Ok(json!({
        "version":1,"attempt":attempt,"artifact_digest":sha256(&saved),
        "answer_digest":result["answer_digest"],"answer_bytes":result["answer_bytes"],
    }))
}

/// Publish checked evidence only from native supervisor completion for an admitted review.
pub(crate) fn publish(
    state: &Path,
    record: &mut RunRecord,
    terminal: &Value,
    answer: Option<&str>,
    allow_shas: &BTreeSet<String>,
) {
    if !terminal[REPOSITORY].is_string() {
        return;
    }
    let result = answer.and_then(|text| result(terminal, text, allow_shas));
    let reference = result
        .as_ref()
        .and_then(|result| seal(state, record, result).ok());
    if let Some(reference) = reference {
        record.set(REFERENCE, reference);
        record.set("checked_review_gap", Value::Null);
    } else {
        record.set(REFERENCE, Value::Null);
        record.set(
            "checked_review_gap",
            json!(if result.is_some() {
                "artifact_refused"
            } else {
                "terminal_evidence_unverified"
            }),
        );
    }
}

#[cfg(test)]
#[path = "checked_run_result_tests.rs"]
mod checked_answer_tests;
