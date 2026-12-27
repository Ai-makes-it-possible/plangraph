//! Prepare close evidence against a committed read before the Keeper writer is borrowed.
use super::landings::legacy_landing;
use super::*;
use crate::keeper_policy::refresh_preview::deployment::Classification;
use std::{collections::BTreeSet, path::PathBuf};

/// The HTTP dispatcher calls this after authentication and before acquiring the request lock.
pub(in super::super) fn begin(
    py: &Python,
    handler: &Object<'_>,
    verb: &Object<'_>,
    body: &Object<'_>,
) -> Result<()> {
    let verb = py.decode(verb)?;
    if !matches!(
        verb.as_str(),
        "close_merged"
            | "close_merged_auto"
            | "close_on_decision"
            | "answer"
            | "verdict"
            | "write_receipt"
            | "replay"
            | crate::keeper_outbox::part_credit::VERB
            | "apply_ops"
    ) {
        return Ok(());
    }
    let body: Value = body.decode_json()?;
    if verb == "verdict" && body["ok"] != true {
        return Ok(());
    }
    let mut keys = BTreeSet::new();
    let mut decisions = BTreeSet::new();
    match verb.as_str() {
        "write_receipt" => keys.extend(receipt_key(&body).map(str::to_owned)),
        "replay" => keys.extend(
            body["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(receipt_key)
                .map(str::to_owned),
        ),
        _ => keys.extend(body["key"].as_str().map(str::to_owned)),
    }
    if verb == "apply_ops" {
        for op in body["ops"].as_array().into_iter().flatten() {
            if matches!(
                op["op"].as_str(),
                Some("close_on_decision" | "answer" | "close_merged" | "verdict")
            ) {
                if let Some(key) = op["key"].as_str() {
                    keys.insert(key.to_owned());
                    if matches!(op["op"].as_str(), Some("close_on_decision" | "answer")) {
                        decisions.insert(key.to_owned());
                    }
                }
            }
        }
    }
    let auto = verb == "close_merged_auto";
    if auto && (body["refresh"].is_string() || body["repos_only"] == true) {
        return Ok(());
    }
    if !auto && keys.is_empty() {
        return Ok(());
    }
    let server = handler.attr("server")?;
    if auto && body["refresh"].is_object() {
        // These pages already use a detached, committed reader for every candidate.
        catalog(py, true);
        return Ok(());
    }
    let reader = server.method("read_store", &[])?;
    py.with(&reader, |view| {
        if auto {
            let rows = view.method(
                "_auto_merge_candidates",
                &[
                    &py.json(&body["project"])?,
                    &py.json(&body["after"])?,
                    &py.json(
                        &body["limit"]
                            .as_u64()
                            .or_else(|| (body["watch"] != true).then_some(25)),
                    )?,
                ],
            )?;
            for row in rows.decode_json::<Vec<Value>>()? {
                if let Some(key) = row["key"].as_str() {
                    keys.insert(key.to_owned());
                }
            }
        }
        let mut resolved_keys = BTreeMap::new();
        for key in keys {
            let resolved = py
                .text(&key)
                .and_then(|key| view.method("resolve_key", &[&key]))
                .and_then(|resolved| resolved.decode_json::<Option<String>>());
            match resolved {
                Ok(Some(resolved)) => {
                    let decision = matches!(verb.as_str(), "close_on_decision" | "answer")
                        || decisions.contains(&key);
                    let flag = resolved_keys.entry(resolved).or_insert(false);
                    *flag |= decision;
                }
                Ok(None) => {}
                Err(error) => preparation_failed(py, key, &error),
            }
        }
        for (key, decision) in resolved_keys {
            let result = (|| {
                let item = view.method("_item", &[&py.text(&key)?])?;
                if item.truth()? {
                    if verb == "close_merged" {
                        let merge_item = view.method("_with_merge_repo", &[&item])?;
                        prepare(py, &view, &item, &merge_item, decision, None)?;
                    } else {
                        prepare(py, &view, &item, &item, decision, None)?;
                    }
                }
                Ok::<_, String>(())
            })();
            if let Err(error) = result {
                preparation_failed(py, key, &error);
            }
        }
        Ok(())
    })
}

/// A passing, deliverable receipt can call the Store's closing verdict.
fn receipt_key(entry: &Value) -> Option<&str> {
    (entry["verb"] == "verdict" && entry["legacy"] != true && entry["body"]["ok"] == true)
        .then(|| entry["body"]["key"].as_str())
        .flatten()
}

/// Keep a failed key enforceable while the detached reader prepares the remaining keys.
fn preparation_failed(py: &Python, key: String, error: &str) {
    py.clear_exception();
    let reason = pg_worker_core::redact::redact(error);
    REQUEST.with_borrow_mut(|request| {
        request.preparation_errors.insert(key, reason);
    });
}

fn catalog(py: &Python, receipts: bool) -> Rc<Catalog> {
    if let Some(catalog) = REQUEST.with_borrow(|request| request.catalog.clone()) {
        return catalog;
    }
    let state = std::env::var_os("PLANGRAPH_SPAWN_STATE")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| crate::host_sync::release::state_path(&PathBuf::from(home)))
        })
        .unwrap_or_default();
    let hosts = std::env::var_os("PG_LANDING_HOSTS")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let catalog = Rc::new(py.native(|| Catalog::read(state, hosts.as_deref(), receipts)));
    REQUEST.with_borrow_mut(|request| request.catalog = Some(catalog.clone()));
    catalog
}

/// Read merge evidence for every close path before entering the write transaction.
fn prepare(
    py: &Python,
    view: &Object<'_>,
    item: &Object<'_>,
    merge_item: &Object<'_>,
    verify_decision: bool,
    duties: Option<&Classification>,
) -> Result<()> {
    let row: Value = item.decode_json()?;
    let key = row["key"]
        .as_str()
        .ok_or("item key is unavailable")?
        .to_owned();
    if !crate::merge_close::named::qualified(&key) {
        return Ok(());
    }
    let git = view.method("_adapter", &[&py.text("git")?])?;
    let repo: Option<PathBuf> = if git.truth()? {
        let project = view.method("_merge_project", &[merge_item])?;
        git.method("repo_path", &[&project])?.decode_json()?
    } else {
        None
    };
    let hosts = py
        .module("plangraph.keeper.evidence")?
        .method("deploy_hosts", &[item])?;
    let mut hosts: BTreeSet<String> = py
        .module("builtins")?
        .method("list", &[&hosts])?
        .decode_json()?;
    if let Some(duties) = duties {
        hosts.extend(duties.duties.iter().map(|duty| duty.host.clone()));
    }
    let catalog = catalog(py, true);
    let fallback = if repo.is_some() {
        legacy_landing(py, view, merge_item)
    } else {
        Ok(None)
    };
    let prepared =
        py.native(|| catalog.prepare(row, repo.as_deref(), fallback, hosts, verify_decision));
    REQUEST.with_borrow_mut(|request| {
        request.prepared.insert(key, prepared);
    });
    Ok(())
}

/// Native close pages call this around a detached Store preview or apply pass.
pub(in crate::keeper_policy::refresh_preview) fn detached<T>(work: impl FnOnce() -> T) -> T {
    let before = DETACHED.replace(true);
    let result = work();
    DETACHED.set(before);
    result
}

/// Before the candidate's Store transaction, pin its row and the already warmed merge fallback.
pub(in super::super) fn prepare_candidate(
    py: &Python,
    view: &Object<'_>,
    args: &Object<'_>,
    duties: Option<&Classification>,
) -> Result<()> {
    if !DETACHED.get() || REQUEST.with_borrow(|request| request.catalog.is_none()) {
        return Ok(());
    }
    let item = args.tuple_at(2)?;
    let key = item.method("__getitem__", &[&py.text("key")?])?;
    let key_text = py.decode(&key)?;
    if REQUEST.with_borrow(|request| request.prepared.contains_key(&key_text)) {
        return Ok(());
    }
    let result = (|| {
        let row = view.method("_item", &[&key])?;
        if row.truth()? {
            prepare(py, view, &row, &item, false, duties)?;
        }
        Ok::<_, String>(())
    })();
    if let Err(error) = result {
        preparation_failed(py, key_text, &error);
        return Ok(());
    }
    if args.tuple_at(4)?.truth()? {
        REQUEST.with_borrow_mut(|request| {
            if let Some(prepared) = request.prepared.get(&key_text).filter(|p| p.failed()) {
                let reason = Refusal(vec![
                    "acceptance check failed during the install watch".into()
                ]);
                if let Some(publication) = Publication::from_prepared(prepared, Some(&reason)) {
                    request.publications.insert(key_text, publication);
                }
            }
        });
    }
    Ok(())
}

pub(in super::super) fn ordinary_auto<'py>(
    py: &'py Python,
    store: &Object<'py>,
    original: &Object<'py>,
    args: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    prepare_candidate(py, store, args, None)?;
    let result = original.forward_preserving_error(args, || Ok(()))?;
    if let Some(row) = &result {
        if let Some(reason) = preview_reason(py, store, args, row)? {
            return refused(py, "evidence_unverified", &reason);
        }
    }
    Ok(result)
}

pub(in super::super) fn preview_reason(
    py: &Python,
    store: &Object<'_>,
    args: &Object<'_>,
    row: &Object<'_>,
) -> Result<Option<String>> {
    if args.tuple_at(4)?.truth()?
        || REQUEST.with_borrow(|request| request.catalog.is_none())
        || !row.method("__contains__", &[&py.text("key")?])?.truth()?
    {
        return Ok(None);
    }
    let item = args.tuple_at(2)?;
    evaluate(py, store, &item, false)
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
