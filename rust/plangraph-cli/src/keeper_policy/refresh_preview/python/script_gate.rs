//! One Keeper route for the per-host script register and hourly projections.
use super::{
    batch::{invoke, method},
    delivery::refused,
    review_return::transaction,
    MethodDef, Object, Python, Raw, Result,
};
use pg_hook::script_gate::register::{landing_count, plain, Mutation, Snapshot};
use serde_json::{json, Value};
use std::path::Path;

const VERB: &str = "script_gate";
const ITEM: &str = "plangraph:ONE-PIPELINE-SCRIPT-GATE";
// A tagged frozen event kind; the deployment and graph replayers ignore this payload.
const LEDGER: &str = "apply_revoked";
static ROUTE: MethodDef = method(c"native_script_gate", route);
static READ: MethodDef = method(c"native_script_gate_counts", read);
static TEXT: MethodDef = method(c"native_script_gate_text", text);

/// Add only the authenticated script-gate endpoint, leaving other verbs in place.
pub(super) fn install(py: &Python) -> Result<()> {
    let module = py.module("plangraph.keeper.api_routes")?;
    let name = py.text(VERB)?;
    let none = py.module("builtins")?.attr("None")?;
    let handler = py.scoped_callable(&ROUTE, &none)?;
    module
        .attr("ROLE_CHECKED_VERBS")?
        .method("__setitem__", &[&name, &handler])?;
    module.attr("WRITE_VERBS")?.method("add", &[&name])?;
    module.attr("READ_VERBS")?.method("add", &[&name])?;
    module
        .attr("READ_CALLS")?
        .method("__setitem__", &[&name, &py.scoped_callable(&READ, &none)?])?;
    py.module("plangraph.keeper.fmt")?
        .set("script_gate_text", &py.scoped_callable(&TEXT, &none)?)?;
    Ok(())
}

/// Fetch seven days of hourly aggregate observations for the plan page.
unsafe extern "C" fn read(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let role: String = principal.attr("role")?.decode_json()?;
        let projects: Vec<String> = principal.attr("projects")?.decode_json()?;
        if role != "router" && !projects.iter().any(|project| project == "plangraph") {
            return refused(
                py,
                "forbidden",
                "script gate counts require Plangraph read access",
            );
        }
        let since = (chrono::Utc::now() - chrono::Duration::days(7)).to_rfc3339();
        let cursor = store.attr("conn")?.raising(
            "execute",
            &[
                &py.text(
                    "SELECT payload FROM events WHERE key=? AND type=? AND ts>=? \
                AND payload LIKE ? ORDER BY seq DESC LIMIT 4096",
                )?,
                &py.json(&json!([
                    ITEM,
                    LEDGER,
                    since,
                    "%\"kind\":\"script-gate-count\"%"
                ]))?,
            ],
        )?;
        let rows = cursor.raising("fetchall", &[])?;
        let length: usize = rows.method("__len__", &[])?.decode_json()?;
        let mut unique = std::collections::BTreeMap::new();
        for index in 0..length {
            let row = rows.method("__getitem__", &[&py.json(&json!(index))?])?;
            let body: String = row
                .method("__getitem__", &[&py.text("payload")?])?
                .decode_json()?;
            let body: Value =
                serde_json::from_str(&body).map_err(|_| "invalid script-gate count journal")?;
            let count: crate::script_gate::Count = serde_json::from_value(body["count"].clone())
                .map_err(|_| "invalid script-gate count")?;
            if body["host"] != count.host || body["kind"] != "script-gate-count" {
                return Err("script-gate count identity mismatch".into());
            }
            unique
                .entry((count.host.clone(), count.hour))
                .or_insert(count);
        }
        py.json(&json!({"counts":unique.into_values().collect::<Vec<_>>()}))
            .map(Some)
    })
}

/// Expose the same aggregate rows to text and JSON clients.
unsafe extern "C" fn text(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, _, args| {
        py.module("json")?
            .method("dumps", &[&args.tuple_at(0)?])
            .map(Some)
    })
}

/// Run register readback or a single mutation under the Keeper's authenticated transaction.
unsafe extern "C" fn route(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        let role: String = principal.attr("role")?.decode_json()?;
        if role != "router" {
            return refused(py, "forbidden", "script gate requires the router principal");
        }
        let Some(host) = body["host"].as_str().filter(|host| host_name(host)) else {
            return refused(py, "validation", "script gate needs a host id");
        };
        let mut reply = Value::Null;
        let result = transaction(py, &store, || {
            match dispatch(py, &store, &principal, host, &body) {
                Ok(Some(value)) => {
                    reply = value;
                    Ok(Some(()))
                }
                Ok(None) => Ok(None),
                Err(_) if py.pending() => Ok(None),
                Err(error) => Err(error),
            }
        })?;
        result.map(|_| py.json(&reply)).transpose()
    })
}

/// Validate the host id before using it as a register identity or SQL search value.
fn host_name(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 64
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Dispatch exactly one operation after authentication.
fn dispatch<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    host: &str,
    body: &Value,
) -> Result<Option<Value>> {
    let mut snapshot = projection(py, store, host)?;
    if body["op"] == "sync" {
        return Ok(Some(json!(snapshot)));
    }
    let now: f64 = store.raising("now", &[])?.decode_json()?;
    if body["op"] == "count" {
        let Ok(report) = serde_json::from_value::<crate::script_gate::Count>(body["count"].clone())
        else {
            return refuse(py, "invalid script-gate count");
        };
        if report.host != host || report.hour > now as i64 / 3600 {
            return refuse(py, "invalid script-gate count identity");
        }
        append(
            py,
            store,
            principal,
            &json!({
                "kind": "script-gate-count", "host": host, "count": report,
            }),
            now,
        )?;
        return Ok(Some(json!(snapshot)));
    }
    let Some(session) = body["session"].as_str().filter(|value| plain(value, 120)) else {
        return refuse(py, "missing orchestrator session");
    };
    let Ok(mutation) = serde_json::from_value::<Mutation>(body["mutation"].clone()) else {
        return refuse(py, "invalid script-gate mutation");
    };
    if body["op"] != "mutate" {
        return refuse(py, "unknown script-gate operation");
    }
    let Some(item) = mutation.item(&snapshot) else {
        return refuse(py, "registration has no item");
    };
    let row = store.raising("_item", &[&py.text(item)?])?;
    if !row.truth()? {
        return refuse(py, "registration needs an existing Keeper item");
    }
    let state: String = row.method("get", &[&py.text("state")?])?.decode_json()?;
    if matches!(state.as_str(), "done" | "cancelled") {
        return refuse(py, "registration item is closed");
    }
    let item_in_work = matches!(state.as_str(), "claimed" | "in_review");
    let landings = if matches!(mutation, Mutation::Extend { .. }) {
        let git = store.attr_or_none("ctx")?.attr_or_none("git")?;
        let repo: Option<String> = git
            .method("repo_path", &[&py.text("plangraph")?])?
            .decode_json()?;
        let anchor = snapshot
            .rows
            .iter()
            .find(|row| row.hash == mutation.hash())
            .map(|row| row.main_at_registration.as_str());
        py.native(|| {
            repo.as_deref()
                .zip(anchor)
                .and_then(|(repo, anchor)| landing_count(Path::new(repo), anchor))
        })
    } else {
        None
    };
    let audit = json!(mutation);
    if let Err(reason) = mutation.apply(&mut snapshot, now as i64, item_in_work, landings) {
        return refuse(py, reason);
    }
    append(
        py,
        store,
        principal,
        &json!({
            "kind": "script-gate-register", "host": host, "session": session,
            "mutation": audit, "rows": snapshot.rows,
        }),
        now,
    )?;
    Ok(Some(json!(projection(py, store, host)?)))
}

/// Read the latest committed register for the exact host from the Keeper journal.
fn projection(py: &Python, store: &Object<'_>, host: &str) -> Result<Snapshot> {
    let cursor = store.attr("conn")?.raising(
        "execute",
        &[
            &py.text(
                "SELECT seq, payload FROM events WHERE key=? AND type=? \
                 AND payload LIKE ? AND payload LIKE ? ORDER BY seq DESC LIMIT 1",
            )?,
            &py.json(&json!([
                ITEM,
                LEDGER,
                format!("%\"host\":\"{host}\"%"),
                "%\"kind\":\"script-gate-register\"%"
            ]))?,
        ],
    )?;
    let row = cursor.raising("fetchone", &[])?;
    if !row.truth()? {
        return Ok(Snapshot {
            host: host.into(),
            ..Snapshot::default()
        });
    }
    let seq = row
        .method("__getitem__", &[&py.text("seq")?])?
        .decode_json()?;
    let payload: String = row
        .method("__getitem__", &[&py.text("payload")?])?
        .decode_json()?;
    let payload: Value =
        serde_json::from_str(&payload).map_err(|_| "invalid script-gate journal")?;
    if payload["host"] != host || payload["kind"] != "script-gate-register" {
        return Err("script-gate journal identity mismatch".into());
    }
    let rows =
        serde_json::from_value(payload["rows"].clone()).map_err(|_| "invalid script-gate rows")?;
    Ok(Snapshot {
        host: host.into(),
        rows,
        sequence: seq,
    })
}

/// Append through the Keeper ledger so auth, ordering and audience remain intact.
fn append(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    payload: &Value,
    now: f64,
) -> Result<()> {
    store.raising(
        "_append",
        &[
            principal,
            &py.text(ITEM)?,
            &py.text(LEDGER)?,
            &py.json(payload)?,
            &py.json(&json!(now))?,
        ],
    )?;
    Ok(())
}

/// Return a validation error using the normal HTTP refusal.
fn refuse(py: &Python, reason: &str) -> Result<Option<Value>> {
    refused(py, "validation", reason)?;
    Ok(None)
}
