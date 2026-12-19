//! Bind the native merge endpoint after the original Keeper server is ready.
use super::{
    batch::{invoke, method},
    Object, Python, Raw, Result,
};
use serde::Serialize;

static READY: super::MethodDef = method(c"native_merge_ready", ready);
static CONTROL: super::MethodDef = method(c"native_merge_control", control);

impl Python {
    pub(in super::super) fn json<T: Serialize>(&self, value: &T) -> Result<Object<'_>> {
        let data =
            serde_json::to_string(value).map_err(|err| format!("encode Keeper exchange: {err}"))?;
        self.module("json")?.method("loads", &[&self.text(&data)?])
    }

    pub(in super::super) fn daemon_ready(&self, settings: &Object<'_>) -> Result<Object<'_>> {
        self.scoped_callable(&READY, settings)
    }

    /// Run native I/O without holding the interpreter lock or touching Python objects.
    pub(in super::super) fn native<T>(&self, work: impl FnOnce() -> T) -> T {
        struct Restore<'a>(&'a super::Api, Raw);
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                unsafe { (self.0.restore_gil)(self.1) };
            }
        }
        let _restore = Restore(&self.0, unsafe { (self.0.release_gil)() });
        work()
    }

    /// Enter a Keeper lock or I/O context and always leave it before reporting a Rust error.
    pub(in super::super) fn with<'py, T>(
        &'py self,
        manager: &Object<'py>,
        work: impl FnOnce(Object<'py>) -> Result<T>,
    ) -> Result<T> {
        let none = self.module("builtins")?.attr("None")?;
        let view = manager.method("__enter__", &[])?;
        let result = work(view);
        manager.method("__exit__", &[&none, &none, &none])?;
        result
    }
}

unsafe extern "C" fn ready(settings: Raw, args: Raw) -> Raw {
    invoke(settings, args, |py, settings, args| {
        let server = args.tuple_at(0)?;
        let refresh = server.attr("merge_refresh")?;
        let original = refresh.attr("control")?;
        let data = py.arguments(&[&server, &settings, &original])?;
        refresh.set("control", &py.scoped_callable(&CONTROL, &data)?)?;
        Ok(Some(py.module("builtins")?.attr("None")?))
    })
}

unsafe extern "C" fn control(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let action = args.tuple_at(0)?;
        if action.decode_json::<serde_json::Value>()?.is_object() {
            return super::super::daemon::control(
                py,
                &data.tuple_at(0)?,
                &data.tuple_at(1)?,
                &action,
            )
            .map(Some);
        }
        data.tuple_at(2)?
            .call_preserving_error(&[&action], || Ok(()))
    })
}
