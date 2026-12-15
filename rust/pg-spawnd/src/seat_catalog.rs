//! Catalog review quotas and the identity shared by their live runs and reservations.
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

#[derive(Deserialize)]
struct Catalog {
    policy: SeatPolicy,
}

#[derive(Deserialize)]
struct SeatPolicy {
    review_concurrency: Vec<Rule>,
}

#[derive(Deserialize)]
struct Rule {
    provider: String,
    harness: String,
    model_namespace: Option<String>,
    tier: String,
    scope: Scope,
    seats: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Scope {
    Plan,
    Model,
}

pub(super) struct Bucket {
    pub(super) key: String,
    pub(super) limit: usize,
    pub(super) provider: Option<&'static str>,
}

impl Bucket {
    /// Match existing records, including routes planned before catalog admission.
    pub(super) fn contains(&self, leg: &Value) -> bool {
        if self.provider.is_some() {
            catalog_bucket(leg).is_some_and(|bucket| bucket.key == self.key)
        } else {
            leg["id"] == self.key
        }
    }
}

/// Match the route tier explicitly. Promotional model names on a paid account can end in "-free".
pub(super) fn catalog_bucket(leg: &Value) -> Option<Bucket> {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    let catalog = CATALOG.get_or_init(|| {
        serde_json::from_str(include_str!("../../../catalog/ai-registry.json"))
            .expect("checked-in seat catalog")
    });
    let model = leg["model"].as_str()?;
    let namespace = model.split_once('/').map(|(provider, _)| provider);
    let harness = leg["harness"].as_str()?;
    let tier = leg["tier"].as_str()?;
    let rule = catalog.policy.review_concurrency.iter().find(|rule| {
        rule.harness == harness
            && rule.tier == tier
            && rule
                .model_namespace
                .as_deref()
                .is_none_or(|ns| namespace == Some(ns))
    })?;
    let member = match rule.scope {
        Scope::Plan => "",
        Scope::Model => model,
    };
    // Keep slot names bounded while retaining the identity of models that differ in punctuation.
    let key = Sha256::digest([&*rule.provider, tier, member].join("\0"));
    Some(Bucket {
        key: format!("catalog-{key:x}"),
        limit: rule.seats,
        provider: Some(&rule.provider),
    })
}

/// Read the serving provider from the catalog or from the routed model namespace.
pub(super) fn provider(leg: &Value) -> Option<&str> {
    if let Some(provider) = catalog_bucket(leg).and_then(|bucket| bucket.provider) {
        return Some(provider);
    }
    leg["model"]
        .as_str()
        .and_then(|model| model.split_once('/').map(|(namespace, _)| namespace))
        .or_else(|| leg["harness"].as_str())
}
