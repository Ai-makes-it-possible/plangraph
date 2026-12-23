//! `POST /v1/spec_gate`: the writer starts that do not claim, the claim for spec work and the
//! report of the records.
use super::super::super::{Object, Python, Raw, Result};
use super::{super::super::batch::invoke, judge, keeper, record, Start, FOR_SPEC};
use crate::keeper_policy::spec_gate;
use serde_json::{json, Value};

/// Past this many seconds of judging the Keeper answers `unknown`: the caller waits 10. A record
/// says that a start was asked about and judged, not that it happened.
const ANSWER_AFTER_S: f64 = 8.0;

/// `POST /v1/spec_gate` as `(store, principal, body, need)`: `keys` and `path` ask for a writer
/// start, `claim_for_spec` claims to write a spec, `report_hours` counts the records.
pub(super) unsafe extern "C" fn route(settings: Raw, args: Raw) -> Raw {
    invoke(settings, args, |py, settings, args| {
        let (store, principal) = (args.tuple_at(0)?, args.tuple_at(1)?);
        let request: Value = args.tuple_at(2)?.decode_json()?;
        // The roles the transport lets through to a claim or a start; the claim narrows them more.
        let mut roles = vec![principal.owned()];
        for role in ["l1", "worker", "spawner", "router"] {
            roles.push(py.text(role)?);
        }
        let roles: Vec<&Object<'_>> = roles.iter().collect();
        if keeper(&store, "_require_role", &roles)?.is_none() {
            return Ok(None);
        }
        if let Some(key) = request["claim_for_spec"].as_str() {
            let Some(key) = keeper(&store, "resolve_key", &[&py.text(key)?])? else {
                return Ok(None);
            };
            let claim = store.attr("claim")?;
            FOR_SPEC.set(true);
            let reply = claim.call_preserving_error(&[&principal, &key], || Ok(()));
            FOR_SPEC.set(false);
            return reply;
        }
        let router = py.decode(&principal.attr("role")?)? == "router";
        if let Some(hours) = request["report_hours"].as_u64() {
            let visible: Vec<String> = principal.attr("projects")?.decode_json()?;
            let Some(mut rows) = records(py, &store, hours)? else {
                return Ok(None);
            };
            rows.retain(|(key, _)| {
                router
                    || key
                        .split_once(':')
                        .is_some_and(|(project, _)| visible.iter().any(|seen| seen == project))
            });
            return py.json(&spec_gate::report(&rows)).map(Some);
        }
        let asked: Vec<String> = serde_json::from_value(request["keys"].clone())
            .map_err(|_| "spec_gate needs keys, claim_for_spec or report_hours")?;
        let path = request["path"].as_str().unwrap_or("unnamed");
        let mut keys = Vec::new();
        for key in asked {
            let Some(key) = keeper(&store, "resolve_key", &[&py.text(&key)?])? else {
                return Ok(None);
            };
            let key = py.decode(&key)?;
            if !router {
                let project = key.split_once(':').map_or("", |(project, _)| project);
                let own = [&principal, &py.text(project)?];
                if keeper(&store, "_require_project", &own)?.is_none() {
                    return Ok(None);
                }
            }
            keys.push(key);
        }
        // Best effort: the time is looked at between the steps, and past it nothing is recorded.
        let timing = py.module("plangraph.keeper.timing")?;
        let clock = || -> Result<f64> { timing.method("clock", &[])?.decode_json() };
        let asked_at = clock()?;
        let Some(starts) = judge_all(py, &store, &keys, &settings, path)? else {
            return Ok(None);
        };
        if clock()? - asked_at >= ANSWER_AFTER_S {
            let late = |key: &String| format!("unknown: {key}: the Keeper's deadline passed");
            let notices: Vec<_> = keys.iter().map(late).collect();
            return py
                .json(&json!({"refused": null, "notices": notices}))
                .map(Some);
        }
        if record(py, &store, &principal, &starts)?.is_none() {
            return Ok(None);
        }
        let (refusals, notices): (Vec<_>, Vec<_>) =
            starts.iter().partition(|(_, start)| start.refuse);
        let line =
            |(key, start): &&(String, Start)| format!("{}: {key}: {}", start.word, start.detail);
        let refused = refusals.iter().map(line).collect::<Vec<_>>().join("; ");
        py.json(&json!({
            "refused": (!refused.is_empty()).then_some(refused),
            "notices": notices.iter().map(line).collect::<Vec<_>>(),
        }))
        .map(Some)
    })
}

/// The starts of `keys` that have no proven packet.
fn judge_all<'py>(
    py: &'py Python,
    store: &Object<'py>,
    keys: &[String],
    settings: &Object<'py>,
    path: &str,
) -> Result<Option<Vec<(String, Start)>>> {
    let mut starts = Vec::new();
    for key in keys {
        let Some(judged) = judge(py, store, key, settings, path)? else {
            return Ok(None);
        };
        starts.extend(judged.map(|start| (key.clone(), start)));
    }
    Ok(Some(starts))
}

/// The `(key, word)` of every record of the last `hours`.
fn records<'py>(
    py: &'py Python,
    store: &Object<'py>,
    hours: u64,
) -> Result<Option<Vec<(String, String)>>> {
    let now: f64 = store.method("now", &[])?.decode_json()?;
    let since = now - hours.min(24 * 366) as f64 * 3600.0;
    let since = store.method("_iso", &[&py.json(&since)?])?;
    let sql = "SELECT key || ' ' || code FROM audit_log \
               WHERE action='spec_gate' AND ts>=? ORDER BY id";
    let conn = store.attr("conn")?;
    let query = [&py.text(sql)?, &py.arguments(&[&since])?];
    let Some(cursor) = keeper(&conn, "execute", &query)? else {
        return Ok(None);
    };
    let Some(rows) = keeper(&cursor, "fetchall", &[])? else {
        return Ok(None);
    };
    let first = py
        .module("operator")?
        .method("itemgetter", &[&py.int(0)?])?;
    let builtins = py.module("builtins")?;
    let texts = builtins.method("map", &[&first, &rows])?;
    let texts: Vec<String> = builtins.method("list", &[&texts])?.decode_json()?;
    Ok(Some(
        texts
            .iter()
            .filter_map(|text| text.rsplit_once(' '))
            .map(|(key, word)| (key.to_owned(), word.to_owned()))
            .collect(),
    ))
}
