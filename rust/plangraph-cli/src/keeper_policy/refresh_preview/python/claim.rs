//! Install spec-landing projections at the Keeper's existing context boundaries.
pub(super) mod cache;
mod direct;
mod index;
mod spec_gate;
#[cfg(test)]
mod tests;

use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::refresh_preview::claim_landings::spec_hint;
use serde_json::Value;
use std::time::{Duration, Instant};

const HINT: &str = "trailer_only";
static WORK: MethodDef = method(c"native_claim_work", direct::work);
static DELIVERY: MethodDef = method(c"native_indexed_delivery", index::delivery);
static STALE: MethodDef = method(c"native_claim_stale", stale);
static NOTE: MethodDef = method(c"native_show_note", note);

impl Python {
    /// Bind the writer and all committed read views before the daemon serves requests.
    pub(in super::super) fn bind_claim_landings(&self) -> Result<()> {
        let class = self
            .module("plangraph.keeper.store_context")?
            .attr("ContextMixin")?;
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        let builtins = self.module("builtins")?;
        for (class, name, callback) in [
            (class.owned(), "_work", &WORK),
            (class.owned(), "_indexed_delivery", &DELIVERY),
            (class, "_stale_reason", &STALE),
            (
                self.module("plangraph.keeper.store_read")?
                    .attr("ReadMixin")?,
                "_run_derived",
                &NOTE,
            ),
        ] {
            let original = get(self, &class.attr("__dict__")?, name)?;
            if builtins
                .method("isinstance", &[&original, &descriptor])?
                .truth()?
            {
                continue;
            }
            let payload = if name == "_work" {
                self.arguments(&[&original, &self.trailer_candidates()?])?
            } else {
                original
            };
            let native = self.scoped_callable(callback, &payload)?;
            class.set(name, &descriptor.call(&[&native], &[])?)?;
        }
        Ok(())
    }
}

/// Show a trailer-only landing on an active item without a proven delivery.
unsafe extern "C" fn stale(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let ctx = args.tuple_at(2)?;
        let Some(previous) = original.call_preserving_error(&[&store, &item, &ctx], || Ok(()))?
        else {
            return Ok(None);
        };
        let work = lookup(py, &ctx, "work_exists")?;
        if !work.truth()? {
            return Ok(Some(previous));
        }
        let terminal = py.module("plangraph.views")?.attr("TERMINAL")?;
        if terminal
            .method("__contains__", &[&lookup(py, &item, "state")?])?
            .truth()?
        {
            return Ok(Some(previous));
        }
        let commits = lookup(py, &work, "commits")?;
        if commits.truth()? {
            let commit: Value = commits
                .method("__getitem__", &[&py.int(0)?])?
                .decode_json()?;
            return match commit_details(&commit) {
                Some(details) if previous.truth()? => py
                    .text(&format!("{} | {details}", py.decode(&previous)?))
                    .map(Some),
                _ => Ok(Some(previous)),
            };
        }
        let commit: Value = lookup(py, &work, HINT)?.decode_json()?;
        let Some(hint) = spec_hint(&commit) else {
            return Ok(Some(previous));
        };
        let hint =
            commit_details(&commit).map_or(hint.clone(), |details| format!("{hint} | {details}"));
        let message = if previous.truth()? {
            format!("{}; {hint}", py.decode(&previous)?)
        } else {
            hint
        };
        py.text(&message).map(Some)
    })
}

/// Include immutable subject and paths in the existing text rendering surfaces.
fn commit_details(commit: &Value) -> Option<String> {
    let paths: Vec<String> = serde_json::from_value(commit["changed_paths"].clone()).ok()?;
    let subject = commit["subject"].as_str()?.replace(char::is_control, " ");
    let paths = if paths.is_empty() {
        "no changed paths".into()
    } else {
        paths.join(", ").replace(char::is_control, " ")
    };
    Some(format!("{subject} | {paths}"))
}

/// Expose the persisted note from the same row used to build Keeper show.
unsafe extern "C" fn note(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let result = original.forward_preserving_error(&args, || Ok(()))?;
        if let Some(info) = &result {
            let item = args.tuple_at(2)?;
            put(py, info, "note", &lookup(py, &item, "note")?)?;
            let lost = py
                .module("plangraph.keeper.errors")?
                .attr("ConnectionLost")?;
            if let Err(error) = spec_gate::annotate(py, &args.tuple_at(0)?, &item, info) {
                if py.pending() {
                    // A lost session stays one, so the API answers 503 and recovers.
                    if unsafe { (py.0.error_matches)(lost.value) } != 0 {
                        return Ok(None);
                    }
                    py.clear_exception();
                }
                eprintln!("keeper: spec gate unreadable: {error}");
                let answer = serde_json::json!({
                    "mode": spec_gate::item_mode(py, &item), "admit": false,
                    "code": "spec_gate_unavailable", "detail": "the Keeper gate failed",
                });
                put(py, info, "spec_gate", &py.json(&answer)?)?;
            }
        }
        Ok(result)
    })
}

/// Reserve time for installing the partial projection inside the claim budget.
fn deadline(py: &Python, timing: &Object<'_>) -> Result<Instant> {
    let budget: f64 = timing.method("io_timeout", &[&py.int(4)?])?.decode_json()?;
    Ok(Instant::now() + Duration::from_secs_f64(budget * 0.9))
}

/// Read a required Python mapping entry.
fn get<'py>(py: &'py Python, mapping: &Object<'py>, name: &str) -> Result<Object<'py>> {
    mapping.method("__getitem__", &[&py.text(name)?])
}

/// Read an optional Python mapping entry.
fn lookup<'py>(py: &'py Python, mapping: &Object<'py>, name: &str) -> Result<Object<'py>> {
    mapping.method("get", &[&py.text(name)?])
}

/// Set a Python mapping entry without translating its other values.
fn put<'py>(py: &'py Python, mapping: &Object<'py>, name: &str, value: &Object<'py>) -> Result<()> {
    mapping.method("__setitem__", &[&py.text(name)?, value])?;
    Ok(())
}
