//! Compile the registry's native review priorities for the source and packaged planner.
use pg_worker_core::review_split::REQUIRED_LEGS;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::Path,
};

#[derive(Deserialize)]
struct Registry {
    policy: Policy,
}

#[derive(Deserialize)]
struct Policy {
    spawner_review_order: Vec<Seat>,
    spawner_review_late: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Seat {
    Leg(String),
    Native { harness: Harness },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Harness {
    Codex,
}

impl Seat {
    fn key(&self) -> &str {
        match self {
            Self::Leg(id) => id,
            Self::Native {
                harness: Harness::Codex,
            } => "codex",
        }
    }
}

#[derive(Serialize)]
struct Order<'a> {
    ids: Vec<&'a str>,
    ranks: BTreeMap<&'a str, usize>,
    unlisted: usize,
}

impl<'a> Order<'a> {
    fn new(ids: Vec<&'a str>, late: &BTreeSet<&str>) -> Self {
        let unlisted = ids.len();
        let ranks = ids
            .iter()
            .enumerate()
            .map(|(index, &id)| {
                let rank = if late.contains(id) {
                    unlisted + 2 + index
                } else {
                    index
                };
                (id, rank)
            })
            .collect();
        Self {
            ids,
            ranks,
            unlisted,
        }
    }
}

#[derive(Serialize)]
struct Projection<'a> {
    native: Order<'a>,
    required: Order<'a>,
}

fn compile(policy: &Policy) -> Result<Projection<'_>, String> {
    let ids: Vec<&str> = policy.spawner_review_order.iter().map(Seat::key).collect();
    let late: BTreeSet<&str> = policy
        .spawner_review_late
        .iter()
        .map(String::as_str)
        .collect();
    let registered: BTreeSet<&str> = ids.iter().copied().collect();
    let slots = REQUIRED_LEGS
        .iter()
        .flat_map(|(choices, _)| choices.iter().copied());
    if ids.is_empty()
        || registered.len() != ids.len()
        || late.len() != policy.spawner_review_late.len()
        || !late.is_subset(&registered)
        || slots
            .clone()
            .any(|id| !registered.contains(id) || late.contains(id))
    {
        return Err("invalid spawner review order or required review seats".into());
    }
    let reserved: BTreeSet<&str> = slots.clone().collect();
    let required = slots
        .chain(ids.iter().copied().filter(|id| !reserved.contains(id)))
        .collect();
    Ok(Projection {
        native: Order::new(ids, &late),
        required: Order::new(required, &late),
    })
}

fn render(source: &str) -> Result<String, String> {
    let registry: Registry = serde_json::from_str(source).map_err(|error| error.to_string())?;
    let policy = compile(&registry.policy)?;
    serde_json::to_string_pretty(&policy).map_err(|error| error.to_string())
}

pub(crate) fn execute(args: &[String], out: &mut dyn Write) -> Result<(), String> {
    let [catalog] = args else {
        return Err("usage: pg-spawnd render-review-order CATALOG".into());
    };
    let source = std::fs::read_to_string(Path::new(catalog)).map_err(|error| error.to_string())?;
    writeln!(out, "{}", render(&source)?).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_review_order_matches_catalog() {
        let catalog = include_str!("../../../catalog/ai-registry.json");
        let projection = include_str!("../../../src/plangraph/config/spawner-review-order.json");
        assert_eq!(render(catalog).unwrap(), projection.trim_end());
    }

    #[test]
    fn policy_prioritizes_available_legs_and_preserves_required_slots() {
        let registry: Registry =
            serde_json::from_str(include_str!("../../../catalog/ai-registry.json")).unwrap();
        let policy = compile(&registry.policy).unwrap();
        let mut available = [
            "opencode-go-subq-savant",
            "opencode-go-muse-ember",
            "agy-gemini-4-hydrogen-high",
        ];
        available.sort_by_key(|leg| policy.native.ranks[leg]);
        assert_eq!(
            available,
            [
                "agy-gemini-4-hydrogen-high",
                "opencode-go-muse-ember",
                "opencode-go-subq-savant"
            ]
        );
        assert_eq!(
            policy.required.ids[..4],
            [
                "opencode-go-muse-ember",
                "opencode-meta-muse-ember",
                "opencode-go-subq-savant",
                "opencode-go-deepseek-v4-flash"
            ]
        );
        assert!(policy.native.unlisted + 1 < policy.native.ranks["agy-gemini-4-argon-low"]);
    }
}
