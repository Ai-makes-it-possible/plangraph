//! Share request-scoped spec observations across the native Keeper policy seams.
mod definitions;
mod preflight;
mod readiness;
mod transaction;

use preflight::{prepare, prepare_before, Prepared, PREFLIGHT_BUDGET};
use transaction::{observed, scope, with_preflight};

use super::{
    batch::invoke, delivery::refused as refuse, MethodCall, MethodDef, Object, Python, Raw, Result,
};
use crate::spec::prerequisite_git::Policy;
use serde_json::Value;
use std::{collections::BTreeSet, ffi::CStr};

impl Python {
    /// Bind the complete Store policy once, leaving non-Store daemon adapters alone.
    pub(in super::super) fn bind_spec_prerequisites(&self, store: &Object<'_>) -> Result<()> {
        let hooks = definitions::HOOKS.into_iter().chain(readiness::HOOKS);
        let expected = definitions::HOOKS.len() + readiness::HOOKS.len();
        self.bind_store_methods(store, hooks, expected)
    }

    /// Wrap the named Store methods once. A Store with only part of the set is refused.
    pub(super) fn bind_store_methods(
        &self,
        store: &Object<'_>,
        hooks: impl Iterator<Item = (&'static str, &'static MethodDef)>,
        expected: usize,
    ) -> Result<()> {
        let class = store.attr("__class__")?;
        let dictionary = class.attr("__dict__")?;
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        let builtins = self.module("builtins")?;
        let inspect = self.module("inspect")?;
        let mut present = 0;
        let mut staged = Vec::new();
        for (name, callback) in hooks {
            let attr = self.text(name)?;
            let current = dictionary.method("get", &[&attr])?;
            if builtins
                .method("isinstance", &[&current, &descriptor])?
                .truth()?
            {
                present += 1;
                continue;
            }
            let original = class.attr_or_none(name)?;
            if !original.truth()? {
                continue;
            }
            present += 1;
            let signature = inspect.method("signature", &[&original])?;
            let payload = self.arguments(&[&original, &signature])?;
            let callable = self.scoped_callable(callback, &payload)?;
            staged.push((name, descriptor.call(&[&callable], &[])?));
        }
        if present != 0 && present != expected {
            return Err("Keeper Store exposes an incomplete native hook set".into());
        }
        for (name, hook) in staged {
            class.set(name, &hook)?;
        }
        Ok(())
    }
}

/// Observe the specs of `keys` before a native rule opens its transaction: a preflight
/// releases the request lock, so it cannot run inside one.
pub(super) fn preflighted<'py, T>(
    py: &'py Python,
    store: &Object<'py>,
    keys: &BTreeSet<String>,
    work: impl FnOnce() -> Result<T>,
) -> Result<T> {
    if scope().is_some() {
        return work();
    }
    transaction::scoped(prepare(py, store, keys)?, work)
}

/// What the running preflight saw of the spec packet of `key`, if it looked.
pub(super) fn observed_spec(key: &str) -> Option<Policy> {
    scope().and_then(|scope| scope.borrow().prepared.policies.get(key).cloned())
}

/// Check the spec prerequisites of what the running write defined, before it commits.
pub(super) fn verify_definitions<'py>(
    py: &'py Python,
    store: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let none = py.module("builtins")?.attr("None")?;
    definitions::check_commit(py, store, none)
}

/// Describe a native Store method that accepts the original keyword arguments.
pub(super) const fn kw_method(
    name: &'static CStr,
    call: unsafe extern "C" fn(Raw, Raw, Raw) -> Raw,
) -> MethodDef {
    MethodDef {
        name: name.as_ptr(),
        call: MethodCall { keywords: call },
        flags: 3,
        doc: std::ptr::null(),
    }
}

pub(super) struct Bound<'py> {
    pub(super) py: &'py Python,
    original: Object<'py>,
    bound: Object<'py>,
    values: Object<'py>,
}

impl<'py> Bound<'py> {
    /// Pick up a named argument after the original signature binds the call.
    pub(super) fn get(&self, key: &str) -> Result<Object<'py>> {
        self.values.method("__getitem__", &[&self.py.text(key)?])
    }

    /// Replace one named argument while retaining all other Python objects.
    fn put(&self, key: &str, value: &Object<'_>) -> Result<()> {
        self.values
            .method("__setitem__", &[&self.py.text(key)?, value])?;
        Ok(())
    }

    /// Call the original implementation and allow its typed refusal to propagate.
    pub(super) fn forward(&self) -> Result<Option<Object<'py>>> {
        self.original
            .forward_keywords(&self.bound.attr("args")?, self.bound.attr("kwargs")?.value)
    }
}

/// Bind real Store arguments before inspecting or replacing a field.
pub(super) fn callback<F>(payload: Raw, args: Raw, kwargs: Raw, work: F) -> Raw
where
    F: for<'py> FnOnce(Bound<'py>) -> Result<Option<Object<'py>>>,
{
    invoke(payload, args, |py, payload, args| {
        let original = payload.tuple_at(0)?;
        let Some(bound) = payload
            .tuple_at(1)?
            .attr("bind")?
            .forward_keywords(&args, kwargs)?
        else {
            return Ok(None);
        };
        bound.method("apply_defaults", &[])?;
        let values = bound.attr("arguments")?;
        work(Bound {
            py,
            original,
            bound,
            values,
        })
    })
}

/// Access an optional Python mapping field without rebuilding or serializing its other entries.
fn lookup<'py>(py: &'py Python, map: &Object<'py>, key: &str) -> Result<Object<'py>> {
    map.method("get", &[&py.text(key)?])
}

/// Read the current graph item, using Keeper's own alias resolution entry point.
pub(super) fn item<'py>(py: &'py Python, store: &Object<'py>, key: &str) -> Result<Value> {
    store.raising("_item", &[&py.text(key)?])?.decode_json()
}

/// Preserve Keeper's canonical dependency identity and alias behavior.
pub(super) fn resolve<'py>(py: &'py Python, store: &Object<'py>, key: &str) -> Result<String> {
    py.decode(&store.raising("resolve_key", &[&py.text(key)?])?)
}

static PRELOCK: MethodDef = kw_method(c"native_spec_prelock", prelock);

/// Prepare only after the batch passes its existing shape and role checks.
unsafe extern "C" fn prelock(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let Some(result) = call.forward()? else {
            return Ok(None);
        };
        let Some(scope) = scope() else {
            return Ok(Some(result));
        };
        let store = call.get("self")?;
        let ops: Vec<Value> = call.get("ops")?.decode_json()?;
        let mut keys = BTreeSet::new();
        for op in ops {
            match op["op"].as_str() {
                Some("create") => {
                    let raw = &op["item"];
                    let rows = raw
                        .as_array()
                        .map_or(std::slice::from_ref(raw), Vec::as_slice);
                    keys.extend(rows.iter().filter_map(definitions::create_key));
                }
                Some("edit" | "add_dep" | "remove_dep" | "rehome") => {
                    if let Some(key) = op["key"].as_str() {
                        keys.insert(key.into());
                        if let Some((_, id)) = key.split_once(':') {
                            if let Some(project) = op["new_project"].as_str() {
                                keys.insert(format!("{project}:{id}"));
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        // The writer's audit fields belong to this call even if preflight yields the request lock.
        let names = [
            "_oversight_meta_list",
            "_oversight_ops",
            "_oversight_fail",
            "_oversight_denied_written",
        ];
        let audit = names
            .iter()
            .map(|name| store.attr_or_none(name))
            .collect::<Result<Vec<_>>>()?;
        let prepared = prepare(call.py, &store, &keys);
        for (name, value) in names.into_iter().zip(audit) {
            store.set(name, &value)?;
        }
        let prepared = prepared?;
        let ops: Vec<Value> = call.get("ops")?.decode_json()?;
        let observed = super::keeper_rules::question::observe(call.py, &store, &ops)?;
        scope.borrow_mut().prepared = prepared;
        scope.borrow_mut().observed = observed;
        Ok(Some(result))
    })
}

#[cfg(test)]
impl Python {
    /// Verify actual Store descriptors remain identical across repeated installation.
    pub(in super::super) fn check_spec_prerequisite_install<'py>(
        &'py self,
        namespace: &Object<'py>,
    ) -> Result<Object<'py>> {
        let builtins = self.module("builtins")?;
        let store_class = self.module("plangraph.keeper.store")?.attr("Store")?;
        let store = store_class.attr("__new__")?.call(&[&store_class], &[])?;
        let descriptor = || -> Result<Object<'_>> {
            let dict = store_class.attr("__dict__")?;
            dict.method("__getitem__", &[&self.text("_create")?])
        };
        self.bind_spec_prerequisites(&store)?;
        let installed = descriptor()?;
        let partial = self.module("functools")?.attr("partialmethod")?;
        assert!(builtins
            .method("isinstance", &[&installed, &partial])?
            .truth()?);
        self.bind_spec_prerequisites(&store)?;
        assert_eq!(descriptor()?.value, installed.value);

        definitions::check_definition_and_store_holder_rules(self, &store)?;
        definitions::check_edit_keys(self, &store)?;
        readiness::check_ready_races(self, namespace)?;
        let view = namespace.call(&[], &[])?;
        self.bind_spec_prerequisites(&view)?;
        let failing_git = namespace.call(&[], &[("repo_path", &builtins.attr("int")?)])?;
        assert!(preflight::source(self, &failing_git, "demo").is_err());
        Ok(view)
    }
}
