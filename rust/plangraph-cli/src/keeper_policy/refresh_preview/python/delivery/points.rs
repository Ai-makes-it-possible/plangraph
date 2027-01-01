//! Hold a landing back from a delivery while its proof file leaves a done point unproved.
//!
//! The facts of a landing are read from Git once, where Git may be read: warming for a frozen
//! scan, and the first call of the hook outside the write transaction otherwise. They are kept
//! per landing and item and judged against the item's current done text. The call that runs
//! inside the write transaction reads only what was kept and never opens Git.
use super::{Object, Python, Result};
use crate::keeper_policy::refresh_preview::observations::timeout;
use pg_worker_core::done_proofs::{self, Facts};
use serde_json::Value;
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) const FACTS: &str = "_native_done_facts";
const SECONDS: f64 = 10.0;
/// The refusal of a landing whose facts are not known yet; the close is retried.
pub(super) const UNAVAILABLE: &str = "done_points_unavailable";

/// The sha that names a landing commit.
pub(super) fn landing_sha(commit: &Value) -> Option<&str> {
    commit["merge"]["sha"]
        .as_str()
        .or_else(|| commit["sha"].as_str())
}

/// Read one landing's facts for `key`; `None` when the base of the landing never adopted the rule.
pub(super) fn read(repo: &Path, sha: &str, key: &str, until: Instant) -> Result<Option<Facts>> {
    if !done_proofs::adopted(repo, &format!("{sha}^1"), until)? {
        return Ok(None);
    }
    Ok(Some(done_proofs::read(repo, sha, key, until)?))
}

/// The kept facts of a landing: outer `None` when nothing was kept, inner `None` when the rule is off.
fn kept(py: &Python, cache: &Object<'_>, sha: &str, key: &str) -> Result<Option<Option<Facts>>> {
    let row = cache.method("get", &[&py.text(sha)?])?;
    let row: Option<serde_json::Map<String, Value>> = row.decode_json()?;
    let Some(value) = row.and_then(|row| row.get(key).cloned()) else {
        return Ok(None);
    };
    Ok(Some(
        serde_json::from_value(value).map_err(|error| error.to_string())?,
    ))
}

fn keep(
    py: &Python,
    cache: &Object<'_>,
    sha: &str,
    key: &str,
    facts: &Option<Facts>,
) -> Result<()> {
    let row = cache.method("get", &[&py.text(sha)?])?;
    let mut row: serde_json::Map<String, Value> =
        row.decode_json::<Option<_>>()?.unwrap_or_default();
    row.insert(
        key.to_owned(),
        serde_json::to_value(facts).map_err(|error| error.to_string())?,
    );
    cache.method("__setitem__", &[&py.text(sha)?, &py.json(&row)?])?;
    Ok(())
}

/// Read and keep the facts of every landing and key that is not kept yet.
pub(super) fn warm<'py>(
    py: &'py Python,
    cache: &Object<'py>,
    repo: &Path,
    landings: &[(String, String)],
) -> Result<()> {
    let until = Instant::now() + Duration::from_secs_f64(timeout(py, SECONDS)?.max(0.0));
    for (sha, key) in landings {
        if kept(py, cache, sha, key)?.is_some() {
            continue;
        }
        // An unreadable landing stays unkept and unavailable; a later pass reads it again.
        if let Ok(facts) = py.native(|| read(repo, sha, key, until)) {
            keep(py, cache, sha, key, &facts)?;
        }
    }
    Ok(())
}

/// The landings of `key` whose proof file covers every done point, or why there is none.
///
/// `commits` run newest first. The newest landing always sets the live-evidence cutoff, so one
/// that leaves a point unproved refuses the whole delivery, whatever older landings prove.
///
/// With `repo` set, a landing without kept facts is read now. Without it, none is read and such a
/// landing makes the answer unavailable.
pub(super) fn complete<'py>(
    py: &'py Python,
    cache: &Object<'py>,
    repo: Option<&Path>,
    commits: &[Value],
    key: &str,
    done: &[String],
) -> Result<std::result::Result<Vec<Value>, String>> {
    let mut unproved = Vec::new();
    let mut whole = Vec::new();
    let mut newest_unproved = false;
    for (place, commit) in commits.iter().enumerate() {
        let Some(sha) = landing_sha(commit) else {
            return Ok(Err(UNAVAILABLE.into()));
        };
        if kept(py, cache, sha, key)?.is_none() {
            if let Some(repo) = repo {
                warm(py, cache, repo, &[(sha.to_owned(), key.to_owned())])?;
            }
        }
        let Some(facts) = kept(py, cache, sha, key)? else {
            return Ok(Err(UNAVAILABLE.into()));
        };
        let missing = facts.map_or_else(Vec::new, |facts| facts.unproved(done));
        if missing.is_empty() {
            whole.push(commit.clone());
        } else if place == 0 {
            newest_unproved = true;
        }
        for point in missing {
            if !unproved.contains(&point) {
                unproved.push(point);
            }
        }
    }
    if whole.is_empty() || newest_unproved {
        return Ok(Err(format!(
            "done_points_unproved: {}",
            unproved.join("; ")
        )));
    }
    Ok(Ok(whole))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    use serde_json::json;

    /// The call inside the write transaction has no repository: it answers from kept facts only.
    #[test]
    fn a_call_without_a_repository_reads_only_the_kept_facts() {
        let Some(py) = interpreter_for(
            module_path!(),
            "a_call_without_a_repository_reads_only_the_kept_facts",
        ) else {
            return;
        };
        let cache = py.dict().unwrap();
        let commits = vec![json!({"merge":{"sha":"a".repeat(40)}})];
        let done = vec!["the point holds".to_owned()];
        let answer = complete(&py, &cache, None, &commits, "demo:X", &done).unwrap();
        assert_eq!(answer, Err(UNAVAILABLE.to_owned()));

        // A landing kept as "rule off" answers without any Git.
        keep(&py, &cache, &"a".repeat(40), "demo:X", &None).unwrap();
        let answer = complete(&py, &cache, None, &commits, "demo:X", &done).unwrap();
        assert_eq!(answer, Ok(commits));
    }
}
