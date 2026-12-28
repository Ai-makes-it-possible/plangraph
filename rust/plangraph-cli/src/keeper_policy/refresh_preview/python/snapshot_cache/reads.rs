//! Serve the existing ready and show renderers with facts from their committed snapshot.
use super::{
    bridge::{Exception, SnapshotResult},
    Object, Python,
};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyList, PyTuple},
};
use std::{cell::RefCell, collections::HashMap, sync::Arc};

type Shared = Py<PyAny>;

pub(super) struct Captured<'py> {
    pub graph: Object<'py>,
    pub hosts: Object<'py>,
    pub reads: Reads,
}

#[derive(Default)]
pub(super) struct Reads {
    graph: Option<Arc<Graph>>,
}

struct Graph {
    items: Shared,
    states: Shared,
    trains: Option<Shared>,
    dependents: Shared,
    corrected: Shared,
    fixed: Shared,
    candidates: Shared,
    priorities: Shared,
    unblocks: Shared,
    clock: Shared,
    activity: Shared,
    reasons: Shared,
    show: Shared,
    deployment_requirements: Arc<Requirements>,
    unmet_deployment_requirements: Arc<Requirements>,
    completed: HashMap<(Option<String>, Option<String>), Counts>,
}

use crate::keeper_policy::refresh_preview::deployment_graph::Requirements;

#[derive(Clone, Copy, Default)]
struct Counts {
    total: usize,
    deployed: usize,
}

/// Reuse the same rows for the snapshot builder and for keyed reads of this head.
pub(super) fn capture<'py>(
    store: &Object<'py>,
    now: &Object<'py>,
    capture_trains: bool,
) -> SnapshotResult<'py, (Object<'py>, Reads)> {
    let py = store.python;
    let store = py.module("copy")?.method("copy", &[store])?;
    let rows = super::bridge::Exception::call(
        &store.attr("_build_items")?,
        &[&super::bridge::Exception::call(
            &store.attr("_build_dep_map")?,
            &[],
            &[],
        )?],
        &[],
    )?;
    pyo3::Python::attach(|py| {
        constant(
            &store.to_bound(py),
            "_all_items",
            rows.to_bound(py).unbind(),
        )
    })
    .map_err(error)?;
    let measured = super::timing::measured(&store.attr("_snapshot")?, "build_ms")?;
    let graph = super::bridge::Exception::call(&measured, &[now], &[])?;
    let reads = pyo3::Python::attach(|attached| {
        match Reads::new(
            &store.to_bound(attached),
            &rows.to_bound(attached),
            &graph.to_bound(attached),
            capture_trains,
        ) {
            Ok(reads) => Ok(reads),
            Err(error) => {
                error.restore(attached);
                Err(Exception::take(py)?)
            }
        }
    })?;
    Ok((graph, reads))
}

fn error(error: PyErr) -> String {
    pyo3::Python::attach(|py| error.get_type(py).to_string())
}

fn constant(owner: &Bound<'_, PyAny>, name: &str, value: Shared) -> PyResult<()> {
    let callback = PyCFunction::new_closure(owner.py(), None, None, move |args, _| {
        Ok::<_, PyErr>(value.clone_ref(args.py()))
    })?;
    owner.setattr(name, callback)
}

fn dict_get<'py>(mapping: &Bound<'py, PyAny>, key: &str) -> PyResult<Bound<'py, PyAny>> {
    mapping.call_method1("get", (key,))
}

impl Reads {
    fn new(
        store: &Bound<'_, PyAny>,
        rows: &Bound<'_, PyAny>,
        snapshot: &Bound<'_, PyAny>,
        capture_trains: bool,
    ) -> PyResult<Self> {
        let py = store.py();
        let views = py.import("plangraph.views")?;
        let context = py.import("plangraph.keeper.store_context")?;
        let items = views.call_method1("index", (rows,))?;
        let graph = context.call_method1("_graph", (&items,))?;
        let unblocks = views.call_method1("unblocks", (rows,))?;
        let states = PyDict::new(py);
        let fixed = PyDict::new(py);
        let priorities = PyDict::new(py);
        let show = PyDict::new(py);
        let candidates = PyList::empty(py);
        let mut deployment_requirements = Requirements::new();
        let mut unmet_deployment_requirements = Requirements::new();
        let mut completed = HashMap::<_, Counts>::new();
        let published = views.call_method1("index", (snapshot.get_item("items")?,))?;
        let mut cancelled = Vec::new();
        for row in rows.try_iter()? {
            let row = row?;
            let key: String = row.get_item("key")?.extract()?;
            let state: String = row.get_item("state")?.extract()?;
            let selected = published.get_item(&key)?;
            states.set_item(&key, &state)?;
            if state == "open" {
                candidates.append(&row)?;
            } else if state == "cancelled" {
                cancelled.push(key.clone());
            }
            let priority = PyDict::new(py);
            let effective = dict_get(&selected, "effective_priority")?;
            priority.set_item(
                "effective",
                if effective.is_none() {
                    row.get_item("priority")?
                } else {
                    effective
                },
            )?;
            priority.set_item("via", dict_get(&selected, "priority_via")?)?;
            priorities.set_item(&key, priority)?;
            let fields = PyDict::new(py);
            for field in [
                "writer_model",
                "seat_models",
                "run_ids",
                "created_at",
                "done_at",
                "reviewed",
                "merged",
                "reviews",
                "incidents",
                "deployment",
                "effective_state",
                "depends_on_deployed",
            ] {
                fields.set_item(field, dict_get(&selected, field)?)?;
            }
            show.set_item(&key, fields)?;
            fixed.set_item(&key, selected.get_item("fixed_by")?)?;
            if let Some(deps) =
                dict_get(&selected, "depends_on_deployed")?.extract::<Option<Vec<String>>>()?
            {
                for dep in deps {
                    let deployed = published.call_method1("get", (&dep,))?;
                    if deployed.is_none()
                        || dict_get(&deployed, "effective_state")?
                            .extract::<Option<String>>()?
                            .as_deref()
                            != Some("deployed")
                    {
                        unmet_deployment_requirements
                            .entry(key.clone())
                            .or_default()
                            .insert(dep.clone());
                    }
                    deployment_requirements
                        .entry(key.clone())
                        .or_default()
                        .insert(dep);
                }
            }
            if state == "done" {
                let project = row.get_item("project")?.extract::<String>()?;
                let owner = row.get_item("owner")?.extract::<Option<String>>()?;
                let deployed = dict_get(&selected, "effective_state")?
                    .extract::<Option<String>>()?
                    .as_deref()
                    == Some("deployed");
                for project in [None, Some(project)] {
                    for owner in std::iter::once(None).chain(owner.clone().map(Some)) {
                        let entry = completed.entry((project.clone(), owner)).or_default();
                        entry.total += 1;
                        entry.deployed += usize::from(deployed);
                    }
                }
            }
        }
        let reasons = PyDict::new(py);
        for keys in cancelled.chunks(1024) {
            let batch = store.call_method1("_reasons", (PyList::new(py, keys)?,))?;
            reasons.update(batch.cast()?)?;
        }
        Ok(Self {
            graph: Some(Arc::new(Graph {
                items: items.unbind(),
                states: states.into_any().unbind(),
                trains: capture_trains
                    .then(|| store.call_method0("_open_claim_trains"))
                    .transpose()?
                    .map(Bound::unbind),
                dependents: graph.get_item(0)?.unbind(),
                corrected: graph.get_item(1)?.unbind(),
                fixed: fixed.into_any().unbind(),
                candidates: candidates.into_any().unbind(),
                priorities: PyTuple::new(
                    py,
                    [priorities.into_any(), PyList::empty(py).into_any()],
                )?
                .into_any()
                .unbind(),
                unblocks: unblocks.unbind(),
                clock: store.call_method0("_decision_clock")?.unbind(),
                activity: store.call_method0("_last_activity_map")?.unbind(),
                reasons: reasons.into_any().unbind(),
                show: show.into_any().unbind(),
                deployment_requirements: Arc::new(deployment_requirements),
                unmet_deployment_requirements: Arc::new(unmet_deployment_requirements),
                completed,
            })),
        })
    }

    /// Install overrides on the request's private committed Store copy.
    pub(super) fn configure(&self, store: &Object<'_>, verb: &str) -> super::Result<Scope> {
        let Some(graph) = &self.graph else {
            return Err("snapshot has no read facts".into());
        };
        pyo3::Python::attach(|py| configure(&store.to_bound(py), graph, verb)).map_err(error)?;
        let previous = ACTIVE.replace(Some(Active {
            store: store.value as usize,
            graph: Arc::clone(graph),
            ready: verb == "ready",
        }));
        Ok(Scope(previous))
    }
}

struct Active {
    store: usize,
    graph: Arc<Graph>,
    ready: bool,
}

thread_local! {
    static ACTIVE: RefCell<Option<Active>> = const { RefCell::new(None) };
}

pub(super) struct Scope(Option<Active>);

impl Drop for Scope {
    fn drop(&mut self) {
        ACTIVE.replace(self.0.take());
    }
}

pub(in crate::keeper_policy) fn project_show(
    store: &Object<'_>,
    row: &Object<'_>,
    key: &Object<'_>,
) -> super::Result<bool> {
    let graph = ACTIVE.with_borrow(|active| {
        active
            .as_ref()
            .filter(|active| !active.ready && active.store == store.value as usize)
            .map(|active| Arc::clone(&active.graph))
    });
    let Some(graph) = graph else {
        return Ok(false);
    };
    pyo3::Python::attach(|py| -> PyResult<bool> {
        let fields = graph.show.bind(py).get_item(key.to_bound(py))?;
        if fields.get_item("effective_state")?.is_none() {
            return Ok(false);
        }
        let row = row.to_bound(py);
        for key in ["deployment", "effective_state", "depends_on_deployed"] {
            let value = fields.get_item(key)?;
            if !value.is_none() {
                row.set_item(key, value)?;
            }
        }
        Ok(true)
    })
    .map_err(error)
}

fn deployment_graph(store: &Object<'_>) -> Option<Arc<Graph>> {
    ACTIVE.with_borrow(|active| {
        active
            .as_ref()
            .filter(|active| active.ready && active.store == store.value as usize)
            .map(|active| Arc::clone(&active.graph))
    })
}

/// Borrow the committed state index for the production ready prerequisite checks.
pub(in crate::keeper_policy) fn ready_states<'py>(store: &Object<'py>) -> Option<Object<'py>> {
    deployment_graph(store).map(|graph| loan(store.python, &graph.states))
}

pub(in crate::keeper_policy) fn requirements(
    store: &Object<'_>,
    unmet: bool,
) -> Option<Arc<Requirements>> {
    deployment_graph(store).map(|graph| {
        if unmet {
            Arc::clone(&graph.unmet_deployment_requirements)
        } else {
            Arc::clone(&graph.deployment_requirements)
        }
    })
}

pub(in crate::keeper_policy) fn completed(
    store: &Object<'_>,
    project: &Object<'_>,
    owner: &Object<'_>,
    scope: Option<Vec<String>>,
) -> super::Result<Option<serde_json::Value>> {
    let Some(graph) = deployment_graph(store) else {
        return Ok(None);
    };
    let project: Option<String> = project.decode_json()?;
    let owner: Option<String> = owner.decode_json()?;
    let projects = match scope {
        Some(scope) => scope
            .into_iter()
            .filter(|allowed| project.as_ref().is_none_or(|project| project == allowed))
            .map(Some)
            .collect::<std::collections::BTreeSet<_>>(),
        None => [project].into_iter().collect(),
    };
    let mut total = Counts::default();
    for project in projects {
        if let Some(entry) = graph.completed.get(&(project, owner.clone())) {
            total.total += entry.total;
            total.deployed += entry.deployed;
        }
    }
    Ok(Some(serde_json::json!({
        "done": total.total - total.deployed,
        "deployed": total.deployed,
        "completed": total.total
    })))
}

fn configure(store: &Bound<'_, PyAny>, graph: &Arc<Graph>, verb: &str) -> PyResult<()> {
    let py = store.py();
    constant(store, "_decision_clock", graph.clock.clone_ref(py))?;
    let reasons = graph.reasons.clone_ref(py);
    store.setattr(
        "_reasons",
        PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let selected = PyDict::new(py);
            for key in args.get_item(0)?.try_iter()? {
                let key = key?;
                let value = reasons.bind(py).call_method1("get", (&key,))?;
                if !value.is_none() {
                    selected.set_item(key, value)?;
                }
            }
            Ok::<_, PyErr>(selected.unbind())
        })?,
    )?;
    if verb == "ready" {
        ready(store, graph)
    } else {
        show(store, graph)
    }
}

fn ready(store: &Bound<'_, PyAny>, graph: &Arc<Graph>) -> PyResult<()> {
    let py = store.py();
    constant(store, "_all_items", graph.candidates.clone_ref(py))?;
    constant(store, "_last_activity_map", graph.activity.clone_ref(py))?;
    if let Some(trains) = &graph.trains {
        constant(store, "_open_claim_trains", trains.clone_ref(py))?;
    }
    let store_ref = py
        .import("weakref")?
        .call_method1("ref", (store,))?
        .unbind();
    let facts = Arc::clone(graph);
    store.setattr(
        "_inputs",
        PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let store = store_ref.bind(py).call0()?;
            let book = py
                .import("plangraph.keeper.context_sources")?
                .call_method1(
                    "decision_book",
                    (store.call_method1("_adapter", ("decisions",))?,),
                )?;
            let result = PyDict::new(py);
            result.set_item("book", book)?;
            result.set_item(
                "graph",
                (facts.dependents.bind(py), facts.corrected.bind(py)),
            )?;
            result.set_item("clock", facts.clock.bind(py))?;
            Ok::<_, PyErr>(result.unbind())
        })?,
    )?;

    let items = graph.items.clone_ref(py);
    let context = store.get_type().getattr("_task_context")?.unbind();
    let store_ref = py
        .import("weakref")?
        .call_method1("ref", (store,))?
        .unbind();
    store.setattr(
        "_task_context",
        PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let py = args.py();
            let store = store_ref.bind(py).call0()?;
            context
                .bind(py)
                .call((store, args.get_item(0)?, items.bind(py)), kwargs)
                .map(Bound::unbind)
        })?,
    )?;
    let claim_train = store.getattr("_claim_train")?.unbind();
    let states = graph.states.clone_ref(py);
    store.setattr(
        "_claim_train",
        PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            claim_train
                .bind(py)
                .call1((args.get_item(0)?, states.bind(py), args.get_item(2)?))
                .map(Bound::unbind)
        })?,
    )
}

fn show(store: &Bound<'_, PyAny>, graph: &Arc<Graph>) -> PyResult<()> {
    let py = store.py();
    let items = graph.items.clone_ref(py);
    store.setattr(
        "_item",
        PyCFunction::new_closure(py, None, None, move |args, _| {
            items
                .bind(args.py())
                .call_method1("get", (args.get_item(0)?,))
                .map(Bound::unbind)
        })?,
    )?;
    let activity = graph.activity.clone_ref(py);
    store.setattr(
        "_last_activity",
        PyCFunction::new_closure(py, None, None, move |args, _| {
            activity
                .bind(args.py())
                .call_method1("get", (args.get_item(0)?,))
                .map(Bound::unbind)
        })?,
    )?;

    let facts = Arc::clone(graph);
    store.setattr(
        "_item_neighborhood",
        PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let item = args.get_item(0)?;
            let key: String = item.get_item("key")?.extract()?;
            let index = PyDict::new(py);
            index.set_item(&key, &item)?;
            let include = |keys: &Bound<'_, PyAny>, include_corrections: bool| -> PyResult<()> {
                if keys.is_none() {
                    return Ok(());
                }
                for neighbor in keys.try_iter()? {
                    let neighbor = neighbor?;
                    if let Some(row) = facts.items.bind(py).cast::<PyDict>()?.get_item(&neighbor)? {
                        index.set_item(&neighbor, row)?;
                    }
                    if include_corrections {
                        let corrections =
                            facts.corrected.bind(py).call_method1("get", (&neighbor,))?;
                        if !corrections.is_none() {
                            for correction in corrections.try_iter()? {
                                let correction = correction?;
                                index.set_item(
                                    &correction,
                                    facts.items.bind(py).get_item(&correction)?,
                                )?;
                            }
                        }
                    }
                }
                Ok(())
            };
            include(&item.get_item("depends_on")?, true)?;
            include(&dict_get(facts.dependents.bind(py), &key)?, true)?;
            include(&dict_get(facts.corrected.bind(py), &key)?, false)?;
            include(&dict_get(facts.fixed.bind(py), &key)?, false)?;
            Ok::<_, PyErr>(index.unbind())
        })?,
    )?;

    let fields = graph.show.clone_ref(py);
    store.setattr(
        "_round_verdicts",
        PyCFunction::new_closure(py, None, None, move |args, _| {
            fields
                .bind(args.py())
                .get_item(args.get_item(0)?.get_item("key")?)?
                .get_item("reviews")
                .map(Bound::unbind)
        })?,
    )?;
    let fields = graph.show.clone_ref(py);
    store.setattr(
        "_run_derived",
        PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let fields = fields.bind(py).get_item(args.get_item(0)?)?;
            let result = PyDict::new(py);
            for name in [
                "writer_model",
                "seat_models",
                "run_ids",
                "created_at",
                "done_at",
                "reviewed",
                "merged",
            ] {
                result.set_item(name, fields.get_item(name)?)?;
            }
            result.set_item("note", args.get_item(1)?.get_item("note")?)?;
            Ok::<_, PyErr>(result.unbind())
        })?,
    )?;
    let fields = graph.show.clone_ref(py);
    store.setattr(
        "_incidents_by_key",
        PyCFunction::new_closure(py, None, None, move |args, _| {
            let py = args.py();
            let key = args.get_item(0)?;
            let incidents = fields.bind(py).get_item(&key)?.get_item("incidents")?;
            let result = PyDict::new(py);
            if !incidents.is_none() {
                result.set_item(key, incidents)?;
            }
            Ok::<_, PyErr>(result.unbind())
        })?,
    )
}

pub(super) fn install(py: &Python) -> super::Result<()> {
    let module = py.module("plangraph.views")?;
    for (name, binding) in [
        ("effective_priorities", &PRIORITIES),
        ("unblocks", &UNBLOCKS),
    ] {
        module.set(name, &py.scoped_callable(binding, &module.attr(name)?)?)?;
    }
    Ok(())
}

use super::super::batch::invoke;
use super::{
    bridge::{forward, keyword, keywords},
    Raw,
};

static PRIORITIES: super::MethodDef = keywords(c"native_read_priorities", priorities);
static UNBLOCKS: super::MethodDef = keywords(c"native_read_unblocks", unblocks);

fn candidate_graph(items: &Object<'_>) -> Option<Arc<Graph>> {
    ACTIVE.with_borrow(|active| {
        active
            .as_ref()
            .filter(|active| {
                active.ready && std::ptr::eq(active.graph.candidates.as_ptr().cast(), items.value)
            })
            .map(|active| Arc::clone(&active.graph))
    })
}

fn loan<'py>(py: &'py Python, value: &Shared) -> Object<'py> {
    let value = value.as_ptr().cast();
    unsafe { (py.0.incref)(value) };
    Object { python: py, value }
}

unsafe extern "C" fn priorities(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let graph = if unsafe { (py.0.tuple_size)(args.value) } > 0 {
            Some(args.tuple_at(0)?)
        } else {
            keyword(py, kwargs, c"items")
        };
        Ok(match graph.as_ref().and_then(candidate_graph) {
            Some(graph) => Some(loan(py, &graph.priorities)),
            None => forward(&original, &args, kwargs),
        })
    })
}

unsafe extern "C" fn unblocks(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let graph = if unsafe { (py.0.tuple_size)(args.value) } > 0 {
            Some(args.tuple_at(0)?)
        } else {
            keyword(py, kwargs, c"items")
        };
        Ok(match graph.as_ref().and_then(candidate_graph) {
            Some(graph) => Some(loan(py, &graph.unblocks)),
            None => forward(&original, &args, kwargs),
        })
    })
}
