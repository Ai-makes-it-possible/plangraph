//! One stored answer of main's state for the timed readers (the land queue tick and ci-watch): an
//! answer is reused only for the exact tip it was read on and only while it is younger than
//! `SHARE_SECS`; an unreadable state is never stored.
use super::main_state::{Answer, State};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Shorter than the interval of the quickest timed reader.
pub(crate) const SHARE_SECS: i64 = 45;

#[derive(Serialize, Deserialize)]
struct Stored {
    saved: i64,
    answer: Answer,
}

fn file(dir: &Path, repo: &str, branch: &str) -> PathBuf {
    dir.join(format!(
        "main-answer-{}-{branch}.json",
        repo.replace('/', "_")
    ))
}

/// The stored answer for `tip` when it is young enough.
pub(crate) fn reuse(dir: &Path, repo: &str, branch: &str, tip: &str, now: i64) -> Option<Answer> {
    let stored: Stored =
        serde_json::from_slice(&std::fs::read(file(dir, repo, branch)).ok()?).ok()?;
    let age = now - stored.saved;
    ((0..SHARE_SECS).contains(&age)
        && stored.answer.tip == tip
        && !matches!(stored.answer.state, State::StateUnknown { .. }))
    .then_some(stored.answer)
}

pub(crate) fn save(dir: &Path, repo: &str, branch: &str, answer: &Answer, now: i64) {
    if matches!(answer.state, State::StateUnknown { .. }) || std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let stored = Stored {
        saved: now,
        answer: answer.clone(),
    };
    if let Ok(bytes) = serde_json::to_vec(&stored) {
        let _ = crate::atomic::write(&file(dir, repo, branch), &bytes);
    }
}

/// Whether the current run listing of the tip still says what the stored answer was judged on: every
/// stored run is there with the same newest attempt and status, and no other run that is not a pull
/// request run has appeared (a rerun or a new run makes the stored answer stale).
pub(crate) fn still_current(answer: &Answer, rows: &[Value]) -> bool {
    let newest = |run: &super::main_state::Run| {
        run.attempts
            .iter()
            .max_by_key(|attempt| attempt.number)
            .map(|attempt| (attempt.number, attempt.status.clone()))
    };
    let stored_ok = answer.runs.iter().all(|run| {
        rows.iter().any(|row| {
            row["id"].as_u64() == Some(run.id)
                && Some((
                    row["run_attempt"].as_u64().unwrap_or(1) as u32,
                    row["status"].as_str().unwrap_or("").to_owned(),
                )) == newest(run)
        })
    });
    let none_new = rows.iter().all(|row| {
        let known = answer
            .runs
            .iter()
            .any(|run| Some(run.id) == row["id"].as_u64());
        known
            || row["head_sha"] != answer.tip.as_str()
            || matches!(
                row["event"].as_str(),
                Some("pull_request" | "pull_request_target")
            )
    });
    stored_ok && none_new
}

/// The run listing of `tip`, read fresh (a conditional request that GitHub does not count when unchanged).
pub(crate) fn listing(repo: &str, tip: &str) -> Option<Vec<Value>> {
    use crate::ci_watch::github::{Gh, Github};
    Gh { repo: repo.into() }
        .page(
            &format!("{}?head_sha={tip}&per_page=100", super::main_gh::WORKFLOW),
            Some("workflow_runs"),
        )
        .ok()
}

/// Read main's state through the stored answer: `tip` is the live tip (`None` when unreadable, which
/// never reuses), `rows` reads the current run listing once a stored answer for that tip exists, and
/// `read` makes a fresh answer. The age counts from the moment of the decision, not the caller's start.
pub(crate) fn through(
    repo: &str,
    branch: &str,
    tip: Option<&str>,
    rows: impl FnOnce() -> Option<Vec<Value>>,
    read: impl FnOnce() -> Answer,
) -> Answer {
    let Some(dir) = crate::ci_watch::github_budget::dir() else {
        return read();
    };
    let now = chrono::Utc::now().timestamp();
    if let Some(answer) = tip.and_then(|tip| reuse(&dir, repo, branch, tip, now)) {
        if rows().is_some_and(|rows| still_current(&answer, &rows)) {
            return answer;
        }
    }
    let answer = read();
    save(&dir, repo, branch, &answer, chrono::Utc::now().timestamp());
    answer
}

#[cfg(test)]
#[path = "main_shared_tests.rs"]
mod tests;
