//! Review scope and runtime ceilings shared by routing, planning and supervision.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    num::{NonZeroU64, NonZeroUsize},
    sync::LazyLock,
};

/// Maximum changed lines and process wall time for one review leg.
#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct ReviewLegLimits {
    pub max_changed_lines: NonZeroUsize,
    pub wall_clock_seconds: NonZeroU64,
}

#[derive(Deserialize)]
struct Catalog {
    default: ReviewLegLimits,
    legs: BTreeMap<String, ReviewLegLimits>,
}

static CATALOG: LazyLock<Catalog> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../catalog/review-leg-limits.json"))
        .expect("review leg catalog contains positive limits")
});

impl ReviewLegLimits {
    /// Read the catalog budget for a leg, allowing routed limits to tighten either ceiling.
    pub fn for_leg(leg: &Value) -> Self {
        let mut limits = leg["id"]
            .as_str()
            .and_then(|id| CATALOG.legs.get(id))
            .copied()
            .unwrap_or(CATALOG.default);
        let requested = &leg["review_limits"];
        if let Some(lines) = requested["max_changed_lines"]
            .as_u64()
            .and_then(|lines| usize::try_from(lines).ok())
            .and_then(NonZeroUsize::new)
        {
            limits.max_changed_lines = limits.max_changed_lines.min(lines);
        }
        if let Some(seconds) = requested["wall_clock_seconds"]
            .as_u64()
            .and_then(NonZeroU64::new)
        {
            limits.wall_clock_seconds = limits.wall_clock_seconds.min(seconds);
        }
        limits
    }

    /// Return the smallest catalog scope limit when previewing before route selection.
    pub(crate) fn preview_changed_lines() -> usize {
        CATALOG
            .legs
            .values()
            .map(|leg| leg.max_changed_lines)
            .min()
            .map_or(CATALOG.default.max_changed_lines, |lines| {
                lines.min(CATALOG.default.max_changed_lines)
            })
            .get()
    }
}
