//! Run attempts: every attempt is read with all its jobs or left out whole.
use std::collections::BTreeSet;
use std::io::Read;

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;

use super::{
    maybe, number, numbered, stamp, text, Attempt, Failure, Job, Scope, Source, TESTS_WORKFLOW,
};

/// The selector outputs a run attempt published, `None` when it published none.
fn selector(source: &mut dyn Source, run: i64, attempt: i32) -> Result<Option<String>, String> {
    let endpoint = format!("actions/runs/{run}/artifacts?per_page=100");
    let artifacts = numbered(source, &endpoint, Some("artifacts"), |_| false)?;
    let wanted = format!("ci-select-attempt-{attempt}");
    let Some(artifact) = artifacts
        .iter()
        .find(|row| row["name"] == wanted.as_str() && row["expired"] != true)
    else {
        return Ok(None);
    };
    let id = artifact["id"].as_u64().ok_or("missing artifact id")?;
    Ok(read_selection(source.archive(id)?))
}

/// The JSON object in `selection.json` of the archive; anything else is unknown.
fn read_selection(archive: Vec<u8>) -> Option<String> {
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(archive)).ok()?;
    let file = archive.by_name("selection.json").ok()?;
    let mut body = String::new();
    file.take(1 << 16).read_to_string(&mut body).ok()?;
    let value: Value = serde_json::from_str(&body).ok()?;
    value.is_object().then(|| value.to_string())
}

fn job(row: &Value) -> Result<Job, String> {
    Ok(Job {
        id: number(row, "id")?,
        name: text(row, "name")?,
        status: text(row, "status")?,
        conclusion: maybe(row, "conclusion"),
        started_at: maybe(row, "started_at"),
        completed_at: maybe(row, "completed_at"),
    })
}

/// One attempt with all its jobs, or nothing.
fn attempt(source: &mut dyn Source, run: i64, number_of: i32) -> Result<Attempt, String> {
    let (id, ordinal) = (run.unsigned_abs(), u64::from(number_of.unsigned_abs()));
    let row = source.page(&pg_github_read::attempt(id, ordinal))?;
    let jobs = numbered(
        source,
        &pg_github_read::attempt_jobs(id, ordinal),
        Some("jobs"),
        |_| false,
    )?;
    let workflow = text(&row, "path")?;
    let status = text(&row, "status")?;
    let published = status == "completed" && workflow == TESTS_WORKFLOW;
    Ok(Attempt {
        run_id: run,
        attempt: number_of,
        event: text(&row, "event")?,
        head_sha: text(&row, "head_sha")?,
        head_branch: maybe(&row, "head_branch").unwrap_or_default(),
        conclusion: maybe(&row, "conclusion"),
        created_at: text(&row, "created_at")?,
        started_at: maybe(&row, "run_started_at"),
        updated_at: text(&row, "updated_at")?,
        selector: if published {
            selector(source, run, number_of)?
        } else {
            None
        },
        jobs: jobs.iter().map(job).collect::<Result<_, _>>()?,
        workflow,
        status,
    })
}

/// What the store already knows about attempts.
#[derive(Debug, Default)]
pub struct Known {
    /// Completed attempts, never read again.
    pub done: BTreeSet<(i64, i32)>,
    /// Stored attempts that had not completed, and ones that could not be read.
    pub open: BTreeSet<(i64, i32)>,
}

/// GitHub answers at most this many rows of a filtered run listing.
const LISTED: u64 = 1000;

fn window(from: &str, to: &str) -> Result<(DateTime<Utc>, DateTime<Utc>), String> {
    let at = |text: &str| {
        DateTime::parse_from_rfc3339(text)
            .map(|time| time.with_timezone(&Utc))
            .map_err(|_| "unreadable window".to_string())
    };
    Ok((at(from)?, at(to)?))
}

/// The runs created in the window, halving it until GitHub answers all of it.
fn listing(
    source: &mut dyn Source,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> Result<Vec<Value>, String> {
    let range = format!("{}..{}", stamp(from), stamp(to));
    let endpoint = format!("actions/runs?per_page=100&created={range}");
    let first = source.page(&format!("{endpoint}&page=1"))?;
    if first["total_count"].as_u64().ok_or("missing gh total")? <= LISTED {
        return numbered(source, &endpoint, Some("workflow_runs"), |_| false);
    }
    let half = (to - from) / 2;
    if half < Duration::seconds(1) {
        return Err("more runs than GitHub lists".into());
    }
    let mut rows = listing(source, from, from + half)?;
    rows.extend(listing(source, from + half, to)?);
    Ok(rows)
}

/// Every unseen attempt of the runs created since the stamp, and every open one.
pub fn runs(source: &mut dyn Source, since: &str, now: &str, known: &Known) -> Scope<Attempt> {
    let listed = match window(since, now).and_then(|(from, to)| listing(source, from, to)) {
        Ok(listed) => listed,
        Err(reason) => return Scope::unread("runs", reason),
    };
    let mut wanted = known.open.clone();
    let mut watermark = None;
    for row in &listed {
        let (Some(id), Some(latest), Some(created)) = (
            row["id"].as_i64(),
            row["run_attempt"].as_i64(),
            row["created_at"].as_str(),
        ) else {
            return Scope::unread("runs", "unreadable run listing".into());
        };
        watermark = watermark.max(Some(created.to_string()));
        for number_of in 1..=i32::try_from(latest).unwrap_or(0) {
            if !known.done.contains(&(id, number_of)) {
                wanted.insert((id, number_of));
            }
        }
    }
    let (mut rows, mut failures) = (Vec::new(), Vec::new());
    for (run, number_of) in wanted {
        match attempt(source, run, number_of) {
            Ok(found) => rows.push(found),
            Err(reason) => failures.push(Failure {
                scope: format!("{run}/{number_of}"),
                reason,
            }),
        }
    }
    Scope {
        watermark: watermark.filter(|_| failures.is_empty()),
        rows,
        failures,
    }
}
