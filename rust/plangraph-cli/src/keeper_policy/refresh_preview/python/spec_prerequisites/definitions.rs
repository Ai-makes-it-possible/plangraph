//! Materialize verified prerequisite edges through Keeper's existing graph writer.

use super::readiness::qualified;
use super::{
    callback, item, kw_method, refuse, resolve, scope, scoped, with_preflight, Bound, MethodDef,
    Object, Policy, Prepared, Python, Raw, Result, COMMIT, PRELOCK, WRITE,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;

static APPLY: MethodDef = kw_method(c"native_spec_apply", apply);

static CREATE: MethodDef = kw_method(c"native_spec_create", create);
static EDIT: MethodDef = kw_method(c"native_spec_edit", edit);
static DEP_FORM: MethodDef = kw_method(c"native_spec_dep_form", dep_form);
static DEP_OP: MethodDef = kw_method(c"native_spec_dep_op", dep_op);
pub(super) const HOOKS: [(&str, &MethodDef); 8] = [
    ("_create", &CREATE),
    ("_edit", &EDIT),
    ("_apply_ops", &APPLY),
    ("_prelock", &PRELOCK),
    ("_deps_from_form", &DEP_FORM),
    ("_dep_op", &DEP_OP),
    ("_write", &WRITE),
    ("_final_validation", &COMMIT),
];

/// Read mandatory edges from the already prepared policy and current alias table.
fn required<'py>(
    py: &'py Python,
    store: &Object<'py>,
    policy: Policy,
    key: &str,
) -> Result<std::result::Result<BTreeSet<String>, String>> {
    let req = match policy {
        Policy::Absent => return Ok(Ok(BTreeSet::new())),
        Policy::Legacy => return Ok(Err(format!("{key}: legacy_classification_needed"))),
        Policy::Unverified => return Ok(Err(format!("{key}: unverified_packet"))),
        Policy::Verified(req) => req,
    };
    let canonical = req
        .items
        .iter()
        .map(|dep| resolve(py, store, dep))
        .collect::<Result<BTreeSet<_>>>()?;
    if canonical.contains(key) {
        return Ok(Err(format!("{key}: spec prerequisite resolves to itself")));
    }
    Ok(Ok(canonical))
}

/// Return the canonical lane key from an otherwise unmodified create definition.
pub(super) fn create_key(row: &Value) -> Option<String> {
    if row.get("kind").is_some_and(|kind| kind != "lane") {
        return None;
    }
    let id = row["id"].as_str()?;
    let key = format!("{}:{id}", row["project"].as_str()?);
    (!id.contains(':') && pg_worker_core::run::record::valid_item_key(&key)).then_some(key)
}

/// Apply the native union before the original create normalizes its candidate graph.
unsafe extern "C" fn create(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        if call.get("legacy")?.truth()? {
            return call.forward();
        }
        let py = call.py;
        let store = call.get("self")?;
        let Some(mut rows) = call
            .get("items")?
            .decode_json::<Value>()?
            .as_array()
            .cloned()
        else {
            return call.forward();
        };
        let keys = rows.iter().filter_map(create_key).collect::<BTreeSet<_>>();
        if keys.is_empty() {
            return call.forward();
        }
        let principal = call.get("principal")?;
        for row in rows.iter().filter(|row| create_key(row).is_some()) {
            if store
                .attr("_may_manage")?
                .call_preserving_error(
                    &[&principal, &py.text(row["project"].as_str().unwrap())?],
                    || Ok(()),
                )?
                .is_none()
            {
                return Ok(None);
            }
        }
        with_preflight(py, &store, keys, || {
            let scope = scope().unwrap();
            if !scope.borrow().prepared.pins_current() {
                return refuse(
                    py,
                    "conflict",
                    "spec prerequisite ref moved; retry definition",
                );
            }
            for row in &mut rows {
                let Some(key) = create_key(row) else { continue };
                let policy = scope
                    .borrow()
                    .prepared
                    .policy(&key, row["design_ref"].as_str());
                let req = match required(py, &store, policy, &key)? {
                    Ok(req) => req,
                    Err(reason) => return refuse(py, "bad_state", &reason),
                };
                if let Some((code, reason)) = derived_access(py, &store, &principal, req.iter())? {
                    return refuse(py, &code, &reason);
                }
                if !req.is_empty() {
                    let mut deps = match &row["depends_on"] {
                        Value::Null => Vec::new(),
                        Value::Array(deps) => deps.clone(),
                        _ => return call.forward(),
                    };
                    deps.extend(req.iter().map(|key| json!(key)));
                    row["depends_on"] = json!(deps);
                }
                scope.borrow_mut().touched.insert(key);
            }
            call.put("items", &py.json(&rows)?)?;
            call.forward()
        })
    })
}

/// Preserve replacement/derived dependency semantics and augment the current edit candidate.
unsafe extern "C" fn edit(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let py = call.py;
        let store = call.get("self")?;
        let key = py.decode(&call.get("key")?)?;
        let key = resolve(py, &store, &key)?;
        let row = item(py, &store, &key)?;
        let Some(mut fields) = call
            .get("fields")?
            .decode_json::<Value>()?
            .as_object()
            .cloned()
        else {
            return call.forward();
        };
        if row["kind"] != "lane" {
            return call.forward();
        }
        let principal = call.get("principal")?;
        let holder = row["state"] == "claimed"
            && fields.len() == 1
            && fields.contains_key("depends_on")
            && py.decode(&principal.attr("name")?)? == row["claimed_by"];
        if !holder
            && store
                .attr("_may_manage")?
                .call_preserving_error(
                    &[
                        &principal,
                        &py.text(row["project"].as_str().unwrap_or_default())?,
                    ],
                    || Ok(()),
                )?
                .is_none()
        {
            return Ok(None);
        }
        with_preflight(py, &store, BTreeSet::from([key.clone()]), || {
            let scope = scope().unwrap();
            let row = item(py, &store, &key)?;
            let link = fields
                .get("design_ref")
                .unwrap_or(&row["design_ref"])
                .as_str();
            let policy = scope.borrow().prepared.policy(&key, link);
            let req = match required(py, &store, policy, &key)? {
                Ok(req) => req,
                Err(reason) => return refuse(py, "bad_state", &reason),
            };
            if !req.is_empty() {
                let old = row["depends_on"].as_array().cloned().unwrap_or_default();
                let mut deps = match fields.get("depends_on") {
                    Some(Value::Object(form)) if !holder => {
                        let item = store.method("_item", &[&py.text(&key)?])?;
                        let Some(expanded) = store
                            .attr("_deps_from_form")?
                            .call_preserving_error(&[&item, &py.json(form)?], || Ok(()))?
                        else {
                            return Ok(None);
                        };
                        call.put("deps_derived", &py.int(1)?)?;
                        expanded.decode_json()?
                    }
                    Some(Value::Array(deps)) => deps.clone(),
                    Some(_) => return call.forward(),
                    None => old.clone(),
                };
                let project = row["project"].as_str().unwrap_or_default();
                let before = qualified(py, &store, project, &old)?;
                let proposed = qualified(py, &store, project, &deps)?;
                if let Some((code, reason)) =
                    derived_access(py, &store, &principal, req.difference(&before))?
                {
                    return refuse(py, &code, &reason);
                }
                for dep in req.difference(&proposed) {
                    if before.contains(dep) && fields.contains_key("depends_on") {
                        return refuse(
                            py,
                            "validation",
                            &format!("{key}: cannot remove mandatory spec prerequisite {dep}"),
                        );
                    }
                    deps.push(json!(dep));
                }
                if deps != old || fields.contains_key("depends_on") {
                    fields.insert("depends_on".into(), json!(deps));
                    call.put("fields", &py.json(&fields)?)?;
                }
            }
            call.put("key", &py.text(&key)?)?;
            scope.borrow_mut().touched.insert(key.clone());
            call.forward()
        })
    })
}

/// Check explicit add/remove forms before their intent can be lost during expansion.
unsafe extern "C" fn dep_form(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let Some(result) = call.forward()? else {
            return Ok(None);
        };
        let form: Value = call.get("spec")?.decode_json()?;
        if let Some(removed) = form["remove"].as_array() {
            let row = call.get("item")?.decode_json()?;
            let store = call.get("self")?;
            if let Some(reason) = removal(&call, &store, &row, removed)? {
                return refuse(call.py, "validation", &reason);
            }
        }
        Ok(Some(result))
    })
}

/// Check a remove op even when the existing edge is absent and Keeper would no-op.
unsafe extern "C" fn dep_op(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        if call.py.decode(&call.get("name")?)? == "remove_dep" {
            let store = call.get("self")?;
            let key = call.py.decode(&call.get("key")?)?;
            let row = item(call.py, &store, &key)?;
            if let Some(reason) = removal(&call, &store, &row, &[call.get("dep")?.decode_json()?])?
            {
                return refuse(call.py, "validation", &reason);
            }
        }
        call.forward()
    })
}

/// Name an explicitly removed canonical prerequisite, including aliases.
fn removal<'py>(
    call: &Bound<'py>,
    store: &Object<'py>,
    row: &Value,
    removed: &[Value],
) -> Result<Option<String>> {
    let Some(scope) = scope() else {
        return Ok(None);
    };
    let Some(key) = row["key"].as_str().filter(|_| row["kind"] == "lane") else {
        return Ok(None);
    };
    let policy = scope
        .borrow()
        .prepared
        .policy(key, row["design_ref"].as_str());
    let Ok(req) = required(call.py, store, policy, key)? else {
        return Ok(None);
    };
    let removed = qualified(
        call.py,
        store,
        row["project"].as_str().unwrap_or_default(),
        removed,
    )?;
    Ok(req
        .intersection(&removed)
        .next()
        .map(|dep| format!("{key}: cannot remove mandatory spec prerequisite {dep}")))
}

/// Apply the existing scoped-write rules to mandatory edges added after batch authorization.
fn derived_access<'py, 'key>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    added: impl Iterator<Item = &'key String>,
) -> Result<Option<(String, String)>> {
    let granted = principal.attr_or_none("granted")?;
    let oversight = py.decode(&principal.attr("role")?)? == "oversight";
    if !granted.truth()? && !oversight {
        return Ok(None);
    }
    for dep in added {
        let key = py.text(dep)?;
        if oversight {
            let policy = py.module("plangraph.keeper.oversight_policy")?;
            let graph = py.dict()?;
            let row = store.method("_item", &[&key])?;
            if row.truth()? {
                graph.method("__setitem__", &[&key, &row])?;
            }
            let projects = principal.attr("projects")?;
            let dependency = policy.method("_dependency_reason", &[&key, &graph])?;
            let reason = if dependency.truth()? {
                dependency
            } else {
                policy.method("_scope_reason", &[&graph, &key, &projects])?
            };
            if reason.truth()? {
                let code = policy.attr("_CODES")?.method("__getitem__", &[&reason])?;
                return Ok(Some((
                    py.decode(&code)?,
                    format!("oversight:{} {dep}", py.decode(&reason)?),
                )));
            }
        } else {
            let project = store.method("_key_project", &[&key])?;
            if !granted.method("__contains__", &[&project])?.truth()? {
                return Ok(Some((
                    "forbidden".into(),
                    format!("mandatory spec prerequisite {dep} is outside the granted projects"),
                )));
            }
        }
    }
    Ok(None)
}

/// Fail atomically if the pin moved or normalization dropped an indispensable edge.
pub(super) fn check_commit<'py>(
    py: &'py Python,
    store: &Object<'py>,
    result: Object<'py>,
) -> Result<Option<Object<'py>>> {
    let Some(scope) = scope() else {
        return Ok(Some(result));
    };
    let scope = scope.borrow();
    if !scope.prepared.pins_current() {
        return refuse(
            py,
            "conflict",
            "spec prerequisite ref moved; retry definition",
        );
    }
    for key in &scope.touched {
        let current = item(py, store, key)?;
        if current["kind"] != "lane" {
            continue;
        }
        let policy = scope.prepared.policy(key, current["design_ref"].as_str());
        let req = match required(py, store, policy, key)? {
            Ok(req) => req,
            Err(reason) => return refuse(py, "bad_state", &reason),
        };
        let edges = current["depends_on"]
            .as_array()
            .map_or(&[][..], Vec::as_slice);
        let canonical = qualified(
            py,
            store,
            current["project"].as_str().unwrap_or_default(),
            edges,
        )?;
        for dep in req {
            let target = item(py, store, &dep)?;
            if !canonical.contains(&dep) || target.is_null() || target["state"] == "cancelled" {
                return refuse(
                    py,
                    "bad_state",
                    &format!("{key}: missing or invalid mandatory spec prerequisite {dep}"),
                );
            }
        }
    }
    Ok(Some(result))
}
/// Tie the preflight to the lifetime of the original atomic apply call.
unsafe extern "C" fn apply(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        scoped(Prepared::default(), || call.forward())
    })
}
