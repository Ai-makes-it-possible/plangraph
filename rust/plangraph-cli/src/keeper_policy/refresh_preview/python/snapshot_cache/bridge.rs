//! Keep callback arguments and Python errors across native cleanup.
use super::super::{MethodCall, MethodDef, Object, Python, Raw, Result};
use super::{super::batch::invoke, timing};
use std::{ffi::CStr, ptr};

/// Install a native descriptor while retaining the prior method in its payload.
pub(super) fn wrap(
    py: &Python,
    class: &Object<'_>,
    name: &str,
    binding: &'static MethodDef,
) -> Result<()> {
    let callback = py.scoped_callable(binding, &class.attr(name)?)?;
    let descriptor = py.object(unsafe { (py.0.instance_method)(callback.value) }, name)?;
    class.set(name, &descriptor)
}

/// Build a CPython descriptor that can forward untouched keyword arguments.
pub(super) const fn keywords(
    name: &'static CStr,
    call: unsafe extern "C" fn(Raw, Raw, Raw) -> Raw,
) -> MethodDef {
    MethodDef {
        name: name.as_ptr(),
        call: MethodCall { keywords: call },
        flags: 3,
        doc: ptr::null(),
    }
}

/// Keep the original exception live when forwarding into a Python dispatcher.
pub(super) fn forward<'py>(
    original: &Object<'py>,
    args: &Object<'py>,
    kwargs: Raw,
) -> Option<Object<'py>> {
    let py = original.python;
    let value = unsafe { (py.0.call)(original.value, args.value, kwargs) };
    (!value.is_null()).then(|| Object { python: py, value })
}

/// Fetch a keyword if supplied by the existing committed dispatcher.
pub(in crate::keeper_policy::refresh_preview::python) fn keyword<'py>(
    py: &'py Python,
    kwargs: Raw,
    name: &CStr,
) -> Option<Object<'py>> {
    if kwargs.is_null() {
        return None;
    }
    let value = unsafe { (py.0.dict_item)(kwargs, py.text(name.to_str().ok()?).ok()?.value) };
    (!value.is_null()).then(|| {
        unsafe { (py.0.incref)(value) };
        Object { python: py, value }
    })
}

pub(super) type SnapshotResult<'py, T> = std::result::Result<T, Exception<'py>>;

pub(super) enum Exception<'py> {
    Bridge(String),
    Python(Object<'py>, Object<'py>),
}

impl From<String> for Exception<'_> {
    /// Report a native bridge failure through the established exception wrapper.
    fn from(error: String) -> Self {
        Self::Bridge(error)
    }
}
impl From<&str> for Exception<'_> {
    /// Keep fixed diagnostics free of Python exception payloads.
    fn from(error: &str) -> Self {
        Self::Bridge(error.into())
    }
}

impl<'py> Exception<'py> {
    /// Take ownership of a pending exception so cleanup can call into Python.
    pub(super) fn take(py: &'py Python) -> SnapshotResult<'py, Self> {
        let (kind, value, _) = py.take_exception()?;
        Ok(Self::Python(kind, value))
    }

    /// Call without printing errors, including when a path or request target appears in them.
    pub(super) fn call(
        callable: &Object<'py>,
        args: &[&Object<'py>],
        kwargs: &[(&str, &Object<'py>)],
    ) -> SnapshotResult<'py, Object<'py>> {
        match callable.call_unprinted(args, kwargs)? {
            Some(value) => Ok(value),
            None => Err(Self::take(callable.python)?),
        }
    }

    /// Tell a lost database session from every other failure.
    pub(super) fn connection_lost(&self, py: &'py Python) -> Result<bool> {
        let Self::Python(_, value) = self else {
            return Ok(false);
        };
        let lost = py
            .module("plangraph.keeper.errors")?
            .attr("ConnectionLost")?;
        py.module("builtins")?
            .method("isinstance", &[value, &lost])?
            .truth()
    }

    /// Report an isolated session loss using the same diagnostic as committed reads.
    pub(super) fn report_reader_loss(&self, handler: &Object<'py>) -> Result<bool> {
        let reader_lost = self.connection_lost(handler.python)?;
        if let (true, Self::Python(_, value)) = (reader_lost, self) {
            handler.method("_fail_line", &[value])?;
        }
        Ok(reader_lost)
    }

    /// Return the original class and value to the Python handler after native cleanup.
    pub(super) fn raise(self) -> Result<Option<Object<'py>>> {
        match self {
            Self::Bridge(error) => Err(error),
            Self::Python(kind, value) => {
                unsafe { (kind.python.0.set_exception)(kind.value, value.value) };
                Ok(None)
            }
        }
    }
}

/// Apply the original transport checks for oversight without treating its token ID as a run token.
pub(super) unsafe extern "C" fn run_gate(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let verb = args.tuple_at(1)?;
        if timing::handler(py).is_none() || py.decode(&verb)? != "snapshot" {
            return Ok(forward(&original, &args, ptr::null_mut()));
        }
        let principal = args.tuple_at(0)?;
        let builtins = py.module("builtins")?;
        let auth = py.module("plangraph.keeper.auth")?;
        if !builtins
            .method(
                "isinstance",
                &[&principal, &auth.attr("OversightPrincipal")?],
            )?
            .truth()?
        {
            return Ok(forward(&original, &args, ptr::null_mut()));
        }
        let policy = py.module("plangraph.keeper.worker_policy")?;
        match Exception::call(
            &policy.attr("check")?,
            &[&principal, &verb],
            &[("transport", &builtins.attr("True")?)],
        ) {
            Ok(result) => Ok(Some(result)),
            Err(error) => error.raise(),
        }
    })
}
