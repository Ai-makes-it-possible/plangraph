use super::{Context, Observation};

#[path = "feeder_holds.rs"]
mod feeder_holds;
#[path = "feeder_ticks.rs"]
mod feeder_ticks;
use crate::feeder::KnownNames;
use crate::oversight::finding::{one_line, Severity, Signal};
use crate::oversight::probe::FileRead;
use feeder_holds::holds;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Default, Deserialize, Serialize)]
pub(super) struct Cursor {
    identity: Option<(u64, u64)>,
    offset: u64,
    streak: i64,
    last_event: Option<i64>,
    #[serde(default)]
    reason_streaks: BTreeMap<String, i64>,
    watching_since: Option<i64>,
    #[serde(default)]
    pub(super) idle_places: BTreeMap<String, Value>,
    #[serde(default)]
    ticks_recovered: bool,
}

/// The finding a pass saw absent although it read no new event: a dry feeder writes none.
pub(in crate::oversight) fn known_absences(data: &Value) -> Vec<&'static str> {
    (data["ticks_recovered"] == true)
        .then_some(feeder_ticks::SUBJECT)
        .into_iter()
        .collect()
}

/// Observe the selected feeder check from the stored event cursor.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let mut cursor: Cursor = if ctx.prior.is_null() {
        Cursor::default()
    } else {
        serde_json::from_value(ctx.prior.clone()).map_err(|_| "invalid feeder cursor")?
    };
    let id = ctx.check.id.as_str();
    if id == "hold.unowned" {
        return result(holds(ctx)?, cursor, true, None);
    }
    if id == "feeder.silent" && !enabled(ctx)? {
        return result(vec![], Cursor::default(), true, None);
    }
    let path = ctx.home.join(".local/state/plangraph/feeder/events.jsonl");
    let rows = read_events(ctx, &path, &mut cursor)?;
    if id == "feeder.silent" {
        return silence(ctx, cursor);
    }
    let registry = (id == "feeder.error")
        .then(|| ctx.known_names())
        .transpose();
    let known = registry.as_ref().ok().and_then(Option::as_ref);
    if let Some(known) = known {
        let stored = std::mem::take(&mut cursor.idle_places);
        cursor.idle_places = super::alpha::current_idle_rows(stored, known);
    } else if registry.is_err() && !rows.is_empty() {
        cursor.idle_places.clear();
    }
    let mut signals = BTreeMap::new();
    let mut complete = !rows.is_empty();
    for row in &rows {
        let observed = if id == "feeder.error" {
            Some(
                [observe_error(ctx, &mut cursor, row), observe_pool_pace(row)]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>(),
            )
        } else {
            observe_refusals(ctx, &mut cursor, row)
        };
        complete &= observed.is_some();
        for signal in observed.into_iter().flatten() {
            let current = signals
                .entry(signal.subject.clone())
                .or_insert_with(|| signal.clone());
            if signal.severity >= current.severity {
                *current = signal;
            }
        }
        if let Some(known) = known {
            observe_idle_places(&mut cursor, row, known);
        }
    }
    if known.is_some() {
        signals.extend(cursor.idle_places.values().filter_map(|row| {
            super::alpha::idle_alarm(row, ctx.now).map(|signal| (signal.subject.clone(), signal))
        }));
    }
    if id == "feeder.error" {
        // An unreadable history is what `feeder.shadow` reports.
        let history = super::feeder_shadow::read(ctx.probe, ctx.home);
        let samples = history.ok().flatten().unwrap_or_default();
        cursor.ticks_recovered = feeder_ticks::recovered(&samples);
        // Failing live ticks of the same window are already reported under their own reason.
        let live =
            feeder_ticks::live_covers(cursor.streak, ctx.check.limit, cursor.last_event, ctx.now);
        if !live {
            if let Some(signal) = feeder_ticks::every_tick_failed(&samples, ctx.now) {
                signals.insert(signal.subject.clone(), signal);
            }
        }
    }
    result(
        signals.into_values().collect(),
        cursor,
        complete,
        registry.err(),
    )
}

/// Determine whether the feeder is expected to emit periodic events.
fn enabled(ctx: &Context<'_>) -> Result<bool, String> {
    let output = ctx
        .probe
        .run("systemctl", &["--user", "is-enabled", "pg-feeder.timer"])?;
    match output.stdout.trim() {
        "enabled" | "enabled-runtime" => Ok(true),
        "disabled" | "masked" | "masked-runtime" | "not-found" => Ok(false),
        _ => Err("cannot determine whether pg-feeder.timer is enabled".into()),
    }
}

/// Alarm when an enabled feeder stops emitting ticks for the configured period.
fn silence(ctx: &Context<'_>, mut cursor: Cursor) -> Result<Observation, String> {
    let start = *cursor.watching_since.get_or_insert(ctx.now);
    let shadow_at = super::feeder_shadow::read(ctx.probe, ctx.home)?
        .into_iter()
        .flatten()
        .map(|row| row.at)
        .filter(|at| *at <= ctx.now)
        .max();
    let last_event = cursor.last_event.max(shadow_at);
    let last = last_event.unwrap_or(start);
    let elapsed = ctx.now.saturating_sub(last.max(start));
    let signal = (elapsed >= ctx.check.limit.saturating_mul(ctx.check.period)).then(|| {
        let mut signal = Signal::new(
            "",
            Severity::Urgent,
            "enabled feeder has stopped logging ticks",
        );
        signal.evidence = json!({"last_event": last_event, "observed_seconds": elapsed});
        signal
    });
    result(signal.into_iter().collect(), cursor, true, None)
}

/// Accumulate consecutive feeder samples with free slots and remaining eligible work.
pub(super) fn observe_idle_places(cursor: &mut Cursor, row: &Value, known: &KnownNames) {
    let (Some(host), Some(at), Some(slots)) = (
        row["host"].as_str(),
        row["at"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok()),
        row["capacity"]["new_writers_allowed"].as_u64(),
    ) else {
        return;
    };
    let host = crate::feeder::host_id(host, known);
    let at = at.timestamp();
    let free = slots.saturating_sub(row["slots"].as_u64().unwrap_or(0));
    let ready = row["decision"] == "refused"
        || row["stopped"]
            .as_str()
            .is_some_and(|reason| reason != "no_eligible_item");
    if free == 0 || !ready {
        cursor.idle_places.remove(&host);
        return;
    }
    let since = cursor
        .idle_places
        .get(&host)
        .filter(|prior| {
            prior["at"]
                .as_i64()
                .is_some_and(|seen| (0..=300).contains(&at.saturating_sub(seen)))
        })
        .and_then(|prior| prior["since"].as_i64())
        .unwrap_or(at);
    cursor.idle_places.insert(
        host.clone(),
        json!({"at":at,"since":since,"ready":ready,"free":free,"host":host}),
    );
}

/// Publish the observed signals and retain the reason for incomplete coverage.
fn result(
    signals: Vec<Signal>,
    cursor: Cursor,
    complete: bool,
    blind: Option<String>,
) -> Result<Observation, String> {
    let data = serde_json::to_value(cursor).map_err(|e| e.to_string())?;
    Ok(Observation {
        signals,
        data,
        complete: complete && blind.is_none(),
        blind,
    })
}

fn read_events(ctx: &Context<'_>, path: &Path, cursor: &mut Cursor) -> Result<Vec<Value>, String> {
    let chunk = |path: &Path| {
        let read = ctx.probe.file_chunk(path, cursor.identity, cursor.offset);
        read.map_err(|error| error.to_string())
    };
    let Some(current) = chunk(path)? else {
        return Ok(vec![]);
    };
    let mut rows = Vec::new();
    if cursor.identity.is_some_and(|id| id != current.meta.id) {
        let rotated = path.with_file_name("events.jsonl.1");
        if let Some(old) = chunk(&rotated)? {
            if Some(old.meta.id) == cursor.identity {
                let mut old_offset = cursor.offset;
                read_rows(
                    old,
                    ctx.now,
                    &mut old_offset,
                    &mut cursor.last_event,
                    &mut rows,
                )?;
            }
        }
    }
    cursor.identity = Some(current.meta.id);
    read_rows(
        current,
        ctx.now,
        &mut cursor.offset,
        &mut cursor.last_event,
        &mut rows,
    )?;
    Ok(rows)
}

fn read_rows(
    chunk: FileRead,
    now: i64,
    offset: &mut u64,
    last: &mut Option<i64>,
    rows: &mut Vec<Value>,
) -> Result<(), String> {
    *offset = chunk.start;
    for line in chunk.bytes.split_inclusive(|byte| *byte == b'\n') {
        if line.last() != Some(&b'\n') {
            if *offset == chunk.start && chunk.start + (chunk.bytes.len() as u64) < chunk.meta.len {
                return Err("feeder event exceeds the read limit".into());
            }
            break;
        }
        let row: Value =
            serde_json::from_slice(line).map_err(|e| format!("invalid feeder event: {e}"))?;
        if !row.is_object() || row["decision"].as_str().is_none() {
            return Err("invalid feeder event shape".into());
        }
        *offset += line.len() as u64;
        if row["dry_run"] == true {
            continue;
        }
        let at = row["at"]
            .as_str()
            .map(|at| {
                chrono::DateTime::parse_from_rfc3339(at)
                    .map(|at| at.timestamp())
                    .map_err(|_| "invalid feeder event time")
            })
            .transpose()?
            .unwrap_or(chunk.meta.modified)
            .min(now);
        *last = Some(last.map_or(at, |last| last.max(at)));
        rows.push(row);
    }
    Ok(())
}

fn observe_error(ctx: &Context<'_>, cursor: &mut Cursor, row: &Value) -> Option<Signal> {
    if row["error"] != true {
        cursor.streak = 0;
        return None;
    }
    let reason = safe_reason(row["reason"].as_str().unwrap_or("unknown"));
    let grouping = reason
        .chars()
        .filter(|c| !c.is_ascii_digit())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    cursor.streak = cursor.streak.saturating_add(1);
    let severity = if ctx.check.urgent > 0 && cursor.streak >= ctx.check.urgent {
        Severity::Urgent
    } else {
        Severity::Warn
    };
    (cursor.streak >= ctx.check.limit)
        .then(|| event_signal(&grouping, &reason, severity, cursor.streak))
}

/// Redact and bound a reason before it enters the inbox.
fn safe_reason(reason: &str) -> String {
    one_line(&pg_worker_core::redact::redact(reason), 130)
}

/// Route the feeder's capacity-backed pool alert through normal oversight delivery.
fn observe_pool_pace(row: &Value) -> Option<Signal> {
    let pace = &row["codex_pool"]["alert"];
    let startable = pace["startable_runs"].as_u64()?;
    let mut signal = Signal::new(
        "codex-pool-underuse",
        Severity::Warn,
        &format!("Codex pool below 70% of window pace with {startable} startable runs"),
    );
    signal.evidence = json!({"path":"feeder/events.jsonl", "startable_runs":startable, "windows":pace["windows"]});
    Some(signal)
}

fn event_signal(subject: &str, reason: &str, severity: Severity, streak: i64) -> Signal {
    let mut signal = Signal::new(
        subject,
        severity,
        &format!("{reason} ({streak} consecutive)"),
    );
    signal.evidence = json!({"path": "feeder/events.jsonl", "consecutive": streak});
    signal
}

/// Track consecutive refusals by classification using complete feeder events.
fn observe_refusals(ctx: &Context<'_>, cursor: &mut Cursor, row: &Value) -> Option<Vec<Signal>> {
    if row["decision"] != "refused" || row["error"] == true {
        cursor.reason_streaks.clear();
        return Some(Vec::new());
    }

    let mut all = match row.get("refusals") {
        Some(reasons) => reason_set(reasons)?,
        None => BTreeSet::new(),
    };
    if let Some(reason) = row["reason"].as_str().filter(|reason| !reason.is_empty()) {
        all.insert(reason);
    }
    let live_writers = row["capacity"]["running_writers"].as_u64();
    let routine = routine_codes(row, &all)?;
    if all.is_empty() || !routine.is_subset(&all) {
        return None;
    }

    let relevant: Vec<_> = if ctx.check.id == "feeder.refusal" {
        all.difference(&routine).copied().collect()
    } else {
        // A mixed refusal has an unexplained blocker. Only a routine-only refusal
        // with confirmed waiting work and zero writers counts toward the stall.
        if all != routine {
            cursor.reason_streaks.clear();
            return Some(Vec::new());
        }
        // Live admission logs use "refused" when eligible work reached admission.
        let eligible = row["eligible_item_count"]
            .as_u64()
            .or(live_writers.map(|_| 1))?;
        let running = row["running_writer_count"].as_u64().or(live_writers)?;
        if eligible == 0 || running != 0 {
            cursor.reason_streaks.clear();
            return Some(Vec::new());
        }
        routine.into_iter().collect()
    };

    // Earlier cursors stored the full diagnostic as the streak key.
    let mut previous = BTreeMap::<String, i64>::new();
    for (reason, count) in std::mem::take(&mut cursor.reason_streaks) {
        let streak = previous
            .entry(refusal_code(&reason).to_owned())
            .or_default();
        *streak = (*streak).max(count);
    }
    let reasons: BTreeMap<_, _> = relevant
        .into_iter()
        .map(|reason| (safe_reason(refusal_code(reason)), safe_reason(reason)))
        .collect();
    let mut signals = Vec::new();
    for (code, reason) in reasons {
        let streak = previous.remove(&code).unwrap_or(0).saturating_add(1);
        if streak >= ctx.check.limit {
            signals.push(event_signal(&code, &reason, Severity::Warn, streak));
        }
        cursor.reason_streaks.insert(code, streak);
    }
    Some(signals)
}

/// The codes of `all` that are the feeder's own limits; nothing when a row does not say.
pub(super) fn routine_codes<'a>(
    row: &'a Value,
    all: &BTreeSet<&'a str>,
) -> Option<BTreeSet<&'a str>> {
    if let Some(reasons) = row.get("routine_reasons") {
        return reason_set(reasons);
    }
    // Rows without classification or live capacity are incomplete evidence.
    row["capacity"]["running_writers"].as_u64()?;
    let limits = all.iter().copied().filter(|reason| {
        // The current feeder records resource constraints as named refusal codes.
        matches!(
            *reason,
            "ram"
                | "disk"
                | "max_writers"
                | "provider_quota"
                | "kill_switch"
                | "canary_in_progress"
        ) || reason.starts_with("cpu_pressure ")
            || reason.starts_with("disk_low:")
            || pg_worker_core::admission::writer_capacity_reason(reason).is_some()
    });
    Some(limits.collect())
}

/// Return the stable code for live reasons that include a changing measurement or diagnosis.
fn refusal_code(reason: &str) -> &str {
    if let Some(code) = pg_worker_core::admission::writer_capacity_reason(reason) {
        return code;
    }
    ["cpu_pressure ", "barren_rate:", "disk_low:", "quota_stale:"]
        .into_iter()
        .find(|prefix| reason.starts_with(prefix))
        .map_or(reason, |prefix| prefix.trim_end_matches([' ', ':']))
}

/// Validate the recorded list of refusal codes.
fn reason_set(value: &Value) -> Option<BTreeSet<&str>> {
    value.as_array()?.iter().map(Value::as_str).collect()
}
