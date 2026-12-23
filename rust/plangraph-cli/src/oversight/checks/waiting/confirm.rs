//! The snapshot feed omits some events, such as reconfirmations: an open item is called idle
//! only after the keeper's item view shows its newest event.
use super::gaps::Gaps;
use super::{age, items, lanes, list, read, Context};
use crate::oversight::finding::Signal;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const IDLE_RULES: [&str; 3] = ["operator_step_stale", "critical_idle", "lane_idle"];
/// A confirmation pass starts no item read after this much of its own time.
const OWN_LIMIT: Duration = Duration::from_secs(8);
/// Nor after this much of the check: a read takes 8 s at most and the runner stops at 30 s.
const LAST_START: Duration = Duration::from_secs(21);
const PARALLEL: usize = 8;

/// The newest event stamp of each asked key, or why it was not read.
type Views = BTreeMap<String, Result<Value, String>>;
type Scanned = Result<(Vec<lanes::Lane>, Vec<lanes::Skipped>), String>;
/// Judge items and lanes. An idle claim on an open item stays only when its view was read.
pub(super) fn judge(
    ctx: &Context<'_>,
    snapshot: Result<Value, String>,
    open: &Result<Vec<Value>, String>,
    lanes: impl FnOnce() -> Scanned,
    began: Instant,
) -> (Vec<Signal>, Gaps) {
    let mut gaps = Gaps::default();
    let view = snapshot.and_then(|view| {
        let rows = list(&view, "items")?.clone();
        Ok((rows, list(&view, "activity")?.clone()))
    });
    let (rows, activity) = match view {
        Ok(view) => view,
        Err(error) => {
            gaps.reads.push(("items", error));
            match lanes() {
                Ok((_, skipped)) => gaps.lanes = skipped,
                Err(error) => gaps.reads.push(("lanes", error)),
            }
            return (Vec::new(), gaps);
        }
    };
    let asked = open.as_deref().unwrap_or_default();
    let mut latest = items::latest_events(&rows, &activity, asked);
    // Without the questions a finished item's quiet lane cannot be confirmed either.
    let unasked = open.is_err();
    let first = idle_keys(&items::signals(&rows, &latest, ctx.now), &rows, unasked);
    // Lane claims are confirmed beside the others, so that a slow scan delays only them.
    let (views, quiet, skipped, second) = std::thread::scope(|scope| {
        let steps = scope.spawn(|| fetch(ctx, open, &first, began));
        let (quiet, skipped) = match lanes() {
            Ok((quiet, skipped)) => (quiet, Ok(skipped)),
            Err(error) => (Vec::new(), Err(error)),
        };
        let claims = lanes::signals(&quiet, &rows, &latest, ctx.now);
        let mut second = idle_keys(&claims, &rows, unasked);
        second.retain(|key| !first.contains(key));
        let mut views = fetch(ctx, open, &second, began);
        views.extend(steps.join().unwrap_or_default());
        (views, quiet, skipped, second)
    });
    for (key, view) in &views {
        if let Ok(stamp) = view {
            items::note(&mut latest, key, stamp);
        }
    }
    let mut found = items::signals(&rows, &latest, ctx.now);
    found.extend(lanes::signals(&quiet, &rows, &latest, ctx.now));
    found.retain(|signal| {
        idle_item(signal, &rows, unasked).is_none_or(|key| matches!(views.get(key), Some(Ok(_))))
    });
    match skipped {
        Ok(skipped) => gaps.lanes = skipped,
        Err(error) => gaps.reads.push(("lanes", error)),
    }
    gaps.items = first
        .iter()
        .chain(&second)
        .filter_map(|key| {
            let why = match views.get(key) {
                Some(Ok(_)) => return None,
                Some(Err(why)) => why.as_str(),
                None => "read panicked",
            };
            Some((key.clone(), why.to_owned()))
        })
        .collect();
    (found, gaps)
}

/// The item a signal calls idle and that needs its view: an open one, as a finished one gets no
/// further run or reconfirmation; with `finished`, a finished one too.
fn idle_item<'a>(signal: &'a Signal, rows: &[Value], finished: bool) -> Option<&'a str> {
    let kind = signal.evidence["kind"].as_str()?;
    let key = signal.evidence["key"]
        .as_str()
        .filter(|_| IDLE_RULES.contains(&kind))?;
    rows.iter()
        .any(|item| {
            let over = matches!(item["state"].as_str(), Some("done" | "cancelled"));
            item["key"] == key && (finished || !over)
        })
        .then_some(key)
}

/// The keys these signals call idle, each once.
fn idle_keys(signals: &[Signal], rows: &[Value], finished: bool) -> Vec<String> {
    let keys: BTreeSet<&str> = signals
        .iter()
        .filter_map(|signal| idle_item(signal, rows, finished))
        .collect();
    keys.into_iter().map(str::to_owned).collect()
}

/// Read the item views of `keys`, several at a time, so that a slow one holds back no other.
fn fetch(
    ctx: &Context<'_>,
    open: &Result<Vec<Value>, String>,
    keys: &[String],
    began: Instant,
) -> Views {
    let unread = |why: &str| -> Views {
        let unread = keys.iter().map(|key| (key.clone(), Err(why.to_owned())));
        unread.collect()
    };
    // A recent question can be the only sign of work: without them nothing is idle.
    if open.is_err() {
        return unread("open questions not read");
    }
    let started = Instant::now();
    // A different first key each period, so that a long list is read in turn.
    let turn = (ctx.now / ctx.check.period.max(1)) as usize;
    let next = AtomicUsize::new(0);
    let views = Mutex::new(unread("not read in time"));
    std::thread::scope(|scope| {
        for _ in 0..PARALLEL.min(keys.len()) {
            scope.spawn(|| {
                while started.elapsed() < OWN_LIMIT && began.elapsed() < LAST_START {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= keys.len() {
                        break;
                    }
                    let key = &keys[(turn % keys.len() + index) % keys.len()];
                    let view = item_view(ctx, key);
                    let mut views = views.lock().unwrap_or_else(PoisonError::into_inner);
                    views.insert(key.clone(), view);
                }
            });
        }
    });
    views.into_inner().unwrap_or_else(PoisonError::into_inner)
}

/// The newest event of one item; an answer without a readable one counts as not read.
fn item_view(ctx: &Context<'_>, key: &str) -> Result<Value, String> {
    let view = read(ctx, &format!("v1/show?key={key}&fmt=json"))?;
    let stamp = &view["last_activity"]["at"];
    age(stamp, ctx.now)
        .map(|_| stamp.clone())
        .ok_or_else(|| "no readable last_activity".into())
}
