//! Materialize verified prerequisite edges through Keeper's existing graph writer.

mod edges;

use super::transaction::{scoped, COMMIT, WRITE};
use super::{
    callback, item, kw_method, refuse, resolve, scope, with_preflight, MethodDef, Object, Prepared,
    Python, Raw, Result, PRELOCK,
};
#[cfg(test)]
pub(super) use edges::check_holder_dependencies;
pub(super) use edges::qualified;
use edges::{authorize_edit, authorize_holder_deps, derived_access, required, EDIT_OP, REMOVE_OP};
use serde_json::{json, Value};
use std::collections::BTreeSet;

static APPLY: MethodDef = kw_method(c"native_spec_apply", apply);

static CREATE: MethodDef = kw_method(c"native_spec_create", create);
static EDIT_DEFINITION: MethodDef = kw_method(c"native_spec_edit_definition", edit_definition);
static EDIT: MethodDef = kw_method(c"native_spec_edit", edit);
pub(super) const HOOKS: [(&str, &MethodDef); 9] = [
    ("_create", &CREATE),
    ("edit_definition", &EDIT_DEFINITION),
    ("_edit", &EDIT),
    ("_apply_ops", &APPLY),
    ("_prelock", &PRELOCK),
    ("_edit_op", &EDIT_OP),
    ("_dep_op", &REMOVE_OP),
    ("_write", &WRITE),
    ("_final_validation", &COMMIT),
];

/// Check direct Store edits and their audit keys without a PostgreSQL fixture.
#[cfg(test)]
pub(super) fn check_edit_keys(py: &Python, store: &Object<'_>) -> Result<()> {
    use super::super::batch::{invoke, method};

    /// Record the verb, key, and refusal code from Store's real audit call.
    unsafe extern "C" fn record_audit(audits: Raw, args: Raw) -> Raw {
        invoke(audits, args, |py, audits, args| {
            let entry =
                py.arguments(&[&args.tuple_at(1)?, &args.tuple_at(2)?, &args.tuple_at(4)?])?;
            audits.method("append", &[&entry]).map(Some)
        })
    }

    static AUDIT: MethodDef = method(c"fixture_edit_key_audit", record_audit);
    let builtins = py.module("builtins")?;
    let audits = py.json(&json!([]))?;
    store.set("now", &builtins.attr("int")?)?;
    store.set("_check_principal", &builtins.attr("bool")?)?;
    store.set("resolve_key", &builtins.attr("str")?)?;
    store.set("_item", &py.dict()?.attr("get")?)?;
    store.set("_audit", &py.scoped_callable(&AUDIT, &audits)?)?;
    let principal = py
        .module("plangraph.keeper.auth")?
        .attr("Principal")?
        .call(&[&py.text("fixture-router")?, &py.text("router")?], &[])?;
    let edit = store.attr("edit_definition")?;
    let fields = py.json(&json!({"title":"Still a fixture"}))?;
    let invalid = [json!(19), json!(false), json!([]), json!({}), Value::Null];
    let mut expected_audits = Vec::new();
    for key in invalid {
        assert!(edit
            .call_preserving_error(&[&principal, &py.json(&key)?, &fields], || Ok(()))?
            .is_none());
        assert_eq!(py.exception_summary()?, "validation: key must be a string");
        expected_audits.push(json!(["edit_definition", null, "validation"]));
    }
    assert!(edit
        .call_preserving_error(&[&principal, &py.text("demo:MISSING")?, &fields], || Ok(()))?
        .is_none());
    assert_eq!(py.exception_summary()?, "not_found: no item 'demo:MISSING'");
    expected_audits.push(json!(["edit_definition", "demo:MISSING", "not_found"]));
    assert_eq!(audits.decode_json::<Vec<Value>>()?, expected_audits);
    Ok(())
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
                    let raw = &row["depends_on"];
                    let project = row["project"].as_str().unwrap_or_default();
                    let mut deps = match raw {
                        Value::Array(deps) if deps.iter().all(Value::is_string) => {
                            qualified(py, &store, project, deps)?
                        }
                        Value::Array(_) => {
                            return refuse(py, "validation", "depends_on entries must be strings")
                        }
                        _ if !py.json(raw)?.truth()? => BTreeSet::new(),
                        _ => return refuse(py, "validation", "depends_on must be a list"),
                    };
                    deps.extend(req);
                    row["depends_on"] = json!(deps);
                }
                scope.borrow_mut().touched.insert(key);
            }
            call.put("items", &py.json(&rows)?)?;
            call.forward()
        })
    })
}

/// Keep malformed keys out of the keyed audit path while retaining Store authorization.
unsafe extern "C" fn edit_definition(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let builtins = call.py.module("builtins")?;
        let key = call.get("key")?;
        if !builtins
            .method("isinstance", &[&key, &builtins.attr("str")?])?
            .truth()?
        {
            // Store audits the refusal without an item key. The edit hook supplies the error.
            call.put("key", &builtins.attr("None")?)?;
        }
        call.forward()
    })
}

/// Preserve replacement/derived dependency semantics and augment the current edit candidate.
unsafe extern "C" fn edit(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let py = call.py;
        let store = call.get("self")?;
        let input: Value = call.get("key")?.decode_json()?;
        let Some(key) = input.as_str() else {
            return refuse(py, "validation", "key must be a string");
        };
        let key = resolve(py, &store, key)?;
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
        let Some(holder) = authorize_edit(&call, &store, &key, &row, &principal, &fields)? else {
            return Ok(None);
        };
        if holder && authorize_holder_deps(py, &store, &key, &row, &fields["depends_on"])?.is_none()
        {
            return Ok(None);
        }
        with_preflight(py, &store, BTreeSet::from([key.clone()]), || {
            let scope = scope().unwrap();
            let row = item(py, &store, &key)?;
            if row["kind"] != "lane" {
                return call.forward();
            }
            let Some(holder) = authorize_edit(&call, &store, &key, &row, &principal, &fields)?
            else {
                return Ok(None);
            };
            let unchanged_holder = if holder {
                let Some(unchanged) =
                    authorize_holder_deps(py, &store, &key, &row, &fields["depends_on"])?
                else {
                    return Ok(None);
                };
                unchanged
            } else {
                false
            };
            let link = fields
                .get("design_ref")
                .unwrap_or(&row["design_ref"])
                .as_str();
            let policy = scope.borrow().prepared.policy(&key, link);
            let req = match required(py, &store, policy, &key)? {
                Ok(req) => req,
                Err(_) if unchanged_holder => return call.forward(),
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
                        if let Some(removed) = form.get("remove").and_then(Value::as_array) {
                            let project = row["project"].as_str().unwrap_or_default();
                            let removed = qualified(py, &store, project, removed)?;
                            if let Some(dep) = removed.intersection(&req).next() {
                                return refuse(py, "validation", &edges::removal_reason(&key, dep));
                            }
                        }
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
                        return refuse(py, "validation", &edges::removal_reason(&key, dep));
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
            // Store authorizes holder additions against the complete candidate.
            call.forward()
        })
    })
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
