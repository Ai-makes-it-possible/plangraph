//! Seal the supervised review answer and its terminal attempt before publishing a reference.
use crate::evidence::{regular, EvidenceError};
use pg_spawnd::record_file::{open_record, MAX_RECORD_BYTES};
use pg_worker_core::{
    lane_delete::valid_sha,
    lockfile::lock_for,
    redact::redact_with_allowlist,
    review_split::unquoted_lines,
    review_text::{classify_answer, AnswerDecision},
    run::{
        record::{normalize_item_key, run_dir, valid_item_key, RunRecord},
        record_io::atomic_write_private_in_existing_dir,
    },
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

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
    let observed = common_dir(checkout)?;
    let requested = card["diff_ref"]["repo_id"].as_str();
    let mut matching = crate::prompt::repos().into_iter().filter(|(id, entry)| {
        requested.is_none_or(|requested| requested == id)
            && common_dir(Path::new(&entry.root)).as_ref() == Some(&observed)
    });
    let (repository, _) = matching.next()?;
    matching.next().is_none().then_some(repository)
}

/// Enroll the local result producer when admission has pinned a repository and review scope.
pub(crate) fn admit(record: &mut Value, card: &Value, checkout: &Path) {
    if scope(record).is_some() {
        if let Some(repository) = repository(card, checkout) {
            record[REPOSITORY] = json!(repository);
        }
    }
}

/// Verify that an admitted review retry still has the original registered repository.
pub(crate) fn same_repository(record: &Value, card: &Value, checkout: &Path) -> bool {
    record[REPOSITORY]
        .as_str()
        .is_none_or(|original| repository(card, checkout).as_deref() == Some(original))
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
        && [model, family].iter().all(|value| {
            !value.trim().is_empty() && !matches!(*value, "unknown" | "unsure" | "unwitnessed")
        })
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
    let mut heads = unquoted_lines(answer).filter_map(|line| line.strip_prefix("HEAD:"));
    if heads.next().map(str::trim) != Some(head) || heads.next().is_some() {
        return None;
    }
    let AnswerDecision::Review(verdict) = classify_answer(record, answer)? else {
        return None;
    };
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
    let answer = redact_with_allowlist(answer, &allow_shas);
    Some(json!({
        "version":1,"run_id":run,"owner":owner,"generation":record["generation"],
        "attempt":attempts.len(),"repository":repository,"item_keys":items,
        "base":base,"head":head,"diff_digest":diff,"part":part,"witness":witness,
        "verdict":verdict.as_str(),"answer_bytes":answer.len(),
        "answer_digest":sha256(answer.as_bytes()),"answer":answer,
    }))
}

/// Hash exact bytes for storage and read-back.
pub(crate) fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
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
    let _lock = lock_for(&dir.join("checked-review.lock"), Duration::from_secs(1))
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
mod checked_answer_tests {
    use super::*;
    use crate::review_artifacts::publish;
    use pg_worker_core::run::record::Status;
    use std::fs;

    /// An exact-head seat can use only the complete answer rendered from its closed stream.
    #[test]
    fn scoped_review_publication_refuses_a_saved_tail_without_a_complete_answer() {
        let state = tempfile::tempdir().unwrap();
        let run = state.path().join("runs/run-fixture");
        fs::create_dir_all(&run).unwrap();
        let log = run.join("live.log");
        let head = "a".repeat(40);
        let answer =
            format!("HEAD: {head}\nFILES READ: src/lib.rs\nVERDICT: PASS\nTEST_GAMING: no\n");
        let result_frame = json!({"type":"result","is_error":false,"result":answer});
        let base = json!({
            "run_id":"run-fixture","role":"review","status":"completed","head_sha":head,
            "live_log":log,"chosen_leg":{"id":"fixture-claude","harness":"claude"},
            "review_binding":{"base_sha":"b".repeat(40),"head_sha":head,"diff_sha256":"c".repeat(64)},
            "stdout_tail":answer,
        });
        fs::write(run.join("record.json"), base.to_string()).unwrap();
        let mut record = RunRecord::read(state.path(), "run-fixture").unwrap();
        fs::write(&log, result_frame.to_string()).unwrap();
        publish(
            state.path(),
            &mut record,
            Status::Completed,
            &BTreeSet::new(),
        );
        assert_ne!(record.get("review_result"), Some(&json!("verdict")));

        fs::write(&log, format!("{result_frame}\n")).unwrap();
        record.set("stdout_tail", json!("diagnostic output"));
        publish(
            state.path(),
            &mut record,
            Status::Completed,
            &BTreeSet::new(),
        );
        assert_eq!(record.get("review_result"), Some(&json!("verdict")));
    }

    /// A terminal artifact binds its complete answer to the actual admitted attempt.
    #[test]
    fn checked_review_capture_requires_the_current_attempt_witness() {
        let state = tempfile::tempdir().unwrap();
        let run = state.path().join("runs/run-fixture");
        fs::create_dir_all(&run).unwrap();
        let log = run.join("live.log");
        let head = "a".repeat(40);
        let binding = json!({
            "base_sha":"b".repeat(40), "head_sha":head, "diff_sha256":"c".repeat(64),
        });
        let answer = format!(
            "{}HEAD: {head}\nVERDICT: REQUEST_CHANGES\n",
            "fixture review line.\n".repeat(2_500),
        );
        let result_frame = json!({"type":"result","is_error":false,"result":answer});
        let base = json!({
            "run_id":"run-fixture","role":"review","status":"completed","exit_code":0,
            "host":"fixture-owner","item_key":"example:ONE","head_sha":head,
            "live_log":log,"chosen_leg":{"id":"fixture-claude","harness":"claude"},
            "review_binding":binding,"completion":{"review_binding":binding},
            "checked_review_repository":"fixture-repo",
            "attempts":[
                {"status":"completed","witness_kind":"cli_reported","served_family":"anthropic",
                 "served_model":"claude-sonnet-5-5","finish_reason":"stop"},
                {"status":"completed"}
            ],
            "stdout_tail":"VERDICT: PASS"
        });
        fs::write(run.join("record.json"), base.to_string()).unwrap();
        fs::write(&log, format!("{result_frame}\n")).unwrap();
        let mut record = RunRecord::read(state.path(), "run-fixture").unwrap();
        publish(
            state.path(),
            &mut record,
            Status::Completed,
            &BTreeSet::new(),
        );
        let path = run.join("checked-review-2.json");
        assert!(!path.exists());

        let first = &base["attempts"][0];
        record.set("attempts", json!([first, first]));
        publish(
            state.path(),
            &mut record,
            Status::Completed,
            &BTreeSet::new(),
        );
        let stored = pg_spawnd::record_file::read_json(&path).unwrap();
        assert_eq!(stored["attempt"], 2);
        assert_eq!(stored["run_id"], "run-fixture");
        assert_eq!(stored["answer"], answer);
        assert_eq!(stored["verdict"], "REQUEST_CHANGES");
        assert_eq!(stored["witness"]["family"], "anthropic");
        assert!(record.get("checked_review_result").unwrap()["artifact_digest"].is_string());

        let changed = json!({"type":"result","is_error":false,"result":format!(
            "HEAD: {head}\nVERDICT: FAIL\n"
        )});
        fs::write(&log, format!("{changed}\n")).unwrap();
        publish(
            state.path(),
            &mut record,
            Status::Completed,
            &BTreeSet::new(),
        );
        assert_eq!(
            record.get("checked_review_gap"),
            Some(&json!("artifact_refused"))
        );
        assert_eq!(pg_spawnd::record_file::read_json(&path).unwrap(), stored);
    }
}
