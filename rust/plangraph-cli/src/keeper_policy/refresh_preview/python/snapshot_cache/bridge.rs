//! Keep callback arguments and Python errors across native cleanup.
use super::super::{MethodCall, MethodDef, Object, Python, Raw, Result};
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
pub(super) fn keyword<'py>(py: &'py Python, kwargs: Raw, name: &CStr) -> Option<Object<'py>> {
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
        let py = callable.python;
        let args = py.arguments(args)?;
        let keywords = py.dict()?;
        for (key, value) in kwargs {
            if unsafe {
                (py.0.dict_set)(
                    keywords.value,
                    super::super::cstr(key)?.as_ptr(),
                    value.value,
                )
            } != 0
            {
                return Err(Self::take(py)?);
            }
        }
        forward(callable, &args, keywords.value).map_or_else(|| Self::take(py).and_then(Err), Ok)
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
