//! Call existing Keeper methods and run native work inside its writer transaction.
use super::{Object, Python, Result};

/// Invoke an existing guard while allowing the HTTP layer to preserve its refusal.
pub(super) fn call<'py>(
    store: &Object<'py>,
    name: &str,
    args: &[&Object<'py>],
) -> Result<Option<Object<'py>>> {
    store.attr(name)?.call_preserving_error(args, || Ok(()))
}

/// Commit what `work` wrote when it answers; a refusal or an error rolls everything back.
pub(super) fn write<'py>(
    py: &'py Python,
    store: &Object<'py>,
    work: impl FnOnce() -> Result<Option<Object<'py>>>,
) -> Result<Option<Object<'py>>> {
    let none = py.module("builtins")?.attr("None")?;
    let abort = py.module("builtins")?.attr("RuntimeError")?;
    let fallback = py.arguments(&[&abort, &abort.call(&[], &[])?, &none])?;
    let transaction = store.method("_write", &[])?;
    let exit = transaction.attr("__exit__")?;
    if transaction
        .attr("__enter__")?
        .call_preserving_error(&[], || Ok(()))?
        .is_none()
    {
        return Ok(None);
    }
    match work() {
        Ok(Some(reply)) => {
            if exit
                .call_preserving_error(&[&none, &none, &none], || Ok(()))?
                .is_none()
            {
                return Ok(None);
            }
            Ok(Some(reply))
        }
        Ok(None) => py.unwind_error(&exit, &fallback),
        Err(error) => {
            py.rollback(&exit, &fallback);
            Err(error)
        }
    }
}
