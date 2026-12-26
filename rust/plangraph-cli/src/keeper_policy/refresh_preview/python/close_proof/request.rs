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
                    prepare(py, &view, &item, &item, decision, None)?;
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
        let reason = py.exception_summary()?;
        return Err(format!("cannot pin the older landing lookup: {reason}"));
    };
    let Some(proofs) = view
        .attr("_merged_auto_proofs")?
        .call_preserving_error(&[&pin], || Ok(()))?
    else {
        let reason = py.exception_summary()?;
        if reason == "evidence_unverified: merged_on_default_missing" {
            return Ok(None);
        }
        return Err(format!("cannot look up older landings: {reason}"));
    };
    let rows: Vec<Value> = proofs.decode_json()?;
    let Some(merges) = rows
        .iter()
        .map(|proof| proof["merge_sha"].as_str().map(str::to_owned))
        .collect::<Option<Vec<_>>>()
    else {
        return Err("older landing lookup returned an unreadable merge".into());
    };
    if merges.is_empty() {
        return Ok(None);
    }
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

#[test]
/// A failed Store lookup differs from a known empty merged-work list.
fn close_proof_regression_legacy_lookup_failure_is_reported() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_legacy_lookup_failure_is_reported",
    ) else {
        return;
    };
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    let view = mock.call(&[], &[]).unwrap();
    let failure = py
        .module("plangraph.keeper.errors")
        .unwrap()
        .attr("Refused")
        .unwrap()
        .call(
            &[
                &py.text("evidence_unverified").unwrap(),
                &py.text("merged_pr_missing").unwrap(),
            ],
            &[],
        )
        .unwrap();
    view.set(
        "_merged_auto_proofs",
        &mock.call(&[], &[("side_effect", &failure)]).unwrap(),
    )
    .unwrap();
    let reason = legacy_landing(&py, &view, &py.dict().unwrap())
        .err()
        .expect("failed lookup");
    assert!(reason.contains("merged_pr_missing"), "{reason}");
}

#[test]
/// A failed key cannot stop later preparation, and split reconciles prepare their key.
fn close_proof_regression_request_prepares_later_and_split_keys() {
    use crate::keeper_policy::refresh_preview::daemon::test_support::interpreter_for;
    use serde_json::json;
    let Some(py) = interpreter_for(
        module_path!(),
        "close_proof_regression_request_prepares_later_and_split_keys",
    ) else {
        return;
    };
    let mock = py
        .module("unittest.mock")
        .unwrap()
        .attr("MagicMock")
        .unwrap();
    let handler = mock.call(&[], &[]).unwrap();
    let server = handler.attr("server").unwrap();
    let reader = server.method("read_store", &[]).unwrap();
    let view = reader.method("__enter__", &[]).unwrap();
    let late = py
        .json(&json!({"key": "fixture:LATER", "kind": "lane"}))
        .unwrap();
    let failure = py
        .module("builtins")
        .unwrap()
        .attr("RuntimeError")
        .unwrap()
        .call(&[], &[])
        .unwrap();
    let values = py.arguments(&[&failure, &late]).unwrap();
    view.attr("_item")
        .unwrap()
        .set("side_effect", &values)
        .unwrap();
    let keys = py.json(&json!(["fixture:FIRST", "fixture:LATER"])).unwrap();
    view.attr("resolve_key")
        .unwrap()
        .set("side_effect", &keys)
        .unwrap();
    view.attr("_adapter")
        .unwrap()
        .set("return_value", &py.json(&json!(false)).unwrap())
        .unwrap();
    let request = py.json(&json!({"ops": [
        {"op": "close_on_decision", "key": "fixture:FIRST"}, {"op": "close_on_decision", "key": "fixture:LATER"}
    ]})).unwrap();
    let verb = |verb| py.text(verb).unwrap();
    let batch = begin(&py, &handler, &verb("apply_ops"), &request);
    batch.unwrap();
    REQUEST.with_borrow(|r| {
        assert!(r.preparation_errors.contains_key("fixture:FIRST"));
        assert!(r.prepared.contains_key("fixture:LATER"));
    });
    super::reset();
    view.attr("_item")
        .unwrap()
        .set("side_effect", &py.arguments(&[&late]).unwrap())
        .unwrap();
    view.attr("resolve_key")
        .unwrap()
        .set("side_effect", &py.json(&json!(["fixture:LATER"])).unwrap())
        .unwrap();
    begin(
        &py,
        &handler,
        &verb("part_review_reconcile"),
        &py.json(&json!({"key":"fixture:LATER"})).unwrap(),
    )
    .unwrap();
    assert!(REQUEST.with_borrow(|r| r.prepared.contains_key("fixture:LATER")));
}
