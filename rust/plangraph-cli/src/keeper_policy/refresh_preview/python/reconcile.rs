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
        let configured = server.attr_or_none("read_path")?.truth()?;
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
            let Some(view) = py.open_merge_reader(&stack, &server)? else {
                return py.preserve_error(|| stack.method("close", &[]).map(|_| ()));
            };
            view.attr("__dict__")?.method("update", &[&bundle])?;
            py.merge_reader_hooks(&stack, &server, &view, apply.then_some(&principal))?;
            if watched && !apply {
                let none = builtins.attr("None")?;
                view.set("_watch_merged_open", &py.select_page(&none)?)?;
                // The close gate judges this reader's report before the route checks it.
                view.set("_watch_report", &builtins.attr("True")?)?;
            }
            let args = [&view, &principal, &body, &need];
            let Some(reply) = original.call_preserving_error(&args, || Ok(()))? else {
                return py.preserve_error(|| stack.method("close", &[]).map(|_| ()));
            };
            // The landing times come from the reader's pinned index, so before it closes.
            if watched {
                super::merged_open::annotate(py, &view, &reply)?;
            }
            stack.method("close", &[])?;
            Ok(Some(reply))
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
                return super::delivery::refused(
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

impl Python {
    /// Release the authentication-only closure that captures the private Store.
    pub(super) fn discard_reader_auth_audit(&self, view: &Object<'_>) -> Result<()> {
        let fields = view.attr("__dict__")?;
        let none = self.module("builtins")?.attr("None")?;
        fields.method("pop", &[&self.text("audit_auth_failure")?, &none])?;
        Ok(())
    }

    /// Enter the committed reader without printing expected connection errors.
    pub(in super::super) fn open_merge_reader<'py>(
        &'py self,
        stack: &Object<'py>,
        server: &Object<'py>,
    ) -> Result<Option<Object<'py>>> {
        let yes = self.module("builtins")?.attr("True")?;
        let runtime = self.module("builtins")?.attr("RuntimeError")?;
        let operational = self
            .module("plangraph.keeper.db_errors")?
            .attr("OPERATIONAL")?;
        let factory = self
            .module("functools")?
            .attr("partial")?
            .call(&[&server.attr("read_store")?], &[("defer_audit", &yes)])?;
        let view = match factory.call_preserving_error(&[], || Ok(()))? {
            Some(reader) => stack
                .attr("enter_context")?
                .call_preserving_error(&[&reader], || Ok(()))?,
            None => None,
        };
        if let Some(view) = &view {
            // These views open after authentication. Store operation audits still use _audit.
            self.discard_reader_auth_audit(view)?;
        } else if unsafe {
            (self.0.error_matches)(runtime.value) != 0
                || (self.0.error_matches)(operational.value) != 0
        } {
            self.clear_exception();
            return super::delivery::refused(
                self,
                "unavailable",
                "keeper read connection unavailable",
            );
        }
        Ok(view)
    }
}
