//! Install spec-landing projections at the Keeper's existing context boundaries.
mod cache;
mod direct;
mod index;
#[cfg(test)]
mod tests;

use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use std::time::{Duration, Instant};

const HINT: &str = "spec_landed";
static WORK: MethodDef = method(c"native_claim_work", direct::work);
static DELIVERY: MethodDef = method(c"native_indexed_delivery", index::delivery);
static STALE: MethodDef = method(c"native_claim_stale", stale);

impl Python {
    /// Bind the writer and all committed read views before the daemon serves requests.
    pub(in super::super) fn bind_claim_landings(&self) -> Result<()> {
        let class = self
            .module("plangraph.keeper.store_context")?
            .attr("ContextMixin")?;
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        let builtins = self.module("builtins")?;
        for (name, callback) in [
            ("_work", &WORK),
            ("_indexed_delivery", &DELIVERY),
            ("_stale_reason", &STALE),
        ] {
            let original = get(self, &class.attr("__dict__")?, name)?;
            if builtins
                .method("isinstance", &[&original, &descriptor])?
                .truth()?
            {
                continue;
            }
            let payload = if name == "_work" {
                self.arguments(&[&original, &direct::candidate_reader(self)?])?
            } else {
                original
            };
            let native = self.scoped_callable(callback, &payload)?;
            class.set(name, &descriptor.call(&[&native], &[])?)?;
        }
        Ok(())
    }
}

/// Report a spec landing on active items when the existing stale reason has no delivery.
unsafe extern "C" fn stale(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let ctx = args.tuple_at(2)?;
        let Some(previous) = original.call_preserving_error(&[&store, &item, &ctx], || Ok(()))?
        else {
            return Ok(None);
        };
        let work = lookup(py, &ctx, "work_exists")?;
        if !work.truth()? || lookup(py, &work, "commits")?.truth()? {
            return Ok(Some(previous));
        }
        let hint = lookup(py, &work, HINT)?;
        let terminal = py.module("plangraph.views")?.attr("TERMINAL")?;
        if !hint.truth()?
            || terminal
                .method("__contains__", &[&lookup(py, &item, "state")?])?
                .truth()?
        {
            return Ok(Some(previous));
        }
        let hint = py.decode(&hint)?;
        let message = if previous.truth()? {
            format!("{}; {hint}", py.decode(&previous)?)
        } else {
            hint
        };
        py.text(&message).map(Some)
    })
}

/// Reserve time for installing the partial projection inside the claim budget.
fn deadline(py: &Python, timing: &Object<'_>) -> Result<Instant> {
    let budget: f64 = timing.method("io_timeout", &[&py.int(4)?])?.decode_json()?;
    Ok(Instant::now() + Duration::from_secs_f64(budget * 0.9))
}

/// Read a required Python mapping entry.
fn get<'py>(py: &'py Python, mapping: &Object<'py>, name: &str) -> Result<Object<'py>> {
    mapping.method("__getitem__", &[&py.text(name)?])
}

/// Read an optional Python mapping entry.
fn lookup<'py>(py: &'py Python, mapping: &Object<'py>, name: &str) -> Result<Object<'py>> {
    mapping.method("get", &[&py.text(name)?])
}

/// Set a Python mapping entry without translating its other values.
fn put<'py>(py: &'py Python, mapping: &Object<'py>, name: &str, value: &Object<'py>) -> Result<()> {
    mapping.method("__setitem__", &[&py.text(name)?, value])?;
    Ok(())
}
