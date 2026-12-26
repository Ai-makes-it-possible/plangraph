//! Prepare close evidence against a committed read before the Keeper writer is borrowed.
use super::*;
use crate::keeper_policy::refresh_preview::close_proof::LegacyLanding;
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
    if let Some(key) = body["key"].as_str() {
        keys.insert(key.to_owned());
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
        if keys.is_empty() {
            return Ok(());
        }
    }
    let auto = verb == "close_merged_auto";
    if auto && (body["refresh"].is_string() || body["repos_only"] == true) {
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
            let resolved = view.method("resolve_key", &[&py.text(&key)?])?;
            if let Some(resolved) = resolved.decode_json::<Option<String>>()? {
                let decision = matches!(verb.as_str(), "close_on_decision" | "answer")
                    || decisions.contains(&key);
                let flag = resolved_keys.entry(resolved).or_insert(false);
                *flag |= decision;
            }
        }
        for (key, decision) in resolved_keys {
            let item = view.method("_item", &[&py.text(&key)?])?;
            if item.truth()? {
                prepare(py, &view, &item, &item, decision, None)?;
            }
        }
        Ok(())
    })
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
        legacy_landing(py, view, merge_item)?
    } else {
        None
    };
    let prepared = py.native(|| {
        catalog.prepare(
            row,
            repo.as_deref(),
            fallback.as_ref(),
            hosts,
            verify_decision,
        )
    });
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
    let row = view.method("_item", &[&key])?;
    if !row.truth()? {
        return Ok(());
    }
    prepare(py, view, &row, &item, false, duties)?;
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

/// Find the Store's merged heads, including any that have no chain record yet.
fn legacy_landing(
    py: &Python,
    view: &Object<'_>,
    item: &Object<'_>,
) -> Result<Option<LegacyLanding>> {
    let Some(pin) = view
        .attr("_pin_close")?
        .call_preserving_error(&[item], || Ok(()))?
    else {
        py.clear_exception();
        return Ok(None);
    };
    let Some(proofs) = view
        .attr("_merged_auto_proofs")?
        .call_preserving_error(&[&pin], || Ok(()))?
    else {
        py.clear_exception();
        return Ok(None);
    };
    let rows: Vec<Value> = proofs.decode_json()?;
    let Some(merges) = rows
        .iter()
        .map(|proof| proof["merge_sha"].as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
        .filter(|merges| !merges.is_empty())
    else {
        return Ok(None);
    };
    let now = view.method("now", &[])?;
    let required = py.module("builtins")?.attr("True")?;
    let reviewed = match view
        .attr("_auto_seats")?
        .call_preserving_error(&[&pin, &proofs, &now, &required], || Ok(()))?
    {
        Some(seats) => seats.tuple_at(0)?.truth()?,
        None => {
            py.clear_exception();
            false
        }
    };
    Ok(Some(LegacyLanding { merges, reviewed }))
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

#[test]
/// The Store can return one merged proof per accepted head of an item.
fn close_proof_regression_reads_two_legacy_merges() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    use serde_json::json;

    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_reads_two_legacy_merges",
    ) else {
        return;
    };
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let view = mock.call(&[], &[]).unwrap();
    for (name, response) in [
        ("_pin_close", json!({})),
        (
            "_merged_auto_proofs",
            json!([
                {"merge_sha": "a".repeat(40), "head": "c".repeat(40)},
                {"merge_sha": "b".repeat(40), "head": "d".repeat(40)},
            ]),
        ),
        ("now", json!(1)),
    ] {
        let method = mock
            .call(&[], &[("return_value", &py.json(&response).unwrap())])
            .unwrap();
        view.set(name, &method).unwrap();
    }
    let seats = py.json(&json!([{"verdict": "pass"}])).unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let review = py.arguments(&[&seats, &none]).unwrap();
    view.set(
        "_auto_seats",
        &mock.call(&[], &[("return_value", &review)]).unwrap(),
    )
    .unwrap();
    let landing = legacy_landing(&py, &view, &py.dict().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(landing.merges, ["a".repeat(40), "b".repeat(40)]);
    assert!(landing.reviewed);

    let repo = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    REQUEST.with_borrow_mut(|request| {
        request.catalog = Some(Rc::new(Catalog::read(state.path().into(), None, false)));
    });
    let item = py
        .json(&json!({"key": "fixture:CASE", "kind": "operator_task"}))
        .unwrap();
    let adapter = view
        .method("_adapter", &[&py.text("git").unwrap()])
        .unwrap();
    let path = py.text(repo.path().to_str().unwrap()).unwrap();
    adapter
        .set(
            "repo_path",
            &mock.call(&[], &[("return_value", &path)]).unwrap(),
        )
        .unwrap();
    prepare(&py, &view, &item, &item, true, None).unwrap();
    let calls = view
        .attr("_merged_auto_proofs")
        .unwrap()
        .attr("call_count")
        .unwrap();
    assert_eq!(calls.decode_json::<u64>().unwrap(), 2);
}
