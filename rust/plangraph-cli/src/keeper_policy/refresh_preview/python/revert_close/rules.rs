//! The lock, replay and automatic close rules that a `close_reverted` event changes.
use super::super::{
    batch::{invoke, keywords, method},
    delivery::refused,
    deployment::{get, select},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::refresh_preview::daemon::named::retired_decision;
use serde_json::{json, Value};

const MARKER: &str = "_native_close_revert";
/// The newest reversal of a key, `current` while no closing event is newer than it.
pub(super) const LATEST: &str = "SELECT COALESCE((SELECT jsonb_build_object('ts', r.ts,
    'payload', r.payload::jsonb, 'current', r.seq > COALESCE((SELECT MAX(seq) FROM events
    WHERE key=r.key AND type IN ('review_passed','closed_on_decision','answered')), 0))
    FROM events r WHERE r.key=? AND r.type='close_reverted' ORDER BY r.seq DESC LIMIT 1),
    'null'::jsonb)::text";
/// Reversals the lock check saw, by key, for the proof rule of the same close.
const SEEN: &str = "_native_reversals";
static UNLOCKED: MethodDef = method(c"native_revert_unlocked", unlocked);
static PROOFS: MethodDef = method(c"native_revert_proofs", proofs);
static FOLD: MethodDef = keywords(c"native_revert_fold", fold);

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
        self.bind_method(&store, "_assert_unlocked", &UNLOCKED)?;
        self.bind_method(&waiver, "_merged_auto_proofs", &PROOFS)?;
        let events = self.module("plangraph.keeper.events")?;
        let original = events.attr("fold")?;
        events.set("fold", &self.scoped_callable(&FOLD, &original)?)?;
        store.set(MARKER, &self.module("builtins")?.attr("True")?)
    }
}

/// Unlock a reverted key and remember its reversal. The automatic close runs this check on an
/// item right before it asks for the item's proofs, outside and under the writer lock.
unsafe extern "C" fn unlocked(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let key = get(py, &item, "key")?;
        let latest: Value = select(py, &store, LATEST, &[&key])?;
        let seen = store
            .attr("__dict__")?
            .method("setdefault", &[&py.text(SEEN)?, &py.dict()?])?;
        let none = py.module("builtins")?.attr("None")?;
        if latest.is_null() {
            seen.method("pop", &[&key, &none])?;
        } else {
            seen.method("__setitem__", &[&key, &py.json(&latest)?])?;
        }
        if latest["current"] == true && py.decode(&get(py, &item, "state")?)? != "cancelled" {
            return Ok(Some(none));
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
/// written after the reversal names it.
unsafe extern "C" fn proofs(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(found) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let key = py.decode(&get(py, &item, "key")?)?;
        let latest: Value = store
            .attr("__dict__")?
            .method("get", &[&py.text(SEEN)?, &py.dict()?])?
            .method("get", &[&py.text(&key)?])?
            .decode_json()?;
        if latest.is_null() {
            return Ok(Some(found));
        }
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
        let named = named_after(py, &store, &item, &key, floor)?;
        let kept = py.module("builtins")?.method("list", &[])?;
        let count: usize = found.method("__len__", &[])?.decode_json()?;
        for index in 0..count {
            let proof = found.method("__getitem__", &[&py.int(index as libc::c_long)?])?;
            let newer = epoch(&get(py, &proof, "merged_at")?)?.is_some_and(|at| at > since);
            let shas: [Value; 2] = [
                get(py, &proof, "head")?.decode_json()?,
                get(py, &proof, "merge_sha")?.decode_json()?,
            ];
            let granted = shas.iter().filter_map(Value::as_str).any(|sha| {
                let sha = sha.to_ascii_lowercase();
                named.iter().any(|head| sha.starts_with(head))
            });
            if newer || granted {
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

/// Commit heads named by standing GO rows with a decision number above `floor`.
fn named_after(
    py: &Python,
    store: &Object<'_>,
    item: &Object<'_>,
    key: &str,
    floor: u64,
) -> Result<Vec<String>> {
    let now = store.method("now", &[])?;
    let decisions = store.method("_ctx", &[item, &now])?.attr("decisions")?;
    if decisions.attr_or_none("_rows_strict")?.truth()? {
        let snapshot = decisions.method("snapshot", &[])?;
        return py.with(&snapshot, |_| {
            let Some(rows) = decisions
                .attr("_rows_strict")?
                .call_preserving_error(&[], || Ok(()))?
            else {
                py.clear_exception();
                return Ok(Vec::new());
            };
            let waiver = py.module("plangraph.keeper.store_waiver")?;
            let scope_of = py.module("plangraph.keeper.store_runs")?;
            let mut heads = Vec::new();
            let ids: Vec<String> = py
                .module("builtins")?
                .method("list", &[&rows])?
                .decode_json()?;
            for id in ids {
                let after = id
                    .strip_prefix("D-")
                    .and_then(|number| number.parse::<u64>().ok())
                    .is_some_and(|number| number > floor);
                let id = py.text(&id)?;
                if !after || retired_decision(py, &rows, &id)? {
                    continue;
                }
                let cell: Option<String> = decisions.method("text", &[&id])?.decode_json()?;
                let Some(statement) = cell.as_deref().and_then(crate::land::go_ruling) else {
                    continue;
                };
                let statement = py.text(statement)?;
                let scope = scope_of.method("go_key_scope", &[&statement])?;
                if scope.value != py.module("builtins")?.attr("None")?.value
                    && !scope.method("__contains__", &[&py.text(key)?])?.truth()?
                {
                    continue;
                }
                let full = waiver
                    .attr("_GO_HEAD")?
                    .method("findall", &[&statement])?
                    .decode_json::<Vec<String>>()?;
                let leading: Option<String> = waiver
                    .method("_go_leading_head", &[&statement])?
                    .decode_json()?;
                heads.extend(
                    full.into_iter()
                        .chain(leading)
                        .map(|head| head.to_ascii_lowercase()),
                );
            }
            Ok(heads)
        });
    }
    Ok(Vec::new())
}
