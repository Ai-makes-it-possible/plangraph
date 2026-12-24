//! Assemble an authorized phase plan from its routed card and readiness facts.

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::{collections::BTreeSet, io::Read};

#[derive(Deserialize, Serialize)]
struct Card {
    key: String,
    ready: bool,
    route: Value,
    start_allowed: bool,
    #[serde(default)]
    deferred: bool,
    #[serde(flatten)]
    evidence: Map<String, Value>,
}

#[derive(Deserialize, Serialize)]
struct Overlap {
    a: String,
    b: String,
    path_a: String,
    path_b: String,
}

#[derive(Deserialize)]
struct PhaseFacts {
    phase: String,
    review_method: Value,
    review_scope: String,
    leg_count: usize,
    cards: Vec<Card>,
    overlaps: Vec<Overlap>,
    skipped: Vec<Value>,
    busy: Vec<Value>,
}

#[derive(Deserialize)]
struct PhaseCards {
    cards: Vec<Card>,
}

fn startable(cards: &[Card]) -> impl Iterator<Item = &str> {
    cards.iter().filter_map(|card| {
        (card.ready && !card.route.is_null() && !card.deferred && card.start_allowed)
            .then_some(card.key.as_str())
    })
}

/// Preserve the admitted card and overlap order while deferring later conflicting cards.
pub(super) fn phase_plan(input: impl Read) -> Result<Value, String> {
    let mut facts: PhaseFacts =
        serde_json::from_reader(input).map_err(|error| error.to_string())?;
    let deferred: BTreeSet<_> = facts.overlaps.iter().map(|overlap| &overlap.b).collect();
    for card in &mut facts.cards {
        card.deferred = deferred.contains(&card.key);
    }
    let blocked = if facts.leg_count == 0 {
        vec!["no opencode leg"]
    } else {
        vec![]
    };
    let ready = blocked.is_empty() && startable(&facts.cards).next().is_some();
    Ok(json!({
        "phase":facts.phase, "review_method":facts.review_method, "review_scope":facts.review_scope,
        "ready":ready, "blocked":blocked, "cards":facts.cards,
        "overlaps":facts.overlaps, "skipped":facts.skipped, "busy":facts.busy,
    }))
}

/// Return the plan's startable keys using the same eligibility rule as phase assembly.
pub(super) fn phase_startable(input: impl Read) -> Result<Value, String> {
    let plan: PhaseCards = serde_json::from_reader(input).map_err(|error| error.to_string())?;
    Ok(json!(startable(&plan.cards).collect::<Vec<_>>()))
}
