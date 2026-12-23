use super::{Context, Observation};
use crate::deploy_manifest::{self, Manifest, Scope};
use crate::oversight::config::Check;
use crate::oversight::finding::{Severity, Signal};
use crate::oversight::probe::Probe;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

mod manager;
mod oversight;
pub(in crate::oversight) use manager::{failed_in_scope, failed_units};
use manager::{installed_units, scope_label, systemctl};
pub(super) use oversight::oversight_health;

pub(super) const MANIFEST: &str = include_str!("../../../../../deploy/manifest.toml");
pub(in crate::oversight) const BASELINE: &str = ".local/state/plangraph/oversight/baseline.json";

pub(super) struct Unit {
    pub name: String,
    pub scope: Scope,
    pub period: Option<i64>,
    pub expected: bool,
}

impl Unit {
    /// Identify a unit independently of other systemd scopes.
    fn key(&self) -> String {
        format!("{}/{}", scope_label(self.scope), self.name)
    }
}

type Properties = BTreeMap<String, String>;

/// Evaluate a systemd finding from sampled unit state.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    if ctx.check.id == "units.failed" {
        let baseline = ctx
            .probe
            .read_file(&ctx.home.join(BASELINE))?
            .map(|bytes| {
                serde_json::from_slice::<BTreeSet<String>>(&bytes)
                    .map_err(|_| "invalid failed-unit baseline")
            })
            .transpose()?
            .unwrap_or_default();
        let mut current = BTreeSet::new();
        let mut problems = Vec::new();
        for scope in [Scope::User, Scope::System] {
            let label = scope_label(scope);
            match failed_in_scope(ctx.probe, scope) {
                Ok(units) => {
                    current.extend(units.into_iter().map(|unit| format!("{label}/{unit}")))
                }
                Err(error) => problems.push(format!("{label}: {error}")),
            }
        }
        return Ok(Observation {
            blind: (!problems.is_empty()).then(|| problems.join("; ")),
            signals: new_failed(ctx.host, &current, &baseline),
            data: Value::Null,
            complete: problems.is_empty(),
        });
    }
    let (units, problems) = monitored(ctx)?;
    evaluate_units(ctx, &units, problems)
}

/// Preserve observations and counters when an individual unit cannot be sampled.
pub(super) fn evaluate_units(
    ctx: &Context<'_>,
    units: &[Unit],
    mut problems: Vec<String>,
) -> Result<Observation, String> {
    let mut counters = serde_json::from_value::<Option<BTreeMap<_, _>>>(ctx.prior.clone())
        .map_err(|_| "invalid unit-check counters")?
        .unwrap_or_default();
    let mut signals = Vec::new();
    let inventory_complete = problems.is_empty();
    for unit in units {
        if ctx.check.id == "timer.late" {
            if !unit.name.ends_with(".timer") {
                continue;
            }
            if unit.period.is_none() {
                problems.push(format!("{}: timer period missing", unit.key()));
                continue;
            }
        } else if ctx.check.id == "timer.noisy" && !unit.name.ends_with(".service") {
            continue;
        }
        let sampled = show(ctx.probe, unit).and_then(|snapshot| match ctx.check.id.as_str() {
            "timer.failed" => failed(ctx.check, ctx.host, unit, &snapshot, &mut counters),
            "timer.late" => late(ctx.check, ctx.host, unit, &snapshot, ctx.now),
            "timer.noisy" => noisy(ctx.probe, unit, &snapshot, ctx.check.limit),
            _ => Err("unknown unit check".into()),
        });
        match sampled {
            Ok(rows) => signals.extend(rows),
            Err(error) => problems.push(format!("{}: {error}", unit.key())),
        }
    }
    if inventory_complete {
        let active: BTreeSet<_> = units.iter().map(Unit::key).collect();
        counters.retain(|unit, _| active.contains(unit));
    }
    Ok(Observation {
        blind: (!problems.is_empty()).then(|| problems.join("; ")),
        signals,
        data: json!(counters),
        complete: problems.is_empty(),
    })
}

/// Resolve manifest units and installed template instances.
fn monitored(ctx: &Context<'_>) -> Result<(Vec<Unit>, Vec<String>), String> {
    let manifest = Manifest::parse(MANIFEST)?;
    let periods = ctx.config.timer_periods();
    let mut units = Vec::new();
    let mut instances = BTreeMap::new();
    for family in manifest.unit.iter().filter(|family| {
        family.not_deployed.is_none() && deploy_manifest::on_roles(&family.hosts, ctx.roles)
    }) {
        let names = family
            .installer
            .as_ref()
            .map_or(&family.files, |installer| &installer.renders);
        for name in names
            .iter()
            .filter(|name| name.ends_with(".timer") || name.ends_with(".service"))
        {
            let period = periods.get(name.as_str()).copied();
            let names = if name.contains("@.") {
                let key = scope_label(family.scope);
                let Ok(installed) = instances
                    .entry(key)
                    .or_insert_with(|| installed_units(ctx.probe, family.scope))
                else {
                    continue;
                };
                let (prefix, suffix) = name.split_once("@.").expect("checked template name");
                installed
                    .iter()
                    .filter(|unit| {
                        unit.starts_with(&format!("{prefix}@"))
                            && unit.ends_with(&format!(".{suffix}"))
                            && unit.as_str() != name
                    })
                    .cloned()
                    .collect()
            } else {
                vec![name.clone()]
            };
            for installed in names {
                units.push(Unit {
                    expected: family
                        .installed_enable_unit()
                        .is_ok_and(|enable| enable == name)
                        || (name.contains("@.") && name.ends_with(".timer")),
                    name: installed,
                    scope: family.scope,
                    period,
                });
            }
        }
    }
    let problems = instances
        .into_iter()
        .filter_map(|(scope, sample)| {
            sample
                .err()
                .map(|error| format!("{scope} template inventory: {error}"))
        })
        .collect();
    Ok((units, problems))
}

/// Parse systemctl's property-block output.
pub(super) fn properties(text: &str) -> Result<Properties, String> {
    let snapshot: Properties = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    if snapshot.is_empty() {
        return Err("empty systemctl properties".into());
    }
    Ok(snapshot)
}

/// Read the unit properties needed by the timer checks.
fn show(probe: &dyn Probe, unit: &Unit) -> Result<Properties, String> {
    let fields =
        "--property=Result,ExecMainStatus,ActiveState,LastTriggerUSec,UnitFileState,LoadState";
    properties(&systemctl(
        probe,
        unit.scope,
        &["show", &unit.name, fields],
    )?)
}

/// Track repeated failures and report an unhealthy unit.
pub(super) fn failed(
    check: &Check,
    host: &str,
    unit: &Unit,
    snapshot: &Properties,
    prior: &mut BTreeMap<String, i64>,
) -> Result<Vec<Signal>, String> {
    let failed = snapshot
        .get("ActiveState")
        .ok_or("unit has no ActiveState")?
        == "failed"
        || snapshot
            .get("Result")
            .is_some_and(|result| !result.is_empty() && result != "success")
        || snapshot
            .get("ExecMainStatus")
            .is_some_and(|status| status != "0" && !status.is_empty());
    if !failed {
        prior.remove(&unit.key());
        return Ok(Vec::new());
    }
    let consecutive = prior.entry(unit.key()).or_default();
    *consecutive = consecutive.saturating_add(1);
    let severity = if check.urgent > 0 && *consecutive >= check.urgent {
        Severity::Urgent
    } else {
        Severity::Warn
    };
    let mut signal = Signal::new(
        &unit.name,
        severity,
        &format!("{} reports a failed result", unit.name),
    );
    signal.key = Some(format!("timer.failed:{}:{host}", unit.key()));
    signal.evidence = json!({"unit": unit.name, "scope": scope_label(unit.scope), "consecutive": *consecutive,
        "result": snapshot.get("Result"), "exec_main_status": snapshot.get("ExecMainStatus")});
    Ok(vec![signal])
}

/// Parse the systemd trigger time for a timer.
fn trigger(value: &str) -> Result<Option<i64>, String> {
    match value {
        "" | "n/a" | "0" => Ok(None),
        _ => {
            if let Ok(number) = value.parse::<i64>() {
                return Ok(Some(if number >= 100_000_000_000_000 {
                    number / 1_000_000
                } else {
                    number
                }));
            }
            chrono::NaiveDateTime::parse_from_str(value, "%a %Y-%m-%d %H:%M:%S UTC")
                .map(|at| Some(at.and_utc().timestamp()))
                .map_err(|_| "unreadable timer LastTriggerUSec".into())
        }
    }
}

/// Report a timer that missed its configured cadence.
pub(super) fn late(
    check: &Check,
    host: &str,
    unit: &Unit,
    snapshot: &Properties,
    now: i64,
) -> Result<Vec<Signal>, String> {
    let period = unit
        .period
        .ok_or("timer period missing from oversight configuration")?;
    let enabled = snapshot
        .get("UnitFileState")
        .ok_or("timer has no UnitFileState")?;
    let disabled = unit.expected
        && !matches!(
            enabled.as_str(),
            "enabled" | "enabled-runtime" | "linked" | "linked-runtime"
        );
    let last = trigger(snapshot.get("LastTriggerUSec").map_or("", String::as_str))?;
    let late = (unit.expected || enabled.starts_with("enabled"))
        && last.is_none_or(|last| now.saturating_sub(last) > check.limit.saturating_mul(period));
    if !disabled && !late {
        return Ok(Vec::new());
    }
    let mut signal = Signal::new(
        &unit.name,
        Severity::Warn,
        &format!("{} is disabled or has not triggered on schedule", unit.name),
    );
    signal.key = Some(format!("timer.late:{}:{host}", unit.key()));
    signal.evidence = json!({"unit": unit.name, "last_trigger": last, "enabled_state": enabled, "period_seconds": period});
    Ok(vec![signal])
}

/// Report recurring journal warnings in a successful service run.
pub(super) fn noisy(
    probe: &dyn Probe,
    unit: &Unit,
    snapshot: &Properties,
    limit: i64,
) -> Result<Vec<Signal>, String> {
    if snapshot
        .get("ExecMainStatus")
        .is_none_or(|status| status != "0")
        || snapshot
            .get("Result")
            .is_some_and(|result| result != "success")
    {
        return Ok(Vec::new());
    }
    let scope = match unit.scope {
        Scope::User => "--user",
        Scope::System => "--system",
    };
    let mut messages = Vec::new();
    probe.lines(
        "journalctl",
        &[
            scope,
            "-u",
            &unit.name,
            "--since",
            "-60min",
            "-p",
            "warning",
            "--output=json",
            "--output-fields=MESSAGE",
            "--no-pager",
        ],
        &mut |row| {
            let row: Value = serde_json::from_str(row).map_err(std::io::Error::other)?;
            messages.extend(row["MESSAGE"].as_str().map(str::to_owned));
            Ok(())
        },
    )?;
    // Redacted as one text: a line of a key stays secret under a header in an earlier message.
    let text = pg_worker_core::redact::redact(&messages.join("\n\u{1e}\n"));
    let mut counts = BTreeMap::<String, i64>::new();
    for normalized in text
        .split('\u{1e}')
        .map(normalize)
        .filter(|n| !n.is_empty())
    {
        *counts.entry(normalized).or_default() += 1;
    }
    Ok(counts
        .into_iter()
        .filter(|(_, count)| *count >= limit)
        .map(|(text, count)| {
            let hash = format!("{:x}", Sha256::digest(text.as_bytes()));
            let mut signal = Signal::new(
                &unit.name,
                Severity::Warn,
                &format!(
                    "{} exited cleanly but repeated a warning {count} times",
                    unit.name
                ),
            );
            signal.subject = format!("{}:{}", unit.name, &hash[..12]);
            signal.key = Some(format!("timer.noisy:{}:{}", unit.key(), &hash[..12]));
            signal.evidence = json!({"unit": unit.name, "count": count, "normalized": text});
            signal
        })
        .collect())
}

/// Group warnings whose variable numeric fields differ.
fn normalize(line: &str) -> String {
    static IDS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)\b[0-9a-f]{8,}(?:-[0-9a-f]{4,})*\b|\d+")
            .expect("fixed normalization pattern")
    });
    IDS.replace_all(line, "")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(400)
        .collect()
}

/// Report failed units outside the accepted baseline.
pub(super) fn new_failed(
    host: &str,
    current: &BTreeSet<String>,
    baseline: &BTreeSet<String>,
) -> Vec<Signal> {
    current
        .difference(baseline)
        .map(|unit| {
            let mut signal = Signal::new(
                unit,
                Severity::Warn,
                &format!("{unit} entered the failed state"),
            );
            signal.key = Some(format!("units.failed:{unit}:{host}"));
            signal.evidence = json!({"unit": unit});
            signal
        })
        .collect()
}
