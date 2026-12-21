//! Evaluate legacy dry-run reports against the committed reader and published index.
use super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::Value;

static REPORT: MethodDef = method(c"native_merge_report", report);

/// Install the committed-reader route around the existing merge-close policy.
pub(super) fn install(py: &Python, server: &Object<'_>) -> Result<()> {
    let routes = py.module("plangraph.keeper.api_routes")?;
    let original = routes.attr("_close_merged_auto")?;
    let data = py.arguments(&[server, &original])?;
    routes.attr("ROLE_CHECKED_VERBS")?.method(
        "__setitem__",
        &[
            &py.text("close_merged_auto")?,
            &py.scoped_callable(&REPORT, &data)?,
        ],
    )?;
    Ok(())
}

/// Preserve the frozen bundle as the request leaves the writer's lock.
unsafe extern "C" fn report(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let server = data.tuple_at(0)?;
        let original = data.tuple_at(1)?;
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body = args.tuple_at(2)?;
        let need = args.tuple_at(3)?;
        let input: Value = body.decode_json()?;
        let watched = input["watch"] == true;
        let builtins = py.module("builtins")?;
        let configured = builtins
            .method(
                "getattr",
                &[&server, &py.text("read_path")?, &builtins.attr("None")?],
            )?
            .truth()?;
        let apply = input["apply"] == true || input.get("apply").is_none();
        if !(input["apply"] == false || apply && py.split_close(&store)?)
            || input.get("repos_only").is_some_and(|value| value != false)
            || !configured
        {
            return original.call_preserving_error(&[&store, &principal, &body, &need], || Ok(()));
        }

        let bundle = py.dict()?;
        let fields = store.attr("__dict__")?;
        let names = server.attr("merge_refresh")?.attr("_FIELDS")?;
        let names: Vec<String> = names.decode_json()?;
        for name in names {
            let key = py.text(&name)?;
            if fields.method("__contains__", &[&key])?.truth()? {
                bundle.method(
                    "__setitem__",
                    &[&key, &fields.method("__getitem__", &[&key])?],
                )?;
            }
        }
        let timing = py.module("plangraph.keeper.timing")?;
        let stack = py.module("contextlib")?.method("ExitStack", &[])?;
        let manager = timing.method("outside_request_lock", &[&server.attr("lock")?])?;
        stack.method("enter_context", &[&manager])?;
        let result = (|| {
            let yes = py.module("builtins")?.attr("True")?;
            let reader = server
                .attr("read_store")?
                .call(&[], &[("defer_audit", &yes)])?;
            let view = stack.method("enter_context", &[&reader])?;
            view.attr("__dict__")?.method("update", &[&bundle])?;
            if apply {
                py.bind_frozen_apply(&server, &view, &bundle)?;
            } else {
                super::super::release::install_gate(py, &view)?;
            }
            if watched && !apply {
                let none = builtins.attr("None")?;
                view.set("_watch_merged_open", &py.select_page(&none)?)?;
            }
            original.call_preserving_error(&[&view, &principal, &body, &need], || {
                stack.method("close", &[])?;
                Ok(())
            })
        })();
        let reply = match result {
            Ok(Some(reply)) => reply,
            Ok(None) => return Ok(None),
            Err(error) => {
                stack.method("close", &[])?;
                return Err(error);
            }
        };
        if watched {
            let warmed = py.text("_warmed")?;
            let current = fields.method("get", &[&warmed])?;
            let pinned = bundle.method("get", &[&warmed])?;
            if current.value != pinned.value {
                return refuse(
                    py,
                    "conflict",
                    "merge index changed during the watched preview",
                );
            }
            let Some(alert) = store
                .attr("_watch_merged_open")?
                .call_preserving_error(&[&reply], || Ok(()))?
            else {
                return Ok(None);
            };
            reply.method("__setitem__", &[&py.text("alert")?, &alert])?;
        }
        Ok(Some(reply))
    })
}

/// Raise the same domain refusal the HTTP dispatcher already understands.
pub(super) fn refuse<'py>(
    py: &'py Python,
    code: &str,
    detail: &str,
) -> Result<Option<Object<'py>>> {
    let class = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    let error = class.call(&[&py.text(code)?, &py.text(detail)?], &[])?;
    unsafe { (py.0.set_exception)(class.value, error.value) };
    Ok(None)
}
