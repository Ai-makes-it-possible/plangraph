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
    spawner_batch::install(py, store)?;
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

/// Find the current work window without counting time before a review return or epoch change.
fn episode(py: &Python, store: &Object<'_>, claim: &Claim) -> Result<Option<Episode>> {
    let key = py.text(&claim.key)?;
    let cursor = query(
        py,
        store,
        "SELECT seq,ts,type,payload FROM events WHERE key=? AND
        seq >= (SELECT MAX(seq) FROM events WHERE key=?
                AND type IN ('claimed','item_reopened','legacy_state_set'))
        AND type IN ('claimed','item_reopened','legacy_state_set','item_defined',
                     'changes_requested','review_withdrawn') ORDER BY seq DESC",
        &[&key, &key],
    )?;
    let mut reset = None;
    loop {
        let row = cursor.method("fetchone", &[])?;
        if !row.truth()? {
            return Ok(None);
        }
        let cell = |i| row.method("__getitem__", &[&py.int(i)?]);
        let kind = py.decode(&cell(2)?)?;
        let payload: Value = serde_json::from_str(&py.decode(&cell(3)?)?)
            .map_err(|_| "invalid Keeper claim event")?;
        let seq = cell(0)?.decode_json()?;
        let stamp = py.decode(&cell(1)?)?;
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

mod spawner_batch {
    //! Admit the spawner login at the two batch lease verbs using Keeper's regular transaction.
    use super::super::{
        batch::keywords, delivery::refused, MethodDef, Object, Python, Raw, Result,
    };
    use super::{invoke, method};
    use std::{cell::Cell, ptr};

    static BATCH: MethodDef = method(c"native_spawner_batch", batch);
    static ROLE: MethodDef = method(c"native_spawner_batch_role", role);
    static PREPARE: MethodDef = method(c"native_spawner_batch_project", prepare);
    static CLAIM_GUARD: MethodDef = keywords(c"native_spawner_batch_claim_guard", claim_guard);
    static HOLDER: MethodDef = method(c"native_spawner_batch_holder", holder);

    thread_local! {
        static BATCH_PRINCIPAL: Cell<(Raw, bool)> = const { Cell::new((ptr::null_mut(), false)) };
    }

    pub(super) fn install(py: &Python, store: &Object<'_>) -> Result<()> {
        for (name, callback) in [
            ("_claim_batch", &BATCH),
            ("_heartbeat_batch", &BATCH),
            ("_prepare_claim", &PREPARE),
            ("_claim_guard", &CLAIM_GUARD),
            ("_actor_or_delegate", &HOLDER),
        ] {
            py.bind_method(store, name, callback)?;
        }
        let gate = py.scoped_callable(&ROLE, &store.attr("_require_role")?)?;
        let staticmethod = py.module("builtins")?.method("staticmethod", &[&gate])?;
        store.set("_require_role", &staticmethod)
    }

    unsafe extern "C" fn batch(original: Raw, args: Raw) -> Raw {
        invoke(original, args, |py, original, args| {
            let principal = args.tuple_at(1)?;
            if py.decode(&principal.attr("role")?)? != "spawner" {
                return original.forward_keywords(&args, ptr::null_mut());
            }
            let previous = BATCH_PRINCIPAL.replace((principal.value, true));
            original.forward_preserving_error(&args, || {
                BATCH_PRINCIPAL.set(previous);
                Ok(())
            })
        })
    }

    /// Extend the one role check at the beginning of this batch call.
    unsafe extern "C" fn role(original: Raw, args: Raw) -> Raw {
        invoke(original, args, |py, original, args| {
            let (principal, unchecked) = BATCH_PRINCIPAL.get();
            if unchecked
                && args.tuple_at(0)?.value == principal
                && py.decode(&args.tuple_at(1)?)? == "l1"
                && py.decode(&args.tuple_at(2)?)? == "worker"
            {
                BATCH_PRINCIPAL.set((principal, false));
                let none = py.module("builtins")?.attr("None")?;
                return Ok(Some(none));
            }
            original.forward_keywords(&args, ptr::null_mut())
        })
    }

    unsafe extern "C" fn prepare(original: Raw, args: Raw) -> Raw {
        invoke(original, args, |py, original, args| {
            let principal = args.tuple_at(1)?;
            if principal.value == BATCH_PRINCIPAL.get().0 {
                let key = py.decode(&args.tuple_at(2)?)?;
                let Some((project, _)) = key.split_once(':') else {
                    return refused(py, "validation", "batch claim requires a project key");
                };
                let store = args.tuple_at(0)?;
                if store
                    .attr("_require_project")?
                    .call_preserving_error(&[&principal, &py.text(project)?], || Ok(()))?
                    .is_none()
                {
                    return Ok(None);
                }
            }
            original.forward_keywords(&args, ptr::null_mut())
        })
    }

    /// Keep the ordinary claim staleness policy for the spawner's batch preflight.
    unsafe extern "C" fn claim_guard(original: Raw, args: Raw, kwargs: Raw) -> Raw {
        invoke(original, args, |py, original, args| {
            if BATCH_PRINCIPAL.get().0.is_null() || kwargs.is_null() {
                return original.forward_keywords(&args, kwargs);
            }
            unsafe { (py.0.incref)(kwargs) };
            let kwargs = Object {
                python: py,
                value: kwargs,
            };
            let scoped = kwargs.method("copy", &[])?;
            scoped.method(
                "__setitem__",
                &[&py.text("stale_checks")?, &py.json(&true)?],
            )?;
            original.forward_keywords(&args, scoped.value)
        })
    }

    /// A spawner can renew only claims it holds itself. The original verb checks the exact epoch.
    unsafe extern "C" fn holder(original: Raw, args: Raw) -> Raw {
        invoke(original, args, |py, original, args| {
            let principal = args.tuple_at(1)?;
            if principal.value == BATCH_PRINCIPAL.get().0 {
                let claimed_by = args
                    .tuple_at(2)?
                    .method("__getitem__", &[&py.text("claimed_by")?])?;
                if claimed_by.decode_json::<Option<String>>()?.as_deref()
                    != Some(py.decode(&principal.attr("name")?)?.as_str())
                {
                    return refused(
                        py,
                        "forbidden",
                        "only the claimant may renew a spawner batch",
                    );
                }
            }
            original.forward_keywords(&args, ptr::null_mut())
        })
    }
}
