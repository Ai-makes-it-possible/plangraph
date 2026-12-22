//! The snapshot feed omits some events, such as recorded runs and reconfirmations: an open
//! item is called idle only after the keeper's item view shows its newest event.
use super::Context;
use super::{items, read};
use crate::oversight::finding::Signal;
use serde_json::Value;
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

const IDLE_RULES: [&str; 3] = ["operator_step_stale", "critical_idle", "lane_idle"];
/// No view is read after this, so that the last one still ends within the runner deadline.
const BUDGET: Duration = Duration::from_secs(8);
const PARALLEL: usize = 8;

/// Whether a signal says that nothing has happened.
pub(super) fn claims_idle(signal: &Signal) -> bool {
    signal.evidence["kind"]
        .as_str()
        .is_some_and(|kind| IDLE_RULES.contains(&kind))
}

/// The open item a signal calls idle; a finished one gets no further run or reconfirmation.
pub(super) fn idle_item<'a>(signal: &'a Signal, rows: &[Value]) -> Option<&'a str> {
    let key = signal.evidence["key"]
        .as_str()
        .filter(|_| claims_idle(signal))?;
    rows.iter()
        .any(|item| {
            item["key"] == key && !matches!(item["state"].as_str(), Some("done" | "cancelled"))
        })
        .then_some(key)
}

/// Add each candidate's newest event to `latest`; return the keys left unread and why.
pub(super) fn events(
    ctx: &Context<'_>,
    rows: &[Value],
    candidates: &[Signal],
    latest: &mut items::Latest,
    started: Instant,
) -> (BTreeSet<String>, Option<String>) {
    let keys: BTreeSet<&str> = candidates
        .iter()
        .filter_map(|signal| idle_item(signal, rows))
        .collect();
    let mut keys: Vec<&str> = keys.into_iter().collect();
    if !keys.is_empty() {
        // A different first key each period, so that a long list is read in turn.
        let turn = (ctx.now / ctx.check.period.max(1)) as usize % keys.len();
        keys.rotate_left(turn);
    }
    let (mut unread, mut why) = (BTreeSet::new(), None);
    for chunk in keys.chunks(PARALLEL) {
        if started.elapsed() > BUDGET {
            unread.extend(chunk.iter().map(|key| key.to_string()));
            why = Some("not all items were read in time".to_owned());
            continue;
        }
        std::thread::scope(|scope| {
            let reads: Vec<_> = chunk
                .iter()
                .map(|key| {
                    let path = format!("v1/show?key={key}&fmt=json");
                    (key, scope.spawn(move || read(ctx, &path)))
                })
                .collect();
            for (key, view) in reads {
                match view.join().unwrap_or_else(|_| Err("read panicked".into())) {
                    Ok(view) => items::note(latest, key, &view["last_activity"]["at"]),
                    Err(error) => {
                        unread.insert(key.to_string());
                        why = Some(error);
                    }
                }
            }
        });
    }
    (unread, why)
}
