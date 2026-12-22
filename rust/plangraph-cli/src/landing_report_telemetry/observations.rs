//! Fold normalized observations and measure the ready-to-green interval.
use serde_json::Value;
use std::collections::BTreeMap;

const PRODUCER_ID: [&str; 2] = ["producer", "producer_run"];
const OUTCOMES: [&str; 3] = ["result", "conclusion", "run_conclusion"];

/// Compare partial producer identities without treating disjoint halves as one identity.
fn compatible_producers(left: &Value, right: &Value) -> bool {
    let pair = |row: &Value| PRODUCER_ID.map(|field| !row[field].is_null());
    let seen = pair(left);
    let incoming = pair(right);
    if seen == [false; 2] || incoming == [false; 2] {
        return true;
    }
    PRODUCER_ID
        .iter()
        .any(|field| !left[field].is_null() && left[field] == right[field])
        && PRODUCER_ID.iter().all(|field| {
            left[field].is_null() || right[field].is_null() || left[field] == right[field]
        })
}

/// Add overlapping observations once and quarantine inconsistent terminal projections.
pub(super) fn fold<K: Ord>(
    rows: impl IntoIterator<Item = Value>,
    identity: impl Fn(&Value) -> Option<K>,
    pending: impl Fn(&Value) -> bool,
    fields: &[&str],
) -> (Vec<Value>, usize) {
    // Let a complete identity corroborate partial rows regardless of input order.
    let mut rows: Vec<_> = rows.into_iter().collect();
    rows.sort_by_key(|row| !PRODUCER_ID.iter().all(|field| !row[field].is_null()));
    let mut current = BTreeMap::<K, Option<Value>>::new();
    for row in rows {
        let Some(id) = identity(&row) else {
            continue;
        };
        current
            .entry(id)
            .and_modify(|old| {
                let Some(prior) = old else {
                    return;
                };
                let prior_pending = pending(prior);
                let incoming_pending = pending(&row);
                let progression = prior_pending != incoming_pending;
                let agrees = fields.iter().all(|field| {
                    let left = &prior[field];
                    let right = &row[field];
                    left == right
                        || left.is_null()
                        || right.is_null()
                        || progression && OUTCOMES.contains(field)
                });
                if !agrees || !compatible_producers(prior, &row) {
                    *old = None;
                    return;
                }
                let replace = prior_pending && !incoming_pending;
                let mut next = if replace { row.clone() } else { prior.clone() };
                let other: &Value = if replace { prior } else { &row };
                let use_other_producer = PRODUCER_ID.iter().all(|field| next[field].is_null())
                    || PRODUCER_ID.iter().all(|field| !other[field].is_null());
                if let (Some(target), Some(extra)) = (next.as_object_mut(), other.as_object()) {
                    for (key, value) in extra {
                        if PRODUCER_ID.contains(&key.as_str()) && !use_other_producer
                            || progression && OUTCOMES.contains(&key.as_str())
                        {
                            continue;
                        }
                        if !value.is_null() && target.get(key).is_none_or(Value::is_null) {
                            target.insert(key.clone(), value.clone());
                        }
                    }
                }
                *old = Some(next);
            })
            .or_insert(Some(row));
    }
    let count = current.values().filter(|row| row.is_none()).count();
    (current.into_values().flatten().collect(), count)
}

/// Use explicit ready or the complete acceptance projection for the observed mode.
pub(super) fn ready_time(
    timeline: Option<&Value>,
    stages: &[Value],
    mode: Option<&str>,
    parts: &[&Value],
) -> Option<i64> {
    stages
        .iter()
        .filter(|row| row["stage"] == "ready")
        .filter_map(|row| row["ended_at_ms"].as_i64())
        .max()
        .or_else(|| {
            mode?;
            let timeline = timeline?;
            let frozen = timeline["train"]["parts"].as_array()?;
            let accepts = timeline["accepts"].as_array()?;
            if frozen.len() != accepts.len() {
                return None;
            }
            frozen
                .iter()
                .zip(accepts)
                .filter(|(part, _)| parts.contains(part))
                .map(|(_, accept)| accept.as_i64())
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .max()
        })
}

/// Compute a union in milliseconds, preserving unknown timing separately.
fn union(mut ranges: Vec<(i64, i64)>) -> Option<i64> {
    ranges.sort_unstable();
    let (mut left, mut right) = *ranges.first()?;
    let mut sum = 0;
    for (start, end) in ranges.into_iter().skip(1) {
        if start > right {
            sum += right - left;
            (left, right) = (start, end);
        } else {
            right = right.max(end);
        }
    }
    Some(sum + (right - left))
}

type StageTimes = (BTreeMap<String, i64>, Option<i64>, Option<i64>, Option<i64>);

/// Measure observed occupancy while retaining unexplained time inside the ready-to-green interval.
pub(super) fn stage_times(stages: &[Value], ready: Option<i64>, green: Option<i64>) -> StageTimes {
    let mut by_stage = BTreeMap::<String, Vec<(i64, i64)>>::new();
    let bounds = ready
        .zip(green)
        .filter(|(start, end)| *start >= 0 && end >= start);
    for row in stages {
        let Some((start, end)) = interval(row) else {
            continue;
        };
        let instant = start == end;
        let (start, end) = bounds.map_or((start, end), |(ready, green)| {
            (start.max(ready), end.min(green))
        });
        if start < end || instant && start == end {
            by_stage
                .entry(row["stage"].as_str().unwrap().to_owned())
                .or_default()
                .push((start, end));
        }
    }
    let covered = union(by_stage.values().flatten().copied().collect());
    let idle = union(by_stage.get("idle").cloned().unwrap_or_default());
    let unresolved = bounds.map(|(start, end)| end - start - covered.unwrap_or_default());
    let measured = by_stage
        .into_iter()
        .filter_map(|(name, spans)| union(spans).map(|ms| (name, ms)))
        .collect();
    (measured, covered, idle, unresolved)
}

/// Convert only complete, nonnegative interval observations.
pub(super) fn interval(row: &Value) -> Option<(i64, i64)> {
    let start = row["started_at_ms"].as_i64()?;
    let end = row["ended_at_ms"].as_i64()?;
    (start >= 0 && end >= start).then_some((start, end))
}

/// Report an observed acceptance-to-GO wait when both boundaries exist.
pub(super) fn decision_wait(stages: &[Value], ready: Option<i64>) -> Option<i64> {
    let ready = ready?;
    stages
        .iter()
        .filter(|row| row["stage"] == "go")
        .filter_map(|row| row["started_at_ms"].as_i64()?.checked_sub(ready))
        .filter(|ms| *ms >= 0)
        .min()
}

use crate::land::timeline::{critical_path, Stage};
use serde_json::json;

/// Reuse the timeline path ordering with millisecond units for observed CI jobs.
pub(super) fn ci_path(jobs: &[Value]) -> Vec<Value> {
    let mut grouped = BTreeMap::<(u64, u64, &str), Vec<Stage>>::new();
    for row in jobs {
        let Some((start, end)) =
            interval(row).filter(|(start, end)| start < end && row["conclusion"] != "skipped")
        else {
            continue;
        };
        let (Some(run), Some(attempt), Some(head)) = (
            row["run_id"].as_u64(),
            row["attempt"].as_u64(),
            row["head"].as_str(),
        ) else {
            continue;
        };
        grouped
            .entry((run, attempt, head))
            .or_default()
            .push(Stage {
                subject: row["job_id"].to_string(),
                head: head.into(),
                stage: row["name"].as_str().unwrap_or("unknown").into(),
                host: String::new(),
                start,
                end,
                result: row["conclusion"].as_str().unwrap_or("unknown").into(),
            });
    }
    grouped.into_iter().map(|((run, attempt, head), values)| json!({
        "run_id":run,"attempt":attempt,"head":head,"jobs":critical_path(&values).iter().map(|job|
            json!({"job_id":job.subject.parse::<u64>().ok(),"name":job.stage,"duration_ms":job.end-job.start})).collect::<Vec<_>>()
    })).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Preserve a complete producer identity without choosing between conflicting observations.
    #[test]
    fn telemetry_fold_preserves_producer_pairs() {
        let one = json!({"ended_at_ms":4,"producer":"review","producer_run":"one"});
        let other_run = json!({"ended_at_ms":4,"producer":"review","producer_run":"two"});
        let other_producer = json!({"ended_at_ms":4,"producer":"ci","producer_run":"one"});
        let only_producer = json!({"ended_at_ms":4,"producer":"review"});
        let only_run = json!({"ended_at_ms":4,"producer_run":"one"});
        for (left, right) in [
            (&one, &other_run),
            (&one, &other_producer),
            (&only_producer, &only_run),
        ] {
            for pair in [[left, right], [right, left]] {
                let (rows, conflicts) = fold(pair.map(Clone::clone), |_| Some(0), |_| false, &[]);
                assert!(rows.is_empty());
                assert_eq!(conflicts, 1);
            }
        }
        for pair in [[&one, &only_run], [&only_run, &one]] {
            let (rows, conflicts) = fold(pair.map(Clone::clone), |_| Some(0), |_| false, &[]);
            assert_eq!(rows, [one.clone()]);
            assert_eq!(conflicts, 0);
        }
        for observations in [
            [&only_run, &only_producer, &one],
            [&one, &only_producer, &only_run],
        ] {
            let (rows, conflicts) =
                fold(observations.map(Clone::clone), |_| Some(0), |_| false, &[]);
            assert_eq!(rows, [one.clone()]);
            assert_eq!(conflicts, 0);
        }
    }

    /// A terminal record without an outcome does not inherit a pending label.
    #[test]
    fn telemetry_fold_leaves_unobserved_terminal_outcome_empty() {
        let pending = json!({"started_at_ms":1,"ended_at_ms":null,"result":"pending"});
        let done = json!({"started_at_ms":1,"ended_at_ms":2});
        for pair in [[&pending, &done], [&done, &pending]] {
            let (rows, conflicts) = fold(
                pair.map(Clone::clone),
                |_| Some(0),
                |row| row["ended_at_ms"].is_null(),
                &["started_at_ms", "ended_at_ms", "result"],
            );
            assert_eq!(rows, [done.clone()]);
            assert_eq!(conflicts, 0);
        }
    }

    /// Observed instants remain zero, while intervals clipped to one point contribute no evidence.
    #[test]
    fn telemetry_stage_times_keep_observed_instants() {
        let rows = [
            json!({"stage":"idle","started_at_ms":10,"ended_at_ms":10}),
            json!({"stage":"review","started_at_ms":5,"ended_at_ms":10}),
            json!({"stage":"write","started_at_ms":25,"ended_at_ms":25}),
        ];
        let (stages, known, idle, unresolved) = stage_times(&rows, Some(10), Some(20));
        assert_eq!(stages, BTreeMap::from([("idle".to_owned(), 0)]));
        assert_eq!((known, idle, unresolved), (Some(0), Some(0), Some(10)));
        let (_, known, idle, _) = stage_times(&rows[..1], None, None);
        assert_eq!((known, idle), (Some(0), Some(0)));
    }
}
