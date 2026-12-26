//! Seal the supervised review answer and its terminal attempt before publishing a reference.
use crate::evidence::{regular, EvidenceError};
use pg_spawnd::record_file::{open_record, MAX_RECORD_BYTES};
use pg_worker_core::{
    lane_delete::valid_sha,
    lockfile::lock_private,
    redact::redact_review_answer,
    review_split::{key_tail, normalize_head_tail, unquoted_lines},
    review_text::{classify_answer, AnswerDecision},
    run::{
        record::{normalize_item_key, run_dir, valid_item_key, RunRecord},
        record_io::atomic_write_private_in_existing_dir,
    },
};
use serde_json::{json, Value};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

pub(crate) use pg_worker_core::review_split::digest as sha256;

pub(crate) const REPOSITORY: &str = "checked_review_repository";
pub(crate) const REFERENCE: &str = "checked_review_result";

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

/// Match a worktree or bind a detached clone to its registered source and exact comparison.
pub(crate) fn repository_in(
    card: &Value,
    checkout: &Path,
    repos: &std::collections::BTreeMap<String, pg_worker_core::hosts::RepoEntry>,
) -> Option<String> {
    let observed = common_dir(checkout)?;
    let reference = &card["diff_ref"];
    let requested = card["diff_ref"]["repo_id"].as_str();
    let mut matching = repos.iter().filter(|(id, entry)| {
        let root = Path::new(&entry.root);
        let common = common_dir(root);
        let source_matches = || match reference["repo"].as_str() {
            Some(source) => common
                .as_ref()
                .is_some_and(|dir| common_dir(Path::new(source)).as_ref() == Some(dir)),
            None => requested.is_some(),
        };
        requested.is_none_or(|requested| requested == id.as_str())
            && (common.as_ref() == Some(&observed)
                || source_matches() && same_comparison(root, checkout, reference))
    });
    let (repository, _) = matching.next()?;
    matching.next().is_none().then(|| repository.clone())
}

/// A separate clone must be clean at the exact head and agree with the registered source's diff.
fn same_comparison(source: &Path, checkout: &Path, reference: &Value) -> bool {
    let Some(head) = reference
        .get("head_sha")
        .or_else(|| reference.get("head"))
        .and_then(Value::as_str)
        .filter(|head| valid_sha(head))
    else {
        return false;
    };
    if pg_worker_core::seat_pool::verify_review_head(checkout, head).is_err()
        || !crate::cli_review::git(checkout, &["remote"]).is_ok_and(|remotes| remotes.is_empty())
    {
        return false;
    }
    let dispatch = |path| {
        crate::cli_review::Dispatch::new(path, head.into(), reference)
            .ok()
            .and_then(|dispatch| dispatch.binding)
    };
    dispatch(source).is_some_and(|binding| dispatch(checkout) == Some(binding))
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

/// Bind either the measured split part or the fully verified CLI comparison.
pub(crate) fn scope(record: &Value) -> Option<(&str, &str, &str, &Value)> {
    let part = &record["review_group"];
    let diff = &record["review_binding"];
    let (base, head, digest) = if part.is_null() {
        (
            diff["base_sha"].as_str()?,
            diff["head_sha"].as_str()?,
            diff["diff_sha256"].as_str()?,
        )
    } else {
        part["seat_group"]
            .as_str()
            .filter(|group| !group.is_empty())?;
        let total = part["total"].as_u64()?;
        part["index"]
            .as_u64()
            .filter(|index| (1..=total).contains(index))?;
        part["manifest_digest"]
            .as_str()
            .filter(|value| valid_digest(value))?;
        (
            part["base"].as_str()?,
            part["head"].as_str()?,
            part["patch_digest"].as_str()?,
        )
    };
    (valid_sha(base)
        && valid_sha(head)
        && base != head
        && valid_digest(digest)
        && record["head_sha"] == head)
        .then_some((base, head, digest, part))
}

/// Check the size and encoding of a SHA-256 digest.
fn valid_digest(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Use only the final attempt's verified serving witness.
pub(crate) fn serving_witness(attempt: &Value) -> Option<Value> {
    let kind = attempt["witness_kind"].as_str()?;
    let model = attempt["served_model"].as_str()?;
    let family = attempt["served_family"].as_str()?;
    let finish = attempt["finish_reason"].as_str()?;
    (attempt["status"] == "completed"
        && matches!(
            kind,
            "cli_reported" | "response-side-gateway-call-log" | "native_harness"
        )
        && [model, family]
            .into_iter()
            .all(pg_worker_core::review_text::known_identity)
        && matches!(finish, "stop" | "end_turn"))
    .then(|| json!({"kind":kind,"model":model,"family":family,"finish_reason":finish}))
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

/// Validate the same exact answer and one canonical HEAD field both at seal and load.
pub(crate) fn verified_answer(
    record: &Value,
    answer: &str,
    head: &str,
) -> Option<pg_worker_core::review_split::SeatVerdict> {
    let mut heads = unquoted_lines(answer).filter_map(|line| key_tail(line, "HEAD"));
    if heads.next().map(normalize_head_tail) != Some(head) || heads.next().is_some() {
        return None;
    }
    match classify_answer(record, answer)? {
        AnswerDecision::Review(verdict) => Some(verdict),
        AnswerDecision::GuardFailure => None,
    }
}

/// Read an existing sealed artifact within the run record size limit.
pub(crate) fn sealed_bytes(path: &Path) -> Result<Vec<u8>, std::io::Error> {
    let mut bytes = Vec::new();
    open_record(path)?
        .take(MAX_RECORD_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(std::io::Error::other("checked result too large"));
    }
    Ok(bytes)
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
