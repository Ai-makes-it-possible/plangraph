//! Lays OmniRoute's limits and the recorded evidence over the admitted adapter plan.
//!
//! The adapter lists the legs and their tiers. This reorders the positions of one tier by
//! health and drops legs that are OPEN. It adds no leg and never drops the last one. Switch
//! `health` (off, shadow, on); `on` needs `route_gate` on. Off and shadow answer with the
//! adapter's bytes.

use crate::{
    errors::ToolError,
    provider_state::{self, deadline, Snapshot, Source},
    provider_state_config::{self, Binding, Defaults, Settings},
};
use pg_worker_core::{
    health::{family_floor, order_legs, Health, LegInfo, Row, State, UntilSrc},
    health_until::{fold_with_provider, ProviderState},
    hosts::Role,
};
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Mode {
    #[default]
    Off,
    Shadow,
    On,
}

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shadow => "shadow",
            Self::On => "on",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Switch {
    requested: Mode,
    effective: Mode,
    route_gate: Mode,
}

/// The process override wins, even when it is not a known value; then the file's string or
/// per-role string. Anything else is off.
fn switch(env: Option<&str>, gate_env: Option<&str>, path: &Path, role: &str) -> Switch {
    let read = |env: Option<&str>, key| {
        let value = env
            .map(str::to_owned)
            .or_else(|| crate::leg_ref::switch_value(path, key, role));
        match value.as_deref() {
            Some("shadow") => Mode::Shadow,
            Some("on") => Mode::On,
            _ => Mode::Off,
        }
    };
    let requested = read(env, "health");
    let route_gate = read(gate_env, "route_gate");
    // Single-flight probes of a half-open leg need the route gate's slot.
    let effective = if requested == Mode::On && route_gate != Mode::On {
        Mode::Off
    } else {
        requested
    };
    Switch {
        requested,
        effective,
        route_gate,
    }
}

struct Leg {
    info: LegInfo,
    tier: String,
    id: String,
    binding: Option<Binding>,
}

/// The plan's legs as the fold sees them, keyed by position so that two equal IDs stay two.
fn plan_legs(plan: &Value, settings: &Settings) -> Option<Vec<Leg>> {
    plan["legs"]
        .as_array()?
        .iter()
        .enumerate()
        .map(|(position, leg)| {
            let id = leg["id"].as_str()?.to_owned();
            let model = leg["model"].as_str()?.to_owned();
            let key = crate::health_report::witness_leg_key(leg)?;
            let route = leg["route_key"].as_str().unwrap_or(&key).to_owned();
            let binding = settings.legs.get(&id).filter(|binding| {
                binding.model == model && leg["harness"].as_str() == Some(&binding.harness)
            });
            Some(Leg {
                info: LegInfo {
                    leg_key: position.to_string(),
                    family: leg["family"].as_str().unwrap_or(&id).to_owned(),
                    tier: 0,
                    route_key: route,
                    model: key,
                },
                tier: leg["tier"].as_str().unwrap_or("").to_owned(),
                binding: binding.cloned(),
                id,
            })
        })
        .collect()
}

/// The later of the leg's breaker and window limits in its own gateway's answer.
fn limit(binding: &Binding, snapshot: &Snapshot) -> Option<ProviderState> {
    [
        binding.breaker.clone().map(Source::Breaker),
        binding.window_model.clone().map(Source::Window),
    ]
    .into_iter()
    .flatten()
    .filter_map(|source| snapshot.get(&source))
    .max_by_key(|state| deadline(state))
    .cloned()
}

struct Projection {
    healths: Vec<Health>,
    /// Positions of the surviving legs in their new order.
    kept: Vec<usize>,
    dropped: Vec<usize>,
    all_open: bool,
    would_reorder: bool,
}

fn project(
    legs: &[Leg],
    role: Role,
    rows: &[Row],
    limits: &[Option<ProviderState>],
    now: i64,
) -> Projection {
    let infos: Vec<LegInfo> = legs.iter().map(|leg| leg.info.clone()).collect();
    let healths: Vec<(String, Health)> = infos
        .iter()
        .zip(limits)
        .map(|(info, limit)| {
            let health = fold_with_provider(
                &info.model,
                &info.route_key,
                role,
                rows,
                now,
                limit.as_ref(),
            );
            (info.leg_key.clone(), health)
        })
        .collect();
    let healths = family_floor(&healths, &infos, role);
    let mut tiers = BTreeMap::<&str, Vec<usize>>::new();
    for (position, leg) in legs.iter().enumerate() {
        tiers.entry(&leg.tier).or_default().push(position);
    }
    let mut order: Vec<usize> = (0..legs.len()).collect();
    for positions in tiers.values() {
        let tier: Vec<LegInfo> = positions.iter().map(|&at| infos[at].clone()).collect();
        for (&at, leg) in positions.iter().zip(order_legs(&tier, &healths, role)) {
            order[at] = leg.leg_key.parse().expect("a position");
        }
    }
    let healths: Vec<Health> = healths.into_iter().map(|(_, health)| health).collect();
    let open = |at: &usize| healths[*at].state == State::Open;
    let all_open = !legs.is_empty() && order.iter().all(open);
    // With every leg closed to us the adapter's plan stands: the last leg is never dropped.
    let (kept, dropped) = if all_open {
        ((0..legs.len()).collect(), Vec::new())
    } else {
        let kept: Vec<usize> = order.into_iter().filter(|at| !open(at)).collect();
        let dropped = (0..legs.len()).filter(open).collect();
        (kept, dropped)
    };
    let would_reorder = kept.windows(2).any(|pair| pair[0] > pair[1]);
    Projection {
        healths,
        kept,
        dropped,
        all_open,
        would_reorder,
    }
}

/// Why a leg is not simply closed, as fixed codes: no response text, address or path.
fn cause(health: &Health) -> String {
    if health.until_src == Some(UntilSrc::OmniRoute) {
        "provider_limit".into()
    } else {
        health
            .reason
            .map_or("evidence", |class| class.as_str())
            .into()
    }
}

/// The recorded outcomes that name their leg, route and role; `None` when they cannot be read.
fn evidence_rows(state: &Path) -> Option<Vec<Row>> {
    let evidence = crate::health_report_rows::read_rows(state).ok()?;
    Some(
        crate::health_report_rows::corrected(&crate::records::list_runs(state), &evidence)
            .iter()
            .filter(|row| {
                // The report's placeholders must never suspend a leg.
                row["leg_key"].is_string()
                    && row["route_key"].is_string()
                    && serde_json::from_value::<Role>(row["role"].clone()).is_ok()
            })
            .filter_map(crate::health_report::health_row)
            .collect(),
    )
}

fn configured(role: &str) -> (Switch, Value) {
    let root = crate::prompt::config_root();
    let path = root.join("reliability.json");
    // An override that is not text is still an override, and an invalid one.
    let env = |name| std::env::var_os(name).map(|v| v.to_string_lossy().into_owned());
    let switch = switch(
        env("PLANGRAPH_RELIABILITY_HEALTH").as_deref(),
        env("PLANGRAPH_RELIABILITY_ROUTE_GATE").as_deref(),
        &path,
        role,
    );
    let config = std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null);
    (switch, config)
}

fn settings(config: &Value) -> Settings {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    provider_state_config::settings(
        config,
        home.as_deref(),
        Defaults {
            endpoint: crate::gateway_witness::configured_endpoint(),
            credential: crate::gateway_witness::default_credential_path(),
        },
    )
}

/// The plan text to answer with for this role's automatic route.
pub(crate) fn apply(state: &Path, role: &str, text: String) -> Result<String, ToolError> {
    let (switch, config) = configured(role);
    if switch.requested == Mode::Off {
        return Ok(text);
    }
    let (Ok(mut plan), Ok(fold_role)) = (
        serde_json::from_str::<Value>(&text),
        serde_json::from_value::<Role>(json!(role)),
    ) else {
        return Ok(text);
    };
    let settings = if switch.effective == Mode::Off {
        Settings::default()
    } else {
        settings(&config)
    };
    let Some(legs) = plan_legs(&plan, &settings) else {
        return Ok(text);
    };
    let clock = || chrono::Utc::now().timestamp();
    let started = clock();
    let original: Vec<&str> = legs.iter().map(|leg| leg.id.as_str()).collect();
    let mut row = json!({"version": 1, "ts": started, "role": role,
        "requested_mode": switch.requested.name(), "effective_mode": switch.effective.name(),
        "route_gate": switch.route_gate.name(), "status": "activation_refused",
        "original_leg_ids": original, "projected_leg_ids": [], "would_reorder": false,
        "would_drop": [], "causes": []});
    if switch.effective == Mode::Off {
        crate::overlay_diagnostics::append_decision(state, started, &row);
        return Ok(text);
    }
    let mut snapshots = BTreeMap::new();
    for binding in legs.iter().filter_map(|leg| leg.binding.as_ref()) {
        if let Some(gateway) = settings.gateways.get(&binding.gateway) {
            snapshots
                .entry(binding.gateway.clone())
                .or_insert_with(|| provider_state::snapshot(&binding.gateway, gateway));
        }
    }
    let read = |binding: &Binding| snapshots.get(&binding.gateway)?.as_ref();
    let limits: Vec<_> = legs
        .iter()
        .map(|leg| limit(leg.binding.as_ref()?, read(leg.binding.as_ref()?)?))
        .collect();
    let rows = evidence_rows(state);
    // Taken after the reads: a limit they first saw must not lie in the fold's future.
    let now = clock();
    row["ts"] = json!(now);
    let projection = project(
        &legs,
        fold_role,
        rows.as_deref().unwrap_or_default(),
        &limits,
        now,
    );
    let provider_read = snapshots.values().any(Option::is_some);
    let mut causes = Vec::new();
    for (leg, health) in legs.iter().zip(&projection.healths) {
        if health.state != State::Closed {
            causes.push(json!({"leg_id": leg.id, "reason": cause(health),
                "state": format!("{:?}", health.state).to_lowercase()}));
        }
        if leg.binding.as_ref().is_some_and(|b| read(b).is_none()) {
            causes.push(json!({"leg_id": leg.id, "state": "unknown",
                "reason": "provider_unavailable"}));
        }
        if rows.is_none() {
            causes.push(json!({"leg_id": leg.id, "state": "unknown",
                "reason": "evidence_unavailable"}));
        }
    }
    let ids = |positions: &[usize]| positions.iter().map(|&at| original[at]).collect::<Vec<_>>();
    let unavailable = projection.all_open || (rows.is_none() && !provider_read);
    row["status"] = json!(if unavailable {
        "unavailable"
    } else {
        "computed"
    });
    // An all-OPEN plan has no candidate, although the plan itself is left alone.
    row["projected_leg_ids"] = json!(if projection.all_open {
        Vec::new()
    } else {
        ids(&projection.kept)
    });
    row["would_reorder"] = json!(projection.would_reorder);
    row["would_drop"] = json!(ids(&projection.dropped));
    row["causes"] = json!(causes);
    crate::overlay_diagnostics::append_decision(state, now, &row);
    if switch.effective != Mode::On || (projection.dropped.is_empty() && !projection.would_reorder)
    {
        return Ok(text);
    }
    crate::overlay_rewrite::rewrite(&mut plan, &projection.kept, &ids(&projection.dropped));
    Ok(plan.to_string())
}

#[cfg(test)]
#[path = "overlay_tests.rs"]
mod tests;
