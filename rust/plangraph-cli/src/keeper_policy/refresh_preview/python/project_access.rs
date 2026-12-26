//! Show effective legacy rights and name the right at an existing scope refusal.
use super::{
    batch::{invoke, keywords, method},
    delivery::refused,
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Value};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
};

static WHOAMI: MethodDef = keywords(c"native_project_whoami", whoami);
static TEXT: MethodDef = method(c"native_project_whoami_text", whoami_text);
static DEFINE: MethodDef = keywords(c"native_define_scope", define);
static CLAIM: MethodDef = keywords(c"native_claim_scope", claim);
static MANAGE: MethodDef = keywords(c"native_manage_refusal", manage);
static MEMBERSHIP: MethodDef = keywords(c"native_membership_refusal", membership);

thread_local! {
    static RIGHT: Cell<Option<&'static str>> = const { Cell::new(None) };
}

/// Bind on the Store before serving, leaving the original project predicates in place.
pub(super) fn install(py: &Python, store: &Object<'_>) -> Result<()> {
    py.bind_method(store, "whoami", &WHOAMI)?;
    for name in ["_create", "_edit"] {
        py.bind_method(store, name, &DEFINE)?;
    }
    for name in [
        "_prepare_claim",
        "_commit_claim",
        "_claimant_evidence",
        "_submit",
    ] {
        py.bind_method(store, name, &CLAIM)?;
    }
    let staticmethod = py.module("builtins")?.attr("staticmethod")?;
    for (name, native) in [("_may_manage", &MANAGE), ("_require_project", &MEMBERSHIP)] {
        let hook = py.scoped_callable(native, &store.attr(name)?)?;
        store.set(name, &staticmethod.call(&[&hook], &[])?)?;
    }
    Ok(())
}

/// Keep the identity line and show the rights when the server supplies them.
pub(super) fn install_text(py: &Python) -> Result<()> {
    let fmt = py.module("plangraph.keeper.fmt")?;
    fmt.set(
        "whoami_text",
        &py.scoped_callable(&TEXT, &fmt.attr("whoami_text")?)?,
    )
}

/// Add a report for ordinary principals after the authenticated identity read succeeds.
unsafe extern "C" fn whoami(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_keywords(&args, kwargs)? else {
            return Ok(None);
        };
        if !kwargs.is_null()
            && py
                .module("builtins")?
                .method("len", &[&args])?
                .decode_json::<usize>()?
                < 2
        {
            return Ok(Some(reply));
        }
        let principal = args.tuple_at(1)?;
        let role = py.decode(&principal.attr("role")?)?;
        if !matches!(role.as_str(), "l1" | "worker" | "reader") || !ordinary(py, &principal)? {
            return Ok(Some(reply));
        }
        let mut identity: Value = reply.decode_json()?;
        let store = args.tuple_at(0)?;
        let mut projects = BTreeMap::<String, BTreeSet<&str>>::new();
        let Some(project_names) = project_names(py, &store)? else {
            return Ok(None);
        };
        for project in project_names {
            projects.entry(project).or_default().insert("read");
        }
        let memberships: Vec<String> = serde_json::from_value(identity["projects"].clone())
            .map_err(|_| "invalid Keeper project membership")?;
        for project in memberships {
            let rights = projects.entry(project).or_default();
            rights.insert("read");
            if matches!(role.as_str(), "l1" | "worker") {
                rights.insert("claim");
            }
            if role == "l1" {
                rights.insert("define_edit");
            }
        }
        if role == "l1" {
            let name = principal.attr("name")?;
            let Some(grants) = store
                .attr("_grant_projects")?
                .call_preserving_error(&[&name], || Ok(()))?
            else {
                return Ok(None);
            };
            let grants: Vec<String> = py
                .module("builtins")?
                .method("sorted", &[&grants])?
                .decode_json()?;
            for project in grants {
                projects
                    .entry(project)
                    .or_default()
                    .extend(["batch_apply", "read"]);
            }
        }
        let rights: Vec<_> = projects.into_iter().map(|(project, rights)| {
            json!({"project":project,"rights":rights,"provenance":"legacy"})
        }).collect();
        identity["project_rights"] = json!(rights);
        identity["legacy_read_mode"] = json!("route_policy");
        py.json(&identity).map(Some)
    })
}

/// Read one project column through the same Store connection as the request.
fn project_names(py: &Python, store: &Object<'_>) -> Result<Option<Vec<String>>> {
    let Some(cursor) = store.attr("conn")?.attr("execute")?.call_preserving_error(
        &[&py.text("SELECT DISTINCT project FROM items")?],
        || Ok(()),
    )?
    else {
        return Ok(None);
    };
    let Some(rows) = cursor
        .attr("fetchall")?
        .call_preserving_error(&[], || Ok(()))?
    else {
        return Ok(None);
    };
    let count = py
        .module("builtins")?
        .method("len", &[&rows])?
        .decode_json::<libc::c_long>()?;
    (0..count)
        .map(|i| {
            let row = rows.method("__getitem__", &[&py.int(i)?])?;
            py.decode(&row.method("__getitem__", &[&py.int(0)?])?)
        })
        .collect::<Result<Vec<_>>>()
        .map(Some)
}

/// Render the optional extension, using the old formatter for the identity line.
unsafe extern "C" fn whoami_text(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(line) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let identity: Value = args.tuple_at(0)?.decode_json()?;
        let Some(rights) = identity["project_rights"].as_array() else {
            return Ok(Some(line));
        };
        let mut text = py.decode(&line)?;
        for row in rights {
            let Some(project) = row["project"].as_str() else {
                continue;
            };
            let rights: Vec<_> = row["rights"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            text.push_str(&format!("\n{project}: {}", rights.join(", ")));
        }
        py.text(&text).map(Some)
    })
}

/// Exclude scoped and synthetic principal classes from ordinary policy reporting.
fn ordinary(py: &Python, principal: &Object<'_>) -> Result<bool> {
    Ok(principal.attr("__class__")?.value
        == py.module("plangraph.keeper.auth")?.attr("Principal")?.value)
}

/// Keep the right local to the nested operation, including all refusal exits.
fn scoped<T>(right: &'static str, work: impl FnOnce() -> T) -> T {
    struct Restore(Option<&'static str>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RIGHT.set(self.0);
        }
    }
    let _restore = Restore(RIGHT.replace(Some(right)));
    work()
}

/// Classify definition mutations without changing their validators.
unsafe extern "C" fn define(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |_, original, args| {
        scoped("define_edit", || original.forward_keywords(&args, kwargs))
    })
}

/// Classify the existing claim membership checks.
unsafe extern "C" fn claim(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |_, original, args| {
        scoped("claim", || original.forward_keywords(&args, kwargs))
    })
}

/// A manage refusal on an ordinary definition names the resolved project right.
unsafe extern "C" fn manage(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if !kwargs.is_null() {
            return original.forward_keywords(&args, kwargs);
        }
        scope_refusal(py, &original, &args, &["l1"])
    })
}

/// A scoped claim denial names the claim right and preserves specialist membership checks.
unsafe extern "C" fn membership(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        if !kwargs.is_null() {
            return original.forward_keywords(&args, kwargs);
        }
        scope_refusal(py, &original, &args, &["l1", "worker"])
    })
}

/// Reword a forbidden decision made by the original predicate for the active operation.
fn scope_refusal<'py>(
    py: &'py Python,
    original: &Object<'py>,
    args: &Object<'py>,
    roles: &[&str],
) -> Result<Option<Object<'py>>> {
    let Some(right) = RIGHT.get() else {
        return original.forward_preserving_error(args, || Ok(()));
    };
    let principal = args.tuple_at(0)?;
    let role = py.decode(&principal.attr("role")?)?;
    if !roles.contains(&role.as_str()) || !ordinary(py, &principal)? {
        return original.forward_preserving_error(args, || Ok(()));
    }
    let project = args.tuple_at(1)?;
    if let Some(allowed) = original.forward_preserving_error(args, || Ok(()))? {
        return Ok(Some(allowed));
    }
    let (kind, error, trace) = py.take_exception()?;
    let expected = py.module("plangraph.keeper.errors")?.attr("Refused")?;
    if kind.value == expected.value && py.decode(&error.attr("code")?)? == "forbidden" {
        let project = py.decode(&project)?;
        let message = if role == "worker" && right == "define_edit" {
            format!("missing project membership for {project}")
        } else {
            format!("missing {right} for project {project}")
        };
        return refused(py, "forbidden", &message);
    }
    let transfer = |object: Object<'_>| {
        let raw = object.value;
        std::mem::forget(object);
        raw
    };
    unsafe {
        (py.0.restore_error)(
            transfer(kind),
            transfer(error),
            trace.map_or(std::ptr::null_mut(), transfer),
        )
    };
    Ok(None)
}
