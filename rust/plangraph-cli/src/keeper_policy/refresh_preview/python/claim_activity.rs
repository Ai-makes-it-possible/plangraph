//! Keep successful renewals and work distinct at the existing lease writer.
mod watchdog;

use super::{
    batch::{invoke, method},
    deployment::query,
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::claim_activity::{seconds, Activity, Claim, ALERT_SECONDS};
use serde_json::{json, Value};

static RENEW: MethodDef = method(c"native_claim_renewal", renew);
static TEXT: MethodDef = method(c"native_heartbeat_text", heartbeat_text);
const RENEWAL: &str = "claim_watchdog_renewal";
const COMMIT: &str = "claim_watchdog_commit";

enum Log<'a> {
    Renewal,
    Commit(&'a str),
}

/// Bind renewal before serving and install the existing authenticated control extension.
pub(super) fn install(py: &Python, store: &Object<'_>, config: &Object<'_>) -> Result<()> {
    py.bind_method(store, "_renew_lease", &RENEW)?;
    watchdog::install(py, config)
}

/// Keep the original batch formatter and append idle hours to successful rows that carry them.
pub(super) fn install_text(py: &Python) -> Result<()> {
    let fmt = py.module("plangraph.keeper.fmt")?;
    fmt.set(
        "result_text",
        &py.scoped_callable(&TEXT, &fmt.attr("result_text")?)?,
    )
}

/// Record successful single and batch renewals inside their original write transaction.
unsafe extern "C" fn renew(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let mut claim: Claim = args.tuple_at(2)?.decode_json()?;
        let now = args.tuple_at(4)?;
        let iso: String = store.method("_iso", &[&now])?.decode_json()?;
        let mut value: Value = reply.decode_json()?;
        claim.lease_until = value["lease_until"]
            .as_str()
            .ok_or("renewal has no lease deadline")?
            .into();
        audit(py, &store, &principal, &claim, Log::Renewal, &now)?;
        if let Some(now) = seconds(&iso) {
            let facts = activity(py, &store, &claim, now)?;
            if let Some(idle) = facts
                .and_then(|facts| facts.idle(now))
                .filter(|_| claim.live(now))
            {
                value["idle_hours"] = json!(idle as f64 / 3600.0);
                return py.json(&value).map(Some);
            }
        }
        Ok(Some(reply))
    })
}

/// Use the ordinary formatter for ordering, errors and the batch exit contract.
unsafe extern "C" fn heartbeat_text(original: Raw, args: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let Some(formatted) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        if py.decode(&args.tuple_at(0)?)? != "heartbeat_batch" {
            return Ok(Some(formatted));
        }
        let value: Value = args.tuple_at(1)?.decode_json()?;
        let Some(rows) = value["results"].as_array() else {
            return Ok(Some(formatted));
        };
        let text = py.decode(&formatted)?;
        if text.lines().count() != rows.len() {
            return Ok(Some(formatted));
        }
        let lines: Vec<String> = text
            .lines()
            .zip(rows)
            .map(
                |(line, row)| match (row.get("error"), row["idle_hours"].as_f64()) {
                    (None, Some(hours)) => format!("{line} idle {hours:.2}h"),
                    _ => line.to_owned(),
                },
            )
            .collect();
        py.text(&lines.join("\n")).map(Some)
    })
}

/// Read the latest claim and its qualifying ledger observations on this connection.
fn activity<'py>(
    py: &'py Python,
    store: &Object<'py>,
    claim: &Claim,
    now: i64,
) -> Result<Option<Activity>> {
    let key = py.text(&claim.key)?;
    let started = query(py, store,
        "SELECT seq,ts,payload FROM events WHERE key=? AND type='claimed' ORDER BY seq DESC LIMIT 1",
        &[&key])?.method("fetchone", &[])?;
    if !started.truth()? {
        return Ok(None);
    }
    let cell = |i| started.method("__getitem__", &[&py.int(i)?]);
    let payload: Value =
        serde_json::from_str(&py.decode(&cell(2)?)?).map_err(|_| "invalid Keeper claim event")?;
    if payload["epoch"] != claim.epoch || payload["claimed_by"] != claim.claimed_by {
        return Ok(None);
    }
    let stamp = cell(1)?;
    let Some(acquired) = seconds(&py.decode(&stamp)?) else {
        return Ok(None);
    };
    if now.saturating_sub(acquired) < ALERT_SECONDS {
        return Ok(Some(Activity {
            acquired,
            last_work: acquired,
            renewed: false,
        }));
    }
    let holder = py.text(&claim.claimed_by)?;
    let delegate = py.json(&claim.delegate)?;
    let event = scalar(py, store, "SELECT MAX(ts) FROM events WHERE key=? AND seq>? AND
        ((actor IN (?,?) AND type IN ('evidence_added','incident_appended','item_defined','submitted'))
         OR (role='spawner' AND type='run_recorded'))",
        &[&key, &cell(0)?, &holder, &delegate])?;
    let epoch = py.text(&claim.epoch.to_string())?;
    let seen_commit = scalar(
        py,
        store,
        "SELECT MAX(ts) FROM audit_log WHERE key=? AND action=? AND ok=1 AND code=?",
        &[&key, &py.text(COMMIT)?, &epoch],
    )?;
    let renewed = scalar(
        py,
        store,
        "SELECT MAX(ts) FROM audit_log WHERE key=? AND ok=1 AND ts>=? AND
         ((action=? AND msg=?) OR (action='heartbeat' AND ts>? AND actor IN (?,?)))",
        &[
            &key,
            &stamp,
            &py.text(RENEWAL)?,
            &epoch,
            &stamp,
            &holder,
            &delegate,
        ],
    )?;
    let last_work = [event, seen_commit]
        .into_iter()
        .flatten()
        .try_fold(acquired, |last, stamp| {
            seconds(&stamp).map(|seen| last.max(seen))
        });
    Ok(last_work.map(|last_work| Activity {
        acquired,
        last_work,
        renewed: renewed.is_some(),
    }))
}

/// Read a single nullable timestamp aggregation.
fn scalar<'py>(
    py: &'py Python,
    store: &Object<'py>,
    sql: &str,
    params: &[&Object<'py>],
) -> Result<Option<String>> {
    query(py, store, sql, params)?
        .method("fetchone", &[])?
        .method("__getitem__", &[&py.int(0)?])?
        .decode_json()
}

/// Use the existing audit table for observations without changing the event fold.
fn audit<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    claim: &Claim,
    observation: Log<'_>,
    now: &Object<'py>,
) -> Result<()> {
    let epoch = claim.epoch.to_string();
    let (action, code, message) = match observation {
        Log::Renewal => (RENEWAL, "", epoch.as_str()),
        Log::Commit(sha) => (COMMIT, epoch.as_str(), sha),
    };
    store
        .method(
            "_audit",
            &[
                principal,
                &py.text(action)?,
                &py.text(&claim.key)?,
                &py.module("builtins")?.attr("True")?,
                &py.text(code)?,
                &py.text(message)?,
                now,
            ],
        )
        .map(drop)
}
