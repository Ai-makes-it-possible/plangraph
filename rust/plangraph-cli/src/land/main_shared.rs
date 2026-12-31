//! One stored answer of main's state for the timed readers (the land queue tick and ci-watch): an
//! answer is reused only for the exact tip it was read on and only while it is younger than
//! `SHARE_SECS`; an unreadable state is never stored.
use super::main_state::{Answer, State};
use serde::{Deserialize, Serialize};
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

/// Read main's state through the stored answer: `tip` is the live tip (`None` when unreadable, which
/// never reuses), `read` makes a fresh answer.
pub(crate) fn through(
    repo: &str,
    branch: &str,
    tip: Option<&str>,
    now: i64,
    read: impl FnOnce() -> Answer,
) -> Answer {
    let Some(dir) = crate::ci_watch::github_budget::dir() else {
        return read();
    };
    if let Some(answer) = tip.and_then(|tip| reuse(&dir, repo, branch, tip, now)) {
        return answer;
    }
    let answer = read();
    save(&dir, repo, branch, &answer, now);
    answer
}

#[cfg(test)]
#[path = "main_shared_tests.rs"]
mod tests;
