//! Keep prerequisite pins and pending definitions scoped to the Store write.
use super::{
    callback, definitions, kw_method, prepare, MethodDef, Object, Prepared, Python, Raw, Result,
};
use crate::keeper_policy::refresh_preview::python::keeper_rules::question::Observed;
use std::{cell::RefCell, collections::BTreeSet, rc::Rc};

pub(super) static WRITE: MethodDef = kw_method(c"native_spec_write", write);
pub(super) static COMMIT: MethodDef = kw_method(c"native_spec_commit", commit);
static EXIT: MethodDef = super::super::batch::method(c"native_spec_write_exit", write_exit);

#[derive(Default)]
pub(super) struct WriteScope {
    pub(super) prepared: Prepared,
    pub(super) touched: BTreeSet<String>,
    /// References of the questions in the running batch, read before it took the writer.
    pub(super) observed: Observed,
}

thread_local! {
    static WRITE_SCOPE: RefCell<Option<Rc<RefCell<WriteScope>>>> = const { RefCell::new(None) };
}

/// Borrow the current thread's transactional preflight without keeping a thread-local borrow.
pub(super) fn scope() -> Option<Rc<RefCell<WriteScope>>> {
    WRITE_SCOPE.with(|slot| slot.borrow().clone())
}

/// What the running batch read about outside references; empty for a single verb.
pub(super) fn observed() -> Observed {
    scope()
        .map(|scope| scope.borrow().observed.clone())
        .unwrap_or_default()
}

/// Keep preflight local to the original call, including on refusal or replay.
pub(super) fn scoped<T>(prepared: Prepared, work: impl FnOnce() -> T) -> T {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            WRITE_SCOPE.with(|slot| slot.replace(None));
        }
    }
    WRITE_SCOPE.with(|slot| {
        slot.replace(Some(Rc::new(RefCell::new(WriteScope {
            prepared,
            touched: BTreeSet::new(),
            observed: Observed::new(),
        }))))
    });
    let _reset = Reset;
    work()
}

/// Preserve the current batch preflight or prepare the keys for a single verb.
pub(super) fn with_preflight<'py, T>(
    py: &'py Python,
    store: &Object<'py>,
    keys: BTreeSet<String>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if scope().is_some() || keys.is_empty() {
        return work();
    }
    scoped(prepare(py, store, &keys)?, work)
}

/// Recheck a direct definition while the original transaction can still roll back.
unsafe extern "C" fn write(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let Some(manager) = call.forward()? else {
            return Ok(None);
        };
        let Some(scope) = scope() else {
            return Ok(Some(manager));
        };
        let py = call.py;
        let store = call.get("self")?;
        if scope.borrow().touched.is_empty() || store.attr("_batch")?.truth()? {
            return Ok(Some(manager));
        }
        let stack = py.module("contextlib")?.method("ExitStack", &[])?;
        let hook = py.scoped_callable(&EXIT, &store)?;
        let exit = stack.attr("__exit__")?;
        let none = py.module("builtins")?.attr("None")?;
        let fallback = py.arguments(&[&none, &none, &none])?;
        if stack
            .attr("enter_context")?
            .call_preserving_error(&[&manager], || Ok(()))?
            .is_none()
        {
            return Ok(None);
        }
        if stack
            .attr("push")?
            .call_preserving_error(&[&hook], || Ok(()))?
            .is_none()
        {
            return py.unwind_error(&exit, &fallback);
        }
        Ok(Some(stack))
    })
}

/// On a successful body, verify the pending definition before ExitStack commits it.
unsafe extern "C" fn write_exit(store: Raw, args: Raw) -> Raw {
    super::super::batch::invoke(store, args, |py, store, args| {
        let none = py.module("builtins")?.attr("None")?;
        if args.tuple_at(0)?.value == none.value {
            return definitions::check_commit(py, &store, none);
        }
        Ok(Some(none))
    })
}

/// Verify the final graph after all earlier batch siblings have been applied.
unsafe extern "C" fn commit(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let Some(result) = call.forward()? else {
            return Ok(None);
        };
        definitions::check_commit(call.py, &call.get("self")?, result)
    })
}
