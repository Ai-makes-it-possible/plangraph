//! Attach the native warmer to a detached Keeper scan.
use super::super::{MethodDef, Object, Python, Raw, Result};
use super::{invoke, method};
use crate::keeper_policy::refresh_preview::scan;
use std::ptr;

static SNAPSHOT: MethodDef = method(c"native_refresh_snapshot", snapshot);
static SCAN: MethodDef = method(c"native_merge_scan", scan_projects);

impl Python {
    /// Wrap the committed read without taking another read or changing its transaction.
    pub(in crate::keeper_policy::refresh_preview) fn batch_snapshot(
        &self,
        original: &Object<'_>,
    ) -> Result<Object<'_>> {
        self.scoped_callable(&SNAPSHOT, original)
    }
}

/// Attach batching only to the detached scan, leaving the live store's adapters alone.
unsafe extern "C" fn snapshot(original: Raw, _: Raw) -> Raw {
    invoke(original, ptr::null_mut(), |py, original, _| {
        let Some(read) = original.call_preserving_error(&[], || Ok(()))? else {
            return Ok(None);
        };
        // The legacy projects control also reads candidates, outside any generation.
        if !py
            .module("plangraph.keeper.timing")?
            .method("merge_refresh_timing", &[])?
            .truth()?
        {
            return Ok(Some(read));
        }
        let scan = read.tuple_at(1)?;
        py.discard_reader_auth_audit(&scan)?;
        isolate_adapters(py, &scan)?;
        let receiver = scan_receiver(py, &scan)?;
        scan.set("warm_merge_scan", &py.scoped_callable(&SCAN, &receiver)?)?;
        Ok(Some(read))
    })
}

/// Avoid retaining the Store through the warming callback installed on that Store.
fn scan_receiver<'py>(py: &'py Python, scan: &Object<'py>) -> Result<Object<'py>> {
    let type_error = py.module("builtins")?.attr("TypeError")?;
    let proxy = py.module("weakref")?.attr("proxy")?;
    match proxy.call_preserving_error(&[scan], || Ok(()))? {
        Some(receiver) => Ok(receiver),
        // Compatibility adapters can supply a view without weak-reference support.
        None if py.clear_if(&type_error) => Ok(scan.owned()),
        None => Err(py.exception_summary()?),
    }
}

/// Run bounded phases on the detached store used by the published generation.
unsafe extern "C" fn scan_projects(scan: Raw, args: Raw) -> Raw {
    invoke(scan, args, |py, scan, args| {
        scan::warm_scan(py, &scan, &args.tuple_at(0)?)?;
        Ok(Some(py.module("builtins")?.attr("None")?))
    })
}

/// Keep repository warming adapters private so concurrent daemon readers use their normal caches.
fn isolate_adapters<'py>(py: &'py Python, scan: &Object<'py>) -> Result<()> {
    let builtins = py.module("builtins")?;
    let none = builtins.attr("None")?;
    let ctx = builtins.method("getattr", &[scan, &py.text("ctx")?, &none])?;
    if !ctx.truth()? {
        return Ok(());
    }
    let copy = py.module("copy")?.attr("copy")?;
    let ctx = copy.call(&[&ctx], &[])?;
    let mapping = builtins
        .method("isinstance", &[&ctx, &builtins.attr("dict")?])?
        .truth()?;
    for name in ["git", "ci"] {
        let key = py.text(name)?;
        let adapter = scan.method("_adapter", &[&key])?;
        if !adapter.truth()? {
            continue;
        }
        if name == "git" {
            let fields = builtins.method("getattr", &[&adapter, &py.text("__dict__")?, &none])?;
            if fields.value != none.value {
                // Share the normal work index across generations, including the first cold read.
                fields.method(
                    "setdefault",
                    &[&py.text("_context_work_index")?, &py.dict()?],
                )?;
            }
        }
        let adapter = copy.call(&[&adapter], &[])?;
        if name == "git"
            && builtins
                .method("hasattr", &[&adapter, &py.text("_context_pure_git")?])?
                .truth()?
        {
            adapter.delete("_context_pure_git")?;
        }
        if mapping {
            ctx.method("__setitem__", &[&key, &adapter])?;
        } else {
            ctx.set(name, &adapter)?;
        }
    }
    scan.set("ctx", &ctx)
}
