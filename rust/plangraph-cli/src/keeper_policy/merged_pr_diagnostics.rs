//! Classify forge failures without admitting associations from a different repository.
use super::{parse, query, split_slug, valid_sha};
use crate::ci_watch::github::same_repository;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::Path,
    time::{Duration, Instant},
};

const BATCH_LIMIT: Duration = Duration::from_secs(4);

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Failure {
    Access,
    NotFound,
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
            io::ErrorKind::Other if error.to_string() == "command output too large" => {
                Self::BadAnswer
            }
            _ => Self::Access,
        }
    }

    /// Interpret the structured forge response before considering command diagnostics.
    pub(super) fn response(stdout: &[u8], stderr: &[u8]) -> Self {
        let structured = serde_json::from_slice::<Value>(stdout)
            .ok()
            .as_ref()
            .and_then(graphql_error);
        if let Some(failure @ (Self::Access | Self::NotFound | Self::Timeout)) = structured {
            return failure;
        }
        let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
        if stderr.contains("timed out") || stderr.contains("timeout") {
            return Self::Timeout;
        }
        let http_status = stderr.match_indices("http ").any(|(index, _)| {
            stderr.as_bytes()[index + 5..].get(..3).is_some_and(|code| {
                matches!(code[0], b'4' | b'5') && code.iter().all(u8::is_ascii_digit)
            })
        });
        if http_status {
            Self::Access
        } else {
            structured.unwrap_or(Self::Access)
        }
    }

    /// Stable diagnostics for tick output.
    fn name(&self) -> &'static str {
        match self {
            Self::Access | Self::NotFound => "access",
            Self::Timeout => "time_limit",
            Self::BadAnswer => "bad_answer",
            Self::Renamed(_) => "renamed",
        }
    }
}

/// Recognize repository misses, access failures and server time limits in GraphQL errors.
fn graphql_error(response: &Value) -> Option<Failure> {
    let status = &response["status"];
    let code = status.as_u64().or_else(|| status.as_str()?.parse().ok());
    if code.is_some_and(|status| (400..600).contains(&status)) {
        return Some(Failure::Access);
    }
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
            "NOT_FOUND" => return Some(Failure::NotFound),
            "FORBIDDEN"
            | "UNAUTHORIZED"
            | "RATE_LIMITED"
            | "SERVICE_UNAVAILABLE"
            | "INTERNAL"
            | "INTERNAL_SERVER_ERROR" => {
                return Some(Failure::Access);
            }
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
    if same_repository(name, slug) {
        Ok(())
    } else {
        Err(Failure::Renamed(name.into()))
    }
}

/// Resolve the name the forge reports, using the same validation as association queries.
pub(crate) fn resolve_repository(gh: &Path, slug: &str) -> Result<String, &'static str> {
    let deadline = Instant::now() + Duration::from_secs(5);
    match query(gh, slug, &[], deadline, false)
        .and_then(|response| repository_name(&response, slug))
    {
        Ok(()) => Ok(slug.to_owned()),
        Err(Failure::Renamed(name)) => Ok(name),
        Err(Failure::NotFound) => Err("not_found"),
        Err(failure) => Err(failure.name()),
    }
}

/// Confirm a redirect between two distinct names.
pub(crate) fn redirect(gh: &Path, old: &str, new: &str) -> bool {
    !same_repository(old, new)
        && resolve_repository(gh, old).is_ok_and(|name| same_repository(&name, new))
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
    let (mut answers, _, mut failures) =
        read_batches(gh, slug, "main", first, deadline, BATCH, true);
    let priority = &first[..retries.min(first.len())];
    if priority.len() > 1
        && priority.iter().all(|sha| !answers.contains_key(*sha))
        && failures
            .iter()
            .all(|failure| matches!(failure, Failure::Timeout | Failure::BadAnswer))
    {
        // Isolate an error that makes a whole retry batch unusable, even in a busy hour.
        let now = Instant::now();
        let budget = deadline.saturating_duration_since(now);
        let recovery = if rest.is_empty() { budget } else { budget / 2 };
        let recovery_end = now + recovery.min(BATCH_LIMIT);
        let (recovered, _, other) = read_batches(gh, slug, "main", priority, recovery_end, 1, true);
        answers.extend(recovered);
        failures.extend(other);
    }
    let (other_rows, _, other_failures) =
        read_batches(gh, slug, "main", rest, deadline, BATCH, true);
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
    include_head_branch: bool,
) -> (BTreeMap<String, Value>, usize, BTreeSet<Failure>) {
    let mut answers = BTreeMap::new();
    let mut requests = 0;
    let mut failures = BTreeSet::new();
    for (index, batch) in shas.chunks(size).enumerate() {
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
        let limit = if size == 1 && shas.len() > 1 {
            let remaining = deadline.saturating_duration_since(now);
            now + remaining
                .div_f64((shas.len() - index) as f64)
                .max(Duration::from_secs(1))
                .min(remaining)
                .min(BATCH_LIMIT)
        } else if size != super::QUERY_LIMIT {
            deadline.min(now + BATCH_LIMIT)
        } else {
            deadline
        };
        match query(gh, slug, &exact, limit, include_head_branch).and_then(|response| {
            repository_name(&response, slug)?;
            Ok(parse(&response, slug, branch, &exact, include_head_branch))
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

    /// Split a malformed priority batch into independently recoverable commit queries.
    #[test]
    fn telemetry_forge_recovers_single_commit_answers() {
        let temp = tempfile::tempdir().unwrap();
        let gh = temp.path().join("gh");
        pg_worker_core::executable_test_support::write_executable(
            &gh,
            r#"#!/bin/sh
body=$(cat)
case "$body" in
  *"c1: object"*) printf '{"errors":[{"message":"Something went wrong"}]}'; exit 1 ;;
  *aaaa*) sha=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa ;;
  *bbbb*) sha=bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb ;;
esac
[ -n "$sha" ] || exit 0
printf '{"data":{"repository":{"nameWithOwner":"Fixture/Repo","defaultBranchRef":{"name":"main"},"c0":{"oid":"%s","associatedPullRequests":{"totalCount":0,"pageInfo":{"hasNextPage":false},"nodes":[]}}}}}' "$sha"
"#,
        );
        let shas = [
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ];
        let (rows, failures) = telemetry_associations(
            &gh,
            "fixture/repo",
            &shas,
            2,
            Instant::now() + Duration::from_secs(10),
        );
        assert_eq!(rows.keys().map(String::as_str).collect::<Vec<_>>(), shas);
        assert_eq!(failures, BTreeSet::from(["bad_answer"]));
    }

    /// A hanging singleton leaves time to retrieve the next pending association.
    #[test]
    fn telemetry_forge_recovery_gives_each_commit_time() {
        let temp = tempfile::tempdir().unwrap();
        let gh = temp.path().join("gh");
        pg_worker_core::executable_test_support::write_executable(
            &gh,
            r#"#!/bin/sh
case "$(cat)" in
  *"c1: object"*) printf '{"errors":[{"message":"invalid batch"}]}'; exit 1 ;;
  *aaaa*) sleep 9 ;;
  *bbbb*) printf '{"data":{"repository":{"nameWithOwner":"fixture/repo","defaultBranchRef":{"name":"main"},"c0":{"oid":"bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb","associatedPullRequests":{"totalCount":0,"pageInfo":{"hasNextPage":false},"nodes":[]}}}}}' ;;
esac
"#,
        );
        let shas = [
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
        ];
        let (rows, failures) = telemetry_associations(
            &gh,
            "fixture/repo",
            &shas,
            2,
            Instant::now() + Duration::from_secs(4),
        );
        assert!(rows.contains_key(shas[1]));
        assert_eq!(failures, BTreeSet::from(["bad_answer", "time_limit"]));
    }

    /// Enforce the per-batch cap even when the surrounding tick has more time left.
    #[test]
    fn telemetry_forge_caps_each_batch_at_four_seconds() {
        let temp = tempfile::tempdir().unwrap();
        let gh = temp.path().join("gh");
        pg_worker_core::executable_test_support::write_executable(&gh, "#!/bin/sh\nsleep 9\n");
        let start = Instant::now();
        let (rows, failures) = telemetry_associations(
            &gh,
            "fixture/repo",
            &["aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"],
            0,
            start + Duration::from_secs(8),
        );
        assert!(rows.is_empty());
        assert_eq!(failures, BTreeSet::from(["time_limit"]));
        assert!(start.elapsed() < Duration::from_secs(6));
    }

    /// Transport refusals avoid retry amplification and oversized answers are diagnosed as data failures.
    #[test]
    fn telemetry_forge_diagnoses_transport_and_output_failures() {
        for stderr in [b"HTTP 429".as_slice(), b"EOF", b"HTTP 503"] {
            assert_eq!(Failure::response(b"", stderr), Failure::Access);
        }
        assert_eq!(
            Failure::response(
                br#"{"errors":[{"message":"upstream refused"}]}"#,
                b"HTTP 503"
            ),
            Failure::Access
        );
        assert_eq!(
            Failure::command(io::Error::other("command output too large")),
            Failure::BadAnswer
        );
    }
}
