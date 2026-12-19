//! Order admitted route legs after the benchmark pass.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
struct Leg(String, String, String, bool, usize, bool, bool);

#[derive(Deserialize)]
pub(in crate::dispatch_catalog_input) struct FinalOrder {
    legs: Vec<Leg>,
    role: String,
    large_context: bool,
    source: String,
    native_review: bool,
    sensitive_review: bool,
    has_diff: bool,
    writers: BTreeSet<String>,
    writer_order: Vec<String>,
    tiers: Vec<String>,
    input_order: Vec<String>,
    review_order: Vec<String>,
    last_review: BTreeSet<String>,
    low_risk_only: BTreeSet<String>,
    claude_fallbacks: Vec<String>,
}

#[derive(Serialize)]
pub(in crate::dispatch_catalog_input) struct FinalRoute {
    order: Vec<usize>,
    source: String,
}

impl FinalOrder {
    /// Order admitted rows using benchmark placement first and the role's final policy second.
    pub(in crate::dispatch_catalog_input) fn rank(self) -> Result<FinalRoute, String> {
        let mut order: Vec<_> = (0..self.legs.len()).collect();
        if matches!(self.role.as_str(), "implement" | "review") {
            let tiers = self
                .legs
                .iter()
                .map(|leg| {
                    self.tiers
                        .iter()
                        .position(|tier| tier == &leg.2)
                        .ok_or_else(|| "unregistered payment tier".to_owned())
                })
                .collect::<Result<Vec<_>, _>>()?;
            if self.role == "implement" {
                order.sort_by_key(|&index| {
                    let priority = self
                        .writer_order
                        .iter()
                        .position(|id| id == &self.legs[index].0)
                        .unwrap_or(self.writer_order.len());
                    (priority, tiers[index])
                });
            } else {
                self.restore_siblings(&mut order);
                order.sort_by_key(|&index| {
                    let Leg(_, family, _, _, priority, _, scored) = &self.legs[index];
                    (
                        self.large_context != (family == "subq"),
                        tiers[index],
                        !scored,
                        if *scored { 0 } else { *priority },
                    )
                });
            }
        }
        if self.native_review {
            self.native(&mut order);
        }
        if matches!(self.role.as_str(), "orchestrate" | "research") {
            order.sort_by_key(|&index| {
                let Leg(id, family, _, claude, ..) = &self.legs[index];
                let bias = self.role == "research" && self.large_context != (family == "subq");
                let priority = self
                    .claude_fallbacks
                    .iter()
                    .position(|fallback| fallback == id)
                    .unwrap_or(0);
                (bias, *claude, priority)
            });
        }
        let source = if self.native_review {
            "operator-order".into()
        } else {
            self.source
        };
        Ok(FinalRoute { order, source })
    }

    /// Restore the table's sibling order without lending measured positions to unmeasured rows.
    fn restore_siblings(&self, order: &mut [usize]) {
        let input: BTreeMap<_, _> = self
            .input_order
            .iter()
            .enumerate()
            .map(|(index, id)| (id, index))
            .collect();
        let mut slots: BTreeMap<_, Vec<usize>> = BTreeMap::new();
        for (position, &index) in order.iter().enumerate() {
            let Leg(_, family, tier, _, _, measured_slot, _) = &self.legs[index];
            if *measured_slot {
                slots.entry((family, tier)).or_default().push(position);
            }
        }
        for positions in slots.into_values() {
            let mut siblings = positions
                .iter()
                .map(|&position| order[position])
                .collect::<Vec<_>>();
            siblings.sort_by_key(|&index| {
                input
                    .get(&self.legs[index].0)
                    .copied()
                    .unwrap_or(usize::MAX)
            });
            for (position, index) in positions.into_iter().zip(siblings) {
                order[position] = index;
            }
        }
    }

    /// Apply operator review order and promote the admitted Claude fallback for sensitive reviews.
    fn native(&self, order: &mut [usize]) {
        let end = self.review_order.len();
        order.sort_by_key(|&index| {
            let Leg(id, family, ..) = &self.legs[index];
            let place = self.review_order.iter().position(|leg| leg == id);
            let priority = if self.last_review.contains(id) {
                end + 2 + place.unwrap_or(end)
            } else {
                place.unwrap_or(end + usize::from(self.low_risk_only.contains(id)))
            };
            (!(self.large_context && family == "subq"), priority)
        });
        if self.sensitive_review && !(self.has_diff && self.writers.contains("openai")) {
            if let Some(&preferred) = order
                .iter()
                .find(|&&index| self.claude_fallbacks.contains(&self.legs[index].0))
            {
                let preferred = &self.legs[preferred].0;
                order.sort_by_key(|&index| &self.legs[index].0 != preferred);
            }
        }
    }
}
