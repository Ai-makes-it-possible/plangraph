//! Adapt legacy graph verbs to the native deployment requirement overlay.
use super::{
    batch::{invoke, keywords, method},
    delivery::refused,
    deployment::{get, installed, put, select},
    Object, Python, Raw, Result,
};
use crate::keeper_policy::refresh_preview::deployment_graph::{unsatisfied, Requirements};
use serde_json::Value;
mod client;
mod write;
use std::{cell::RefCell, collections::BTreeSet};

const FIELD: &str = "depends_on_deployed";
const UNMET: &str = " AND NOT EXISTS (SELECT 1 FROM keeper_current_deployment d WHERE d.key=e.dst AND d.disposition='deployed')";
static CLAIM: super::MethodDef = method(c"native_deployed_claim", claim);
static FACTS: super::MethodDef = method(c"native_deployed_claim_facts", claim_facts);
static ALERTS: super::MethodDef = method(c"native_deployed_alerts", alerts);
static READY: super::MethodDef = keywords(c"native_deployed_ready", ready);
static TRAIN: super::MethodDef = method(c"native_deployed_train", train);
static CRITICAL: super::MethodDef = keywords(c"native_deployed_critical", critical_path);
static BLOCKED: super::MethodDef = keywords(c"native_deployed_blocked", blocked);
static NORMALISE: super::MethodDef = keywords(c"native_deployed_normalise", write::normalise);
static EDIT: super::MethodDef = keywords(c"native_deployed_edit", write::edit);
static APPEND: super::MethodDef = keywords(c"native_deployed_append", write::append);
static INSERT: super::MethodDef = method(c"native_deployed_insert", write::insert);

thread_local! {
    static READY_EDGES: RefCell<Requirements> = const { RefCell::new(Requirements::new()) };
}

pub(super) use client::install as install_client;

/// Install native hooks at the existing eligibility and graph transaction boundaries.
pub(super) fn install(py: &Python) -> Result<()> {
    let workers = py
        .module("plangraph.keeper.store_worker_helpers")?
        .attr("WorkerGuardsMixin")?;
    let context = py
        .module("plangraph.keeper.store_context")?
        .attr("ContextMixin")?;
    let read = py
        .module("plangraph.keeper.store_read")?
        .attr("ReadMixin")?;
    let create = py
        .module("plangraph.keeper.store_create")?
        .attr("CreateMixin")?;
    let support = py
        .module("plangraph.keeper.store_support")?
        .attr("SupportMixin")?;
    for (class, name, method) in [
        (&workers, "_claim_train_for", &CLAIM),
        (&context, "_ready_items", &READY),
        (&context, "_not_open_facts", &FACTS),
        (&read, "blocked", &BLOCKED),
        (&read, "critical_path", &CRITICAL),
        (&read, "_alerts", &ALERTS),
        (&create, "_normalise_create", &NORMALISE),
        (&create, "_insert_item", &INSERT),
        (&create, "_edit", &EDIT),
        (&support, "_append", &APPEND),
    ] {
        py.bind_method(class, name, method)?;
    }
    let original = workers.attr("_claim_train")?;
    let callback = py.scoped_callable(&TRAIN, &original)?;
    let descriptor = py
        .module("builtins")?
        .method("staticmethod", &[&callback])?;
    workers.set("_claim_train", &descriptor)
}

/// Load only existing edges, so an edit cannot leave an orphan constraint visible.
pub(super) fn requirements<'py>(
    py: &'py Python,
    store: &Object<'py>,
    only_unmet: bool,
    key: Option<&Object<'py>>,
) -> Result<Requirements> {
    if !installed(py, store)? {
        return Ok(Requirements::new());
    }
    let unmet = if only_unmet { UNMET } else { "" };
    let base = "SELECT COALESCE(jsonb_agg(jsonb_build_array(e.src,e.dst)), '[]'::jsonb)::text
        FROM keeper_deployed_edges r JOIN edges e USING (src,dst) WHERE TRUE";
    let rows: Vec<(String, String)> = if let Some(key) = key {
        select(py, store, &format!("{base} AND e.src=?{unmet}"), &[key])?
    } else {
        select(py, store, &format!("{base}{unmet}"), &[])?
    };
    let mut requirements = Requirements::new();
    for (src, dst) in rows {
        requirements.entry(src).or_default().insert(dst);
    }
    Ok(requirements)
}

/// Read the overlay for the single item selected by the authorized show path.
pub(super) fn show<'py>(
    py: &'py Python,
    store: &Object<'py>,
    row: &Object<'py>,
    key: &Object<'py>,
) -> Result<()> {
    let edges = requirements(py, store, false, Some(key))?;
    project(py, row, edges.get(&py.decode(key)?))
}

/// Display explicit requirements alongside the original dependency list.
pub(super) fn project(
    py: &Python,
    row: &Object<'_>,
    targets: Option<&BTreeSet<String>>,
) -> Result<()> {
    put(
        py,
        row,
        FIELD,
        &py.json(&targets.cloned().unwrap_or_default())?,
    )
}

/// Refuse an unmet deployed requirement in both prepare and commit claim.
unsafe extern "C" fn claim(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let key = get(py, &args.tuple_at(1)?, "key")?;
        let edges = requirements(py, &store, true, Some(&key))?;
        if unsatisfied(&edges, &py.decode(&key)?).next().is_some() {
            return Ok(Some(py.module("builtins")?.attr("False")?));
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Include unmet deployment targets in the existing claim refusal.
unsafe extern "C" fn claim_facts(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let key = get(py, &args.tuple_at(1)?, "key")?;
        let mut facts = py.decode(&reply)?;
        let edges = requirements(py, &args.tuple_at(0)?, true, Some(&key))?;
        for target in unsatisfied(&edges, &py.decode(&key)?) {
            if !facts.is_empty() {
                facts.push_str("; ");
            }
            facts.push_str(&format!("dep {target} requires deployed"));
        }
        Ok(Some(py.text(&facts)?))
    })
}

/// Count an open goal as stalled when its only ready items wait on deployment.
unsafe extern "C" fn alerts(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        let edges = requirements(py, &store, true, None)?;
        if edges.is_empty() || get(py, &reply, "stalled")?.truth()? {
            return Ok(Some(reply));
        }
        let project = args.tuple_at(2)?;
        let filter: Option<String> = project.decode_json()?;
        let items = store.method("_all_items", &[])?;
        let graph: Vec<Value> = items.decode_json()?;
        let scoped = || {
            graph.iter().filter(|row| {
                filter
                    .as_deref()
                    .is_none_or(|name| row["project"].as_str() == Some(name))
            })
        };
        let goal = scoped().any(|row| {
            row["kind"] == "goal" && !matches!(row["state"].as_str(), Some("done" | "cancelled"))
        });
        let in_flight =
            scoped().any(|row| matches!(row["state"].as_str(), Some("claimed" | "in_review")));
        if goal && !in_flight {
            let ready: Vec<Value> = py
                .module("plangraph.views")?
                .method("ready", &[&items, &project])?
                .decode_json()?;
            if ready.iter().all(|row| {
                row["key"]
                    .as_str()
                    .is_some_and(|key| edges.contains_key(key))
            }) {
                put(py, &reply, "stalled", &py.module("builtins")?.attr("True")?)?;
            }
        }
        Ok(Some(reply))
    })
}

/// Resolve all explicit requirements once for ready, avoiding SQL per candidate.
unsafe extern "C" fn ready(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let edges = requirements(py, &store, true, None)?;
        let previous = READY_EDGES.with(|scope| scope.replace(edges));
        original.forward_keywords(&args, kwargs, || {
            READY_EDGES.with(|scope| scope.replace(previous));
            Ok(())
        })
    })
}

/// Keep the existing claim-train exception for ordinary edges only.
unsafe extern "C" fn train(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if !READY_EDGES.with(|scope| scope.borrow().is_empty()) {
            let item = args.tuple_at(0)?;
            let key = py.decode(&get(py, &item, "key")?)?;
            if READY_EDGES.with(|scope| unsatisfied(&scope.borrow(), &key).next().is_some()) {
                return Ok(Some(py.module("builtins")?.attr("False")?));
            }
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}

/// Retain ordinary blocker reporting and add the exact deployed-edge targets.
unsafe extern "C" fn blocked(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_keywords(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        let project = if kwargs.is_null() {
            None
        } else {
            let key = py.text("project")?;
            let value = unsafe { (py.0.dict_item)(kwargs, key.value) };
            if value.is_null() {
                None
            } else {
                unsafe { (py.0.incref)(value) };
                py.object(value, "blocked project")?
                    .decode_json::<Option<String>>()?
            }
        };
        let project = if unsafe { (py.0.tuple_size)(args.value) } > 2 {
            args.tuple_at(2)?.decode_json()?
        } else {
            project
        };
        let edges = requirements(py, &store, true, None)?;
        if edges.is_empty() {
            return Ok(Some(reply));
        }
        let rows: Vec<(String, String)> = select(
            py,
            &store,
            "SELECT COALESCE(jsonb_agg(jsonb_build_array(key,project)), '[]'::jsonb)::text
             FROM items WHERE state IN ('open','claimed')",
            &[],
        )?;
        for (key, owner) in rows {
            if project.as_ref().is_some_and(|project| project != &owner) {
                continue;
            }
            if let Some(required) = edges.get(&key) {
                let name = py.text(&key)?;
                let old = reply.method("get", &[&name, &py.json(&Vec::<String>::new())?])?;
                let mut deps: BTreeSet<String> = old.decode_json()?;
                deps.extend(required.iter().cloned());
                reply.method("__setitem__", &[&name, &py.json(&deps)?])?;
            }
        }
        Ok(Some(reply))
    })
}

/// Keep work waiting on deployment outside the actionable critical path.
unsafe extern "C" fn critical_path(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_keywords(&args, kwargs, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        let edges = requirements(py, &store, true, None)?;
        if edges.is_empty() {
            return Ok(Some(reply));
        }
        let items: Vec<Value> = store.method("_all_items", &[])?.decode_json()?;
        let held = super::super::deployment_graph::waiting_on_deploy(&items, &edges);
        let actionable: Vec<_> = items
            .iter()
            .filter(|row| !row["key"].as_str().is_some_and(|key| held.contains(key)))
            .collect();
        let view = py.module("plangraph.views")?.attr("critical_path")?;
        let input = py.json(&actionable)?;
        let passed = if unsafe { (py.0.tuple_size)(args.value) } > 2 {
            py.arguments(&[&input, &args.tuple_at(2)?])?
        } else {
            py.arguments(&[&input])?
        };
        view.forward_keywords(&passed, kwargs, || Ok(()))
    })
}
