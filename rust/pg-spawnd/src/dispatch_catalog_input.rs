//! Project one catalog snapshot into the planner's cost and intelligence inputs.

#[path = "dispatch_catalog_input/keeper.rs"]
mod keeper;

use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{Read, Write},
};

#[derive(Deserialize)]
struct Row {
    id: Option<String>,
    model_id: Option<String>,
    provider_id: Option<String>,
    harness: Option<String>,
    upstream_id: Option<String>,
    #[serde(default)]
    tier: Value,
    #[serde(default)]
    aa_intelligence: Value,
}

#[derive(Deserialize)]
struct Leg {
    id: String,
    model: String,
    harness: String,
    #[serde(default)]
    roles: Vec<String>,
}

#[derive(Deserialize)]
struct Snapshot {
    rows: Vec<Row>,
    legs: Vec<Leg>,
    #[serde(default)]
    served: BTreeSet<String>,
    #[serde(default)]
    skipped: BTreeMap<String, Value>,
}

fn present(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|value| !value.is_empty())
}

fn bindings(rows: &[Row]) -> BTreeMap<String, &Row> {
    let mut current: BTreeMap<_, _> = rows
        .iter()
        .filter_map(|row| {
            let id = present(&row.id).or_else(|| present(&row.model_id))?;
            Some((id.to_owned(), row))
        })
        .collect();
    for row in rows {
        let provider = present(&row.provider_id).or_else(|| present(&row.harness));
        if let (Some(provider), Some(upstream)) = (provider, present(&row.upstream_id)) {
            current
                .entry(format!("{provider}/{upstream}"))
                .or_insert(row);
        }
    }
    current
}

fn score<'a>(leg: &Leg, current: &BTreeMap<String, &'a Row>) -> &'a Value {
    let qualified = if leg.model.contains('/') {
        leg.model.clone()
    } else {
        format!("{}/{}", leg.harness, leg.model)
    };
    let registered = match leg.id.as_str() {
        "cx-gpt-6.2-sol-medium" | "cx-gpt-6.2-astra" => Some("cxa/gpt-6-sol-xhigh"),
        "agy-gemini-4-argon-low" | "agy-gemini-4-argon-medium" => {
            Some("gemini/gemini-4-argon-high")
        }
        _ => None,
    };
    let resolved = [
        Some(leg.model.as_str()),
        Some(qualified.as_str()),
        registered,
    ]
    .into_iter()
    .flatten()
    .filter_map(|key| current.get(key).copied().map(|row| &row.aa_intelligence))
    .find(|score| !score.is_null());
    resolved.unwrap_or(&Value::Null)
}

/// Produce role-compatible routing facts without reading or changing the supplying catalog.
pub(crate) fn execute(
    args: &[String],
    input: impl Read,
    out: &mut dyn Write,
) -> Result<(), String> {
    if args == ["route-card"] {
        let request: keeper::CardRoute =
            serde_json::from_reader(input).map_err(|error| error.to_string())?;
        serde_json::to_writer(&mut *out, &request.rank()?).map_err(|error| error.to_string())?;
        return writeln!(out).map_err(|error| error.to_string());
    }
    if args == ["final-order"] {
        let request: keeper::FinalOrder =
            serde_json::from_reader(input).map_err(|error| error.to_string())?;
        return writeln!(out, "{}", json!(request.rank()?)).map_err(|error| error.to_string());
    }
    let mode = match args {
        [mode] if matches!(mode.as_str(), "tiers" | "scores" | "writer-snapshot") => mode,
        _ => return Err(
            "routing-catalog requires tiers, scores, writer-snapshot, route-card or final-order"
                .into(),
        ),
    };
    let result = if mode == "tiers" {
        let rows: Vec<Row> = serde_json::from_reader(input).map_err(|error| error.to_string())?;
        Value::Object(
            bindings(&rows)
                .into_iter()
                .map(|(key, row)| (key, row.tier.clone()))
                .collect(),
        )
    } else {
        let snapshot: Snapshot =
            serde_json::from_reader(input).map_err(|error| error.to_string())?;
        let current = bindings(&snapshot.rows);
        if mode == "scores" {
            Value::Object(
                snapshot
                    .legs
                    .iter()
                    .map(|leg| (leg.id.clone(), score(leg, &current).clone()))
                    .collect(),
            )
        } else {
            Value::Array(writer_snapshot(&snapshot, &current))
        }
    };
    writeln!(out, "{result}").map_err(|error| error.to_string())
}

fn writer_snapshot(snapshot: &Snapshot, current: &BTreeMap<String, &Row>) -> Vec<Value> {
    snapshot
        .legs
        .iter()
        .filter(|leg| leg.roles.iter().any(|role| role == "implement"))
        .map(|leg| {
            let served = snapshot.served.contains(&leg.id);
            let reason = if served {
                None
            } else {
                snapshot.skipped.get(&leg.id)
            };
            json!({"id":leg.id,"aa_intelligence":score(leg,current),"served":served,
                "unavailable_reason":reason})
        })
        .collect()
}
