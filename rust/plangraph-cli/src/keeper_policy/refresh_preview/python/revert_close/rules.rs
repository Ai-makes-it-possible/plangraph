//! The lock, replay and automatic close rules that a `close_reverted` event changes.
use super::super::{
    batch::{invoke, keywords, method},
    delivery::refused,
    deployment::{get, select},
    transaction::call,
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::HashMap};

const MARKER: &str = "_native_close_revert";
/// The newest reversal of a key, `current` while no closing event is newer than it.
const LATEST: &str = "SELECT COALESCE((SELECT jsonb_build_object('seq', r.seq, 'ts', r.ts,
    'payload', r.payload::jsonb, 'current', r.seq > COALESCE((SELECT MAX(seq) FROM events
    WHERE key=r.key AND type IN ('review_passed','closed_on_decision','answered')), 0))
    FROM events r WHERE r.key=? AND r.type='close_reverted' ORDER BY r.seq DESC LIMIT 1),
    'null'::jsonb)::text";
static UNLOCKED: MethodDef = method(c"native_revert_unlocked", unlocked);
static PROOFS: MethodDef = method(c"native_revert_proofs", proofs);
static FOLD: MethodDef = keywords(c"native_revert_fold", fold);
static SCOPE: MethodDef = method(c"native_revert_page", page);

/// What one automatic close page read, kept only while that page runs on this thread.
#[derive(Default)]
struct Page {
    /// The reversal the lock check last read for each key.
    reversals: HashMap<String, Value>,
    /// Standing GO statements by decision number, read at most once.
    grants: Option<Vec<(u64, String)>>,
}

thread_local!(static PAGE: RefCell<Option<Page>> = const { RefCell::new(None) });

/// The sequence number of the reversal this page read for `key`, 0 without one.
pub(in super::super) fn reversal_seq(key: &str) -> i64 {
    PAGE.with_borrow(|page| page.as_ref()?.reversals.get(key)?["seq"].as_i64())
        .unwrap_or(0)
}

/// Run `work` with its own page, so nothing read for it outlives it.
fn in_page<T>(work: impl FnOnce() -> T) -> T {
    let outer = PAGE.replace(Some(Page::default()));
    let result = work();
    PAGE.set(outer);
    result
}

/// Record what the lock check read for `key` in the current page, if one runs.
fn saw(key: &str, latest: &Value) {
    PAGE.with_borrow_mut(|page| {
        let Some(page) = page else { return };
        if latest.is_null() {
            page.reversals.remove(key);
        } else {
            page.reversals.insert(key.into(), latest.clone());
        }
    });
}

unsafe extern "C" fn page(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |_, original, args| {
        in_page(|| original.forward_preserving_error(&args, || Ok(())))
    })
}

impl Python {
    /// Bind the rules once; this wraps the delivery gate, so it runs after that one.
    pub(in super::super::super) fn bind_revert_close(&self) -> Result<()> {
        let store = self.module("plangraph.keeper.store")?.attr("Store")?;
        if store.attr_or_none(MARKER)?.truth()? {
            return Ok(());
        }
        let waiver = self
            .module("plangraph.keeper.store_waiver")?
            .attr("WaiverMixin")?;
        let close = self
            .module("plangraph.keeper.store_close")?
            .attr("CloseMixin")?;
        self.bind_method(&store, "_assert_unlocked", &UNLOCKED)?;
        self.bind_method(&waiver, "_merged_auto_proofs", &PROOFS)?;
        self.bind_method(&close, "_close_merged_auto", &SCOPE)?;
        let events = self.module("plangraph.keeper.events")?;
        let original = events.attr("fold")?;
        events.set("fold", &self.scoped_callable(&FOLD, &original)?)?;
        store.set(MARKER, &self.module("builtins")?.attr("True")?)
    }
}

/// Unlock a reverted key. The automatic close runs this check on an item right before it asks
/// for the item's proofs, outside and under the writer lock, so the page holds what the current
/// transaction reads.
unsafe extern "C" fn unlocked(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let key = get(py, &item, "key")?;
        let latest: Value = select(py, &store, LATEST, &[&key])?;
        saw(&py.decode(&key)?, &latest);
        if latest["current"] == true && py.decode(&get(py, &item, "state")?)? != "cancelled" {
            return py.module("builtins")?.attr("None").map(Some);
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Replay a reversal as the existing claimless move to `open` at a new epoch.
unsafe extern "C" fn fold(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let builtins = py.module("builtins")?;
        let events = builtins.method("list", &[&args.tuple_at(0)?])?;
        let length: usize = events.method("__len__", &[])?.decode_json()?;
        for index in 0..length {
            let index = py.int(index as libc::c_long)?;
            let event = events.method("__getitem__", &[&index])?;
            if py.decode(&get(py, &event, "type")?)? != "close_reverted" {
                continue;
            }
            let epoch: Value = get(py, &get(py, &event, "payload")?, "epoch")?.decode_json()?;
            let replayed = builtins.method("dict", &[&event])?;
            replayed.method(
                "__setitem__",
                &[&py.text("type")?, &py.text("legacy_state_set")?],
            )?;
            let payload = json!({"state":"open","claimed_by":null,"epoch":epoch,"round":0});
            replayed.method("__setitem__", &[&py.text("payload")?, &py.json(&payload)?])?;
            events.method("__setitem__", &[&index, &replayed])?;
        }
        let positional = builtins.method("list", &[&args])?;
        positional.method("__setitem__", &[&py.int(0)?, &events])?;
        let positional = builtins.method("tuple", &[&positional])?;
        original.forward_keywords_then(&positional, kwargs, || Ok(()))
    })
}

/// The automatic close counts a landing only if it is newer than the reversal, or if a GO row
/// written after the reversal binds its pull request and head.
unsafe extern "C" fn proofs(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(found) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let key = py.decode(&get(py, &item, "key")?)?;
        let Some(latest) = PAGE.with_borrow(|page| page.as_ref()?.reversals.get(&key).cloned())
        else {
            return Ok(Some(found));
        };
        let as_epoch = py
            .module("plangraph.keeper.evidence_types")?
            .attr("as_epoch")?;
        let epoch = |value: &Object<'_>| -> Result<Option<f64>> {
            as_epoch.call(&[value], &[])?.decode_json()
        };
        let since = epoch(&py.text(latest["ts"].as_str().ok_or("reversal without a time")?)?)?
            .ok_or("reversal with an unreadable time")?;
        let floor = latest["payload"]["decision_floor"]
            .as_u64()
            .ok_or("reversal without a decision floor")?;
        let kept = py.module("builtins")?.method("list", &[])?;
        let mut bound = None;
        let count: usize = found.method("__len__", &[])?.decode_json()?;
        for index in 0..count {
            let proof = found.method("__getitem__", &[&py.int(index as libc::c_long)?])?;
            let mut counts = epoch(&get(py, &proof, "merged_at")?)?.is_some_and(|at| at > since);
            if !counts {
                if bound.is_none() {
                    let Some(read) = bindings(py, &store, &item, &key, floor)? else {
                        return Ok(None);
                    };
                    bound = Some(read);
                }
                let pr: Option<i64> = get(py, &proof, "pr")?.decode_json()?;
                let head: Option<String> = get(py, &proof, "head")?.decode_json()?;
                if let (Some(pr), Some(head), Some(bound)) = (pr, head, &bound) {
                    counts = bound.contains(&(pr, head.to_ascii_lowercase()));
                }
            }
            if counts {
                kept.method("append", &[&proof])?;
            }
        }
        if !kept.truth()? {
            return refused(
                py,
                "evidence_unverified",
                &format!(
                    "close_reverted: no landing is newer than the revert of {key} or named in \
                     a GO row written after it (after D-{floor})"
                ),
            );
        }
        Ok(Some(kept))
    })
}

/// The pull request heads that standing GO rows above `floor` bind for this item, by the rule
/// that binds a GO to a named merge.
fn bindings(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    key: &str,
    floor: u64,
) -> Result<Option<Vec<(i64, String)>>> {
    let grants = grants(py, store)?;
    let Some(merge_project) = call(store, "_merge_project", &[item])? else {
        return Ok(None);
    };
    let own_project = get(py, item, "project")?;
    let waiver = py.module("plangraph.keeper.store_waiver")?;
    let runs = py.module("plangraph.keeper.store_runs")?;
    let none = py.module("builtins")?.attr("None")?;
    let mut bound = Vec::new();
    for (_, statement) in grants.iter().filter(|(number, _)| *number > floor) {
        let statement = py.text(statement)?;
        let scope = runs.method("go_key_scope", &[&statement])?;
        if scope.value != none.value && !scope.method("__contains__", &[&py.text(key)?])?.truth()? {
            continue;
        }
        for project in [&merge_project, &own_project] {
            let (pr, head): (Option<i64>, Option<String>) = waiver
                .method("_go_binding", &[&statement, project])?
                .decode_json()?;
            if let (Some(pr), Some(head)) = (pr, head) {
                bound.push((pr, head));
                break;
            }
        }
    }
    Ok(Some(bound))
}

/// The standing GO statements of the page, read on the first use.
fn grants(py: &Python, store: &Object<'_>) -> Result<Vec<(u64, String)>> {
    if let Some(known) = PAGE.with_borrow(|page| page.as_ref()?.grants.clone()) {
        return Ok(known);
    }
    let read = read_grants(py, store)?;
    PAGE.with_borrow_mut(|page| {
        if let Some(page) = page {
            page.grants = Some(read.clone());
        }
    });
    Ok(read)
}

/// An unreadable decisions file grants nothing.
fn read_grants(py: &Python, store: &Object<'_>) -> Result<Vec<(u64, String)>> {
    let decisions = store.method("_adapter", &[&py.text("decisions")?])?;
    if !decisions.attr_or_none("_rows_strict")?.truth()? {
        return Ok(Vec::new());
    }
    // The snapshot serves each row's text from the one read of the rows.
    let snapshot = decisions.method("snapshot", &[])?;
    py.with(&snapshot, |_| {
        let Some(rows) = decision_rows(py, &decisions)? else {
            return Ok(Vec::new());
        };
        let retired = py
            .module("plangraph.keeper.evidence_decisions")?
            .method("superseded_map", &[&rows])?;
        let ids: Vec<String> = py
            .module("builtins")?
            .method("list", &[&rows])?
            .decode_json()?;
        let mut grants = Vec::new();
        for id in ids {
            let Some(number) = id.strip_prefix("D-").and_then(|number| number.parse().ok()) else {
                continue;
            };
            let id = py.text(&id)?;
            if retired.method("__contains__", &[&id])?.truth()? {
                continue;
            }
            let cell: Option<String> = decisions.method("text", &[&id])?.decode_json()?;
            if let Some(statement) = cell.as_deref().and_then(crate::land::go_ruling) {
                grants.push((number, statement.to_owned()));
            }
        }
        Ok(grants)
    })
}

/// The rows of the decisions document from one read of at most 10 seconds, `None` when it is
/// unreadable.
pub(super) fn decision_rows<'py>(
    py: &'py Python,
    decisions: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let timing = py.module("plangraph.keeper.timing")?;
    let seconds = timing.method("io_timeout", &[&py.int(10)?])?;
    let budget = timing.method("io_budget", &[&seconds])?;
    py.with(&budget, |_| {
        let rows = call(decisions, "_rows_strict", &[])?;
        if rows.is_none() {
            py.clear_exception();
        }
        Ok(rows)
    })
}

#[cfg(test)]
mod tests;
