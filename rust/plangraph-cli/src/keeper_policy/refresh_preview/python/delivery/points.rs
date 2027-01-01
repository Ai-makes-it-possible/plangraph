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

/// The place of a landing on the default line: the number of first-parent commits up to it, so a
/// later landing has a larger one. Read with the facts, where Git may be read.
fn depth(repo: &Path, sha: &str) -> Option<u64> {
    pg_worker_core::git::git(repo, &["rev-list", "--count", "--first-parent", sha])
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn depth_key(key: &str) -> String {
    format!("{key}#depth")
}

fn kept_depth(py: &Python, cache: &Object<'_>, sha: &str, key: &str) -> Result<Option<u64>> {
    let row = cache.method("get", &[&py.text(sha)?])?;
    let row: Option<serde_json::Map<String, Value>> = row.decode_json()?;
    Ok(row.and_then(|row| row.get(&depth_key(key))?.as_u64()))
}

fn keep(
    py: &Python,
    cache: &Object<'_>,
    sha: &str,
    key: &str,
    (facts, depth): (&Option<Facts>, Option<u64>),
) -> Result<()> {
    let row = cache.method("get", &[&py.text(sha)?])?;
    let mut row: serde_json::Map<String, Value> =
        row.decode_json::<Option<_>>()?.unwrap_or_default();
    if let Some(depth) = depth {
        row.insert(depth_key(key), Value::from(depth));
    }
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
            keep(py, cache, sha, key, (&facts, depth(repo, sha)))?;
        }
    }
    Ok(())
}

/// The landings of `key` whose proof file covers every done point, or why there is none.
///
/// The newest landing is the one furthest along the default line, whatever the order of `commits`
/// (both Keeper lookups order commits before attaching their merges). It always sets the
/// live-evidence cutoff, so one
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
    // The landing furthest along the default line, and whether it leaves a point unproved.
    let mut newest: Option<(u64, bool)> = None;
    for commit in commits {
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
        let Some(landed) = kept_depth(py, cache, sha, key)? else {
            return Ok(Err(UNAVAILABLE.into()));
        };
        if newest.is_none_or(|(deepest, _)| landed > deepest) {
            newest = Some((landed, !missing.is_empty()));
        }
        if missing.is_empty() {
            whole.push(commit.clone());
        }
        for point in missing {
            if !unproved.contains(&point) {
                unproved.push(point);
            }
        }
    }
    if whole.is_empty() || newest.is_some_and(|(_, unproved)| unproved) {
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
        keep(&py, &cache, &"a".repeat(40), "demo:X", (&None, Some(1))).unwrap();
        let answer = complete(&py, &cache, None, &commits, "demo:X", &done).unwrap();
        assert_eq!(answer, Ok(commits));
    }

    /// The newest landing is the one furthest along the default line, not the first listed.
    #[test]
    fn the_newest_landing_sets_the_cutoff_in_either_listing_order() {
        let Some(py) = interpreter_for(
            module_path!(),
            "the_newest_landing_sets_the_cutoff_in_either_listing_order",
        ) else {
            return;
        };
        let (older, newer) = ("a".repeat(40), "b".repeat(40));
        let done = vec!["the point holds".to_owned()];
        let absent: Option<Facts> =
            serde_json::from_value(json!({"key": "demo:X", "content": "Absent"})).unwrap();
        let rule_off: Option<Facts> = None;
        for listing in [[&older, &newer], [&newer, &older]] {
            let cache = py.dict().unwrap();
            // The older landing proves everything (rule off); the newer one proves nothing.
            keep(&py, &cache, &older, "demo:X", (&rule_off, Some(5))).unwrap();
            keep(&py, &cache, &newer, "demo:X", (&absent, Some(9))).unwrap();
            let commits: Vec<Value> = listing
                .iter()
                .map(|sha| json!({"merge": {"sha": sha}}))
                .collect();
            let answer = complete(&py, &cache, None, &commits, "demo:X", &done).unwrap();
            assert!(
                answer
                    .as_ref()
                    .is_err_and(|reason| reason.starts_with("done_points_unproved")),
                "{answer:?}"
            );
        }
    }
}
