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
const CLAIM_BUDGET: Duration = Duration::from_secs(8);
const PAGE_BUDGET: Duration = Duration::from_secs(40);
const PAGE_SIZE: libc::c_long = 250;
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
    #[serde(default)]
    after: String,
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
            Err(_) => {
                return refused(
                    py,
                    "validation",
                    "expected optional boolean shadow and string after",
                )
            }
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
            &request.after,
            settings.alerts && trusted && !request.shadow,
            settings.release && trusted && !request.shadow,
        )?;
        py.json(&report).map(Some)
    })
}

/// Give each candidate a full I/O budget and resume on the first unvisited key in the next page.
fn evaluate(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    after: &str,
    alert: bool,
    apply: bool,
) -> Result<Value> {
    let deadline = Instant::now() + PAGE_BUDGET;
    let rows = query(
        py,
        store,
        "SELECT key FROM items WHERE state='claimed' AND lease_until IS NOT NULL AND key>?
         ORDER BY key LIMIT ?",
        &[&py.text(after)?, &py.int(PAGE_SIZE + 1)?],
    )?
    .method("fetchall", &[])?;
    let count: libc::c_long = py
        .module("builtins")?
        .method("len", &[&rows])?
        .decode_json()?;
    let mut report = Vec::new();
    let mut after = after.to_owned();
    for index in 0..count {
        if index == PAGE_SIZE
            || (index > 0 && deadline.saturating_duration_since(Instant::now()) < CLAIM_BUDGET)
        {
            return Ok(json!({"idle_claims":report,"next_after":after}));
        }
        let key = rows
            .method("__getitem__", &[&py.int(index)?])?
            .method("__getitem__", &[&py.int(0)?])?;
        after = py.decode(&key)?;
        match check_claim(py, store, principal, &key, alert, apply) {
            Ok(Some(row)) => report.push(row),
            Ok(None) => {}
            Err(_) => {
                py.clear_exception();
                report.push(json!({"key":after,"action":"check_failed","alert":false}));
            }
        }
    }
    Ok(json!({"idle_claims":report}))
}

/// Observe external work and decisions without using the Store outside the request lock.
fn check_claim<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    key: &Object<'py>,
    alert: bool,
    apply: bool,
) -> Result<Option<Value>> {
    let now = current_time(py, store)?.1;
    let item = store.method("_get_or_refuse", &[key])?;
    let claim: Claim = item.decode_json()?;
    if !claim.live(now) {
        return Ok(None);
    }
    let mut row = json!({"key":claim.key,"holder":claim.claimed_by,"epoch":claim.epoch,
        "last_work":null,"idle_hours":null,"alert":false});
    let Some(facts) = activity(py, store, &claim)? else {
        row["action"] = json!("work_unreadable");
        return Ok(Some(row));
    };
    let Some(idle) = facts.idle(now) else {
        return Ok(None);
    };
    row["last_work"] = json!(facts.last_work);
    row["idle_hours"] = json!(idle as f64 / 3600.);
    let git = store.method("_adapter", &[&py.text("git")?])?;
    let decisions = (idle >= RELEASE_SECONDS && claim.high_priority())
        .then(|| store.method("_adapter", &[&py.text("decisions")?]))
        .transpose()?;
    let unlocked = py
        .module("plangraph.keeper.timing")?
        .method("outside_request_lock", &[])?;
    let scanned = py.with(&unlocked, |_| {
        refs::observe(
            py,
            &git,
            &item,
            &claim,
            facts.acquired,
            Instant::now() + CLAIM_BUDGET,
            || decisions.as_ref().map(|adapter| held(py, adapter, &claim)),
        )
    });
    let Ok(scanned) = scanned else {
        row["action"] = json!("work_unreadable");
        return Ok(Some(row));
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
        decided = settle(py, store, principal, &claim, facts, &scanned, apply)?;
        Ok(Some(()))
    })?
    .is_none()
    {
        return Err("claim watchdog transaction refused".into());
    }
    Ok(decided.map(|action| {
        row["action"] = json!(action);
        row["alert"] = json!(alert && action != "work_unreadable");
        row
    }))
}

/// Keep the watchdog's clock and the incident's timestamp on the Store's clock.
fn current_time<'py>(py: &'py Python, store: &Object<'py>) -> Result<(Object<'py>, i64)> {
    let now = store.method("now", &[])?;
    let stamp = store.method("_iso", &[&now])?;
    let seconds = seconds(&py.decode(&stamp)?).ok_or("invalid Keeper clock")?;
    Ok((now, seconds))
}

/// Recheck the observed claim and its ledger after reacquiring the lock, before any write.
fn settle<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    seen: &Claim,
    facts: Activity,
    scanned: &refs::Observation,
    apply: bool,
) -> Result<Option<&'static str>> {
    let key = py.text(&seen.key)?;
    let item = store.method("_get_or_refuse", &[&key])?;
    let claim: Claim = item.decode_json()?;
    let (now, clock) = current_time(py, store)?;
    if claim.epoch != seen.epoch
        || claim.claimed_by != seen.claimed_by
        || claim.delegate != seen.delegate
        || claim.project != seen.project
        || claim.track != seen.track
        || claim.priority != seen.priority
        || !claim.live(clock)
        || activity(py, store, &claim)? != Some(facts)
    {
        return Ok(None);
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
    if idle < RELEASE_SECONDS || !claim.high_priority() {
        return Ok(Some("idle"));
    }
    match &scanned.hold {
        Some(Ok(Some(expiry))) if *expiry > clock => return Ok(Some("held")),
        Some(Ok(_)) if !apply => return Ok(Some("would_release")),
        Some(Ok(_)) => {}
        Some(Err(_)) => return Ok(Some("hold_unreadable")),
        None => return Ok(Some("idle")),
    }
    let reason = format!(
        "Claim epoch {} released after {:.2}h idle despite renewal",
        claim.epoch,
        idle as f64 / 3600.
    );
    let git = store.method("_adapter", &[&py.text("git")?])?;
    if !scanned.still_pinned(py, &git, &item, &claim) {
        return Ok(Some("work_unreadable"));
    }
    let bases = scanned.bases();
    let payload = json!({"reason":reason,"base":bases[&claim.project],"bases":bases});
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

/// Read the latest valid expiry. A malformed hold naming this claim fences release.
fn held(py: &Python, adapter: &Object<'_>, claim: &Claim) -> Result<Option<i64>> {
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
    let mut latest = None;
    for (id, lines) in rows {
        if retired.contains_key(&id) {
            continue;
        }
        for line in &lines {
            let cell = py.decode(&module.method("_decision_cell", &[&py.text(line)?])?)?;
            let parts: Vec<_> = cell
                .trim()
                .trim_matches(['`', '*', '_'])
                .split_whitespace()
                .map(|part| part.trim_matches(['`', '*']))
                .collect();
            let ["HOLD", "idle-claim", key, tail @ ..] = parts.as_slice() else {
                continue;
            };
            if *key != claim.key {
                continue;
            }
            let [epoch, until] = tail else {
                return Err("invalid claim hold syntax".into());
            };
            let epoch = epoch
                .parse::<i64>()
                .map_err(|_| "invalid claim hold epoch")?;
            if epoch != claim.epoch {
                continue;
            }
            let until = seconds(until).ok_or("invalid claim hold expiry")?;
            if lines.len() != 1 {
                return Err("ambiguous claim hold decision".into());
            }
            latest = latest.max(Some(until));
        }
    }
    Ok(latest)
}
