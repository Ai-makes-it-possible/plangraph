//! GitHub pull requests, workflow run attempts, main ref updates and main commits into the
//! `telemetry` schema. Collection turns GitHub's answers into facts; `persist` stores them.
//! A listing that cannot be read is a gap, and its cursor stays where it was.
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use serde_json::Value;

pub mod cli;
pub mod daily;
pub mod persist;
mod runs;

pub use runs::{runs, Known};

/// The tables and the views, with `schema` as the validated quoted name.
pub fn schema_sql(schema: &str) -> String {
    [
        include_str!("github_ingest/schema.sql"),
        include_str!("github_ingest/views.sql"),
    ]
    .concat()
    .replace("{schema}", schema)
}

/// The workflow whose runs carry a selector artifact.
pub const TESTS_WORKFLOW: &str = ".github/workflows/tests.yml";
/// A listing that needs more pages than this is incomplete, not truncated.
const MAX_PAGES: u64 = 100;
const PAGE: usize = 100;

/// Where the answers come from. Every method reads one repository.
pub trait Source {
    /// One endpoint's answer: an object, or one page of a listing.
    fn page(&mut self, endpoint: &str) -> Result<Value, String>;
    /// Every page of a listing that only offers cursor pagination.
    fn all(&mut self, endpoint: &str) -> Result<Vec<Value>, String>;
    /// The zip archive of one artifact.
    fn archive(&mut self, artifact: u64) -> Result<Vec<u8>, String>;
}

/// The `gh` program as a source.
pub struct GhSource {
    pub repo: String,
}

impl Source for GhSource {
    fn page(&mut self, endpoint: &str) -> Result<Value, String> {
        pg_github_read::value(&mut pg_github_read::gh, &self.repo, endpoint)
    }
    fn all(&mut self, endpoint: &str) -> Result<Vec<Value>, String> {
        pg_github_read::pages(&mut pg_github_read::gh, &self.repo, endpoint, None)
    }
    fn archive(&mut self, artifact: u64) -> Result<Vec<u8>, String> {
        let endpoint = format!("actions/artifacts/{artifact}/zip");
        let path = pg_github_read::path(&self.repo, &endpoint);
        pg_github_read::gh_bytes(&["api", &path])
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Pull {
    pub number: i64,
    pub state: String,
    pub draft: bool,
    pub base_ref: String,
    pub head_ref: String,
    pub head_sha: String,
    pub merge_sha: Option<String>,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
    pub merged_at: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Job {
    pub id: i64,
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Attempt {
    pub run_id: i64,
    pub attempt: i32,
    pub workflow: String,
    pub event: String,
    pub head_sha: String,
    pub head_branch: String,
    pub status: String,
    pub conclusion: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub updated_at: String,
    /// The selector's published outputs; `None` is unknown.
    pub selector: Option<String>,
    pub jobs: Vec<Job>,
}

#[derive(Debug, Default, PartialEq)]
pub struct RefUpdate {
    pub id: i64,
    pub name: String,
    pub before: String,
    pub after: String,
    pub at: String,
    pub kind: String,
}

#[derive(Debug, Default, PartialEq)]
pub struct Commit {
    pub sha: String,
    pub committed_at: String,
    pub plan_items: Vec<String>,
}

/// A part of a source that could not be read.
#[derive(Debug, PartialEq)]
pub struct Failure {
    pub scope: String,
    pub reason: String,
}

/// What one source yielded: complete records, the new high-water mark and what failed.
#[derive(Debug)]
pub struct Scope<T> {
    pub rows: Vec<T>,
    /// `None` leaves the cursor where it is.
    pub watermark: Option<String>,
    pub failures: Vec<Failure>,
}

impl<T> Scope<T> {
    fn unread(scope: &str, reason: String) -> Scope<T> {
        Scope {
            rows: Vec::new(),
            watermark: None,
            failures: vec![Failure {
                scope: scope.into(),
                reason,
            }],
        }
    }

    fn complete(rows: Vec<T>, stamp: impl Fn(&T) -> &str) -> Scope<T> {
        Scope {
            watermark: rows.iter().map(|row| stamp(row).to_string()).max(),
            rows,
            failures: Vec::new(),
        }
    }
}

/// The stamp GitHub's filters and the cursors use.
pub fn stamp(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// Where a refresh starts: the cursor less its overlap, or a lookback when there is none.
pub fn since(
    cursor: Option<&str>,
    now: DateTime<Utc>,
    overlap: Duration,
    lookback: Duration,
) -> String {
    let mark = cursor.and_then(|text| DateTime::parse_from_rfc3339(text).ok());
    stamp(mark.map_or(now - lookback, |mark| mark.with_timezone(&Utc) - overlap))
}

fn text(row: &Value, field: &str) -> Result<String, String> {
    row[field]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("missing {field}"))
}

fn number(row: &Value, field: &str) -> Result<i64, String> {
    row[field]
        .as_i64()
        .ok_or_else(|| format!("missing {field}"))
}

fn maybe(row: &Value, field: &str) -> Option<String> {
    row[field].as_str().map(str::to_owned)
}

/// Every row of a numbered listing until a short page, or until `done` says the rest is old.
fn numbered(
    source: &mut dyn Source,
    endpoint: &str,
    field: Option<&str>,
    done: impl Fn(&[Value]) -> bool,
) -> Result<Vec<Value>, String> {
    let mut rows = Vec::new();
    for page in 1..=MAX_PAGES {
        let answer = source.page(&format!("{endpoint}&page={page}"))?;
        let found = field
            .map_or(&answer, |name| &answer[name])
            .as_array()
            .ok_or("missing gh rows")?;
        rows.extend(found.iter().cloned());
        if found.len() < PAGE || done(found) {
            let total = field.and_then(|_| answer["total_count"].as_u64());
            if !done(found) && total.is_some_and(|total| (rows.len() as u64) < total) {
                return Err("incomplete gh listing".into());
            }
            return Ok(rows);
        }
    }
    Err("page bound reached before the listing ended".into())
}

fn pull(row: &Value) -> Result<Pull, String> {
    Ok(Pull {
        number: number(row, "number")?,
        state: text(row, "state")?,
        draft: row["draft"] == true,
        base_ref: text(&row["base"], "ref")?,
        head_ref: text(&row["head"], "ref")?,
        head_sha: text(&row["head"], "sha")?,
        merge_sha: maybe(row, "merge_commit_sha"),
        created_at: text(row, "created_at")?,
        updated_at: text(row, "updated_at")?,
        closed_at: maybe(row, "closed_at"),
        merged_at: maybe(row, "merged_at"),
    })
}

/// Pull requests updated since the stamp, newest first until an older one.
pub fn pulls(source: &mut dyn Source, since: &str) -> Scope<Pull> {
    let old = |row: &Value| row["updated_at"].as_str().is_some_and(|at| at < since);
    let endpoint = "pulls?state=all&sort=updated&direction=desc&per_page=100";
    let rows =
        numbered(source, endpoint, None, |page| page.last().is_some_and(old)).and_then(|rows| {
            rows.iter()
                .filter(|row| !old(row))
                .map(pull)
                .collect::<Result<Vec<_>, _>>()
        });
    match rows {
        Ok(rows) => Scope::complete(rows, |row| &row.updated_at),
        Err(reason) => Scope::unread("pulls", reason),
    }
}

fn ref_update(row: &Value) -> Result<RefUpdate, String> {
    Ok(RefUpdate {
        id: number(row, "id")?,
        name: text(row, "ref")?,
        before: text(row, "before")?,
        after: text(row, "after")?,
        at: text(row, "timestamp")?,
        kind: text(row, "activity_type")?,
    })
}

/// Updates of main GitHub recorded since the stamp.
pub fn refs(source: &mut dyn Source, since: &str) -> Scope<RefUpdate> {
    let endpoint = "activity?ref=refs/heads/main&time_period=month&per_page=100";
    let rows = source
        .all(endpoint)
        .and_then(|rows| rows.iter().map(ref_update).collect::<Result<Vec<_>, _>>());
    match rows {
        Ok(mut rows) => {
            rows.retain(|row| row.at.as_str() >= since);
            Scope::complete(rows, |row| &row.at)
        }
        Err(reason) => Scope::unread("refs", reason),
    }
}

fn commit(row: &Value) -> Result<Commit, String> {
    let message = text(&row["commit"], "message")?;
    Ok(Commit {
        sha: text(row, "sha")?,
        committed_at: text(&row["commit"]["committer"], "date")?,
        plan_items: message
            .lines()
            .filter_map(|line| line.strip_prefix("Plan-Item:"))
            .map(|key| key.trim().to_string())
            .filter(|key| !key.is_empty())
            .collect(),
    })
}

/// Commits of main since the stamp, with their `Plan-Item` trailers.
pub fn commits(source: &mut dyn Source, since: &str) -> Scope<Commit> {
    let endpoint = format!("commits?sha=main&since={since}&per_page=100");
    let rows = numbered(source, &endpoint, None, |_| false)
        .and_then(|rows| rows.iter().map(commit).collect::<Result<Vec<_>, _>>());
    match rows {
        Ok(rows) => Scope::complete(rows, |row| &row.committed_at),
        Err(reason) => Scope::unread("commits", reason),
    }
}
