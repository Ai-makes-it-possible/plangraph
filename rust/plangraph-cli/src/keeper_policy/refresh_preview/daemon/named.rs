//! Run one authenticated close pass over the exact requested Keeper keys.
use super::{
    daemon_pages::{apply_committed, publish_snapshot},
    scope, Object, Python, Result, Session,
};
use crate::{
    decision_ledger::{is_retired, DecisionLog},
    host_sync::release::hold_entry_exists,
    keeper_policy::refresh_preview::{
        python::{named_close::AUTHORITY, scheduled_close},
        NamedPage,
    },
    merge_close::named::{qualified, Request, INVALID_DECISION},
};
use pg_worker_core::review_run::valid_decision;
use serde_json::{json, Value};
use std::{cell::Cell, path::Path, time::Instant};

/// Record one outcome for the named request, including validation refusals.
pub(in super::super) fn control<'py>(
    py: &'py Python,
    server: &Object<'py>,
    action: &Object<'py>,
) -> Result<Object<'py>> {
    let started = Instant::now();
    let raw: Value = action.decode_json()?;
    let request = serde_json::from_value::<Request>(raw.clone())
        .map_err(|_| "invalid named close request: keys and boolean apply are required".to_owned())
        .and_then(Request::validate);
    let timing = py.module("plangraph.keeper.timing")?;
    let result = request.and_then(|request| {
        let manager = timing.method("outside_request_lock", &[&server.attr("lock")?])?;
        py.with(&manager, |_| {
            let budget = timing.method("io_budget", &[&py.int(345)?])?;
            py.with(&budget, |_| run(py, server, &request))
        })
    });
    let reply = match result {
        Ok(rows) => json!({"scan":"ready","rows":rows}),
        Err(reason) => json!({"scan":"failed","reason":pg_worker_core::redact::redact(&reason)}),
    };
    let keys = raw["keys"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|key| qualified(key))
        .collect::<Vec<_>>();
    let dispositions = reply["rows"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|row| json!({"key":row["key"],"action":row["action"],"reason":row["reason"]}))
        .collect::<Vec<_>>();
    let record = json!({
        "apply":raw["apply"].as_bool(), "decision":raw["decision"].as_str().filter(|id| valid_decision(id)),
        "keys":keys, "elapsed_ms":started.elapsed().as_millis(), "dispositions":dispositions,
        "outcome":reply["scan"], "reason":reply["reason"],
    });
    timing.method(
        "_output",
        &[&py.text(&format!(
            "keeper: merge_close_named {}",
            pg_worker_core::redact::redact(&record.to_string())
        ))?],
    )?;
    py.json(&reply)
}

/// Resolve the service user's marker and verify a fresh scoped decision when held.
fn authorize(
    py: &Python,
    store: &Object<'_>,
    keys: &[String],
    decision: Option<&str>,
) -> Result<()> {
    let home = py.module("pathlib")?.attr("Path")?.method("home", &[])?;
    let home = py.decode(&py.module("builtins")?.method("str", &[&home])?)?;
    authorize_at(py, store, Path::new(&home), keys, decision)
}

/// Read strict existence and whole-key grants from one protected decision snapshot.
pub(super) fn authorize_at(
    py: &Python,
    store: &Object<'_>,
    home: &Path,
    keys: &[String],
    decision: Option<&str>,
) -> Result<()> {
    let marker = home.join(".config/plangraph/merge-close.off");
    if !hold_entry_exists(&marker).map_err(|_| "merge_close_hold_unreadable")? && decision.is_none()
    {
        return Ok(());
    }
    let decision = decision.ok_or("merge_close_held: scoped decision required")?;
    if !valid_decision(decision) {
        return Err(INVALID_DECISION.into());
    }
    let decision = py.text(decision)?;
    let adapter = store.method("_adapter", &[&py.text("decisions")?])?;
    let snapshot = adapter
        .method("snapshot", &[])
        .map_err(|_| "merge_close_decisions_unavailable")?;
    py.with(&snapshot, |_| {
        let read = py
            .module("functools")?
            .attr("partial")?
            .call(&[&adapter.attr("_document")?], &[("_strict", &py.int(1)?)])?;
        let Some(text) = read.call_preserving_error(&[], || Ok(()))? else {
            let _ = py.exception_summary();
            return Err("merge_close_decisions_unavailable".into());
        };
        let text = py.decode(&text)?;
        let log = DecisionLog::parse(&text)?;
        let policy = py.module("plangraph.keeper.evidence_decisions")?;
        let canonical = adapter.method("_canonical", &[&decision])?;
        let lines: Option<Vec<String>> = policy
            .method("parse_rows", &[&py.text(&log.prose())?])?
            .method("get", &[&canonical])?
            .decode_json()?;
        let Some(lines) = lines else {
            return Err("merge_close_decision_unrecorded".into());
        };
        if is_retired(&log.retired(), &py.decode(&canonical)?) {
            return Err("merge_close_decision_superseded".into());
        }
        let granted = close_scope(py, &policy, &lines)?;
        for key in keys {
            if !granted.method("__contains__", &[&py.text(key)?])?.truth()? {
                return Err(format!("merge_close_decision_scope_mismatch: {key}"));
            }
        }
        Ok(())
    })
}

/// Resolve whole-key grants from the same rows used to check retirement.
fn close_scope<'py>(py: &'py Python, policy: &Object<'py>, rows: &[String]) -> Result<Object<'py>> {
    let builtins = py.module("builtins")?;
    let pattern = policy.attr("_CLOSES_RE")?;
    let mut tokens = Vec::new();
    for line in rows {
        let cell = policy.method("_decision_cell", &[&py.text(line)?])?;
        let listed = policy.method("_listed_tokens", &[&cell, &pattern])?;
        tokens.extend(
            builtins
                .method("list", &[&listed])?
                .decode_json::<Vec<String>>()?,
        );
    }
    policy.method("_close_commit_tokens", &[&py.json(&tokens)?])
}

/// Check the named grant again under the writer lock, before transaction entry.
pub(in super::super) fn recheck(py: &Python, store: &Object<'_>, view: &Object<'_>) -> Result<()> {
    if let Some((key, decision)) = view
        .attr_or_none(AUTHORITY)?
        .decode_json::<Option<(String, Option<String>)>>()?
    {
        return authorize(py, store, &[key], decision.as_deref());
    }
    scheduled_close::recheck(py, view)
}

/// Warm one private scan, then run existing Keeper policy for each selected row.
fn run(py: &Python, server: &Object<'_>, request: &Request) -> Result<Vec<Value>> {
    let store = server.attr("store")?;
    authorize(py, &store, &request.keys, request.decision.as_deref())?;
    if request.apply && !py.split_close(&store)? {
        return Err("named close requires committed transactional apply".into());
    }
    let session = Session::with_server(py, server)?;
    let started = py.module("time")?.method("monotonic", &[])?;
    let (active, mut rows) = py.named_snapshot(server, &session.refresh, &request.keys)?;
    if !active.is_empty() {
        let failure = py.capture_scan_failures(&session.refresh)?;
        session.build(&started, false)?;
        if py.decode(&session.refresh.attr("state")?)? != "ready" {
            let detail = py.scan_failure(&session.refresh, &failure)?;
            return Err(format!(
                "named close scan failed: {}",
                detail["reason"].as_str().unwrap_or("unavailable")
            ));
        }
        let bundle = session.refresh.attr("_bundle")?;
        let principal = server.attr("system")?;
        let seats = py.json(&request.require_seats)?;
        let yes = py.module("builtins")?.attr("True")?;
        let timing = py.module("plangraph.keeper.timing")?;
        let mut attempted = false;
        for key in &request.keys {
            let Some(expected) = active.get(key) else {
                continue;
            };
            let selected = NamedPage {
                key,
                expected,
                decision: request.decision.as_deref(),
                changed: Cell::new(false),
            };
            let result = (|| {
                let budget = timing.method("io_budget", &[&py.int(90)?])?;
                py.with(&budget, |_| {
                    let page = if request.apply {
                        attempted = true;
                        apply_committed(
                            &session,
                            Some(scope::Page::Named(&selected)),
                            &principal,
                            &bundle,
                            &session.none,
                            &seats,
                        )?
                    } else {
                        session.preview_page(
                            &principal,
                            &session.none,
                            &bundle,
                            &py.int(1)?,
                            &session.none,
                            &yes,
                            Some(scope::Page::Named(&selected)),
                            &seats,
                        )?
                    };
                    disposition(
                        key,
                        request.apply,
                        selected.changed.get(),
                        &page.decode_json()?,
                    )
                })
            })();
            let row = result
                .unwrap_or_else(|reason| refusal(key, &pg_worker_core::redact::redact(&reason)));
            rows.insert(key.clone(), row);
        }
        if attempted {
            if let Err(reason) = publish_snapshot(&session) {
                eprintln!(
                    "keeper: named merge close snapshot publication failed: {}",
                    pg_worker_core::redact::redact(&reason)
                );
            }
        }
    }
    request
        .keys
        .iter()
        .map(|key| {
            rows.remove(key)
                .ok_or_else(|| "named close omitted a disposition".into())
        })
        .collect()
}

/// Preserve existing refusal details and the successful close receipt.
fn disposition(key: &str, apply: bool, changed: bool, page: &Value) -> Result<Value> {
    if !page["next_after"].is_null() {
        return Err("unexpected named close continuation".into());
    }
    let action = if apply { "closed" } else { "would-close" };
    let success = if apply { "closed" } else { "would_close" };
    for field in [
        "closed",
        "would_close",
        "listed",
        "parts",
        "deployment_pending",
    ] {
        let rows = page[field]
            .as_array()
            .ok_or("incomplete named close page")?;
        if rows.iter().any(|row| row["key"] != key) {
            return Err("unexpected key in named close page".into());
        }
    }
    if let Some(mut row) = page[success].get(0).cloned() {
        row["action"] = json!(action);
        return Ok(row);
    }
    if let Some(reason) = page["listed"][0]["reason"].as_str() {
        return Ok(refusal(key, reason));
    }
    let reason = if changed {
        "candidate_changed"
    } else if page["parts"].get(0).is_some() {
        "partial_only"
    } else if page["scan_errors"]
        .as_object()
        .is_some_and(|errors| !errors.is_empty())
    {
        "landing_evidence_unavailable"
    } else {
        "no_delivery_proof"
    };
    Ok(refusal(key, reason))
}

/// Use the same one-row format for selection and policy refusals.
fn refusal(key: &str, reason: &str) -> Value {
    json!({"key":key,"action":"refused","reason":reason})
}
