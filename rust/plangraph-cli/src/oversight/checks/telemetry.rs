//! Evaluate the published charts and their recorded collector source states.
use super::{Context, Observation, Severity, Signal};
use crate::throughput::{
    self,
    sources::{State, COLLECTOR_LIMIT},
};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OpenFlags};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

pub(super) const ID: &str = "telemetry.freshness";
const PUBLICATION: &str = "publication";
const CAP: u64 = 1024 * 1024;
const WEEK: i64 = 7 * 86_400;

// A weekly point ends Monday at midnight. The 03:00 timer gets three hours to publish.
const CHARTS: &[(&str, &str, i64, bool)] = &[
    ("ci", "CI minutes", WEEK + 2 * COLLECTOR_LIMIT, false),
    ("cpu", "Processor load", COLLECTOR_LIMIT, false),
    ("disk", "Disk used", COLLECTOR_LIMIT, false),
    ("duration", "Start to merge", COLLECTOR_LIMIT, true),
    ("items", "Items done", COLLECTOR_LIMIT, false),
    ("memory", "Memory used", COLLECTOR_LIMIT, false),
    ("merge_time", "Time to merge", COLLECTOR_LIMIT, true),
    ("merged", "Merged pull requests", COLLECTOR_LIMIT, true),
    ("rounds", "Review rounds", COLLECTOR_LIMIT, true),
    ("tokens", "Tokens", COLLECTOR_LIMIT, true),
    ("writers", "Writers at work", COLLECTOR_LIMIT, false),
];
const SOURCES: &[&str] = &[
    "forge_lookup",
    "keeper_snapshot",
    "quota",
    "weekly_ci",
    "writer_records",
];

#[derive(Deserialize)]
struct Publication {
    charts: Vec<Chart>,
}

#[derive(Deserialize)]
struct Chart {
    id: String,
    through: Option<i64>,
    series: Vec<Series>,
}

#[derive(Deserialize)]
struct Series {
    values: Vec<Point>,
}

#[derive(Deserialize)]
struct Point {
    at: i64,
    until: Option<i64>,
    value: f64,
    samples: u64,
}

#[derive(Default)]
struct Reading {
    signals: Vec<Signal>,
    healthy: Vec<String>,
    last_seen: BTreeMap<String, i64>,
}

impl Reading {
    /// Keep a stable subject when the reason or observation time changes.
    fn record(&mut self, subject: &str, label: &str, reason: Option<&str>, last: Option<i64>) {
        if let Some(last) = last {
            self.last_seen.insert(subject.into(), last);
        }
        if let Some(reason) = reason {
            let last = self.last_seen.get(subject).copied();
            let stamp = last
                .and_then(|last| DateTime::<Utc>::from_timestamp(last, 0))
                .map_or_else(|| "none".into(), |last| last.to_rfc3339());
            let mut signal = Signal::new(
                subject,
                Severity::Warn,
                &format!("{label} {reason}. Last record {stamp}."),
            );
            signal.evidence = json!({"reason":reason,"last":last});
            self.signals.push(signal);
        } else {
            self.healthy.push(subject.into());
        }
    }
}

/// Read the settings used by the installed render and collector services.
fn settings(ctx: &Context<'_>, file: &Path) -> Result<BTreeMap<String, String>, String> {
    let bytes = ctx
        .probe
        .read_file(file)?
        .ok_or("environment file is missing")?;
    let text = std::str::from_utf8(&bytes).map_err(|_| "environment file is unreadable")?;
    Ok(pg_worker_core::remote_steps::parse_env_file(text)?
        .into_iter()
        .collect())
}

type PublicationRead = Result<(Option<i64>, Publication), (&'static str, Option<i64>)>;

/// Resolve the same release path as the web server and read its timestamp and JSON together.
fn publication(path: &Path) -> PublicationRead {
    let file = File::open(path).map_err(|error| {
        (
            if error.kind() == io::ErrorKind::NotFound {
                "is missing"
            } else {
                "is unreadable"
            },
            None,
        )
    })?;
    let last = file
        .metadata()
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .and_then(|age| i64::try_from(age.as_secs()).ok());
    let mut bytes = Vec::new();
    file.take(CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ("is unreadable", last))?;
    if bytes.len() as u64 > CAP {
        return Err(("exceeds the read limit", last));
    }
    let document = serde_json::from_slice(&bytes).map_err(|_| ("is unreadable", last))?;
    Ok((last, document))
}

/// Measure the newest actual chart observation, using the producer's exact timestamp if present.
fn last_point(chart: &Chart, now: i64) -> Option<i64> {
    let plotted = chart
        .series
        .iter()
        .flat_map(|series| &series.values)
        .filter(|point| point.samples > 0 && point.value.is_finite())
        .map(|point| point.until.unwrap_or(point.at))
        .filter(|at| (0..=now).contains(at))
        .max()?;
    Some(
        chart
            .through
            .filter(|through| (plotted..=now).contains(through))
            .unwrap_or(plotted),
    )
}

/// Judge each published chart independently even when the underlying source store is unavailable.
fn charts(reading: &mut Reading, published: &Publication, now: i64, quiet: bool) {
    for &(id, label, limit, merge_driven) in CHARTS {
        let subject = format!("chart.{id}");
        let mut matching = published.charts.iter().filter(|chart| chart.id == id);
        let chart = matching.next();
        let last = chart.and_then(|chart| last_point(chart, now));
        let reason = if chart.is_none() || matching.next().is_some() {
            Some("is missing or duplicated in the publication")
        } else if quiet && merge_driven {
            None
        } else {
            match last {
                None => Some("has no recorded observations"),
                Some(last) if now - last >= limit => Some("has no recent observations"),
                Some(_) => None,
            }
        };
        reading.record(&subject, label, reason, last);
    }
}

/// Read stored states and verify that there was coverage and no missing or observed merge.
fn source_states(
    db: &Connection,
    repo: &str,
    now: i64,
    reading: &mut Reading,
) -> rusqlite::Result<bool> {
    let mut statement =
        db.prepare("SELECT name,state,last,checked FROM throughput_source WHERE repo=?1")?;
    let rows = statement
        .query_map([repo], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                    row.get::<_, i64>(3)?,
                ),
            ))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    let mut forge_healthy = false;
    let names: BTreeSet<_> = SOURCES
        .iter()
        .copied()
        .chain(rows.keys().map(String::as_str))
        .collect();
    for name in names {
        let subject = format!("source.{name}");
        let (reason, last) = match rows.get(name) {
            None => (Some("has no stored source state"), None),
            Some((state, last, checked)) => {
                let reason = match State::named(state) {
                    Some(State::Ok | State::Empty)
                        if !(0..=COLLECTOR_LIMIT).contains(&now.saturating_sub(*checked)) =>
                    {
                        Some("has an old or invalid collector reading")
                    }
                    Some(State::Ok | State::Empty) => None,
                    Some(State::NotSet) => Some("is not configured"),
                    Some(State::Unreadable) | None => Some("is unreadable"),
                    Some(State::Stale) => Some("is stale"),
                };
                if name == "forge_lookup" {
                    forge_healthy = state == "ok" && reason.is_none();
                }
                (
                    reason,
                    last.or((name == "forge_lookup" && state == "ok").then_some(*checked)),
                )
            }
        };
        reading.record(&subject, name, reason, last);
    }
    let cutoff = now.div_euclid(3600) * 3600;
    let quiet = forge_healthy
        && db
            .query_row(
                "SELECT (SELECT count(*) FROM throughput_hourly
             WHERE repo=?1 AND bucket>=?2 AND bucket<?3 AND through=bucket+3600)=3
         AND NOT EXISTS(SELECT 1 FROM throughput_landing_membership WHERE repo=?1 AND landed_at>=?2)
         AND NOT EXISTS(SELECT 1 FROM throughput_landing_membership_gap
             WHERE repo=?1 AND observed_at>=?2 AND reason!='no_merged_pr')",
                params![repo, cutoff - COLLECTOR_LIMIT, cutoff],
                |row| row.get(0),
            )
            .unwrap_or(false);
    Ok(quiet)
}

/// Open the same landing database path as the publisher and read its active repository.
fn sources(
    ctx: &Context<'_>,
    render: &BTreeMap<String, String>,
    reading: &mut Reading,
) -> Result<bool, ()> {
    let mut collector = settings(ctx, &ctx.home.join(throughput::ENV_FILE)).map_err(|_| ())?;
    if let Some(data) = render
        .get("XDG_DATA_HOME")
        .or_else(|| ctx.env.get("XDG_DATA_HOME"))
    {
        collector
            .entry("XDG_DATA_HOME".into())
            .or_insert_with(|| data.clone());
    }
    let repo = render
        .get("PLANGRAPH_REPO")
        .or_else(|| collector.get("PLANGRAPH_THROUGHPUT_REPO"))
        .filter(|repo| !repo.is_empty())
        .ok_or(())?;
    let mut db = Connection::open_with_flags(
        throughput::database_path(ctx.home, &collector),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )
    .map_err(|_| ())?;
    db.busy_timeout(Duration::from_millis(150))
        .map_err(|_| ())?;
    let snapshot = db.transaction().map_err(|_| ())?;
    let repo = throughput::repository_move::published_repo(&snapshot, &collector, repo);
    source_states(&snapshot, repo, ctx.now, reading).map_err(|_| ())
}

/// Read the controller publication and source store as independent evidence.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let render = settings(ctx, &ctx.home.join(".config/plangraph/render.env")).unwrap_or_default();
    let output = render
        .get("PLANGRAPH_OUT")
        .or_else(|| ctx.env.get("PLANGRAPH_OUT"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let mut reading = Reading {
        last_seen: serde_json::from_value(ctx.prior["last_seen"].clone()).unwrap_or_default(),
        ..Reading::default()
    };
    let source = sources(ctx, &render, &mut reading);
    if source.is_err() {
        for name in SOURCES {
            reading.record(
                &format!("source.{name}"),
                name,
                Some("has an unreadable or unconfigured source store"),
                None,
            );
        }
    }
    let published = output
        .as_deref()
        .map_or(Err(("path is not configured", None)), |output| {
            publication(&output.join("site/current/telemetry.json"))
        });
    let publication_read = published.is_ok();
    match published {
        Ok((last, published)) => {
            let stale = last
                .is_none_or(|last| !(0..=COLLECTOR_LIMIT).contains(&ctx.now.saturating_sub(last)));
            reading.record(
                PUBLICATION,
                "Published telemetry.json",
                stale.then_some("has an old or invalid publication time"),
                last,
            );
            charts(&mut reading, &published, ctx.now, source.unwrap_or(false));
        }
        Err((reason, last)) => {
            reading.record(PUBLICATION, "Published telemetry.json", Some(reason), last)
        }
    }
    Ok(Observation {
        signals: reading.signals,
        data: json!({"healthy":reading.healthy, "last_seen":reading.last_seen}),
        complete: publication_read && source.is_ok(),
        blind: None,
    })
}

/// Clear recovered chart and source findings even if the other input could not be read.
pub(super) fn absences(data: &serde_json::Value) -> Vec<&str> {
    data["healthy"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .collect()
}

#[cfg(test)]
#[path = "telemetry_tests.rs"]
mod tests;
