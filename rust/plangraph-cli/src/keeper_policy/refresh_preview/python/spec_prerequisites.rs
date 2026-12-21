//! Share request-scoped spec observations across the native Keeper policy seams.
mod definitions;
mod readiness;

use super::{batch::invoke, MethodCall, MethodDef, Object, Python, Raw, Result};
use crate::spec::prerequisite_git::{self, Inventory, Policy, Source};
use serde_json::Value;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::CStr,
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

/// Bind descriptors on the real Store class so committed copies receive the same policy.
pub(super) fn install(py: &Python, store: &Object<'_>) -> Result<()> {
    let class = store.attr("__class__")?;
    for (name, callback) in definitions::HOOKS.into_iter().chain(readiness::HOOKS) {
        let original = class.attr(name)?;
        let signature = py.module("inspect")?.method("signature", &[&original])?;
        let payload = py.arguments(&[&original, &signature])?;
        let callable = py.scoped_callable(callback, &payload)?;
        let descriptor = py
            .module("functools")?
            .method("partialmethod", &[&callable])?;
        class.set(name, &descriptor)?;
    }
    Ok(())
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

/// Raise the Keeper refusal used by API status mapping and transactional rollback.
fn refuse<'py>(py: &'py Python, code: &str, reason: &str) -> Result<Option<Object<'py>>> {
    let class = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let error = class.call(&[&py.text(code)?, &py.text(reason)?], &[])?;
    unsafe { (py.0.set_exception)(class.value, error.value) };
    Ok(None)
}

#[derive(Default)]
struct Prepared {
    policies: BTreeMap<String, Policy>,
    pins: BTreeMap<Source, String>,
}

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
    let repo_ref = sources.method("_repo_ref", &[git, &project])?;
    let repo: Option<PathBuf> = repo_ref.tuple_at(0)?.decode_json()?;
    let Some(repo) = repo else {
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
    if keys.is_empty() {
        return Ok(Prepared::default());
    }
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let timing = py.module("plangraph.keeper.timing")?;
    let outside = timing.method("outside_request_lock", &[])?;
    let deadline = Instant::now() + Duration::from_secs(3);
    let projects: BTreeSet<_> = keys
        .iter()
        .filter_map(|key| key.split_once(':').map(|p| p.0))
        .collect();
    py.with(&outside, |_| {
        let budget = timing.method("io_budget", &[&py.int(3)?])?;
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

static WRITE: MethodDef = kw_method(c"native_spec_write", write);
static COMMIT: MethodDef = kw_method(c"native_spec_commit", commit);
static EXIT: MethodDef = super::batch::method(c"native_spec_write_exit", write_exit);

#[derive(Default)]
struct WriteScope {
    prepared: Prepared,
    touched: BTreeSet<String>,
}

thread_local! {
    static WRITE_SCOPE: RefCell<Option<Rc<RefCell<WriteScope>>>> = const { RefCell::new(None) };
}

/// Borrow the current thread's transactional preflight without keeping a thread-local borrow.
fn scope() -> Option<Rc<RefCell<WriteScope>>> {
    WRITE_SCOPE.with(|slot| slot.borrow().clone())
}

/// Keep preflight local to the original call, including on refusal or replay.
fn scoped<T>(prepared: Prepared, work: impl FnOnce() -> T) -> T {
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
        }))))
    });
    let _reset = Reset;
    work()
}

/// Preserve the current batch preflight or prepare the keys for a single verb.
fn with_preflight<'py, T>(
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
    super::batch::invoke(store, args, |py, store, args| {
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
