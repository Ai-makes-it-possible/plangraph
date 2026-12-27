//! Keep successful renewals and work distinct at the existing lease writer.
mod watchdog;

#[cfg(test)]
pub(super) use watchdog::evaluate;

use super::{
    batch::{invoke, method},
    deployment::query,
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::claim_activity::{seconds, Activity, Claim};
use serde_json::{json, Value};

static RENEW: MethodDef = method(c"native_claim_renewal", renew);
static TEXT: MethodDef = method(c"native_heartbeat_text", heartbeat_text);
const RENEWAL: &str = "claim_watchdog_renewal";
const COMMIT: &str = "claim_watchdog_commit";

enum Log<'a> {
    Renewal(Option<i64>),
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
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let item = args.tuple_at(2)?;
        if !super::spawner_claims::check(py, &store, &principal, &item)? {
            return Ok(None);
        }
        let Some(reply) = original.forward_preserving_error(&args, || Ok(()))? else {
            return Ok(None);
        };
        let mut claim: Claim = item.decode_json()?;
        let now = args.tuple_at(4)?;
        let iso: String = store.method("_iso", &[&now])?.decode_json()?;
        let mut value: Value = reply.decode_json()?;
        claim.lease_until = Some(
            value["lease_until"]
                .as_str()
                .ok_or("renewal has no lease deadline")?
                .to_owned(),
        );
        let started = episode(py, &store, &claim)?;
        audit(
            py,
            &store,
            &principal,
            &claim,
            Log::Renewal(started.as_ref().map(|e| e.seq)),
            &now,
        )?;
        if let Some(now) = seconds(&iso) {
            let facts = match started {
                Some(started) => activity_in(py, &store, &claim, started)?,
                None => None,
            };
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

struct Episode {
    seq: i64,
    stamp: String,
}

struct Event {
    seq: i64,
    stamp: String,
    kind: String,
    payload: Value,
}

enum Selection {
    WorkWindow,
    LatestClaim,
    ClaimHistory,
}

/// Open the shared ordered claim event reader on the caller's connection.
fn events<'py>(
    py: &'py Python,
    store: &Object<'py>,
    key: &str,
    selection: Selection,
) -> Result<Option<Object<'py>>> {
    let key = py.text(key)?;
    let (filter, params, limit) = match selection {
        Selection::WorkWindow => (
            "seq >= (SELECT MAX(seq) FROM events WHERE key=?
                     AND type IN ('claimed','item_reopened','legacy_state_set'))
             AND type IN ('claimed','item_reopened','legacy_state_set','item_defined',
                          'changes_requested','review_withdrawn')",
            py.arguments(&[&key, &key])?,
            "",
        ),
        Selection::LatestClaim => ("type='claimed'", py.arguments(&[&key])?, " LIMIT 1"),
        Selection::ClaimHistory => ("type='claimed'", py.arguments(&[&key])?, ""),
    };
    let sql = format!(
        "SELECT seq,ts,type,payload FROM events WHERE key=? AND {filter} ORDER BY seq DESC{limit}"
    );
    store
        .attr("conn")?
        .attr("execute")?
        .call_unprinted(&[&py.text(&sql)?, &params], &[])
}

/// Decode the next event, keeping a database exception distinct from an empty cursor.
fn next_event(py: &Python, cursor: &Object<'_>) -> Result<Option<Option<Event>>> {
    let Some(row) = cursor.attr("fetchone")?.call_unprinted(&[], &[])? else {
        return Ok(None);
    };
    if !row.truth()? {
        return Ok(Some(None));
    }
    let cell = |i| row.method("__getitem__", &[&py.int(i)?]);
    Ok(Some(Some(Event {
        seq: cell(0)?.decode_json()?,
        stamp: py.decode(&cell(1)?)?,
        kind: py.decode(&cell(2)?)?,
        payload: serde_json::from_str(&py.decode(&cell(3)?)?)
            .map_err(|_| "invalid Keeper claim event")?,
    })))
}

/// Find the run recorded at exactly the current epoch, independent of the work window.
pub(super) fn claim_event(
    py: &Python,
    store: &Object<'_>,
    claim: &Claim,
) -> Result<Option<Option<String>>> {
    // Claim epochs increase monotonically. A reopen or a definition can advance
    // the epoch without a new claim event.
    let Some(event) = latest_claim(py, store, &claim.key)? else {
        return Ok(None);
    };
    Ok(Some(
        event
            .filter(|event| {
                event.payload["epoch"] == claim.epoch
                    && event.payload["claimed_by"].as_str() == claim.claimed_by.as_deref()
            })
            .and_then(|event| event.payload["run_id"].as_str().map(str::to_owned)),
    ))
}

/// Check whether the holder received its role-limited lease through this login.
pub(super) fn spawner_claim_origin(
    py: &Python,
    store: &Object<'_>,
    key: &str,
    holder: &str,
) -> Result<Option<bool>> {
    Ok(latest_claim(py, store, key)?.map(|event| {
        event.is_some_and(|event| {
            event.payload["claimed_by"] == holder && event.payload["run_id"].is_string()
        })
    }))
}

/// Read the most recent actual acquisition, including one preceding a review reopen.
fn latest_claim(py: &Python, store: &Object<'_>, key: &str) -> Result<Option<Option<Event>>> {
    let Some(cursor) = events(py, store, key, Selection::LatestClaim)? else {
        return Ok(None);
    };
    next_event(py, &cursor)
}

/// Detect earlier claims by this run on this item inside the new claim transaction.
pub(super) fn previously_claimed(
    py: &Python,
    store: &Object<'_>,
    key: &str,
    run_id: &str,
) -> Result<Option<bool>> {
    let Some(cursor) = events(py, store, key, Selection::ClaimHistory)? else {
        return Ok(None);
    };
    loop {
        match next_event(py, &cursor)? {
            Some(Some(event)) if event.payload["run_id"] == run_id => return Ok(Some(true)),
            Some(Some(_)) => {}
            Some(None) => return Ok(Some(false)),
            None => return Ok(None),
        }
    }
}

/// Find the current work window without counting time before a review return or epoch change.
fn episode(py: &Python, store: &Object<'_>, claim: &Claim) -> Result<Option<Episode>> {
    let cursor =
        events(py, store, &claim.key, Selection::WorkWindow)?.ok_or("read Keeper claim window")?;
    let mut reset = None;
    loop {
        let Some(Event {
            seq,
            stamp,
            kind,
            payload,
        }) = next_event(py, &cursor)?.ok_or("read Keeper claim event")?
        else {
            return Ok(None);
        };
        match kind.as_str() {
            "claimed" | "item_reopened" | "legacy_state_set" => {
                if payload["claimed_by"].as_str() != claim.claimed_by.as_deref()
                    || (reset.is_none()
                        && kind == "legacy_state_set"
                        && payload["state"] != "claimed")
                {
                    return Ok(None);
                }
                return Ok(match reset {
                    Some(window) => Some(window),
                    None if payload["epoch"] == claim.epoch => Some(Episode { seq, stamp }),
                    None => None,
                });
            }
            "item_defined" if reset.is_none() && payload.get("new_epoch").is_some() => {
                if payload["new_epoch"] != claim.epoch {
                    return Ok(None);
                }
                reset = Some(Episode { seq, stamp });
            }
            "changes_requested" | "review_withdrawn" if reset.is_none() => {
                if payload["epoch"] != claim.epoch || payload["state"] == "open" {
                    return Ok(None);
                }
                reset = Some(Episode { seq, stamp });
            }
            _ => {}
        }
    }
}

/// Read qualifying work and renewal observations for the current work window.
fn activity(py: &Python, store: &Object<'_>, claim: &Claim) -> Result<Option<Activity>> {
    match episode(py, store, claim)? {
        Some(started) => activity_in(py, store, claim, started),
        None => Ok(None),
    }
}

/// Accept historical work from a writer run bound to this item and epoch.
fn activity_in(
    py: &Python,
    store: &Object<'_>,
    claim: &Claim,
    started: Episode,
) -> Result<Option<Activity>> {
    let Some(acquired) = seconds(&started.stamp) else {
        return Ok(None);
    };
    let key = py.text(&claim.key)?;
    let seq = py.json(&started.seq)?;
    let epoch_number = py.json(&claim.epoch)?;
    let holder = py.json(&claim.claimed_by)?;
    let delegate = py.json(&claim.delegate)?;
    let work = query(
        py,
        store,
        "SELECT MAX(e.ts), COALESCE(MAX(e.seq),0) FROM events e
        WHERE e.key=? AND e.seq>? AND
        ((e.type IN ('evidence_added','incident_appended','item_defined','submitted') AND
          (e.actor IN (?,?) OR (e.role='worker' AND EXISTS (
             SELECT 1 FROM run_tokens t WHERE t.key=e.key AND t.epoch=? AND t.role='writer'
               AND e.actor='run:' || t.run_id AND t.created_at<=e.ts))))
         OR (e.role='spawner' AND e.type='run_recorded'))",
        &[&key, &seq, &holder, &delegate, &epoch_number],
    )?
    .method("fetchone", &[])?;
    let event: Option<String> = work.method("__getitem__", &[&py.int(0)?])?.decode_json()?;
    let work_seq = work.method("__getitem__", &[&py.int(1)?])?.decode_json()?;
    let epoch = py.text(&claim.epoch.to_string())?;
    let stamp = py.text(&started.stamp)?;
    let seen_commit = scalar(
        py,
        store,
        "SELECT MAX(ts) FROM audit_log WHERE key=? AND action=? AND ok=1 AND code=? AND ts>=?",
        &[&key, &py.text(COMMIT)?, &epoch, &stamp],
    )?;
    let renewed = scalar(
        py,
        store,
        "SELECT MAX(ts) FROM audit_log WHERE key=? AND ok=1 AND
        ((action=? AND msg=? AND (code=? OR (code='' AND ts>?))) OR
         (action='heartbeat' AND ts>? AND actor IN (?,?)))",
        &[
            &key,
            &py.text(RENEWAL)?,
            &epoch,
            &py.text(&started.seq.to_string())?,
            &stamp,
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
        episode_seq: started.seq,
        work_seq,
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
    let episode;
    let (action, code, message) = match observation {
        Log::Renewal(seq) => {
            episode = seq.map(|seq| seq.to_string()).unwrap_or_default();
            (RENEWAL, episode.as_str(), epoch.as_str())
        }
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
