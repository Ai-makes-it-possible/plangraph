//! Recheck live, renewed claim episodes before applying the opt-in release.
mod refs;

use super::{activity, audit, scalar, Log, COMMIT};
use crate::keeper_policy::claim_activity::{seconds, Activity, Claim, RELEASE_SECONDS};
use crate::keeper_policy::refresh_preview::python::{
    batch::{invoke, method},
    delivery::refused,
    deployment::query,
    part_reconcile::AUDITED,
    review_return::transaction,
    MethodDef, Object, Python, Raw, Result,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

const VERB: &str = "claim_watchdog";
static WATCH: MethodDef = method(c"native_claim_watchdog", watch);

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Policy {
    alerts: bool,
    release: bool,
    routing_principal: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    #[serde(default)]
    shadow: bool,
}

/// Register a controller-only operation through the existing Store audit transport.
pub(super) fn install(py: &Python, config: &Object<'_>) -> Result<()> {
    let config: Value = config.decode_json()?;
    let policy = config.get(VERB).cloned().unwrap_or_else(|| json!({}));
    let checked: Policy =
        serde_json::from_value(policy.clone()).map_err(|_| "invalid claim_watchdog settings")?;
    if (checked.alerts || checked.release)
        && checked
            .routing_principal
            .as_deref()
            .is_none_or(str::is_empty)
    {
        return Err("enabled claim_watchdog requires a routing_principal".into());
    }
    let module = py.module("plangraph.keeper.api_routes")?;
    let key = py.text(VERB)?;
    let callback = py.scoped_callable(&WATCH, &py.json(&policy)?)?;
    let payload = py.arguments(&[&key, &callback])?;
    module.attr("ROLE_CHECKED_VERBS")?.method(
        "__setitem__",
        &[&key, &py.scoped_callable(&AUDITED, &payload)?],
    )?;
    module.attr("WRITE_VERBS")?.method("add", &[&key])?;
    Ok(())
}

/// The authenticated controller may inspect the episode; only the named router may apply it.
unsafe extern "C" fn watch(policy: Raw, args: Raw) -> Raw {
    invoke(policy, args, |py, policy, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let settings: Policy = policy.decode_json()?;
        let request: Request = match args.tuple_at(2)?.decode_json() {
            Ok(request) => request,
            Err(_) => return refused(py, "validation", "expected only an optional boolean shadow"),
        };
        if store
            .attr("_require_role")?
            .call_preserving_error(&[&principal, &py.text("router")?], || Ok(()))?
            .is_none()
        {
            return Ok(None);
        }
        let name = py.decode(&principal.attr("name")?)?;
        let trusted = settings.routing_principal.as_deref() == Some(name.as_str());
        if !request.shadow && (settings.alerts || settings.release) && !trusted {
            return refused(
                py,
                "forbidden",
                "claim watchdog requires the configured routing principal",
            );
        }
        let report = evaluate(
            py,
            &store,
            &principal,
            settings.alerts && trusted && !request.shadow,
            settings.release && trusted && !request.shadow,
        )?;
        py.json(&json!({"idle_claims": report})).map(Some)
    })
}

/// Scan one bounded pass. A failed ref or decision observation leaves the claim held.
fn evaluate<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    alert: bool,
    apply: bool,
) -> Result<Vec<Value>> {
    let now = current_time(py, store)?.1;
    let deadline = Instant::now() + Duration::from_secs(8);
    let rows = query(
        py,
        store,
        "SELECT key FROM items WHERE state='claimed' AND lease_until IS NOT NULL ORDER BY key",
        &[],
    )?
    .method("fetchall", &[])?;
    let count: libc::c_long = py
        .module("builtins")?
        .method("len", &[&rows])?
        .decode_json()?;
    let mut report = Vec::new();
    for index in 0..count {
        let key = rows
            .method("__getitem__", &[&py.int(index)?])?
            .method("__getitem__", &[&py.int(0)?])?;
        let item = store.method("_get_or_refuse", &[&key])?;
        let claim: Claim = item.decode_json()?;
        let Some(facts) = activity(py, store, &claim, now)? else {
            if claim.live(now) {
                report.push(
                    json!({"key":claim.key,"holder":claim.claimed_by,"epoch":claim.epoch,
                    "last_work":null,"idle_hours":null,"alert":false,"action":"work_unreadable"}),
                );
            }
            continue;
        };
        let Some(idle) = facts.idle(now).filter(|_| claim.live(now)) else {
            continue;
        };
        let mut row = json!({"key":claim.key,"holder":claim.claimed_by,"epoch":claim.epoch,
            "last_work":facts.last_work,"idle_hours":idle as f64 / 3600.0,"alert":false});
        let scanned = refs::observe(py, store, &claim, facts.acquired, now, deadline);
        let Ok(scanned) = scanned else {
            row["action"] = json!("work_unreadable");
            report.push(row);
            continue;
        };
        let mut decided = None;
        if transaction(py, store, || {
            if store
                .attr("_check_principal")?
                .call_preserving_error(&[principal], || Ok(()))?
                .is_none()
            {
                return Ok(None);
            }
            decided = settle(
                py, store, principal, &claim, facts, &scanned, &mut row, alert, apply,
            )?;
            Ok(Some(()))
        })?
        .is_none()
        {
            return Err("claim watchdog transaction refused".into());
        }
        if let Some(action) = decided {
            row["action"] = json!(action);
            report.push(row);
        }
    }
    Ok(report)
}

/// Keep the watchdog's clock and the incident's timestamp on the Store's clock.
fn current_time<'py>(py: &'py Python, store: &Object<'py>) -> Result<(Object<'py>, i64)> {
    let now = store.method("now", &[])?;
    let stamp = store.method("_iso", &[&now])?;
    let seconds = seconds(&py.decode(&stamp)?).ok_or("invalid Keeper clock")?;
    Ok((now, seconds))
}

/// Recheck claim activity, refs and holds in the same transaction as an idle release.
#[allow(clippy::too_many_arguments)]
fn settle<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    seen: &Claim,
    facts: Activity,
    scanned: &refs::Observation,
    row: &mut Value,
    alert: bool,
    apply: bool,
) -> Result<Option<&'static str>> {
    let key = py.text(&seen.key)?;
    let item = store.method("_get_or_refuse", &[&key])?;
    let claim: Claim = item.decode_json()?;
    let (now, clock) = current_time(py, store)?;
    if claim.epoch != seen.epoch
        || claim.claimed_by != seen.claimed_by
        || !claim.live(clock)
        || activity(py, store, &claim, clock)? != Some(facts)
    {
        return Ok(None);
    }
    if !refs::still_pinned(py, store, &claim, scanned).unwrap_or(false) {
        return Ok(Some("work_unreadable"));
    }
    let epoch = py.text(&claim.epoch.to_string())?;
    let mut new_work = false;
    for sha in &scanned.commits {
        let known = scalar(
            py,
            store,
            "SELECT MIN(ts) FROM audit_log WHERE key=? AND action=? AND ok=1 AND code=? AND msg=?",
            &[&key, &py.text(COMMIT)?, &epoch, &py.text(sha)?],
        )?;
        if known.is_none() {
            audit(py, store, principal, &claim, Log::Commit(sha), &now)?;
            new_work = true;
        }
    }
    if new_work {
        return Ok(None);
    }
    let Some(idle) = facts.idle(clock) else {
        return Ok(None);
    };
    row["alert"] = json!(alert);
    if idle < RELEASE_SECONDS || !claim.high_priority() {
        return Ok(Some("idle"));
    }
    match refs::bounded(py, scanned.deadline, || held(py, store, &claim, clock)) {
        Ok(true) => return Ok(Some("held")),
        Err(_) => return Ok(Some("hold_unreadable")),
        Ok(false) if !apply => return Ok(Some("would_release")),
        Ok(false) => {}
    }
    if !refs::still_pinned(py, store, &claim, scanned).unwrap_or(false) {
        return Ok(Some("work_unreadable"));
    }
    let reason = format!(
        "Claim epoch {} released after {:.2}h idle despite renewal",
        claim.epoch,
        idle as f64 / 3600.
    );
    let payload =
        json!({"reason":reason,"base":scanned.base(),"bases":{(&claim.project):scanned.base()}});
    store.method("_assert_unlocked", &[&item])?;
    store.method(
        "_append",
        &[
            principal,
            &key,
            &py.text("incident_appended")?,
            &py.json(&json!({"text":reason}))?,
            &now,
        ],
    )?;
    store.method(
        "_release_claim",
        &[principal, &item, &py.json(&payload)?, &now],
    )?;
    let none = py.module("builtins")?.attr("None")?;
    store.method(
        "_record_claim_train",
        &[&key, &py.json(&claim.epoch)?, &none],
    )?;
    Ok(Some("released"))
}

/// Inspect active exact holds from the protected decisions adapter. Any read failure fences release.
fn held(py: &Python, store: &Object<'_>, claim: &Claim, now: i64) -> Result<bool> {
    let adapter = store.method("_adapter", &[&py.text("decisions")?])?;
    if !adapter.attr_or_none("_from_origin")?.truth()? {
        return Err("protected decision log is unavailable".into());
    }
    let Some(rows) = adapter
        .attr("_rows_strict")?
        .call_preserving_error(&[], || Ok(()))?
    else {
        py.clear_exception();
        return Err("protected decision log is unreadable".into());
    };
    let module = py.module("plangraph.keeper.evidence_decisions")?;
    let retired: BTreeMap<String, String> =
        module.method("superseded_map", &[&rows])?.decode_json()?;
    let rows: BTreeMap<String, Vec<String>> = rows.decode_json()?;
    for (id, lines) in rows {
        if retired.contains_key(&id) {
            continue;
        }
        let mut matched = false;
        for line in &lines {
            let cell = py.decode(&module.method("_decision_cell", &[&py.text(line)?])?)?;
            let parts: Vec<_> = cell.split_whitespace().collect();
            if let ["HOLD", "idle-claim", key, epoch, until] = parts.as_slice() {
                if *key != claim.key || epoch.parse::<i64>().ok() != Some(claim.epoch) {
                    continue;
                }
                let until = seconds(until).ok_or("invalid claim hold expiry")?;
                matched |= until > now;
            }
        }
        if matched {
            if lines.len() != 1 {
                return Err("ambiguous claim hold decision".into());
            }
            return Ok(true);
        }
    }
    Ok(false)
}
