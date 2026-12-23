//! Feed deployed-edge eligibility into the existing Keeper stalled calculation.
use super::{
    client::filter_ready, invoke, keywords, requirements, Object, Python, Raw, Requirements, Result,
};
use std::cell::RefCell;

static ALERTS: super::super::MethodDef = keywords(c"native_deployed_alerts", alerts);
static READY: super::super::MethodDef = keywords(c"native_alert_ready", ready);

thread_local! {
    static EDGES: RefCell<Requirements> = const { RefCell::new(Requirements::new()) };
}

/// Share the alert readiness hook with the server digest through _alerts.
pub(super) fn install(py: &Python, read: &Object<'_>) -> Result<()> {
    py.bind_method(read, "_alerts", &ALERTS)?;
    let views = py.module("plangraph.views")?;
    views.set("ready", &py.scoped_callable(&READY, &views.attr("ready")?)?)
}

/// Set graph eligibility only for the current alert calculation.
unsafe extern "C" fn alerts(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let edges = requirements(py, &args.tuple_at(0)?, true, None)?;
        let previous = EDGES.with(|scope| scope.replace(edges));
        original.forward_keywords_then(&args, kwargs, || {
            EDGES.with(|scope| scope.replace(previous));
            Ok(())
        })
    })
}

/// Adjust the ready rows while leaving the stalled rule in the frozen reader.
unsafe extern "C" fn ready(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(rows) = original.forward_keywords_then(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        EDGES.with(|scope| filter_ready(py, rows, &scope.borrow()).map(Some))
    })
}
