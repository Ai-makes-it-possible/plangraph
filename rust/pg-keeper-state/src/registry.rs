//! Keeper event order, replay classification, and exec-owner ordering fence.
use pyo3::{prelude::*, types::PyString};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lifecycle {
    Created,
    Claimed,
    Released,
    Submitted,
    ChangesRequested,
    ReviewWithdrawn,
    Reopened,
    ReviewPassed,
    Closed,
    LegacyState,
    Cancelled,
    StateSet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Replay {
    Lifecycle(Lifecycle),
    Defined,
    Delegated,
    Evidence,
    Priority,
    Heartbeat,
    Waiver,
    Run,
    Kind,
    Inert,
}

use self::Lifecycle::*;
use Replay::*;

/// The order is part of the Python EVENT_TYPES interface.
pub(crate) const EVENTS: &[(&str, Replay)] = &[
    ("item_created", Lifecycle(Created)),
    ("item_defined", Defined),
    ("premise_reconfirmed", Inert),
    ("claimed", Lifecycle(Claimed)),
    ("delegated", Delegated),
    ("released", Lifecycle(Released)),
    ("lease_expired", Lifecycle(Released)),
    ("evidence_added", Evidence),
    ("submitted", Lifecycle(Submitted)),
    ("changes_requested", Lifecycle(ChangesRequested)),
    ("review_verdict", Inert),
    ("review_passed", Lifecycle(ReviewPassed)),
    ("closed_on_decision", Lifecycle(Closed)),
    ("cancelled", Lifecycle(Cancelled)),
    ("priority_set", Priority),
    ("heartbeat", Heartbeat),
    ("waiver_set", Waiver),
    ("legacy_state_set", Lifecycle(LegacyState)),
    ("run_recorded", Run),
    ("answered", Lifecycle(Closed)),
    ("token_minted", Inert),
    ("outage_recorded", Inert),
    ("review_withdrawn", Lifecycle(ReviewWithdrawn)),
    ("item_reopened", Lifecycle(Reopened)),
    ("kind_set", Kind),
    ("state_set", Lifecycle(StateSet)),
    ("exec_owner_changed", Inert),
    ("oversight_token_minted", Inert),
    ("apply_granted", Inert),
    ("apply_revoked", Inert),
    ("question_asked", Inert),
    ("question_resolved", Inert),
    ("incident_appended", Inert),
];

/// Match kinds with tuple-style equality even for objects without a Rust UTF-8 representation.
pub(crate) fn classify(kind: &Bound<'_, PyAny>) -> PyResult<Option<Replay>> {
    if let Some(text) = kind
        .cast_exact::<PyString>()
        .ok()
        .and_then(|s| s.to_str().ok())
    {
        return Ok(EVENTS
            .iter()
            .find(|(name, _)| *name == text)
            .map(|(_, replay)| *replay));
    }
    for (name, replay) in EVENTS {
        if PyString::new(kind.py(), name).as_any().eq(kind)? {
            return Ok(Some(*replay));
        }
    }
    Ok(None)
}
