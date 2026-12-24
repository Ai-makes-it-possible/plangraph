//! `POST /v1/spec_gate`: the claim for spec work and the report of the records.
use super::super::super::{Object, Python, Raw, Result};
use super::{super::super::batch::invoke, keeper, refused, FOR_SPEC};
use crate::keeper_policy::spec_gate;
use serde_json::Value;

/// `POST /v1/spec_gate` as `(store, principal, body, need)`: `claim_for_spec` claims to write a
/// spec, `report_hours` counts the records.
pub(super) unsafe extern "C" fn route(settings: Raw, args: Raw) -> Raw {
    invoke(settings, args, |py, _, args| {
        let (store, principal) = (args.tuple_at(0)?, args.tuple_at(1)?);
        let request: Value = args.tuple_at(2)?.decode_json()?;
        // The roles the transport lets through to a claim or the report; the claim narrows them.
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
        let Some(hours) = request["report_hours"].as_u64() else {
            let why = "spec_gate takes claim_for_spec or report_hours";
            return refused(py, "validation", why);
        };
        let router = py.decode(&principal.attr("role")?)? == "router";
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
        py.json(&spec_gate::report(&rows)).map(Some)
    })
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
