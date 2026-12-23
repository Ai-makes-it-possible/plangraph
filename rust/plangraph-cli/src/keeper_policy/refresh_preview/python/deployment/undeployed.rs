//! Read scoped outstanding deployment duties from the Keeper projection.
use super::{installed, select};
use crate::keeper_policy::refresh_preview::python::{
    batch::{invoke, keywords},
    delivery::refused,
    Object, Python, Raw, Result,
};
use serde_json::{json, Value};

static READ: super::super::MethodDef = keywords(c"native_undeployed_read", read);

/// Extend the existing authenticated, committed GET boundary.
pub(super) fn install(py: &Python) -> Result<()> {
    let api = py.module("plangraph.keeper.api")?;
    let route = py.text("undeployed")?;
    api.attr("_READ_VERBS")?.method("add", &[&route])?;
    let committed = api
        .attr("_COMMITTED_READS")?
        .method("union", &[&py.arguments(&[&route])?])?;
    api.set("_COMMITTED_READS", &committed)?;
    py.bind_method(&api.attr("KeeperHandler")?, "_read", &READ)
}

/// Apply authority and the three filters before counting any obligations.
unsafe extern "C" fn read(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if py.decode(&args.tuple_at(1)?)? != "undeployed" {
            return original.forward_keywords_then(&args, kwargs, || Ok(()));
        }
        let handler = args.tuple_at(0)?;
        let query = args.tuple_at(3)?;
        let principal = args.tuple_at(4)?;
        let role = py.decode(&principal.attr("role")?)?;
        let scope = match role.as_str() {
            "router" | "system" => Value::Null,
            "l1" | "worker" | "reviewer" => {
                let projects: Value = principal.attr("projects")?.decode_json()?;
                if projects.is_null() {
                    json!([])
                } else {
                    projects
                }
            }
            _ => return refused(py, "forbidden", "principal may not list deployment duties"),
        };
        let store = active_store(py, &handler, kwargs)?;
        if !installed(py, &store)? {
            return refused(py, "unavailable", "deployment schema migration required");
        }
        let project = handler.method("_one", &[&query, &py.text("project")?])?;
        let host = handler.method("_one", &[&query, &py.text("host")?])?;
        let unit = handler.method("_one", &[&query, &py.text("unit")?])?;
        let scope = (scope != Value::Null)
            .then(|| py.text(&scope.to_string()))
            .transpose()?
            .unwrap_or(py.module("builtins")?.attr("None")?);
        let output: Value = select(
            py,
            &store,
            crate::keeper_deployment_schema::OUTSTANDING,
            &[&scope, &project, &host, &unit],
        )?;
        Ok(Some(py.arguments(&[
            &py.json(&output)?,
            &py.module("builtins")?.attr("False")?,
        ])?))
    })
}

/// Reuse the committed reader supplied by the HTTP handler.
fn active_store<'py>(py: &'py Python, handler: &Object<'py>, kwargs: Raw) -> Result<Object<'py>> {
    if !kwargs.is_null() {
        let key = py.text("store")?;
        let value = unsafe { (py.0.dict_item)(kwargs, key.value) };
        if !value.is_null() {
            unsafe { (py.0.incref)(value) };
            return py.object(value, "committed deployment reader");
        }
    }
    handler.attr("server")?.attr("store")
}
