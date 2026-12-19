//! Rank resolved candidates for authorized stored cards and spawn plans.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[path = "order.rs"]
mod order;
pub(super) use order::FinalOrder;

#[derive(Deserialize)]
struct Leg {
    id: String,
    family: String,
    tier: String,
    windows: Vec<String>,
    max_request_tokens: Option<u64>,
    #[serde(default)]
    trains_on_data: Option<bool>,
    #[serde(default)]
    web_access: bool,
    #[serde(default)]
    tool_mode: String,
    #[serde(default)]
    claude_family: bool,
}

#[derive(Deserialize)]
struct Candidate(Leg, bool, bool, Option<String>, usize);

#[derive(Deserialize)]
pub(super) struct CardRoute {
    candidates: Vec<Candidate>,
    effective: u64,
    window_class: String,
    window_share: u64,
    window_limit: u64,
    share_percent: u64,
    serving_windows: Vec<String>,
    per_leg: bool,
    largest_window: String,
    research: bool,
    no_train: bool,
    low_risk: bool,
    web_required: bool,
    role: Option<String>,
    unavailable: BTreeSet<String>,
    exclude_families: BTreeSet<String>,
    low_risk_only: BTreeSet<String>,
    writer_order: Vec<String>,
    tiers: Vec<String>,
    reasons: Vec<String>,
    unbound: BTreeMap<String, usize>,
}

#[derive(Serialize)]
pub(super) struct RankedCard {
    eligible: Vec<usize>,
    reasons: Vec<String>,
    dropped: Vec<(String, usize)>,
}

impl CardRoute {
    /// Preserve first-observed refusal order and use admitted rows only for ranking.
    pub(super) fn rank(mut self) -> Result<RankedCard, String> {
        let mut dropped: Vec<_> = std::mem::take(&mut self.unbound).into_iter().collect();
        let mut notes = Vec::new();
        let mut eligible = Vec::new();
        for (index, candidate) in self.candidates.iter().enumerate() {
            if let Some(reason) = self.skip(candidate, &mut notes) {
                match dropped.iter_mut().find(|(why, _)| *why == reason) {
                    Some((_, count)) => *count += 1,
                    None => dropped.push((reason, 1)),
                }
            } else {
                eligible.push((self.key(candidate, index)?, index));
            }
        }
        eligible.sort_by_key(|(key, _)| *key);
        self.reasons.extend(
            dropped
                .iter()
                .map(|(why, count)| format!("excluded {count} legs: {why}")),
        );
        self.reasons.extend(notes);
        Ok(RankedCard {
            eligible: eligible.into_iter().map(|(_, index)| index).collect(),
            reasons: self.reasons,
            dropped,
        })
    }

    /// Apply the card's risk, operability and context constraints.
    fn skip(&self, candidate: &Candidate, notes: &mut Vec<String>) -> Option<String> {
        let Candidate(leg, active, implement_excluded, unmet_need, _) = candidate;
        let role = self.role.as_deref();
        if !active {
            return Some("disabled".into());
        }
        if role == Some("implement") && *implement_excluded {
            return Some("excluded_family".into());
        }
        if matches!(role, Some("implement" | "review"))
            && !self.low_risk
            && self.low_risk_only.contains(&leg.id)
        {
            return Some("low_risk_only".into());
        }
        if self.unavailable.contains(&leg.id) {
            return Some("unavailable".into());
        }
        if self.exclude_families.contains(&leg.family) {
            return Some("excluded_family".into());
        }
        if let Some(need) = unmet_need {
            return Some(format!("needs_{need}"));
        }
        if self.no_train && leg.trains_on_data == Some(true) {
            return Some("trains_on_data".into());
        }
        if self.research && self.web_required && !(leg.web_access && leg.tool_mode == "tools") {
            return Some("web_access_unavailable".into());
        }
        self.context_skip(leg, notes).map(str::to_owned)
    }

    /// Compare the usable pack window and the resolved leg's full request cap.
    fn context_skip(&self, leg: &Leg, notes: &mut Vec<String>) -> Option<&'static str> {
        let bound = leg.max_request_tokens.filter(|_| {
            self.per_leg
                && (self.research || self.window_class == self.largest_window)
                && self
                    .serving_windows
                    .iter()
                    .any(|window| leg.windows.contains(window))
        });
        if let Some(limit) = bound {
            if self.effective > limit {
                notes.push(format!("{}: max_request_tokens {limit}", leg.id));
                return Some("max_request_tokens");
            }
        }
        if self.per_leg {
            if let Some(max) = leg.max_request_tokens {
                if bound.is_none()
                    && (self.research
                        || u128::from(self.effective) * 100
                            > u128::from(self.share_percent) * u128::from(max))
                {
                    return Some("window_class");
                }
            }
        }
        if (!self.per_leg || leg.max_request_tokens.is_none())
            && !leg.windows.contains(&self.window_class)
        {
            return Some("window_class");
        }
        if bound.is_none() && self.effective > self.window_share {
            notes.push(format!(
                "{}: {}% of {} is {} tokens",
                leg.id, self.share_percent, self.window_class, self.window_share
            ));
            return Some("over_window_share");
        }
        leg.max_request_tokens
            .filter(|&max| self.effective > max)
            .map(|_| "max_request_tokens")
    }

    /// Use the supplied tier index and operator priorities without reordering equal candidates.
    fn key(
        &self,
        candidate: &Candidate,
        index: usize,
    ) -> Result<(bool, bool, usize, usize, usize), String> {
        let Candidate(leg, _, _, _, review_priority) = candidate;
        let tier = self
            .tiers
            .iter()
            .position(|tier| tier == &leg.tier)
            .ok_or_else(|| "unregistered payment tier".to_owned())?;
        let subq_bias = (self.effective > self.window_limit) != (leg.family == "subq");
        Ok(match self.role.as_deref() {
            Some("implement") => {
                let priority = self
                    .writer_order
                    .iter()
                    .position(|id| id == &leg.id)
                    .unwrap_or(self.writer_order.len());
                (priority != 0, false, priority, tier, index)
            }
            Some("review") => (subq_bias, false, tier, *review_priority, index),
            Some("research") => (leg.claude_family, subq_bias, tier, 0, index),
            _ => (false, false, tier, 0, index),
        })
    }
}
