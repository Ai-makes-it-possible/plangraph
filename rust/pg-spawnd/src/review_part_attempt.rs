use super::{Attempt, HEDGE_SECONDS};
use crate::review_part_scope::ScopePlan;
use crate::review_split::{seat_verdict, SeatVerdict};
use pg_worker_core::review_split::ReviewLimits;
use serde_json::{json, Value};
use std::{collections::BTreeMap, path::Path};

/// Reserve configured capacity without waiting. Pinned family slots default to one seat.
pub(super) fn seat_policy(route: &Value, pinned_families: bool) -> Value {
    let mut policy = route["seat_admission"]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let mut limits = policy
        .remove("legs")
        .and_then(|limits| limits.as_object().cloned())
        .unwrap_or_default();
    if pinned_families {
        for leg in route["legs"].as_array().into_iter().flatten() {
            if let Some(id) = leg["id"].as_str() {
                limits.entry(id).or_insert(json!(1));
            }
        }
    }
    policy.insert("legs".into(), Value::Object(limits));
    policy.insert("queue_wait_seconds".into(), json!(0));
    Value::Object(policy)
}

/// Recognize a reviewer that could not read its assigned evidence.
pub(super) fn missing_scope(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    [
        "could not read the diff",
        "couldn't read the diff",
        "could not access the diff",
        "no diff was provided",
        "diff was unavailable",
        "could not run any tools",
        "all tool calls were refused",
        "could not see the diff",
    ]
    .iter()
    .any(|message| text.contains(message))
}

fn usable_verdict(state: &Path, record: &Value) -> Option<SeatVerdict> {
    match seat_verdict(state, record) {
        Some(SeatVerdict::Pass) => Some(SeatVerdict::Pass),
        Some(SeatVerdict::RequestChanges) => {
            let tail = record["stdout_tail"].as_str().unwrap_or("");
            (!missing_scope(tail)
                && !crate::review_artifacts::review_text(state, record)
                    .is_ok_and(|text| missing_scope(&text)))
            .then_some(SeatVerdict::RequestChanges)
        }
        _ => None,
    }
}

/// Read the best verdict, latest attempt and active start from persisted records.
pub(super) fn inspect(
    state: &Path,
    attempts: &[Attempt],
) -> (Option<(SeatVerdict, Value)>, Option<u64>, Option<Value>) {
    let mut best: Option<(SeatVerdict, Value)> = None;
    let mut active_since = None;
    let mut latest = None;
    for attempt in attempts {
        let Ok(record) = crate::records::read_record(state, &json!(attempt.id)) else {
            // A reserved ID without a saved record was interrupted before launch.
            continue;
        };
        latest = Some(record.clone());
        if !crate::runs::terminal(&record) {
            active_since = Some(attempt.dispatched);
        } else if let Some(verdict) = usable_verdict(state, &record) {
            if best.as_ref().is_none_or(|(prior_verdict, prior)| {
                if verdict == *prior_verdict {
                    record["ended"].as_f64().unwrap_or_default()
                        < prior["ended"].as_f64().unwrap_or_default()
                } else {
                    verdict == SeatVerdict::RequestChanges
                }
            }) {
                best = Some((verdict, record));
            }
        }
    }
    (best, active_since, latest)
}

/// Respect the retry budget and the hedge interval of an active attempt.
pub(super) fn needs_attempt(
    count: usize,
    limit: usize,
    active_since: Option<u64>,
    now: u64,
) -> bool {
    count < limit && active_since.is_none_or(|since| now.saturating_sub(since) >= HEDGE_SECONDS)
}

/// Move to the next admitted leg when the prior seat yielded no review.
pub(super) fn next_leg<'a>(
    state: &Path,
    route: &'a Value,
    initial: &'a Value,
    latest: Option<&Value>,
    scope: (&ScopePlan, usize),
    allow_fallthrough: bool,
    denied: &BTreeMap<String, String>,
) -> Option<&'a Value> {
    let legs = route["legs"].as_array().map_or(&[][..], Vec::as_slice);
    let previous = latest
        .and_then(|record| record["attempts"].as_array())
        .and_then(|attempts| attempts.last())
        .map(|attempt| &attempt["leg"]["id"])
        .unwrap_or(&initial["id"]);
    let current = legs
        .iter()
        .find(|leg| leg["id"] == *previous)
        .unwrap_or(initial);
    let no_review = latest.is_some_and(|record| {
        crate::runs::terminal(record) && seat_verdict(state, record).is_none()
    });
    let excluded = |leg: &Value| leg["id"].as_str().is_some_and(|id| denied.contains_key(id));
    if !no_review && !excluded(current) {
        return Some(current);
    }
    if !allow_fallthrough {
        return None;
    }
    let (scopes, index) = scope;
    let part = &scopes.plan.manifest.parts[index];
    let previous = legs.iter().position(|leg| leg["id"] == current["id"])?;
    pg_worker_core::review_run::fallback_legs(&legs[previous + 1..]).find(|leg| {
        let limits = ReviewLimits::from_policy(&scopes.policy, leg);
        !excluded(leg)
            && (scopes.inline || !crate::prompt::is_inline_only(leg))
            && scopes.plan.patches[index].len() <= limits.max_patch_bytes
            && part.changed_lines <= limits.max_changed_lines
            && part.file_count <= limits.max_files
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_worker_core::review_split::{plan_review_parts, MeasuredPatch};

    #[test]
    fn fixround_missing_part_verdict_advances_to_the_next_eligible_leg() {
        let state = tempfile::tempdir().unwrap();
        let limits = ReviewLimits::from_policy(&Value::Null, &Value::Null);
        let files = [MeasuredPatch {
            paths: vec!["sample.rs".into()],
            bytes: b"@@ -0,0 +1 @@\n+fixture\n".to_vec(),
            item: None,
            generated: false,
            omitted: false,
        }];
        let scopes = ScopePlan {
            plan: plan_review_parts(
                &"a".repeat(40),
                &"b".repeat(40),
                &files,
                limits,
                &Value::Null,
                "",
                false,
                false,
            )
            .unwrap(),
            limits,
            policy: Value::Null,
            inline: true,
            reused: vec![],
        };
        let first = json!({"id":"mimo-v2.6-pro"});
        let next = json!({"id":"next"});
        let route = json!({"legs":[{"id":"earlier"},first,next]});
        let mut latest = json!({"status":"completed","exit_code":0,
            "stdout_tail":"VERDICT:", "attempts":[{"leg":first}]});
        assert_eq!(
            next_leg(
                state.path(),
                &route,
                &first,
                Some(&latest),
                (&scopes, 0),
                true,
                &BTreeMap::new(),
            ),
            Some(&next)
        );
        assert!(next_leg(
            state.path(),
            &route,
            &first,
            Some(&latest),
            (&scopes, 0),
            false,
            &BTreeMap::new(),
        )
        .is_none());
        latest["stdout_tail"] = json!("VERDICT: PASS\n");
        assert_eq!(
            next_leg(
                state.path(),
                &route,
                &first,
                Some(&latest),
                (&scopes, 0),
                true,
                &BTreeMap::new(),
            ),
            Some(&first)
        );
        let denied = BTreeMap::from([("mimo-v2.6-pro".into(), "stale_binding".into())]);
        assert_eq!(
            next_leg(
                state.path(),
                &route,
                &first,
                None,
                (&scopes, 0),
                true,
                &denied
            ),
            Some(&next),
        );
        assert!(next_leg(
            state.path(),
            &route,
            &first,
            None,
            (&scopes, 0),
            false,
            &denied
        )
        .is_none());
    }

    /// A part dispatcher never queues inside admission. Pinned routes also bound unlisted legs.
    #[test]
    fn seat_policy_bounds_unlisted_pinned_legs_and_disables_queue_wait() {
        let route = json!({
            "legs":[{"id":"configured"},{"id":"unlisted"}],
            "seat_admission":{"legs":{"configured":3},"queue_wait_seconds":45,"poll_seconds":2}
        });

        assert_eq!(
            seat_policy(&route, true),
            json!({"legs":{"configured":3,"unlisted":1},"queue_wait_seconds":0,"poll_seconds":2})
        );
        assert_eq!(
            seat_policy(&route, false),
            json!({"legs":{"configured":3},"queue_wait_seconds":0,"poll_seconds":2})
        );
    }
}
