//! Take a false close back: the route, its transaction, and the lock, replay and automatic
//! close rules that a `close_reverted` event changes.
mod rules;

use super::{
    batch::{invoke, method},
    delivery::refused,
    deployment::select,
    transaction::{call, write},
    MethodDef, Object, Python, Raw, Result,
};
use rules::LATEST;
use serde_json::{json, Value};

const VERB: &str = "revert_close";
const REASON_MAX: usize = 500;
const CLOSE_SEQ: &str = "SELECT COALESCE(MAX(seq),0)::text FROM events WHERE key=? AND
    (type IN ('review_passed','closed_on_decision','answered') OR
     (type IN ('state_set','legacy_state_set') AND payload::jsonb->>'state'='done'))";
const REOPEN: &str = "UPDATE items SET state='open', epoch=epoch+1, round=0, claimed_by=NULL,
    delegate=NULL, lease_until=NULL, reviewer=NULL, review_waiver=NULL, updated_at=?
    WHERE key=? AND state='done' AND epoch=?";

static ROUTE: MethodDef = method(c"native_revert_close_route", route);
static REVERT: MethodDef = method(c"native_revert_close", revert);

/// Register the verb on the authenticated write boundary.
pub(super) fn install(py: &Python) -> Result<()> {
    let routes = py.module("plangraph.keeper.api_routes")?;
    let name = py.text(VERB)?;
    let handler = py.scoped_callable(&ROUTE, &py.module("builtins")?.attr("None")?)?;
    routes
        .attr("ROLE_CHECKED_VERBS")?
        .method("__setitem__", &[&name, &handler])?;
    routes.attr("WRITE_VERBS")?.method("add", &[&name])?;
    Ok(())
}

unsafe extern "C" fn route(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body = args.tuple_at(2)?;
        let work = py.scoped_callable(&REVERT, &py.arguments(&[&store, &principal, &body])?)?;
        let key = body.method("get", &[&py.text("key")?])?;
        store.attr("_run")?.call_with_keywords_preserving(
            &[&principal, &py.text(VERB)?, &key, &work],
            &[("success_message", &py.module("builtins")?.attr("None")?)],
        )
    })
}

struct Request {
    key: String,
    reason: String,
    decision: String,
}

/// Validate the body with the wording the other router verbs use.
fn request(py: &Python, body: &Object<'_>) -> Result<Option<Request>> {
    let input: Value = body.decode_json()?;
    let invalid = |message: &str| refused(py, "validation", message).map(|_| None);
    let Some(key) = input["key"].as_str().filter(|key| !key.trim().is_empty()) else {
        return invalid("key is required");
    };
    let Some(reason) = input["reason"]
        .as_str()
        .filter(|reason| !reason.trim().is_empty())
    else {
        return invalid("reason must be a non-empty string");
    };
    if reason.chars().count() > REASON_MAX {
        return invalid("reason must be at most 500 characters");
    }
    let Some(decision) = input["decision_id"].as_str().filter(|id| {
        id.strip_prefix("D-").is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
    }) else {
        return invalid("decision_id must look like D-NNN");
    };
    Ok(Some(Request {
        key: key.into(),
        reason: reason.into(),
        decision: decision.into(),
    }))
}

/// Return the highest decision number on file once `id` is known to be recorded, as `reopen`
/// checks it.
fn recorded_floor<'py>(
    py: &'py Python,
    store: &Object<'py>,
    item: &Object<'py>,
    now: &Object<'py>,
    id: &str,
) -> Result<Option<u64>> {
    let Some(decisions) = call(store, "_decisions_adapter", &[item, now])? else {
        return Ok(None);
    };
    let recorded = call(&decisions, "has", &[&py.text(id)?])?;
    if recorded.is_none() {
        py.clear_exception();
    }
    if recorded.map(|value| value.truth()).transpose()? != Some(true) {
        refused(
            py,
            "evidence_unverified",
            &format!("decision {id} is not in the decisions file"),
        )?;
        return Ok(None);
    }
    let Some(rows) = call(&decisions, "_rows_strict", &[])? else {
        py.clear_exception();
        refused(
            py,
            "evidence_unverified",
            "the decisions file is unreadable",
        )?;
        return Ok(None);
    };
    let ids: Vec<String> = py
        .module("builtins")?
        .method("list", &[&rows])?
        .decode_json()?;
    Ok(Some(
        ids.iter()
            .filter_map(|id| id.strip_prefix("D-")?.parse().ok())
            .max()
            .unwrap_or(0),
    ))
}

unsafe extern "C" fn revert(payload: Raw, args: Raw) -> Raw {
    invoke(payload, args, |py, payload, args| {
        let store = payload.tuple_at(0)?;
        let principal = payload.tuple_at(1)?;
        let now = args.tuple_at(0)?;
        if call(&store, "_require_role", &[&principal, &py.text("router")?])?.is_none() {
            return Ok(None);
        }
        let Some(request) = request(py, &payload.tuple_at(2)?)? else {
            return Ok(None);
        };
        let key = py.text(&request.key)?;
        let guard = py
            .module("plangraph.keeper.credential_guard")?
            .attr("guard")?;
        if guard
            .call_preserving_error(
                &[&py.text("reason")?, &py.text(&request.reason)?, &key],
                || Ok(()),
            )?
            .is_none()
        {
            return Ok(None);
        }
        if !select::<bool>(
            py,
            &store,
            "SELECT (to_regprocedure('keeper_guard_close_reverted()') IS NOT NULL)::text",
            &[],
        )? {
            return refused(py, "unavailable", "close reversal migration required");
        }
        let Some(item) = call(&store, "_get_or_refuse", &[&key])? else {
            return Ok(None);
        };
        let model: Value = item.decode_json()?;
        let state = model["state"].as_str().ok_or("item without a state")?;
        if state != "done" {
            let latest: Value = select(py, &store, LATEST, &[&key])?;
            if state != "cancelled"
                && latest["payload"]["decision_id"] == request.decision.as_str()
                && latest["payload"]["reason"] == request.reason.as_str()
            {
                return py
                    .json(&json!({"key":request.key,"state":state,"already":true}))
                    .map(Some);
            }
            return refused(
                py,
                "bad_state",
                &format!("{} is {state}, not done", request.key),
            );
        }
        let Some(floor) = recorded_floor(py, &store, &item, &now, &request.decision)? else {
            return Ok(None);
        };
        write(py, &store, || {
            apply(
                py,
                &store,
                &principal,
                &request,
                &model["epoch"],
                floor,
                &now,
            )
        })
    })
}

/// Append the event, then move the row, under the writer lock.
fn apply<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    request: &Request,
    epoch: &Value,
    floor: u64,
    now: &Object<'py>,
) -> Result<Option<Object<'py>>> {
    let key = py.text(&request.key)?;
    let Some(fresh) = call(store, "_get_or_refuse", &[&key])? else {
        return Ok(None);
    };
    let fresh: Value = fresh.decode_json()?;
    if fresh["state"] != "done" || fresh["epoch"] != *epoch {
        return refused(
            py,
            "conflict",
            &format!("{} changed under the transaction", request.key),
        );
    }
    let old = epoch.as_i64().ok_or("item without an epoch")?;
    let close_seq: i64 = select(py, store, CLOSE_SEQ, &[&key])?;
    let name = py.decode(&principal.attr("name")?)?;
    let payload = py.json(&json!({
        "reason":request.reason,"decision_id":request.decision,"close_seq":close_seq,
        "principal":name,"epoch":old + 1,"decision_floor":floor
    }))?;
    let kind = py.text("close_reverted")?;
    if call(store, "_append", &[principal, &key, &kind, &payload, now])?.is_none() {
        return Ok(None);
    }
    let Some(stamp) = call(store, "_iso", &[now])? else {
        return Ok(None);
    };
    let conn = store.attr("conn")?;
    let old_epoch = py.int(old as libc::c_long)?;
    let params = py.arguments(&[&stamp, &key, &old_epoch])?;
    let Some(cursor) = call(&conn, "execute", &[&py.text(REOPEN)?, &params])? else {
        return Ok(None);
    };
    let done = py.text("done")?;
    if call(store, "_race_guard", &[&cursor, &key, &done, &old_epoch])?.is_none()
        || call(store, "_exec_clear", &[&conn, &key, principal, now])?.is_none()
    {
        return Ok(None);
    }
    let builtins = py.module("builtins")?;
    if call(
        store,
        "_audit",
        &[
            principal,
            &py.text(VERB)?,
            &key,
            &builtins.attr("True")?,
            &py.text("")?,
            &kind,
            now,
        ],
    )?
    .is_none()
    {
        return Ok(None);
    }
    py.json(&json!({
        "key":request.key,"state":"open","epoch":old + 1,"close_seq":close_seq,
        "decision_id":request.decision,"already":false
    }))
    .map(Some)
}
