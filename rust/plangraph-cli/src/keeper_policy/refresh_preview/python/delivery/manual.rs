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
unsafe extern "C" fn heads(payload: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let original = payload.tuple_at(0)?;
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let Some(repo) = repository(py, &store, &item)? else {
            return Ok(None);
        };
        let sources = py.module("plangraph.keeper.context_sources")?;
        let none = py.module("builtins")?.attr("None")?;
        let read = py.module("functools")?.attr("partial")?.call(
            &[
                &payload.tuple_at(1)?,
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
        let all_work = all_work_arg(py, &args, kwargs, 2)?;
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

/// Read the optional work-history argument from the native descriptor call.
fn all_work_arg<'py>(
    py: &'py Python,
    args: &Object<'py>,
    kwargs: Raw,
    position: isize,
) -> Result<Object<'py>> {
    if unsafe { (py.0.tuple_size)(args.value) } > position {
        args.tuple_at(position)
    } else if kwargs.is_null() {
        py.module("builtins")?.attr("False")
    } else {
        unsafe { (py.0.incref)(kwargs) };
        py.object(kwargs, "manual close keywords")?
            .method("get", &[&py.text("all_work")?])
    }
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

pub(super) static GO: MethodDef = MethodDef {
    name: c"native_manual_go_proof".as_ptr(),
    call: super::super::MethodCall { keywords: go },
    flags: 0x0001 | 0x0002,
    doc: std::ptr::null(),
};

/// Prove a GO and keep the head it named.
unsafe extern "C" fn go(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(proof) = go_proof(py, &original, &args, kwargs)? else {
            return Ok(None);
        };
        remember_head(
            py,
            &args.tuple_at(0)?,
            &args.tuple_at(1)?,
            &proof.tuple_at(0)?,
        )?;
        Ok(Some(proof))
    })
}

/// A GO-named head is a landing of the item's work, so deploy rows from before it do not count.
fn remember_head<'py>(
    py: &'py Python,
    store: &Object<'py>,
    item: &Object<'py>,
    head: &Object<'py>,
) -> Result<()> {
    let key = py.arguments(&[
        &item.method("__getitem__", &[&py.text("key")?])?,
        &item.method("get", &[&py.text("_close_head")?])?,
    ])?;
    let heads = py.module("builtins")?.method("set", &[])?;
    store
        .attr("__dict__")?
        .method("setdefault", &[&py.text("_go_heads")?, &py.dict()?])?
        .method("setdefault", &[&key, &heads])?
        .method("add", &[head])?;
    Ok(())
}

/// Give Keeper a separately established named merge when the delivery-head set is empty.
fn go_proof<'py>(
    py: &'py Python,
    original: &Object<'py>,
    args: &Object<'py>,
    kwargs: Raw,
) -> Result<Option<Object<'py>>> {
    let store = args.tuple_at(0)?;
    let item = args.tuple_at(1)?;
    let decision = args.tuple_at(2)?;
    let now = args.tuple_at(3)?;
    let all_work = all_work_arg(py, args, kwargs, 4)?;
    let partial = py.module("functools")?.attr("partial")?;
    let call = |view| {
        partial.call(
            &[original, view, &item, &decision, &now],
            &[("all_work", &all_work)],
        )
    };
    let Some(repository) = store
        .attr("_merge_repository")?
        .call_preserving_error(&[&item], || Ok(()))?
    else {
        return Ok(None);
    };
    let home = item.method("__getitem__", &[&py.text("project")?])?;
    let pinned = item.method("get", &[&py.text("_close_head")?])?;
    if py.decode(&repository.tuple_at(0)?)? != py.decode(&home)?
        || repository.tuple_at(1)?.truth()?
        || !pinned.truth()?
    {
        return call(&store)?.call_preserving_error(&[], || Ok(()));
    }
    let Some(heads) = store
        .attr("_merged_heads")?
        .call_preserving_error(&[&item, &all_work], || Ok(()))?
    else {
        return Ok(None);
    };
    let view = py.module("copy")?.method("copy", &[&store])?;
    view.set("_merged_heads", &py.select_page(&heads)?)?;
    if heads.truth()? {
        return call(&view)?.call_preserving_error(&[], || Ok(()));
    }

    // The established proof builder still verifies the decision and its item scope.
    // Both reads use the same DecisionsAdapter snapshot for this evaluation.
    let snapshot = store.method("_decisions_snapshot", &[&item, &now])?;
    let exit = snapshot.attr("__exit__")?;
    let none = py.module("builtins")?.attr("None")?;
    snapshot.method("__enter__", &[])?;
    let finish = || exit.call(&[&none, &none, &none], &[]).map(|_| ());
    let prepared = (|| {
        let Some(proof) = named_pr(py, &store, &item, &home, &decision, &now)? else {
            return Ok(None);
        };
        if proof.truth()? {
            view.set("_named_merge_proof", &py.select_page(&proof)?)?;
        }
        call(&view).map(Some)
    })();
    match prepared {
        Ok(Some(proof)) => proof.call_preserving_error(&[], finish),
        Ok(None) => py.preserve_error(finish),
        Err(error) => {
            finish()?;
            Err(error)
        }
    }
}

/// Bind the exact reviewed head and matching merged PR using Keeper's existing resolver.
/// A missing proof is Python None. A pending Python exception is Rust None.
fn named_pr<'py>(
    py: &'py Python,
    store: &Object<'py>,
    item: &Object<'py>,
    home: &Object<'py>,
    decision: &Object<'py>,
    now: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let none = || py.module("builtins")?.attr("None").map(Some);
    let adapter = store.method("_ctx", &[item, now])?.attr("decisions")?;
    if !adapter.truth()? {
        return none();
    }
    let Some(text) = adapter
        .attr("text")?
        .call_preserving_error(&[decision], || Ok(()))?
    else {
        py.clear_exception();
        return none();
    };
    let proofs = py.module("plangraph.keeper.store_waiver")?;
    let statement = proofs.method("_go_statement", &[&text])?;
    let binding = proofs.method("_go_binding", &[&statement, home])?;
    let pr = binding.tuple_at(0)?;
    if !pr.truth()? {
        return none();
    }
    let Some(matched) = store
        .attr("_merged_pr_bound_head")?
        .call_preserving_error(&[item, &statement], || Ok(()))?
    else {
        return Ok(None);
    };
    if !matched.truth()? {
        return none();
    }
    let proof = py.dict()?;
    proof.method("__setitem__", &[&py.text("head")?, &binding.tuple_at(1)?])?;
    proof.method("__setitem__", &[&py.text("pr")?, &pr])?;
    Ok(Some(proof))
}
