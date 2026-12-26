//! Route every Keeper close through the native proof gate at the existing Store write boundary.
mod output;
mod request;
use super::super::close_proof::{publish, Catalog, Prepared, Publication};
use super::{
    batch::{invoke, method},
    delivery::refused,
    spec_prerequisites::kw_method,
    Object, Python, Raw, Result,
};
use crate::close_proof::{Disposition, Item, Refusal};
use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
#[cfg(test)]
pub(super) use output::incident_present;
pub(in super::super) use output::shadow_lines;
pub(super) use output::{attach_shadow, finish, incident_condition};
pub(in super::super) use request::detached;
pub(super) use request::{begin, ordinary_auto, prepare_candidate, preview_reason};
use serde_json::Value;
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
};

static GATE: super::MethodDef = method(c"native_close_proof", gate);
static LIVE: super::MethodDef = method(c"native_close_deployment", live);
static NOTE: super::MethodDef = method(c"native_close_pending_note", note);
static DECISION: super::MethodDef = kw_method(c"native_close_decision_proof", decision);

#[derive(Default)]
struct Request {
    catalog: Option<Rc<Catalog>>,
    prepared: BTreeMap<String, Prepared>,
    shadow: BTreeMap<String, String>,
    publications: BTreeMap<String, Publication>,
}

thread_local! {
    static REQUEST: RefCell<Request> = RefCell::new(Request::default());
    static DECISION_WRITE: Cell<bool> = const { Cell::new(false) };
    static DETACHED: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn reset() {
    REQUEST.take();
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn fixture_prepared(key: &str, prepared: Prepared) {
    REQUEST.with_borrow_mut(|request| {
        request.prepared.insert(key.into(), prepared);
    });
}

#[cfg(all(test, target_os = "linux"))]
pub(super) fn fixture_publish() -> Result<()> {
    for publication in REQUEST.take().publications.into_values() {
        publish(publication)?;
    }
    Ok(())
}

/// The daemon installs this before any HTTP thread can enter the Store.
pub(super) fn bind(py: &Python, store: &Object<'_>) -> Result<()> {
    for (name, hook) in [
        ("_require_live_evidence", &GATE),
        ("_live_status", &LIVE),
        ("_note_live_probe_pending", &NOTE),
        ("close_on_decision", &DECISION),
        ("_close_on_decision", &DECISION),
        ("answer", &DECISION),
    ] {
        py.bind_method(store, name, hook)?;
    }
    Ok(())
}

/// Read the exclusive end of the configured close-proof shadow.
fn shadow_until() -> Option<DateTime<Utc>> {
    let setting = std::env::var("PG_CLOSE_PROOF").ok()?;
    parse_shadow_until(&setting)
}

/// Keep the shadow active through the named UTC day.
fn parse_shadow_until(setting: &str) -> Option<DateTime<Utc>> {
    let date = NaiveDate::parse_from_str(setting.strip_prefix("shadow ")?, "%Y-%m-%d").ok()?;
    Some(date.succ_opt()?.and_time(NaiveTime::MIN).and_utc())
}

#[cfg(test)]
#[test]
/// The next UTC midnight is the deadline, and invalid settings enforce the gate.
fn shadow_date_includes_the_whole_utc_day() {
    use chrono::TimeZone;

    assert_eq!(
        parse_shadow_until("shadow 2026-12-30"),
        Utc.with_ymd_and_hms(2026, 12, 31, 0, 0, 0).single()
    );
    for setting in [
        "",
        "shadow",
        "shadow 2026-02-30",
        "shadow 2026-12-30T19:00:00Z",
    ] {
        assert_eq!(parse_shadow_until(setting), None, "{setting}");
    }
}

fn enforced(key: &str) -> bool {
    let shadow = shadow_until().is_some_and(|end| Utc::now() < end);
    !shadow
        || REQUEST.with_borrow(|r| {
            !r.prepared
                .get(key)
                .is_some_and(|p| matches!(p.plan, Ok(None)))
        })
}

/// Run beside the legacy deployment gate. The caller already re-read the row under its lock.
unsafe extern "C" fn gate(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let row = args.tuple_at(1)?;
        let Some(legacy) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        if let Some(reason) = evaluate(py, &store, &row, true)? {
            return refused(py, "evidence_unverified", &reason);
        }
        Ok(Some(legacy))
    })
}

pub(super) fn evaluate(
    py: &Python,
    store: &Object<'_>,
    row: &Object<'_>,
    writing: bool,
) -> Result<Option<String>> {
    let row: Value = row.decode_json()?;
    let key = row["key"].as_str().ok_or("item key is unavailable")?;
    let evidence_kinds: Vec<String> =
        serde_json::from_value(row["evidence_kinds"].clone()).unwrap_or_default();
    let item = Item {
        key,
        kind: row["kind"].as_str().unwrap_or_default(),
        done: row["done_criteria"].as_str().unwrap_or_default(),
        evidence_kinds: &evidence_kinds,
    };
    REQUEST.with_borrow_mut(|request| {
        let Some(prepared) = request.prepared.get_mut(key) else {
            return Ok(Some("proof_missing: no prepared close evidence".into()));
        };
        if !prepared.current(&row) {
            return Ok(Some(
                "proof_missing: item, release receipt or chain evidence changed during close"
                    .into(),
            ));
        }
        let candidate_decision = prepared.proofs.verified_decision;
        prepared.proofs.verified_decision &= DECISION_WRITE.get();
        mark_incidents(py, store, key, prepared)?;
        let refused = match &prepared.plan {
            Err(_) => Disposition::Refuse(
                prepared
                    .proofs
                    .decide(&item, None)
                    .err()
                    .unwrap_or_else(|| Refusal(vec!["acceptance declaration".into()])),
            ),
            Ok(plan) => {
                prepared
                    .proofs
                    .close_proof(&item, plan.as_ref(), shadow_until(), Utc::now())
            }
        };
        prepared.proofs.verified_decision = candidate_decision;
        let explain = |reason: &Refusal| {
            let mut details: Vec<_> = prepared.details.iter().map(String::as_str).collect();
            details.extend(prepared.plan.as_ref().err().map(String::as_str));
            let mut message = reason.to_string();
            if !details.is_empty() {
                message.push_str(" | ");
                message.push_str(&details.join("; "));
            }
            message
        };
        let publication = match &refused {
            Disposition::Admit if writing => Publication::from_prepared(prepared, None),
            Disposition::Refuse(reason) if writing => {
                Publication::from_prepared(prepared, Some(reason))
            }
            _ => None,
        };
        if let Some(publication) = publication {
            request.publications.insert(key.into(), publication);
        }
        Ok(match refused {
            Disposition::Admit => None,
            Disposition::WouldRefuse(reason) => {
                request.shadow.insert(key.into(), explain(&reason));
                None
            }
            Disposition::Refuse(reason) => Some(explain(&reason)),
        })
    })
}

fn mark_incidents(py: &Python, store: &Object<'_>, key: &str, p: &mut Prepared) -> Result<()> {
    if p.proofs.live.is_empty() {
        return Ok(());
    }
    let rows: BTreeMap<String, Vec<Value>> = store
        .method("_incidents_by_key", &[&py.text(key)?])?
        .decode_json()?;
    for proof in &mut p.proofs.live {
        let Some(start) = proof.install.watch_start_ms else {
            continue;
        };
        let end = proof.install.watch_end_ms.unwrap_or(proof.observed_at_ms);
        proof.incident_during_watch = rows.get(key).into_iter().flatten().any(|row| {
            row["at"]
                .as_str()
                .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
                .and_then(|at| u64::try_from(at.timestamp_millis()).ok())
                .is_none_or(|at| (start..=end).contains(&at))
        });
    }
    Ok(())
}

unsafe extern "C" fn decision(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |_, original, args| {
        let before = DECISION_WRITE.replace(true);
        let result = original.forward_keywords(&args, kwargs);
        DECISION_WRITE.set(before);
        result
    })
}

/// Ask the original deployment rule without its free-form Live clause during enforcement.
unsafe extern "C" fn live(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let store = args.tuple_at(0)?;
        let item = args.tuple_at(1)?;
        let key = py.decode(&item.method("__getitem__", &[&py.text("key")?])?)?;
        if !enforced(&key) {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let deployment_item = item.method("copy", &[])?;
        deployment_item.method("__setitem__", &[&py.text("done_criteria")?, &py.text("")?])?;
        original.call_preserving_error(&[&store, &deployment_item, &args.tuple_at(2)?], || Ok(()))
    })
}

unsafe extern "C" fn note(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let item = args.tuple_at(2)?;
        let key = py.decode(&item.method("__getitem__", &[&py.text("key")?])?)?;
        if enforced(&key) {
            return py.module("builtins")?.attr("None").map(Some);
        }
        original.forward_preserving_error(&args, || Ok(()))
    })
}
