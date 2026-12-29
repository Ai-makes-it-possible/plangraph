//! The authenticated Keeper card projection used by the feeder trial.
use super::super::{
    batch::{invoke, keywords},
    snapshot_cache::keyword,
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Value};

static READ: MethodDef = keywords(c"native_pick_card", read);

/// Offer an opt-in JSON card projection through the existing show dispatcher.
pub(super) fn install(py: &Python, api: &Object<'_>) -> Result<()> {
    py.bind_method(&api.attr("KeeperHandler")?, "_read", &READ)
}

/// Reuse the authenticated Store card reader and return only fields needed by the trial.
unsafe extern "C" fn read(original: Raw, args: Raw, kwargs: Raw) -> Raw {
    invoke(original, args, |py, original, args| {
        let handler = args.tuple_at(0)?;
        let query = args.tuple_at(3)?;
        let one = |name| handler.method("_one", &[&query, &py.text(name)?]);
        if py.decode(&args.tuple_at(1)?)? != "show" {
            return original.forward_keywords(&args, kwargs);
        }
        if one("claim_roster")?
            .decode_json::<Option<String>>()?
            .as_deref()
            == Some("1")
        {
            return super::claim_roster::read(py, &args, &query, kwargs);
        }
        if one("pick_card")?
            .decode_json::<Option<String>>()?
            .as_deref()
            != Some("1")
        {
            return original.forward_keywords(&args, kwargs);
        }
        let store = match keyword(py, kwargs, c"store") {
            Some(store) => store,
            None => handler.attr("server")?.attr("store")?,
        };
        let key = store.method("resolve_key", &[&one("key")?])?;
        let Some(card) = store
            .attr("get_card")?
            .call_preserving_error(&[&args.tuple_at(4)?, &key], || Ok(()))?
        else {
            return Ok(None);
        };
        let card: Value = card.decode_json()?;
        py.json(&json!([{"key":card["key"],"risk_tags":card["risk_tags"]}, false]))
            .map(Some)
    })
}
