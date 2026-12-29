//! The compact claim projection of an authenticated, committed Keeper Show request.
use super::super::{
    batch::{invoke, method},
    delivery::refused,
    deployment::query,
    snapshot_cache::keyword,
    spawner_claims::project_claim,
    MethodDef, Object, Python, Raw, Result,
};
use pg_worker_core::run::record::{valid_item_key, MAX_ITEM_KEYS};
use serde_json::{json, Value};

static CLAIM: MethodDef = method(c"native_claim_roster_row", claim);

pub(super) fn read<'py>(
    py: &'py Python,
    args: &Object<'py>,
    parameters: &Object<'py>,
    kwargs: Raw,
) -> Result<Option<Object<'py>>> {
    let Some(store) = keyword(py, kwargs, c"store") else {
        return refused(
            py,
            "conflict",
            "claim roster requires a committed Keeper view",
        );
    };
    let keys: Vec<String> = parameters
        .method("get", &[&py.text("key")?, &py.json(&json!([]))?])?
        .decode_json()?;
    if keys.is_empty() || keys.len() > MAX_ITEM_KEYS || keys.iter().any(|key| !valid_item_key(key))
    {
        return refused(
            py,
            "validation",
            "claim roster requires 1 to 50 qualified item keys",
        );
    }
    let principal = args.tuple_at(4)?;
    let verb = py.text("show")?;
    let mut rows = Vec::with_capacity(keys.len());
    for key in keys {
        let key = store.method("resolve_key", &[&py.text(&key)?])?;
        let read = py.scoped_callable(&CLAIM, &py.arguments(&[&store, &key])?)?;
        let Some(row) = store
            .attr("_run")?
            .call_preserving_error(&[&principal, &verb, &key, &read], || Ok(()))?
        else {
            return Ok(None);
        };
        rows.push(row.decode_json::<Value>()?);
    }
    py.json(&json!([{"claims":rows}, false])).map(Some)
}

unsafe extern "C" fn claim(context: Raw, args: Raw) -> Raw {
    invoke(context, args, |py, context, _| {
        let store = context.tuple_at(0)?;
        let key = context.tuple_at(1)?;
        let row = query(py, &store, "SELECT key,state,epoch,claimed_by,lease_until,project,track,delegate,priority FROM items WHERE key=?", &[&key])?.method("fetchone", &[])?;
        if !row.truth()? {
            return refused(py, "not_found", "no such item in the claim roster");
        }
        let row = py.module("builtins")?.method("dict", &[&row])?;
        let Some(row) = project_claim(py, &store, row)? else {
            return Ok(None);
        };
        for field in ["project", "track", "delegate", "priority"] {
            row.method("__delitem__", &[&py.text(field)?])?;
        }
        Ok(Some(row))
    })
}
