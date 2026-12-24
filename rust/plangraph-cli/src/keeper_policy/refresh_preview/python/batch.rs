//! Attach native observation preparation to a private Keeper scan.
use super::{MethodCall, MethodDef, Object, Python, Raw, Result, CALLBACK_API};
use std::{marker::PhantomData, ptr};

static SNAPSHOT: MethodDef = method(c"native_refresh_snapshot", snapshot);
static SCAN: MethodDef = method(c"native_merge_scan", scan_projects);
static LOOKUP: MethodDef = method(c"native_refresh_lookup", lookup);

pub(super) const fn method(name: &'static std::ffi::CStr, call: super::CFunction) -> MethodDef {
    MethodDef {
        name: name.as_ptr(),
        call: MethodCall { positional: call },
        flags: 0x0001,
        doc: ptr::null(),
    }
}

impl Python {
    /// Wrap the committed read without taking an extra store read or changing its transaction.
    pub(in super::super) fn batch_snapshot(&self, original: &Object<'_>) -> Result<Object<'_>> {
        self.scoped_callable(&SNAPSHOT, original)
    }

    /// Overlay exact observations, keeping the original callable for cache misses.
    pub(in super::super) fn batch_lookup<'py>(
        &'py self,
        original: &Object<'py>,
        values: &Object<'py>,
    ) -> Result<Object<'py>> {
        let payload = self.arguments(&[original, values])?;
        self.scoped_callable(&LOOKUP, &payload)
    }
}

impl<'py> Object<'py> {
    /// Call an existing function with positional and keyword arguments.
    pub(in super::super) fn call(&self, args: &[&Self], kwargs: &[(&str, &Self)]) -> Result<Self> {
        self.call_unprinted(args, kwargs)?
            .ok_or_else(|| self.python.error("call existing Keeper function"))
    }

    /// Marshal one call and leave any Python exception pending for its caller.
    pub(super) fn call_unprinted(
        &self,
        args: &[&Self],
        kwargs: &[(&str, &Self)],
    ) -> Result<Option<Self>> {
        let py = self.python;
        let Some(positional) = py.positional(args) else {
            return Ok(None);
        };
        let dict = unsafe { (py.0.dict)() };
        if dict.is_null() {
            return Ok(None);
        }
        let keywords = Self {
            python: py,
            value: dict,
        };
        for (key, arg) in kwargs {
            if unsafe { (py.0.dict_set)(dict, super::cstr(key)?.as_ptr(), arg.value) } != 0 {
                return Ok(None);
            }
        }
        let value = unsafe { (py.0.call)(self.value, positional.value, keywords.value) };
        Ok((!value.is_null()).then(|| Self { python: py, value }))
    }

    /// Read an optional attribute without displaying an AttributeError on ordinary absence.
    pub(in super::super) fn attr_or_none(&self, name: &str) -> Result<Self> {
        let py = self.python;
        let builtins = py.module("builtins")?;
        builtins.method("getattr", &[self, &py.text(name)?, &builtins.attr("None")?])
    }

    /// Call a method and leave its exception pending, so that a refusal or a lost
    /// connection reaches Keeper with its own class.
    pub(in super::super) fn raising(&self, name: &str, args: &[&Self]) -> Result<Self> {
        self.attr(name)?
            .call_preserving_error(args, || Ok(()))?
            .ok_or_else(|| format!("{name} raised"))
    }

    /// Leave a Python exception set for the native callback's caller after restoring its adapter.
    pub(in super::super) fn call_preserving_error(
        &self,
        args: &[&Self],
        cleanup: impl FnOnce() -> Result<()>,
    ) -> Result<Option<Self>> {
        self.forward_preserving_error(&self.python.arguments(args)?, cleanup)
    }

    /// Call with keywords without clearing Keeper's original exception.
    pub(super) fn call_with_keywords_preserving(
        &self,
        args: &[&Self],
        kwargs: &[(&str, &Self)],
    ) -> Result<Option<Self>> {
        let py = self.python;
        let positional = py.arguments(args)?;
        let keywords = py.dict()?;
        for (key, value) in kwargs {
            keywords.method("__setitem__", &[&py.text(key)?, value])?;
        }
        self.forward_keywords(&positional, keywords.value)
    }

    /// Pass through a caller's positional and keyword arguments with its exceptions intact.
    pub(super) fn forward_keywords(&self, args: &Self, kwargs: Raw) -> Result<Option<Self>> {
        let py = self.python;
        let value = unsafe { (py.0.call)(self.value, args.value, kwargs) };
        if value.is_null() {
            return Ok(None);
        }
        py.object(value, "native callback return").map(Some)
    }

    /// Call with the actual positional tuple, retaining Python refusals through cleanup.
    pub(super) fn forward_preserving_error(
        &self,
        args: &Self,
        cleanup: impl FnOnce() -> Result<()>,
    ) -> Result<Option<Self>> {
        let Some(value) = self.forward_keywords(args, ptr::null_mut())? else {
            return self.python.preserve_error(cleanup);
        };
        cleanup()?;
        Ok(Some(value))
    }
}

impl<'py> Python {
    /// Build a positional tuple for callers that use ordinary bridge diagnostics.
    pub(in super::super) fn arguments(&self, args: &[&Object<'_>]) -> Result<Object<'_>> {
        self.positional(args).ok_or_else(|| self.error("arguments"))
    }

    /// Allocate and fill positional arguments without consuming a Python exception.
    fn positional(&self, args: &[&Object<'_>]) -> Option<Object<'_>> {
        let value = unsafe { (self.0.tuple)(args.len() as isize) };
        if value.is_null() {
            return None;
        }
        let positional = Object {
            python: self,
            value,
        };
        for (index, arg) in args.iter().enumerate() {
            // PyTuple_SetItem consumes one reference.
            unsafe { (self.0.incref)(arg.value) };
            if unsafe { (self.0.tuple_set)(value, index as isize, arg.value) } != 0 {
                return None;
            }
        }
        Some(positional)
    }

    /// Clear a Python exception that has been classified and will be replaced.
    pub(super) fn clear_exception(&self) {
        unsafe { (self.0.clear)() };
    }

    /// Whether a Python exception waits for the caller.
    pub(in super::super) fn pending(&self) -> bool {
        !unsafe { (self.0.error_set)() }.is_null()
    }

    /// Drop the pending exception when it is one of `class`; every other one stays.
    pub(in super::super) fn clear_if(&self, class: &Object<'_>) -> bool {
        let matched = unsafe { (self.0.error_matches)(class.value) } != 0;
        if matched {
            self.clear_exception();
        }
        matched
    }

    pub(super) fn take_exception(&self) -> Result<(Object<'_>, Object<'_>, Option<Object<'_>>)> {
        let (mut kind, mut error, mut trace) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        unsafe {
            (self.0.fetch_error)(&mut kind, &mut error, &mut trace);
            (self.0.normalize_error)(&mut kind, &mut error, &mut trace);
        }
        let trace = (!trace.is_null())
            .then(|| self.object(trace, "exception traceback"))
            .transpose()?;
        Ok((
            self.object(kind, "exception class")?,
            self.object(error, "exception")?,
            trace,
        ))
    }

    /// Consume the pending error and report only its class and Keeper contract details.
    pub(in super::super) fn exception_summary(&self) -> Result<String> {
        let (kind, error, _) = self.take_exception()?;
        let name = self.decode(&kind.attr("__name__")?)?;
        if !matches!(name.as_str(), "Refused" | "ConnectionLost") {
            return Ok(name);
        }
        let errors = self.module("plangraph.keeper.errors")?;
        if kind.value != errors.attr(&name)?.value {
            return Ok(name);
        }
        let builtins = self.module("builtins")?;
        if name == "ConnectionLost" {
            let phase = error.attr_or_none("phase")?;
            let yes = builtins.attr("True")?;
            for allowed in ["statement", "commit"] {
                if self.text(allowed)?.method("__eq__", &[&phase])?.value == yes.value {
                    return Ok(format!("{name}: {allowed}"));
                }
            }
            return Ok(name);
        }
        let Some(message) = builtins
            .attr("str")?
            .call_preserving_error(&[&error], || Ok(()))?
        else {
            self.clear_exception();
            return Ok(name);
        };
        self.decode(&message)
    }

    /// Pass the pending error into the transaction's exit handlers so a refusal rolls back.
    pub(super) fn unwind_error<'a>(
        &'a self,
        exit: &Object<'a>,
        fallback: &Object<'a>,
    ) -> Result<Option<Object<'a>>> {
        let prepared = (|| {
            let (kind, error, trace) = self.take_exception()?;
            let none = fallback.tuple_at(2)?;
            let args = self.arguments(&[&kind, &error, trace.as_ref().unwrap_or(&none)])?;
            Ok((kind, error, trace, args))
        })();
        let (kind, error, trace, args) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => {
                self.rollback(exit, fallback);
                return Err(error);
            }
        };
        let outcome = unsafe { (self.0.call)(exit.value, args.value, ptr::null_mut()) };
        if outcome.is_null() {
            // A contextmanager re-raises the same exception after rollback.
            if let Ok((_, rollback_error, _)) = self.take_exception() {
                if rollback_error.value != error.value {
                    eprintln!("keeper: merge transaction raised an additional cleanup exception");
                }
            }
        } else {
            drop(self.object(outcome, "Keeper transaction cleanup")?);
        }
        let transfer = |object: Object<'_>| {
            let raw = object.value;
            std::mem::forget(object);
            raw
        };
        unsafe {
            (self.0.restore_error)(
                transfer(kind),
                transfer(error),
                trace.map_or(ptr::null_mut(), transfer),
            )
        };
        Ok(None)
    }

    /// Run the ExitStack with an exception, keeping cleanup diagnostics separate.
    pub(super) fn rollback<'a>(&'a self, exit: &Object<'a>, args: &Object<'a>) {
        let result =
            exit.forward_preserving_error(args, || Ok(()))
                .and_then(|result| match result {
                    Some(_) => Ok(()),
                    None => Err(self.exception_summary()?),
                });
        if let Err(error) = result {
            eprintln!(
                "keeper: merge transaction cleanup failed: {}",
                pg_worker_core::redact::redact(&error)
            );
        }
    }

    /// Expose a Rust callback error to the existing Python exception handlers.
    pub(super) fn raise_runtime_error(&self, error: &str) -> Result<()> {
        let kind = self.module("builtins")?.attr("RuntimeError")?;
        let message = self.text(error)?;
        unsafe { (self.0.set_exception)(kind.value, message.value) };
        Ok(())
    }

    /// Let the current Python exception reach the caller after releasing native resources.
    pub(super) fn preserve_error(
        &self,
        cleanup: impl FnOnce() -> Result<()>,
    ) -> Result<Option<Object<'py>>> {
        let (mut kind, mut error, mut trace) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
        unsafe { (self.0.fetch_error)(&mut kind, &mut error, &mut trace) };
        if let Err(error) = cleanup() {
            eprintln!("keeper: merge callback cleanup failed: {error}");
        }
        unsafe { (self.0.restore_error)(kind, error, trace) };
        Ok(None)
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
        isolate_adapters(py, &scan)?;
        scan.set("warm_merge_scan", &py.scoped_callable(&SCAN, &scan)?)?;
        Ok(Some(read))
    })
}

/// Run bounded phases on the detached store used by the published generation.
unsafe extern "C" fn scan_projects(scan: Raw, args: Raw) -> Raw {
    invoke(scan, args, |py, scan, args| {
        super::super::scan::warm_scan(py, &scan, &args.tuple_at(0)?)?;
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

unsafe extern "C" fn lookup(payload: Raw, args: Raw) -> Raw {
    let Some(api) = CALLBACK_API.get() else {
        return ptr::null_mut();
    };
    // CPython supplies the actual positional tuple, which is also the lookup key.
    let values = unsafe { (api.tuple_item)(payload, 1) };
    let value = unsafe { (api.dict_item)(values, args) };
    if !value.is_null() {
        unsafe { (api.incref)(value) };
        return value;
    }
    if !unsafe { (api.error_set)() }.is_null() {
        return ptr::null_mut();
    }
    let original = unsafe { (api.tuple_item)(payload, 0) };
    unsafe { (api.call)(original, args, ptr::null_mut()) }
}

pub(super) fn invoke<F>(payload: Raw, args: Raw, call: F) -> Raw
where
    F: for<'py> FnOnce(&'py Python, Object<'py>, Object<'py>) -> Result<Option<Object<'py>>>,
{
    let Some(api) = CALLBACK_API.get() else {
        return ptr::null_mut();
    };
    let py = Python(*api, PhantomData);
    let result = (|| {
        // CPython holds both objects and the GIL throughout the callback.
        unsafe { (api.incref)(payload) };
        let payload = py.object(payload, "native batch payload")?;
        let args = if args.is_null() {
            py.arguments(&[])?
        } else {
            unsafe { (api.incref)(args) };
            py.object(args, "native batch arguments")?
        };
        call(&py, payload, args)
    })();
    match result {
        Ok(Some(value)) => {
            unsafe { (api.incref)(value.value) };
            value.value
        }
        Ok(None) => ptr::null_mut(),
        Err(error) => {
            // A pending exception already says what happened, and better.
            if !py.pending() {
                let _ = py.raise_runtime_error(&error);
            }
            ptr::null_mut()
        }
    }
}

/// Register a CPython callback that forwards optional keyword arguments.
pub(super) const fn keywords(
    name: &'static std::ffi::CStr,
    call: unsafe extern "C" fn(Raw, Raw, Raw) -> Raw,
) -> MethodDef {
    MethodDef {
        name: name.as_ptr(),
        call: MethodCall { keywords: call },
        flags: 0x0003,
        doc: ptr::null(),
    }
}

impl<'py> Object<'py> {
    /// Forward arguments and preserve a Keeper refusal across native cleanup.
    pub(super) fn forward_keywords_then(
        &self,
        args: &Self,
        kwargs: Raw,
        cleanup: impl FnOnce() -> Result<()>,
    ) -> Result<Option<Self>> {
        let py = self.python;
        let value = unsafe { (py.0.call)(self.value, args.value, kwargs) };
        if value.is_null() {
            return py.preserve_error(cleanup);
        }
        let result = py.object(value, "Keeper callback result")?;
        cleanup()?;
        Ok(Some(result))
    }
}
