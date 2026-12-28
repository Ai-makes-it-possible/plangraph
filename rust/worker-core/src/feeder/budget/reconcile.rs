use super::*;
use std::collections::BTreeSet;

/// Whether the Keeper holds none of these claims any longer: each item is claimed at another
/// epoch or not at all, or its lease is over.
fn lapsed(members: &BTreeMap<String, u64>, snapshot: &Value) -> bool {
    let now = chrono::Utc::now();
    let over = |row: &Value| {
        row["lease_until"]
            .as_str()
            .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
            .is_some_and(|at| at < now)
    };
    members.iter().all(|(key, epoch)| {
        snapshot["items"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["key"].as_str() == Some(key))
            .is_some_and(|row| row["state"] != "claimed" || row["epoch"] != *epoch || over(row))
    })
}

/// Settle outstanding attempts from the spawner's inventory. Uncertain ones stay reserved while
/// their claim holds. `snapshot` is given when every record of this computer was read: then a
/// dispatched start without any run record is given back once its claims have lapsed.
pub fn reconcile(
    keeper: &dyn Transport,
    state: &Path,
    runs: &[Value],
    snapshot: Option<&Value>,
    end: Option<Instant>,
) {
    for mut record in saved(state) {
        if record.outcome.is_some() {
            settle(keeper, state, &record, false, end);
            continue;
        }
        match proven_run(&record, runs) {
            Some(Some(run)) => {
                let (outcome, reason) = classify(run);
                finish(keeper, state, record, outcome, &reason, end);
            }
            Some(None) => (),
            // Only the Keeper can say that no grant was given; it refuses to abandon one.
            None if record.dispatch != Dispatch::Granted => {
                // The stored stop decides; without a proven fault the start is given back.
                let outcome = if record.dispatch == Dispatch::StoppedLocalFault {
                    "failure"
                } else {
                    "capacity"
                };
                record.outcome = Some(outcome.into());
                if record.reason.is_empty() {
                    record.reason = "reservation abandoned before dispatch".into();
                }
                settle(keeper, state, &record, true, end);
            }
            None if snapshot.is_some_and(|snapshot| lapsed(&record.members, snapshot)) => {
                for (key, epoch) in &record.members {
                    let body = json!({"key":key,"epoch":epoch});
                    // The claim may be gone already; the Keeper then refuses, which is as good.
                    if let Err(error) = keeper.call_before("release?fmt=json", Some(body), end) {
                        eprintln!("feeder claim of a start without a run: {key}: {error}");
                    }
                }
                let reason = "no run record before the claim lease ended";
                finish(keeper, state, record, "capacity", reason, end);
            }
            None => (),
        }
    }
}

/// The verified end of the attempt's launch: `None` when the inventory lists no run of it,
/// `Some(None)` while an end is not proven or its runs do not end in one.
fn proven_run<'a>(record: &Attempt, runs: &'a [Value]) -> Option<Option<&'a Value>> {
    let members: BTreeSet<&str> = record.members.keys().map(String::as_str).collect();
    let status = record.status.as_deref();
    let admitted = record.run_id.as_deref();
    let bound = |run: &Value, id| crate::feeder::receipts::bound(run, &members, status, id);
    let mut heads: Vec<&Value> = runs
        .iter()
        .filter(|run| run["run_id"].as_str() == admitted && bound(run, admitted))
        .collect();
    if heads.is_empty() {
        heads = runs.iter().filter(|run| bound(run, None)).collect();
    }
    let mut ends = heads.iter().map(|head| {
        last_run(runs, head, |run| bound(run, None)).filter(|run| {
            crate::feeder::receipts::proven_end(run)
                && run["status"]
                    .as_str()
                    .is_some_and(crate::run::record::releases_ownership)
        })
    });
    let first = ends.next()?;
    Some(first.filter(|first| ends.all(|end| end == Some(*first))))
}

/// The run a chain of hand-offs ends in; `None` while a link is unreadable or its child is
/// not listed as a run of this launch.
fn last_run<'a>(
    runs: &'a [Value],
    mut run: &'a Value,
    bound: impl Fn(&Value) -> bool,
) -> Option<&'a Value> {
    for _ in runs {
        let Some(child) = crate::feeder::receipts::continuation(run).ok()? else {
            return Some(run);
        };
        run = runs
            .iter()
            .find(|next| next["run_id"] == child)
            .filter(|next| bound(next))?;
    }
    None
}
