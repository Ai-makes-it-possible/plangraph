//! Observe exceptions at the daemon boundaries that turn Python errors into scan state.
use super::{Api, Object, Python, Raw, Result};
use libc::c_int;
use std::{cell::Cell, ptr};

const PY_TRACE_EXCEPTION: c_int = 1;
thread_local! {
    static TRACE: Cell<Option<Trace>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
struct Trace {
    api: *const Api,
    codes: [Raw; 4],
}

struct Reset<'py>(&'py Api);

impl Drop for Reset<'_> {
    fn drop(&mut self) {
        unsafe { (self.0.set_trace)(None, ptr::null_mut()) };
        TRACE.with(|slot| slot.set(None));
    }
}

impl Python {
    /// Keep only exceptions that reached the refresh builder or its repository boundary.
    pub(in super::super) fn trace_refresh<T>(
        &self,
        build: &Object<'_>,
        store: &Object<'_>,
        run: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let build = build.attr("__code__")?;
        let scan = store.attr("warm_merge_scan")?.attr("__code__")?;
        let decisions = store.attr("_decision_snapshot")?.attr("__code__")?;
        // Future.result propagates the worker traceback to this owner-thread frame.
        let deploy = store.attr("_finish_unnamed_deploy")?.attr("__code__")?;
        TRACE.with(|slot| {
            slot.set(Some(Trace {
                api: &self.0,
                codes: [build.value, scan.value, decisions.value, deploy.value],
            }));
        });
        let _reset = Reset(&self.0);
        // The trace is installed only on the calling thread and the code objects outlive it.
        unsafe { (self.0.set_trace)(Some(trace), ptr::null_mut()) };
        run()
    }
}

/// Display the CPython exception triple while its source frame is still available.
unsafe extern "C" fn trace(_: Raw, frame: Raw, event: c_int, args: Raw) -> c_int {
    if event == PY_TRACE_EXCEPTION {
        TRACE.with(|slot| {
            if let Some(trace) = slot.get() {
                // CPython provides a live frame and a borrowed (type, value, traceback) tuple.
                let api = unsafe { &*trace.api };
                let code = unsafe { (api.frame_code)(frame) };
                if code.is_null() {
                    unsafe { (api.clear)() };
                    return;
                }
                let found = trace.codes.contains(&code);
                unsafe { (api.decref)(code) };
                if found {
                    let kind = unsafe { (api.tuple_item)(args, 0) };
                    let value = unsafe { (api.tuple_item)(args, 1) };
                    let traceback = unsafe { (api.tuple_item)(args, 2) };
                    if !kind.is_null() && !value.is_null() {
                        unsafe { (api.display_error)(kind, value, traceback) };
                    }
                }
            }
        });
    }
    0
}
