//! Classify forge failures without admitting associations from a different repository.
use super::{parse, query, split_slug, valid_sha};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Failure {
    Access,
    Timeout,
    BadAnswer,
    Renamed(String),
}

impl Failure {
    /// Classify transport errors separately from invalid answers.
    pub(super) fn command(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::TimedOut => Self::Timeout,
            io::ErrorKind::InvalidData => Self::BadAnswer,
            _ => Self::Access,
        }
    }

    /// Interpret the structured forge response before considering command diagnostics.
    pub(super) fn response(stdout: &[u8], stderr: &[u8]) -> Self {
        if let Ok(value) = serde_json::from_slice::<Value>(stdout) {
            if let Some(failure) = graphql_error(&value) {
                return failure;
            }
        }
        let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
        if [
            "http 401",
            "http 403",
            "http 404",
            "gh auth",
            "authentication",
        ]
        .iter()
        .any(|reason| stderr.contains(reason))
        {
            Self::Access
        } else if stderr.contains("timed out") || stderr.contains("timeout") {
            Self::Timeout
        } else {
            Self::BadAnswer
        }
    }

    /// Stable diagnostics for tick output.
    fn name(&self) -> &'static str {
        match self {
            Self::Access => "access",
            Self::Timeout => "time_limit",
            Self::BadAnswer => "bad_answer",
            Self::Renamed(_) => "renamed",
        }
    }
}

/// Recognize access and server time limits in GraphQL errors.
fn graphql_error(response: &Value) -> Option<Failure> {
    let errors = response.get("errors")?;
    if errors.as_array().is_some_and(Vec::is_empty) {
        return None;
    }
    let kinds = errors.as_array().into_iter().flatten().filter_map(|error| {
        error["type"]
            .as_str()
            .or_else(|| error["extensions"]["type"].as_str())
    });
    for kind in kinds {
        match kind {
            "FORBIDDEN" | "NOT_FOUND" | "UNAUTHORIZED" => return Some(Failure::Access),
            "TIMEOUT" | "SERVICE_TIMEOUT" => return Some(Failure::Timeout),
            _ => {}
        }
    }
    Some(Failure::BadAnswer)
}

/// Require the exact requested repository and return a validated redirect as evidence only.
pub(super) fn repository_name(response: &Value, slug: &str) -> Result<(), Failure> {
    if let Some(error) = graphql_error(response) {
        return Err(error);
    }
    let repo = &response["data"]["repository"];
    if repo.is_null() && response["data"].get("repository").is_some() {
        return Err(Failure::Access);
    }
    let name = repo["nameWithOwner"]
        .as_str()
        .filter(|name| split_slug(name).is_some())
        .ok_or(Failure::BadAnswer)?;
    if name == slug {
        Ok(())
    } else {
        Err(Failure::Renamed(name.into()))
    }
}

/// Confirm a redirect using the same repository identity field as the associations query.
pub(crate) fn redirect(gh: &Path, old: &str, new: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    query(gh, old, &[], deadline)
        .is_ok_and(|response| repository_name(&response, old) == Err(Failure::Renamed(new.into())))
}

/// Reserve a bounded share per batch so a slow batch leaves time for its neighbors.
pub(crate) fn telemetry_associations(
    gh: &Path,
    slug: &str,
    shas: &[&str],
    retries: usize,
    deadline: Instant,
) -> (BTreeMap<String, Value>, BTreeSet<&'static str>) {
    const BATCH: usize = 25;
    let (first, rest) = shas.split_at(shas.len().min(BATCH));
    let (mut answers, _, mut failures) = read_batches(gh, slug, "main", first, deadline, BATCH);
    let priority = &first[..retries.min(first.len())];
    if priority.len() > 1
        && priority.iter().all(|sha| !answers.contains_key(*sha))
        && failures
            .iter()
            .all(|failure| matches!(failure, Failure::Timeout | Failure::BadAnswer))
    {
        // Isolate an error that makes a whole retry batch unusable, even in a busy hour.
        let (recovered, _, other) = read_batches(gh, slug, "main", priority, deadline, 1);
        answers.extend(recovered);
        failures.extend(other);
    }
    let (other_rows, _, other_failures) = read_batches(gh, slug, "main", rest, deadline, BATCH);
    answers.extend(other_rows);
    failures.extend(other_failures);
    (answers, failures.iter().map(Failure::name).collect())
}

/// Collect strict associations and distinguish unavailable or incomplete batches.
pub(super) fn read_batches(
    gh: &Path,
    slug: &str,
    branch: &str,
    shas: &[&str],
    deadline: Instant,
    size: usize,
) -> (BTreeMap<String, Value>, usize, BTreeSet<Failure>) {
    let mut answers = BTreeMap::new();
    let mut requests = 0;
    let mut failures = BTreeSet::new();
    for batch in shas.chunks(size) {
        let now = Instant::now();
        if now >= deadline {
            failures.insert(Failure::Timeout);
            break;
        }
        let mut exact: Vec<_> = batch.iter().copied().filter(|sha| valid_sha(sha)).collect();
        exact.sort_unstable();
        if exact.is_empty() {
            continue;
        }
        requests += 1;
        let limit = if size != super::QUERY_LIMIT {
            deadline.min(now + Duration::from_secs(4))
        } else {
            deadline
        };
        match query(gh, slug, &exact, limit).and_then(|response| {
            repository_name(&response, slug)?;
            Ok(parse(&response, slug, branch, &exact))
        }) {
            Ok(rows) => {
                if rows.len() < exact.len() {
                    failures.insert(Failure::BadAnswer);
                }
                answers.extend(rows);
            }
            Err(failure) => {
                failures.insert(failure);
            }
        }
    }
    (answers, requests, failures)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A nonresponding forge stays inside the lookup deadline and is reported as a time limit.
    #[test]
    fn telemetry_forge_timeout_stops_the_child() {
        let temp = tempfile::tempdir().unwrap();
        let gh = temp.path().join("gh");
        pg_worker_core::executable_test_support::write_executable(&gh, "#!/bin/sh\nsleep 10\n");
        let start = Instant::now();
        let (rows, failures) = telemetry_associations(
            &gh,
            "fixture/repo",
            &["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
            0,
            start + Duration::from_millis(250),
        );
        assert!(rows.is_empty());
        assert_eq!(failures, BTreeSet::from(["time_limit"]));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    /// Access refusal and malformed output cannot be mistaken for a verified repository.
    #[test]
    fn telemetry_forge_distinguishes_access_and_bad_answers() {
        for (answer, failure) in [
            (
                serde_json::json!({"data":{"repository":null}}),
                Failure::Access,
            ),
            (
                serde_json::json!({"data":{"repository":{"nameWithOwner":"wrong"}}}),
                Failure::BadAnswer,
            ),
        ] {
            assert_eq!(repository_name(&answer, "fixture/repo"), Err(failure));
        }
    }
}
