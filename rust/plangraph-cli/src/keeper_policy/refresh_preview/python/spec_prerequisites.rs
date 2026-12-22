//! Share request-scoped spec observations across the native Keeper policy seams.
mod definitions;
mod readiness;
mod transaction;

use transaction::{scope, with_preflight};

use super::{
    batch::invoke, delivery::refused as refuse, MethodCall, MethodDef, Object, Python, Raw, Result,
};
use crate::spec::prerequisite_git::{self, Inventory, Policy, Source};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::CStr,
    path::PathBuf,
    time::{Duration, Instant},
};

impl Python {
    /// Bind the complete Store policy once, leaving non-Store daemon adapters alone.
    pub(in super::super) fn bind_spec_prerequisites(&self, store: &Object<'_>) -> Result<()> {
        let class = store.attr("__class__")?;
        let dictionary = class.attr("__dict__")?;
        let descriptor = self.module("functools")?.attr("partialmethod")?;
        let builtins = self.module("builtins")?;
        let inspect = self.module("inspect")?;
        let hooks = definitions::HOOKS.into_iter().chain(readiness::HOOKS);
        let expected = definitions::HOOKS.len() + readiness::HOOKS.len();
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
            return Err("Keeper Store exposes an incomplete spec prerequisite hook set".into());
        }
        for (name, hook) in staged {
            class.set(name, &hook)?;
        }
        Ok(())
    }
}

/// Describe a native Store method that accepts the original keyword arguments.
const fn kw_method(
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

struct Bound<'py> {
    py: &'py Python,
    original: Object<'py>,
    bound: Object<'py>,
    values: Object<'py>,
}

impl<'py> Bound<'py> {
    /// Pick up a named argument after the original signature binds the call.
    fn get(&self, key: &str) -> Result<Object<'py>> {
        self.values.method("__getitem__", &[&self.py.text(key)?])
    }

    /// Replace one named argument while retaining all other Python objects.
    fn put(&self, key: &str, value: &Object<'_>) -> Result<()> {
        self.values
            .method("__setitem__", &[&self.py.text(key)?, value])?;
        Ok(())
    }

    /// Call the original implementation and allow its typed refusal to propagate.
    fn forward(&self) -> Result<Option<Object<'py>>> {
        self.original
            .forward_keywords(&self.bound.attr("args")?, self.bound.attr("kwargs")?.value)
    }
}

/// Bind real Store arguments before inspecting or replacing a field.
fn callback<F>(payload: Raw, args: Raw, kwargs: Raw, work: F) -> Raw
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

#[derive(Default)]
struct Prepared {
    policies: BTreeMap<String, Policy>,
    pins: BTreeMap<Source, String>,
}

const PREFLIGHT_BUDGET: Duration = Duration::from_secs(3);

impl Prepared {
    /// Bind preflight evidence to the actual definition seen in the Store callback.
    fn policy(&self, key: &str, link: Option<&str>) -> Policy {
        self.policies
            .get(key)
            .map_or(Policy::Unverified, |p| prerequisite_git::bind(key, link, p))
    }

    /// Recheck local refs without fetching or reading triplet blobs inside transactions.
    fn pins_current(&self) -> bool {
        self.pins
            .iter()
            .all(|(source, rev)| source.tip().as_ref() == Ok(rev))
    }
}

/// Read the same config and work-index observation used by Keeper ready.
fn source<'py>(py: &'py Python, git: &Object<'py>, project: &str) -> Result<Option<Source>> {
    let project = py.text(project)?;
    let sources = py.module("plangraph.keeper.context_sources")?;
    if git.value == py.module("builtins")?.attr("None")?.value {
        return Ok(None);
    }
    let Some(configured) = git
        .attr("repo_path")?
        .call_preserving_error(&[&project], || Ok(()))?
    else {
        py.clear_exception();
        return Err("configured spec repository is unavailable".into());
    };
    let Some(repo) = configured.decode_json::<Option<PathBuf>>()? else {
        return Ok(None);
    };
    let Some(index) = sources
        .attr("work_index_cached")?
        .call_preserving_error(&[git, &project], || Ok(()))?
    else {
        py.clear_exception();
        return Err("spec work index unavailable".into());
    };
    if !index.truth()? {
        return Err("spec work index unavailable".into());
    }
    let stale = lookup(py, &index, "origin_stale").and_then(|value| value.truth());
    let reference = lookup(py, &index, "ref").and_then(|value| py.decode(&value));
    match (stale, reference) {
        (Ok(false), Ok(reference)) => Ok(Some(Source { repo, reference })),
        _ => Err("spec work index unavailable".into()),
    }
}

/// Pin each repository/ref once and share object inventories across all requested keys.
fn prepare<'py>(py: &'py Python, store: &Object<'py>, keys: &BTreeSet<String>) -> Result<Prepared> {
    prepare_before(py, store, keys, Instant::now() + PREFLIGHT_BUDGET)
}

/// Use the same deadline across preflights when readiness has to rank again.
fn prepare_before<'py>(
    py: &'py Python,
    store: &Object<'py>,
    keys: &BTreeSet<String>,
    deadline: Instant,
) -> Result<Prepared> {
    if keys.is_empty() {
        return Ok(Prepared::default());
    }
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let timing = py.module("plangraph.keeper.timing")?;
    let outside = timing.method("outside_request_lock", &[])?;
    let projects: BTreeSet<_> = keys
        .iter()
        .filter_map(|key| key.split_once(':').map(|p| p.0))
        .collect();
    py.with(&outside, |_| {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let budget = timing.method("io_budget", &[&py.json(&remaining.as_secs_f64())?])?;
        py.with(&budget, |_| {
            let sources = projects
                .into_iter()
                .map(|project| {
                    let observation = if Instant::now() < deadline {
                        source(py, &git, project)
                    } else {
                        Err("spec work index read budget exhausted".into())
                    };
                    (project, observation)
                })
                .collect::<BTreeMap<_, _>>();
            Ok(py.native(|| read_inventories(keys, sources, deadline)))
        })
    })
}

/// Keep all packet I/O outside request locks and graph transactions.
fn read_inventories(
    keys: &BTreeSet<String>,
    sources: BTreeMap<&str, Result<Option<Source>>>,
    deadline: Instant,
) -> Prepared {
    let mut prepared = Prepared::default();
    let mut inventory = BTreeMap::new();
    for key in keys {
        let project = key.split_once(':').map_or("", |parts| parts.0);
        let observed = match sources.get(project) {
            Some(Ok(Some(source))) => {
                let result = inventory.entry(source).or_insert_with(|| {
                    let rev = source.tip()?;
                    let inv = Inventory::read(&source.repo, &rev, deadline)?;
                    prepared.pins.insert(source.clone(), rev);
                    Ok::<_, String>(inv)
                });
                prerequisite_git::observe(key, result.as_ref().map(Some).map_err(|_| ()))
            }
            Some(Ok(None)) => Policy::Absent,
            _ => Policy::Unverified,
        };
        prepared.policies.insert(key.clone(), observed);
    }
    prepared
}

/// Access an optional Python mapping field without rebuilding or serializing its other entries.
fn lookup<'py>(py: &'py Python, map: &Object<'py>, key: &str) -> Result<Object<'py>> {
    map.method("get", &[&py.text(key)?])
}

/// Read the current graph item, using Keeper's own alias resolution entry point.
fn item<'py>(py: &'py Python, store: &Object<'py>, key: &str) -> Result<Value> {
    store.method("_item", &[&py.text(key)?])?.decode_json()
}

/// Preserve Keeper's canonical dependency identity and alias behavior.
fn resolve<'py>(py: &'py Python, store: &Object<'py>, key: &str) -> Result<String> {
    py.decode(&store.method("resolve_key", &[&py.text(key)?])?)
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
        if !prepared.pins_current() {
            return refuse(
                call.py,
                "conflict",
                "spec prerequisite ref moved; retry batch",
            );
        }
        scope.borrow_mut().prepared = prepared;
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

        definitions::check_holder_dependencies(self, &store)?;
        definitions::check_edit_keys(self, &store)?;
        readiness::check_ready_races(self, namespace)?;
        let view = namespace.call(&[], &[])?;
        self.bind_spec_prerequisites(&view)?;
        let failing_git = namespace.call(&[], &[("repo_path", &builtins.attr("int")?)])?;
        assert!(source(self, &failing_git, "demo").is_err());
        Ok(view)
    }
}
