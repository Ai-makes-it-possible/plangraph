use super::{Context, Observation};
use crate::ci_watch::{github, open_heads};
use crate::feeder::{SlowKeeper, Transport};
use crate::oversight::{
    finding::{one_line, Severity, Signal},
    inbox::{entries, read_json},
};
use chrono::DateTime;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
    sync::{mpsc, LazyLock},
    time::{Duration, Instant},
};

pub(in crate::oversight) const ID: &str = "friction.untracked";
const DAY: i64 = 86_400;
pub(super) const MARKER: &str = "Friction-Signature: ";

/// Group the available failures and report incomplete coverage alongside proven findings.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let state = ctx.home.join(".local/state/plangraph");
    let now = ctx.now;
    let env = ctx.env.clone();
    let (tx, rx) = mpsc::channel();
    let mut pending = BTreeSet::new();
    let mut errors = BTreeSet::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    for source in ["runs", "pre-push", "units", "CI", "keeper", "lessons"] {
        let (tx, state, env) = (tx.clone(), state.clone(), env.clone());
        let started = std::thread::Builder::new()
            .name("friction-source".into())
            .spawn(move || {
                let reading = match source {
                    "keeper" => keeper_links(&env).map(Source::Tracking),
                    "lessons" => {
                        lesson_links().map(|links| Source::Tracking((BTreeSet::new(), links)))
                    }
                    "units" => units(env).map(Source::Incidents),
                    "CI" => ci(&state, now).map(Source::Incidents),
                    "runs" => runs(&state.join("runs"), now)
                        .map(|(rows, gaps)| Source::RunIncidents(rows, gaps)),
                    _ => push_refusals(&state, now).map(Source::Incidents),
                };
                let _ = tx.send((source, reading));
            });
        if started.is_ok() {
            pending.insert(source);
        } else {
            errors.insert((source, "could not start reader".to_owned()));
        }
    }
    drop(tx);
    let mut incidents = Vec::new();
    let mut keys = BTreeSet::new();
    let mut covered = BTreeSet::new();
    while let Ok((source, result)) =
        rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
    {
        pending.remove(source);
        match result {
            Ok(Source::Incidents(rows)) => incidents.extend(rows),
            Ok(Source::RunIncidents(rows, gaps)) => {
                incidents.extend(rows);
                if gaps > 0 {
                    errors.insert((source, format!("{gaps} malformed run observations")));
                }
            }
            Ok(Source::Tracking((items, links))) => {
                keys.extend(items);
                covered.extend(links);
            }
            Err(error) => {
                errors.insert((source, error));
            }
        }
    }
    errors.extend(
        pending
            .into_iter()
            .map(|name| (name, "reader did not finish".to_owned())),
    );
    let verified_links = !errors
        .iter()
        .any(|(source, _)| matches!(*source, "keeper" | "lessons"));
    let signals = {
        let mut grouped = BTreeMap::new();
        for (reason, links, origin) in incidents {
            let signature = signature(&reason);
            if !covered.contains(&signature) && links.iter().all(|key| !keys.contains(key)) {
                let (count, sources) = grouped
                    .entry(signature)
                    .or_insert_with(|| (0_u64, BTreeSet::new()));
                *count += 1;
                sources.insert(origin);
            }
        }
        grouped
            .into_iter()
            .map(|(signature, (count, sources))| {
                let mut signal = Signal::new(
                    &signature,
                    Severity::Warn,
                    &format!(
                        "{signature} ({count} in 24h){}",
                        if verified_links {
                            ""
                        } else {
                            " [link status unknown]"
                        }
                    ),
                );
                signal.window_count = Some(count);
                signal.evidence = json!({
                    "signature": signature, "links_verified": verified_links, "sources": sources,
                });
                signal
            })
            .collect()
    };
    Ok(Observation {
        signals,
        data: Value::Null,
        complete: errors.is_empty(),
        blind: (!errors.is_empty()).then(|| {
            errors
                .into_iter()
                .map(|(source, error)| format!("{source}: {error}"))
                .collect::<Vec<_>>()
                .join("; ")
        }),
    })
}

type Incident = (String, Vec<String>, Origin);

#[derive(Default, Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
struct Origin {
    session_id: Option<String>,
    role: Option<String>,
}

impl Origin {
    fn from_run(row: &Value) -> Self {
        Self {
            session_id: row["session_id"].as_str().map(str::to_owned),
            role: row["role"].as_str().map(str::to_owned),
        }
    }
}

/// A grouped finding is foreign only when every contributor names a different owner.
pub(in crate::oversight) fn belongs_elsewhere(evidence: &Value, session: &str, role: &str) -> bool {
    let Ok(sources) = Vec::<Origin>::deserialize(&evidence["sources"]) else {
        return false;
    };
    !sources.is_empty()
        && sources.iter().all(|origin| {
            let sid = origin
                .session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let name = origin
                .role
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            (sid.is_some() || name.is_some()) && sid != Some(session) && name != Some(role)
        })
}

enum Source {
    Incidents(Vec<Incident>),
    RunIncidents(Vec<Incident>, usize),
    Tracking((BTreeSet<String>, BTreeSet<String>)),
}

/// Select failed/refused terminal runs and individual native push refusals in the window.
fn runs(root: &Path, now: i64) -> Result<(Vec<Incident>, usize), String> {
    if !root.is_dir() {
        return Err("run record directory unavailable".into());
    }
    let mut incidents = Vec::new();
    let mut gaps = 0;
    for dir in entries(root, true)? {
        if !dir
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("run-"))
        {
            continue;
        }
        let path = dir.join("record.json");
        let row = match read_json::<Value>(&path) {
            Ok(Some(row)) => row,
            Ok(None) => continue,
            Err(_) => {
                gaps += 1;
                continue;
            }
        };
        match terminal_reason(&row, now) {
            Ok(Some(reason)) => {
                incidents.push((reason.to_owned(), Vec::new(), Origin::from_run(&row)))
            }
            Ok(None) => (),
            Err(()) => gaps += 1,
        }
        for refusal in row["push_failures"].as_array().into_iter().flatten() {
            match event_time(&refusal["at"]) {
                Ok(at) if !recent(now, at) => (),
                Ok(_) => match refusal["output"].as_str() {
                    Some(reason) => {
                        incidents.push((reason.to_owned(), Vec::new(), Origin::default()))
                    }
                    None => gaps += 1,
                },
                Err(_) => gaps += 1,
            }
        }
    }
    Ok((incidents, gaps))
}

/// Return a recent terminal failure, excluding duplicates saved as push refusals.
fn terminal_reason(row: &Value, now: i64) -> Result<Option<&str>, ()> {
    if !failed_run(row).ok_or(())? || !recent(now, row["ended"].as_f64().ok_or(())? as i64) {
        return Ok(None);
    }
    let reason = recorded_reason(row).ok_or(())?;
    let echoed = row["push_failures"]
        .as_array()
        .is_some_and(|refusals| refusals.iter().any(|failure| failure["output"] == reason));
    Ok((!echoed).then_some(reason))
}

/// Classify terminal failed runs the same way in both oversight readers.
pub(super) fn failed_run(row: &Value) -> Option<bool> {
    row["status"].as_str().map(|state| {
        matches!(
            state,
            "failed" | "refused" | "stalled" | "stalled_no_leg" | "timeout" | "orphaned"
        )
    })
}

/// Read the reason from either the native or the legacy run record field.
pub(super) fn recorded_reason(row: &Value) -> Option<&str> {
    row["reason"]
        .as_str()
        .or(row["refusal"].as_str())
        .or(row["error"].as_str())
}

/// Read refusals that occurred outside the spawner's native push path.
fn push_refusals(state: &Path, now: i64) -> Result<Vec<Incident>, String> {
    let path = state.join("pre-push-refusals.jsonl");
    crate::atomic::regular(&path).map_err(|e| e.to_string())?;
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.to_string()),
    };
    let mut incidents = Vec::new();
    for line in contents.lines() {
        let row: Value = serde_json::from_str(line).map_err(|_| "invalid push refusal")?;
        if recent(now, event_time(&row["at"])?) {
            let reason = row["reason"]
                .as_str()
                .ok_or("push refusal missing reason")?;
            incidents.push((reason.into(), Vec::new(), Origin::default()));
        }
    }
    Ok(incidents)
}

/// Read current failed units from the user manager, including an empty healthy response.
fn units(env: BTreeMap<String, String>) -> Result<Vec<Incident>, String> {
    let probe = crate::oversight::probe::SystemProbe { env };
    let names = super::units::failed_in_scope(&probe, crate::deploy_manifest::Scope::User)?;
    Ok(names
        .into_iter()
        .map(|name| {
            (
                format!("failed systemd unit {name}"),
                Vec::new(),
                Origin::default(),
            )
        })
        .collect())
}

/// Use CI Watch's open-head query and existing fix-task links for failing jobs.
fn ci(state: &Path, now: i64) -> Result<Vec<Incident>, String> {
    let mut gh = open_heads::github()?;
    let jobs = open_heads::failed_jobs(&mut gh, &state.join("ci-watch"), |at| {
        event_time(at).map(|time| recent(now, time))
    })?;
    Ok(jobs
        .into_iter()
        .map(|(reason, links)| (reason, links, Origin::default()))
        .collect())
}

/// Read the keeper's open items and their explicitly linked signatures.
fn keeper_links(
    env: &BTreeMap<String, String>,
) -> Result<(BTreeSet<String>, BTreeSet<String>), String> {
    let snapshot = SlowKeeper {
        env,
        max_time_secs: 10,
    }
    .call(
        "snapshot?fmt=json&open=1&fields=description,note&blocks=items",
        None,
    )?;
    let mut linked = BTreeSet::new();
    let mut keys = BTreeSet::new();
    for item in snapshot["items"]
        .as_array()
        .ok_or("keeper snapshot missing items")?
    {
        keys.insert(
            item["key"]
                .as_str()
                .ok_or("keeper item missing key")?
                .into(),
        );
        for field in ["description", "note"] {
            if let Some(text) = item[field].as_str() {
                links(text, &mut linked);
            }
        }
    }
    Ok((keys, linked))
}

/// Read signature acknowledgements recorded by lessons seen.
fn lesson_links() -> Result<BTreeSet<String>, String> {
    let mut linked = BTreeSet::new();
    let root = github::command("git", &["rev-parse", "--show-toplevel"])?;
    let catalogue = fs::read_to_string(Path::new(root.trim()).join("lessons/catalogue.jsonl"))
        .map_err(|_| "lesson catalogue unreadable")?;
    for lesson in crate::lessons::parse_catalogue(&catalogue)? {
        for note in &lesson.notes {
            let body = note
                .split_once(": ")
                .filter(|(date, _)| chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_ok())
                .map_or(note.as_str(), |(_, body)| body);
            links(body, &mut linked);
        }
    }
    Ok(linked)
}

/// Collect exact signature declarations from keeper descriptions and lesson notes.
fn links(text: &str, linked: &mut BTreeSet<String>) {
    linked.extend(
        text.lines()
            .filter_map(|line| line.trim().strip_prefix(MARKER))
            .map(signature),
    );
}

/// Remove volatile references before storing or comparing the reason.
pub(super) fn signature(reason: &str) -> String {
    static REFERENCES: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?xi) https?://\S+ | (?:[a-z]:|[\w.-]+)?[/\\][^\s'\x22]+ | \[redacted\] |
          \b(?:[0-9a-f]{7,40}|[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}|run-[a-z0-9]+)\b |
          \b(?:pid|run|job|attempt)[\s=:\x23]+[0-9]+\b",
        )
        .expect("valid friction reference pattern")
    });
    let reason = pg_worker_core::redact::redact(reason);
    let normalized = REFERENCES
        .replace_all(&reason, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if normalized.is_empty() {
        "unspecified failure".into()
    } else {
        one_line(&normalized, 160)
    }
}

/// Parse the timestamps used in CI and push history.
fn event_time(at: &Value) -> Result<i64, String> {
    at.as_str()
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.timestamp())
        .ok_or_else(|| "failure missing timestamp".into())
}

/// Only a past incident inside the rolling day is evidence.
fn recent(now: i64, at: i64) -> bool {
    (0..=DAY).contains(&now.saturating_sub(at))
}

#[cfg(test)]
mod run_record_tests {
    use super::*;

    /// A malformed run or push refusal leaves the other recorded incidents visible.
    #[test]
    fn review_followup_friction_keeps_valid_run_incidents() {
        let root = tempfile::tempdir().unwrap();
        for (name, row) in [
            ("run-no-status", json!({})),
            (
                "run-no-time",
                json!({"status":"failed","reason":"missing time"}),
            ),
            ("run-no-reason", json!({"status":"failed","ended":990})),
            (
                "run-good",
                json!({"status":"failed","ended":990,"reason":"test failure"}),
            ),
            (
                "run-pushes",
                json!({"status":"completed","push_failures":[
                    {"at":"invalid","output":"ignored malformed row"},
                    {"at":"1970-01-01T00:16:35Z","output":"forge refused push"}
                ]}),
            ),
        ] {
            let dir = root.path().join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("record.json"), row.to_string()).unwrap();
        }
        let (incidents, gaps) = runs(root.path(), 1000).unwrap();
        assert_eq!(gaps, 4);
        let reasons: BTreeSet<_> = incidents.into_iter().map(|(reason, _, _)| reason).collect();
        assert_eq!(
            reasons,
            ["forge refused push".into(), "test failure".into()].into()
        );
    }
}
