//! Bind the refs used by a prepared lane proof to the listing at transaction entry.
use super::super::{
    batch::{invoke, keywords},
    MethodDef, Object, Python, Raw, Result,
};
use std::{cell::Cell, ptr};

static REFS: MethodDef = keywords(c"native_merge_proof_refs", refs);
static RUN: MethodDef = keywords(c"native_merge_listing_run", run);
const LISTING: &str = "lane_listing";

thread_local! {
    static CAPTURE: Cell<Raw> = const { Cell::new(ptr::null_mut()) };
}

struct RestoreCapture(Raw);

impl Drop for RestoreCapture {
    fn drop(&mut self) {
        CAPTURE.set(self.0);
    }
}

/// Install the strict reader for Keeper's lane inventories.
pub(super) fn install(py: &Python) -> Result<()> {
    let sources = py.module("plangraph.keeper.context_sources")?;
    let original = sources.attr("_refs")?;
    if original.value != sources.attr_or_none("_native_merge_proof_refs")?.value {
        let hook = py.scoped_callable(&REFS, &original)?;
        sources.set("_refs", &hook)?;
        sources.set("_native_merge_proof_refs", &hook)?;
    }
    Ok(())
}

/// Record the exact listing consulted by this candidate's normal preparation.
pub(super) fn prepare<'py>(
    state: &Object<'py>,
    original: &Object<'py>,
    args: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let _restore = RestoreCapture(CAPTURE.replace(state.value));
    original.forward_preserving_error(args, || Ok(()))
}

/// Compare names, remotes and object IDs. The fourth tuple field memoizes resolved refs.
fn inventory<'py>(py: &'py Python, refs: &Object<'py>) -> Result<Object<'py>> {
    py.arguments(&[&refs.tuple_at(0)?, &refs.tuple_at(1)?, &refs.tuple_at(2)?])
}

/// Refuse a partial Git answer and keep the listing used by a preparing proof.
unsafe extern "C" fn refs(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let git = args.tuple_at(0)?;
        let builtins = py.module("builtins")?;
        let none = builtins.attr("None")?;
        let run = git.attr_or_none("_run")?;
        if run.value == none.value {
            return original.forward_keywords(&args, kwargs);
        }
        // The lane reader only uses the adapter's local command runner.
        let strict = py.module("types")?.method("SimpleNamespace", &[])?;
        strict.set("_run", &py.scoped_callable(&RUN, &run)?)?;
        let tail = args.method(
            "__getitem__",
            &[&builtins.method("slice", &[&py.int(1)?, &none])?],
        )?;
        let forwarded = py.arguments(&[&strict])?.method("__add__", &[&tail])?;
        let result = original.forward_keywords(&forwarded, kwargs)?;
        let state = CAPTURE.get();
        if let Some(listing) = result.as_ref().filter(|_| !state.is_null()) {
            if listing.value != none.value {
                // The preparation holds the state while this thread has capture armed.
                unsafe { (py.0.incref)(state) };
                let state = py.object(state, "merge close proof state")?;
                let entry = py.arguments(&[&git, &args.tuple_at(1)?, &inventory(py, listing)?])?;
                state.method("__setitem__", &[&py.text(LISTING)?, &entry])?;
            }
        }
        Ok(result)
    })
}

/// Git can skip broken refs, emit a warning, and still exit successfully.
unsafe extern "C" fn run(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let result = original.forward_keywords(&args, kwargs)?;
        if let Some(process) = &result {
            if process.attr_or_none("stderr")?.truth()? {
                process.set("returncode", &py.int(1)?)?;
            }
        }
        Ok(result)
    })
}

/// Repeat only the local listing while the write is open. Any change invalidates the proof.
pub(super) fn unchanged(py: &Python, state: &Object<'_>) -> Result<bool> {
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let entry = state.method("get", &[&py.text(LISTING)?])?;
    if entry.value == none.value {
        return Ok(false);
    }
    let sources = py.module("plangraph.keeper.context_sources")?;
    let Some(current) = sources.attr("_refs")?.call_preserving_error(
        &[
            &entry.tuple_at(0)?,
            &entry.tuple_at(1)?,
            &builtins.attr("True")?,
        ],
        || Ok(()),
    )?
    else {
        py.clear_exception();
        return Ok(false);
    };
    Ok(current.value != none.value
        && entry
            .tuple_at(2)?
            .method("__eq__", &[&inventory(py, &current)?])?
            .truth()?)
}
