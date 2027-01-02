//! Recheck live, renewed claim episodes before applying the opt-in release.
mod hold;
mod notices;
mod refs;

use super::{activity, audit, scalar, Log, COMMIT};
use crate::keeper_policy::claim_activity::{seconds, Activity, Claim, RELEASE_SECONDS};
use crate::keeper_policy::refresh_preview::python::{
    batch::{invoke, method},
    decision_reads::head::UNDER_LOCK_SECONDS,
    delivery::refused,
    deployment::query,
    part_reconcile::AUDITED,
    review_return::transaction,
    MethodDef, Object, Python, Raw, Result,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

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

#[derive(Clone, Copy)]
struct Effects {
    alerts: bool,
    release: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    #[serde(default)]
    shadow: bool,
    #[serde(default)]
    after: String,
    delivery: Option<notices::Request>,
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
                    "expected optional boolean shadow, string after or delivery request",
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
        if let Some(delivery) = request.delivery {
            if request.shadow || !request.after.is_empty() {
                return refused(py, "validation", "delivery cannot be combined with a scan");
            }
            return notices::handle(py, &store, &principal, delivery, trusted, settings.alerts);
        }
        let report = evaluate(
            py,
            &store,
            &principal,
            &request.after,
            settings.alerts && trusted && !request.shadow,
            settings.release && trusted && !request.shadow,
            Instant::now() + PAGE_BUDGET,
        )?;
        py.json(&report).map(Some)
    })
}

/// Give each candidate a full I/O budget and resume on the first unvisited key in the next page.
pub(in crate::keeper_policy::refresh_preview::python) fn evaluate(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    after: &str,
    alert: bool,
    apply: bool,
    deadline: Instant,
) -> Result<Value> {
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
    let effects = Effects {
        alerts: alert,
        release: apply,
    };
    // A live release may also need to confirm the protected origin under the lock.
    let claim_budget =
        CLAIM_BUDGET + Duration::from_secs(if apply { UNDER_LOCK_SECONDS as u64 } else { 0 });
    for index in 0..count {
        if index == PAGE_SIZE
            || (index > 0 && deadline.saturating_duration_since(Instant::now()) < claim_budget)
        {
            return Ok(json!({"idle_claims":report,"next_after":after}));
        }
        let key = rows
            .method("__getitem__", &[&py.int(index)?])?
            .method("__getitem__", &[&py.int(0)?])?;
        after = py.decode(&key)?;
        match check_claim(py, store, principal, &key, effects) {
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
    effects: Effects,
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
            || {
                decisions
                    .as_ref()
                    .map(|adapter| hold::read(py, adapter, &claim))
            },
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
        decided = settle(py, store, principal, &claim, facts, &scanned, effects)?;
        Ok(Some(()))
    })?
    .is_none()
    {
        return Err("claim watchdog transaction refused".into());
    }
    Ok(decided.map(|action| {
        row["action"] = json!(action);
        row["alert"] = json!(effects.alerts && action != "work_unreadable");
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
    scanned: &refs::Observation<'_>,
    effects: Effects,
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
    let hold = match &scanned.hold {
        Some(Ok(hold)) if hold.expiry.is_some_and(|expiry| expiry > clock) => {
            return Ok(Some("held"))
        }
        Some(Ok(_)) if !effects.release => return Ok(Some("would_release")),
        Some(Ok(hold)) => hold,
        Some(Err(reason)) => {
            eprintln!("claim hold: {}", pg_worker_core::redact::redact(reason));
            return Ok(Some("hold_unreadable"));
        }
        None => return Ok(Some("idle")),
    };
    if !hold.document.is_current()? {
        return Ok(Some("hold_unreadable"));
    }
    let (now, clock) = current_time(py, store)?;
    if !claim.live(clock) {
        return Ok(None);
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
    if effects.alerts {
        notices::record_release(py, store, principal, &now, &claim, facts.last_work, idle)?;
    }
    let none = py.module("builtins")?.attr("None")?;
    store.method(
        "_record_claim_train",
        &[&key, &py.json(&claim.epoch)?, &none],
    )?;
    Ok(Some("released"))
}
