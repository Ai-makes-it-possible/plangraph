//! Evaluate the published charts and their recorded collector source states.
use super::{Context, Observation, Severity, Signal};
use crate::throughput::sources::COLLECTOR_LIMIT;
use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[path = "telemetry_sources.rs"]
mod source_store;
use source_store::{sources, MergeActivity, StoreError, SOURCES};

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
    withheld: bool,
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
    let text = text
        .lines()
        .filter(|line| !line.trim_start().starts_with(';'))
        .collect::<Vec<_>>()
        .join("\n");
    Ok(pg_worker_core::remote_steps::parse_env_file(&text)?
        .into_iter()
        .collect())
}

/// Read render settings set by the user manager, including service drop-ins.
fn render_unit_settings(ctx: &Context<'_>) -> BTreeMap<String, String> {
    let args = [
        "--user",
        "show",
        "plangraph-render.service",
        "--property=Environment",
        "--value",
    ];
    ctx.probe
        .run("systemctl", &args)
        .ok()
        .filter(|result| result.code == Some(0))
        .and_then(|result| shlex::split(&result.stdout))
        .into_iter()
        .flatten()
        .filter_map(|word| {
            word.split_once('=')
                .map(|(key, value)| (key.into(), value.into()))
        })
        .collect()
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

/// Accept collector timestamps within the elapsed freshness window.
fn fresh_timestamp(at: i64, now: i64) -> bool {
    (0..=now).contains(&at) && now - at <= COLLECTOR_LIMIT
}

/// Judge each published chart independently even when the underlying source store is unavailable.
fn charts(reading: &mut Reading, published: &Publication, now: i64, quiet: bool) {
    for &(id, label, limit, merge_driven) in CHARTS {
        let subject = format!("chart.{id}");
        let mut matching = published.charts.iter().filter(|chart| chart.id == id);
        let chart = matching.next();
        let last = chart.and_then(|chart| last_point(chart, now));
        let valid_chart = chart.is_some() && matching.next().is_none();
        let reason = if !valid_chart {
            Some("is missing or duplicated in the publication")
        } else {
            match last {
                None => Some("has no recorded observations"),
                Some(last) if now - last >= limit => Some("has no recent observations"),
                Some(_) => None,
            }
        };
        if quiet && merge_driven && reason.is_some() && valid_chart {
            reading.withheld = true;
        } else {
            reading.record(&subject, label, reason, last);
        }
    }
}

/// Read the controller publication and source store as independent evidence.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    evaluate_with_clock(ctx, || Utc::now().timestamp())
}

/// Sample the clock after each input has been read.
fn evaluate_with_clock(ctx: &Context<'_>, now: impl Fn() -> i64) -> Result<Observation, String> {
    let mut render = render_unit_settings(ctx);
    render
        .extend(settings(ctx, &ctx.home.join(".config/plangraph/render.env")).unwrap_or_default());
    let output = render
        .get("PLANGRAPH_OUT")
        .or_else(|| ctx.env.get("PLANGRAPH_OUT"))
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let mut reading = Reading {
        last_seen: serde_json::from_value(ctx.prior["last_seen"].clone()).unwrap_or_default(),
        ..Reading::default()
    };
    let source = sources(ctx, &render, &mut reading, &now);
    if matches!(source, Err(StoreError::Unreadable)) {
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
            let observed = now();
            let stale = !last.is_some_and(|last| fresh_timestamp(last, observed));
            reading.record(
                PUBLICATION,
                "Published telemetry.json",
                stale.then_some("has an old or invalid publication time"),
                last,
            );
            charts(
                &mut reading,
                &published,
                observed,
                matches!(
                    source,
                    Ok(MergeActivity::Quiet | MergeActivity::Unknown) | Err(StoreError::Busy)
                ),
            );
        }
        Err((reason, last)) => {
            reading.record(PUBLICATION, "Published telemetry.json", Some(reason), last)
        }
    }
    Ok(Observation {
        signals: reading.signals,
        data: json!({"healthy":reading.healthy, "last_seen":reading.last_seen}),
        complete: publication_read
            && source.is_ok_and(|activity| activity != MergeActivity::CoverageUnreadable)
            && !reading.withheld,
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
