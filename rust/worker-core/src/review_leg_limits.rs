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

impl Catalog {
    /// Find the tightest changed-line limit before a route has chosen its legs.
    fn preview_changed_lines(&self) -> usize {
        self.legs
            .values()
            .map(|leg| leg.max_changed_lines)
            .min()
            .map_or(self.default.max_changed_lines, |lines| {
                lines.min(self.default.max_changed_lines)
            })
            .get()
    }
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
        CATALOG.preview_changed_lines()
    }
}

/// Keep the default, configured leg and routed caps in the established precedence order.
#[test]
fn round3_review_leg_limits_only_tighten_catalog_values() {
    let read = |leg| {
        let limits = ReviewLegLimits::for_leg(&leg);
        (
            limits.max_changed_lines.get(),
            limits.wall_clock_seconds.get(),
        )
    };
    let leg = "opencode-go-subq-savant";
    assert_eq!(read(serde_json::json!({"id":"unknown"})), (400, 2700));
    assert_eq!(read(serde_json::json!({"id":leg})), (400, 2400));
    assert_eq!(
        read(
            serde_json::json!({"id":leg,"review_limits":{"max_changed_lines":100,"wall_clock_seconds":45}})
        ),
        (100, 45)
    );
    assert_eq!(
        read(
            serde_json::json!({"id":leg,"review_limits":{"max_changed_lines":800,"wall_clock_seconds":3600}})
        ),
        (400, 2400)
    );
    assert_eq!(ReviewLegLimits::preview_changed_lines(), 400);
    let catalog: Catalog = serde_json::from_value(serde_json::json!({
        "default": {"max_changed_lines": 400, "wall_clock_seconds": 2700},
        "legs": {
            "narrow": {"max_changed_lines": 80, "wall_clock_seconds": 800},
            "wide": {"max_changed_lines": 600, "wall_clock_seconds": 3000},
        },
    }))
    .unwrap();
    assert_eq!(catalog.preview_changed_lines(), 80);
}
