//! Apply the shared authored-commit rule to the router's trailer-derived proofs.
use super::super::claim::cache;
use super::{
    invoke, method, refused, MethodDef, Object, Python, Raw, Result, DIFF_UNAVAILABLE,
    SPEC_ONLY_LANDING,
};
use serde_json::Value;
use std::path::PathBuf;

pub(super) static WORK: MethodDef = method(c"native_manual_delivery_work", work);
pub(super) static HEADS: MethodDef = MethodDef {
    name: c"native_manual_delivery_heads".as_ptr(),
    call: super::super::MethodCall { keywords: heads },
    flags: 0x0001 | 0x0002,
    doc: std::ptr::null(),
};
static FILTERED_READ: MethodDef = MethodDef {
    name: c"native_manual_filtered_read".as_ptr(),
    call: super::super::MethodCall {
        keywords: filtered_read,
    },
    flags: 0x0001 | 0x0002,
    doc: std::ptr::null(),
};

/// Keep the waiver's lane and pin checks, then retain only authored delivery commits.
unsafe extern "C" fn work(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let Some(commits) = original.call_preserving_error(&[&store, &item], || Ok(()))? else {
            return Ok(None);
        };
        if store.attr_or_none("_frozen_lanes")?.truth()? {
            return Ok(Some(commits));
        }
        let Some(repo) = repository(py, &store, &item)? else {
            return Ok(None);
        };
        let (delivered, complete) = classify(py, &repo, &item, commits.decode_json()?)?;
        if delivered.is_empty() {
            return refused(
                py,
                "evidence_unverified",
                if complete {
                    SPEC_ONLY_LANDING
                } else {
                    DIFF_UNAVAILABLE
                },
            );
        }
        py.json(&delivered).map(Some)
    })
}

/// Keep Keeper's head and PR proof logic with a delivery-only trailer lookup.
unsafe extern "C" fn heads(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let Some(repo) = repository(py, &store, &item)? else {
            return Ok(None);
        };
        let sources = py.module("plangraph.keeper.context_sources")?;
        let none = py.module("builtins")?.attr("None")?;
        let read = py.module("functools")?.attr("partial")?.call(
            &[
                &sources.attr("plan_item_commits")?,
                &repo.git,
                &repo.name,
                &item.method("__getitem__", &[&py.text("key")?])?,
            ],
            &[
                ("fetch", &py.module("builtins")?.attr("False")?),
                ("limit", &none),
                ("head", &item.method("get", &[&py.text("_close_head")?])?),
            ],
        )?;
        let commits = match read.call_preserving_error(&[], || Ok(()))? {
            Some(commits) => commits
                .decode_json::<Option<Vec<Value>>>()?
                .unwrap_or_default(),
            None => {
                py.clear_exception();
                Vec::new()
            }
        };
        let (mut delivered, _) = classify(py, &repo, &item, commits)?;
        let all_work = if unsafe { (py.0.tuple_size)(args.value) } > 2 {
            args.tuple_at(2)?
        } else if kwargs.is_null() {
            none
        } else {
            unsafe { (py.0.incref)(kwargs) };
            let kwargs = py.object(kwargs, "manual close keywords")?;
            kwargs.method("get", &[&py.text("all_work")?])?
        };
        if !all_work.truth()? {
            delivered.truncate(sources.attr("COMMIT_LIMIT")?.decode_json()?);
        }
        let read = py.scoped_callable(&FILTERED_READ, &py.json(&delivered)?)?;
        let namespace = py
            .module("types")?
            .attr("SimpleNamespace")?
            .call(&[], &[("plan_item_commits", &read)])?;
        let globals = original.attr("__globals__")?.method("copy", &[])?;
        globals.method("__setitem__", &[&py.text("context_sources")?, &namespace])?;
        let function = py.module("types")?.method(
            "FunctionType",
            &[
                &original.attr("__code__")?,
                &globals,
                &original.attr("__name__")?,
                &original.attr("__defaults__")?,
            ],
        )?;
        function.call_preserving_error(&[&store, &item, &all_work], || Ok(()))
    })
}

/// Supply the already attributed candidates to the private head lookup.
unsafe extern "C" fn filtered_read(rows: Raw, args: Raw, _keywords: Raw) -> Raw {
    invoke(rows, args, |_, rows, _| Ok(Some(rows)))
}

struct Repository<'py> {
    git: Object<'py>,
    name: Object<'py>,
    path: Option<PathBuf>,
    local: bool,
}

/// Use the resolved merge repository while keeping legacy bare trailers repository-local.
fn repository<'py>(
    py: &'py Python,
    store: &Object<'py>,
    item: &Object<'py>,
) -> Result<Option<Repository<'py>>> {
    let Some(name) = store
        .attr("_merge_project")?
        .call_preserving_error(&[item], || Ok(()))?
    else {
        return Ok(None);
    };
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let path = if git.truth()? {
        git.method("repo_path", &[&name])?.decode_json()?
    } else {
        None
    };
    let local =
        py.decode(&name)? == py.decode(&item.method("__getitem__", &[&py.text("project")?])?)?;
    Ok(Some(Repository {
        git,
        name,
        path,
        local,
    }))
}

/// Apply the same immutable observation used by claim and frozen automatic close.
fn classify(
    py: &Python,
    repo: &Repository<'_>,
    item: &Object<'_>,
    commits: Vec<Value>,
) -> Result<(Vec<Value>, bool)> {
    let Some(path) = &repo.path else {
        return Ok((Vec::new(), false));
    };
    let key = py.decode(&item.method("__getitem__", &[&py.text("key")?])?)?;
    let timing = py.module("plangraph.keeper.timing")?;
    let repo_key = py.text(path.to_str().ok_or("invalid Git repository path")?)?;
    let mut projection = cache::classify(
        py,
        &repo.git,
        &repo_key,
        path,
        &timing,
        [(key.clone(), commits)].into(),
    )?;
    let mut rows = projection.deliveries.remove(&key).unwrap_or_default();
    if !repo.local {
        rows.retain(|row| {
            use crate::keeper_policy::refresh_preview::claim_landings::{names_item, sha};
            sha(row)
                .and_then(|id| projection.known.get(id))
                .is_some_and(|observed| names_item(observed.delivery_names().iter(), &key, false))
        });
    }
    Ok((rows, projection.complete))
}
