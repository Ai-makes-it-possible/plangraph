use super::{Context, Observation};
use crate::oversight::finding::{Severity, Signal};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[cfg(target_os = "linux")]
mod local;

pub(super) struct Session {
    pub id: String,
    pub role: String,
    pub activity: Option<i64>,
    pub open: Option<bool>,
    pub children: Option<bool>,
    pub usage: Option<Usage>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Usage {
    pub at: i64,
    pub used: u64,
    pub window: u64,
}

/// Evaluate one session activity or context check.
pub(super) fn evaluate(ctx: &Context<'_>) -> Result<Observation, String> {
    let id = ctx.check.id.as_str();
    let (sessions, missing) = read_sessions(ctx, id == "session.ctx")?;
    evaluate_census(ctx, sessions, missing)
}

/// Evaluate the census and report unreadable sessions without clearing existing findings.
pub(super) fn evaluate_census(
    ctx: &Context<'_>,
    sessions: Vec<Session>,
    missing: usize,
) -> Result<Observation, String> {
    let (signals, data, unreadable) = match ctx.check.id.as_str() {
        "session.silent" => {
            let mut signals = Vec::new();
            let mut unreadable = 0;
            for session in &sessions {
                match silent(session, ctx.now, ctx.check.limit, ctx.check.urgent) {
                    Ok(Some(signal)) => signals.push(signal),
                    Ok(None) => (),
                    Err(_) => unreadable += 1,
                }
            }
            (signals, Value::Null, unreadable)
        }
        "session.expected" => {
            let site = crate::site::config::SiteConfig::load(ctx.home)?;
            let roles: Vec<_> = ctx
                .config
                .expected_roles
                .iter()
                .map(|role| {
                    if role == "overseer" {
                        site.oversight.overseer_role.clone()
                    } else {
                        role.clone()
                    }
                })
                .collect();
            let signals = if missing == 0 {
                expected(&sessions, &roles, ctx.now, ctx.check.limit)
            } else {
                Vec::new()
            };
            let unreadable = sessions
                .iter()
                .filter(|session| session.activity.is_none() && roles.contains(&session.role))
                .count();
            (signals, Value::Null, unreadable)
        }
        "session.ctx" => context(ctx, sessions)?,
        _ => return Err("unknown session check".into()),
    };
    let unreadable = unreadable + missing;
    Ok(Observation {
        blind: (unreadable > 0).then(|| format!("{unreadable} session readings are unavailable")),
        signals,
        data,
        complete: unreadable == 0,
    })
}

/// Read the local session inventory with optional context usage.
pub(super) fn read_sessions(
    ctx: &Context<'_>,
    usage: bool,
) -> Result<(Vec<Session>, usize), String> {
    #[cfg(target_os = "linux")]
    return local::read(ctx, usage);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (ctx, usage);
        Err("session census requires Linux".into())
    }
}

/// Report an active task with no recent session activity.
pub(super) fn silent(
    session: &Session,
    now: i64,
    limit: i64,
    urgent: i64,
) -> Result<Option<Signal>, String> {
    let Some(open) = session.open else {
        return Err("session task state unavailable".into());
    };
    if !open {
        return Ok(None);
    }
    let Some(at) = session.activity else {
        return Err("session activity unavailable".into());
    };
    let age = now.saturating_sub(at);
    if age < limit {
        return Ok(None);
    }
    let severity = match session.children {
        Some(true) if age < urgent => Severity::Info,
        Some(true) => Severity::Warn,
        Some(false) => Severity::Urgent,
        None => return Err("session children unavailable".into()),
    };
    let mut signal = Signal::new(&session.id, severity, "an open session task has gone quiet");
    signal.key = Some(format!("session.silent:{}", session.id));
    signal.evidence = json!({"session":session.id,"role":session.role,"age_seconds":age,"children":session.children});
    Ok(Some(signal))
}

/// Report expected roles without a recent live session.
pub(super) fn expected(
    sessions: &[Session],
    roles: &[String],
    now: i64,
    limit: i64,
) -> Vec<Signal> {
    roles
        .iter()
        .filter(|role| {
            !sessions.iter().any(|session| {
                &session.role == *role
                    && session
                        .activity
                        .is_none_or(|at| now.saturating_sub(at) <= limit)
            })
        })
        .map(|role| {
            let mut signal = Signal::new(
                role,
                Severity::Urgent,
                &format!("expected role {role} has no live and recent session"),
            );
            signal.key = Some(format!("session.expected:{role}"));
            signal
        })
        .collect()
}

/// Evaluate measured sessions and retain recent samples when a reading is temporarily unavailable.
fn context(
    ctx: &Context<'_>,
    sessions: Vec<Session>,
) -> Result<(Vec<Signal>, Value, usize), String> {
    let mut history: BTreeMap<String, Vec<Usage>> = if ctx.prior.is_null() {
        BTreeMap::new()
    } else {
        serde_json::from_value(ctx.prior.clone()).map_err(|_| "invalid session usage history")?
    };
    let mut signals = Vec::new();
    let mut next = BTreeMap::new();
    let mut unreadable = 0;
    for session in sessions {
        let mut samples = history.remove(&session.id).unwrap_or_default();
        let Some(usage) = session.usage.filter(|usage| usage.window > 0) else {
            unreadable += 1;
            samples.retain(|sample| (0..=1800).contains(&ctx.now.saturating_sub(sample.at)));
            if !samples.is_empty() {
                next.insert(session.id, samples);
            }
            continue;
        };
        samples.retain(|sample| {
            sample.at < usage.at
                && sample.window == usage.window
                && sample.used <= usage.used
                && usage.at.saturating_sub(sample.at) <= 1800
        });
        let old = samples.len().saturating_sub(5);
        samples.drain(..old);
        samples.push(usage);
        if let Some(signal) =
            session_context(&session.id, &samples, ctx.check.limit, ctx.check.urgent)
        {
            signals.push(signal);
        }
        next.insert(session.id, samples);
    }
    Ok((signals, json!(next), unreadable))
}

/// Check capacity and estimate how soon context will run out.
pub(super) fn session_context(
    id: &str,
    samples: &[Usage],
    warn: i64,
    urgent: i64,
) -> Option<Signal> {
    let first = samples.first()?;
    let last = samples.last()?;
    if last.window == 0 {
        return None;
    }
    let percent = 100.0 * last.used as f64 / last.window as f64;
    let delta = last.at.saturating_sub(first.at);
    let burned = last.used.saturating_sub(first.used);
    let projected_seconds = (burned > 0 && delta > 0)
        .then(|| last.window.saturating_sub(last.used) as f64 * delta as f64 / burned as f64);
    let severity =
        if percent >= urgent as f64 || projected_seconds.is_some_and(|seconds| seconds <= 1800.0) {
            Severity::Urgent
        } else if percent >= warn as f64 {
            Severity::Warn
        } else {
            return None;
        };
    let mut signal = Signal::new(
        id,
        severity,
        &format!("session context is {percent:.1}% used"),
    );
    signal.key = Some(format!("session.ctx:{id}"));
    signal.evidence = json!({"session":id,"percent":percent,"window":last.window,"projected_seconds_to_full":projected_seconds});
    Some(signal)
}
