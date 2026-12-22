//! Authorize prerequisite edge changes through the original Store checks.
use super::super::{
    callback, item, kw_method, refuse, resolve, scope, Bound, MethodDef, Object, Policy, Python,
    Raw, Result,
};
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) static EDIT_OP: MethodDef = kw_method(c"native_spec_edit_op", edit_op);
pub(super) static REMOVE_OP: MethodDef = kw_method(c"native_spec_dep_op", dep_op);

/// Read mandatory edges from the already prepared policy and current alias table.
pub(super) fn required<'py>(
    py: &'py Python,
    store: &Object<'py>,
    policy: Policy,
    key: &str,
) -> Result<std::result::Result<BTreeSet<String>, String>> {
    let req = match policy {
        Policy::Verified(req) => req,
        _ => return Ok(Ok(BTreeSet::new())),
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

/// Authorize an open edit before reading its declaration.
pub(super) fn authorize_edit<'py>(
    call: &Bound<'py>,
    store: &Object<'py>,
    key: &str,
    row: &Value,
    principal: &Object<'py>,
) -> Result<bool> {
    let project = call.py.text(row["project"].as_str().unwrap_or_default())?;
    let current = store.method("_item", &[&call.py.text(key)?])?;
    Ok(check(store, "_assert_unlocked", &[&current])?
        && check(store, "_may_manage", &[principal, &project])?)
}

/// Check non-authoritative policies and the Store's ordinary holder rules.
#[cfg(test)]
pub(in super::super) fn check_definition_and_store_holder_rules(
    py: &Python,
    store: &Object<'_>,
) -> Result<()> {
    use serde_json::json;

    for policy in [
        Policy::Legacy,
        Policy::Absent,
        Policy::Unverified,
        Policy::Unavailable,
    ] {
        assert!(required(py, store, policy, "demo:LEGACY")?
            .unwrap()
            .is_empty());
    }
    let row = json!({"project":"demo","depends_on":["demo:MANUAL"]});
    let graph = py.json(&json!({"demo:HUMAN":{"operator":true,"state":"open"}}))?;
    store.set("_item", &graph.attr("get")?)?;
    store.set("resolve_key", &py.module("builtins")?.attr("str")?)?;
    let authorize = |deps| {
        check(
            store,
            "_operator_dep_addition",
            &[&py.json(&row)?, &py.json(&deps)?],
        )
    };
    assert!(authorize(json!(["MANUAL", "HUMAN"]))?);
    for (deps, message) in [
        (
            json!({"add":["HUMAN"]}),
            "only adding open operator dependencies is allowed",
        ),
        (
            json!(["HUMAN"]),
            "operator dependencies must be additions only",
        ),
        (
            json!(["MANUAL"]),
            "operator dependencies must be additions only",
        ),
        (
            json!(["MANUAL", "other:HUMAN"]),
            "added dependencies must be open operator items",
        ),
    ] {
        assert!(!authorize(deps)?);
        assert_eq!(py.exception_summary()?, format!("forbidden: {message}"));
    }
    Ok(())
}

/// Check a Store assertion and leave its original Python refusal pending.
fn check<'py>(store: &Object<'py>, name: &str, args: &[&Object<'py>]) -> Result<bool> {
    Ok(store
        .attr(name)?
        .call_preserving_error(args, || Ok(()))?
        .is_some())
}

/// Check explicitly removed keys before batch edit normalizes the form to a replacement list.
unsafe extern "C" fn edit_op(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        let fields: Value = call.get("fields")?.decode_json()?;
        let Some(removed) = fields["depends_on"]["remove"]
            .as_array()
            .filter(|keys| !keys.is_empty())
        else {
            return call.forward();
        };
        let py = call.py;
        let store = call.get("self")?;
        let key = py.decode(&call.get("key")?)?;
        let row = item(py, &store, &key)?;
        if !super::open_lane(&row) {
            return call.forward();
        }
        if !authorize_edit(&call, &store, &key, &row, &call.get("principal")?)? {
            return Ok(None);
        }
        if let Some(reason) = removal(&call, &store, &row, removed)? {
            return refuse(py, "validation", &reason);
        }
        call.forward()
    })
}

/// Run the authorized no-op path before checking removal of an absent mandatory edge.
unsafe extern "C" fn dep_op(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    callback(payload, args, kwargs, |call| {
        if call.py.decode(&call.get("name")?)? != "remove_dep" {
            return call.forward();
        }
        let store = call.get("self")?;
        let key = call.py.decode(&call.get("key")?)?;
        let row = item(call.py, &store, &key)?;
        if !super::open_lane(&row) {
            return call.forward();
        }
        let removed = [call.get("dep")?.decode_json()?];
        let project = row["project"].as_str().unwrap_or_default();
        let target = qualified(call.py, &store, project, &removed)?;
        let current = qualified(
            call.py,
            &store,
            project,
            row["depends_on"].as_array().map_or(&[][..], Vec::as_slice),
        )?;
        if !target.is_disjoint(&current) {
            return call.forward(); // The replacement flows through the authenticated edit hook.
        }
        let Some(result) = call.forward()? else {
            return Ok(None);
        };
        if let Some(reason) = removal(&call, &store, &row, &removed)? {
            return refuse(call.py, "validation", &reason);
        }
        Ok(Some(result))
    })
}

/// Find an explicitly removed prerequisite in the prepared definition.
fn removal<'py>(
    call: &Bound<'py>,
    store: &Object<'py>,
    row: &Value,
    removed: &[Value],
) -> Result<Option<String>> {
    let Some(scope) = scope() else {
        return Ok(None);
    };
    let Some(key) = row["key"].as_str() else {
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
        .map(|dep| removal_reason(key, dep)))
}

/// Format the common refusal for explicit removal of a required edge.
pub(super) fn removal_reason(key: &str, dep: &str) -> String {
    format!("{key}: cannot remove mandatory spec prerequisite {dep}")
}

/// Apply the existing scoped-write rules to mandatory edges added after batch authorization.
pub(super) fn derived_access<'py, 'key>(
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

/// Qualify the original edge forms with Keeper's own alias and bare-key resolver.
pub(in super::super) fn qualified<'py>(
    py: &'py Python,
    store: &Object<'py>,
    project: &str,
    deps: &[Value],
) -> Result<BTreeSet<String>> {
    let project = py.text(project)?;
    deps.iter()
        .filter_map(Value::as_str)
        .map(|dep| py.decode(&store.method("_qualify", &[&project, &py.text(dep)?])?))
        .collect()
}
