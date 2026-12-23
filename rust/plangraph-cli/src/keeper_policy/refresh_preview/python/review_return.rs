//! `review_return`: put an item that nobody reviews back to open, with the reason in its note.
//!
//! The Store has no verb that leaves `in_review` without a verdict or a recorded decision.

use super::{
    batch::{invoke, method},
    delivery::refused,
    part_note::{append_note, transaction},
    part_reconcile::AUDITED,
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Value};

pub(crate) const VERB: &str = "review_return";
const REASON_MAX: usize = 300;
static ENDPOINT: MethodDef = method(c"review_return", endpoint);

/// Register the verb behind the HTTP authentication and the Store's audit.
pub(super) fn install(py: &Python) -> Result<()> {
    let module = py.module("plangraph.keeper.api_routes")?;
    let key = py.text(VERB)?;
    let handler = py.scoped_callable(&ENDPOINT, &key)?;
    let payload = py.arguments(&[&key, &handler])?;
    module.attr("ROLE_CHECKED_VERBS")?.method(
        "__setitem__",
        &[&key, &py.scoped_callable(&AUDITED, &payload)?],
    )?;
    module.attr("WRITE_VERBS")?.method("add", &[&key])?;
    Ok(())
}

/// Arguments: store, principal, body, need.
unsafe extern "C" fn endpoint(data: Raw, arguments: Raw) -> Raw {
    invoke(data, arguments, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        let (Some(key), Some(epoch), Some(reason)) = (
            body["key"].as_str(),
            body["epoch"].as_i64(),
            body["reason"].as_str().filter(|reason| {
                !reason.trim().is_empty()
                    && reason.len() <= REASON_MAX
                    && !reason.chars().any(char::is_control)
            }),
        ) else {
            return refused(
                py,
                "validation",
                "key, epoch and a one-line reason are needed",
            );
        };
        if store
            .attr("_require_role")?
            .call_preserving_error(
                &[&principal, &py.text("router")?, &py.text("system")?],
                || Ok(()),
            )?
            .is_none()
        {
            return Ok(None);
        }
        if transaction(py, &store, || {
            give_back(py, &store, &principal, key, epoch, reason)
        })?
        .is_none()
        {
            return Ok(None);
        }
        py.json(&json!({"key":key,"state":"open"})).map(Some)
    })
}

/// Inside the transaction: check the item once more, note the reason and release it.
fn give_back<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    key: &str,
    epoch: i64,
    reason: &str,
) -> Result<Option<()>> {
    let Some(found) = store
        .attr("_get_or_refuse")?
        .call_preserving_error(&[&py.text(key)?], || Ok(()))?
    else {
        return Ok(None);
    };
    let item: Value = found.decode_json()?;
    if item["state"] != "in_review" || item["epoch"].as_i64() != Some(epoch) {
        return refused(py, "conflict", "the item is no longer in this review")
            .map(|refusal| refusal.map(|_| ()));
    }
    // A passed or decided item is locked, so a late return cannot undo a verdict.
    if store
        .attr("_assert_unlocked")?
        .call_preserving_error(&[&found], || Ok(()))?
        .is_none()
    {
        return Ok(None);
    }
    let now = store.method("now", &[])?;
    let lines = [format!("Back to open: {reason}")];
    if append_note(py, store, principal, &item, &lines, &now)?.is_none() {
        return Ok(None);
    }
    let payload = py.json(&json!({"reason":reason}))?;
    Ok(store
        .attr("_release_claim")?
        .call_preserving_error(&[principal, &found, &payload, &now], || Ok(()))?
        .map(|_| ()))
}

/// Drive the registered verb over a mocked Store: the refusals write nothing.
#[cfg(test)]
pub(in super::super) fn exercise_return_verb(py: &Python) {
    install(py).unwrap();
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    fn returns<'py>(mock: &Object<'py>, value: &Object<'py>) -> Object<'py> {
        mock.call(&[], &[("return_value", value)]).unwrap()
    }
    let builtins = py.module("builtins").unwrap();
    let class = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap();
    let store = builtins
        .attr("object")
        .unwrap()
        .method("__new__", &[&class])
        .unwrap();
    let run = builtins
        .method(
            "eval",
            &[
                &py.text("lambda *a: a[-1](None)").unwrap(),
                &py.json(&json!({})).unwrap(),
            ],
        )
        .unwrap();
    let context = py
        .module("contextlib")
        .unwrap()
        .attr("nullcontext")
        .unwrap();
    let item = py
        .json(&json!({"key":"demo:R","epoch":2,"state":"in_review","note":""}))
        .unwrap();
    let new = || mock.call(&[], &[]).unwrap();
    let (append, release) = (new(), new());
    for (name, value) in [
        ("_run", run),
        ("_write", context),
        ("_get_or_refuse", returns(&mock, &item)),
        ("_assert_unlocked", new()),
        ("now", new()),
        ("conn", new()),
        ("_race_guard", new()),
        ("_iso", returns(&mock, &py.text("now").unwrap())),
    ] {
        store.set(name, &value).unwrap();
    }
    store.set("_append", &append).unwrap();
    store.set("_release_claim", &release).unwrap();
    let verb = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROLE_CHECKED_VERBS")
        .unwrap()
        .method("__getitem__", &[&py.text(VERB).unwrap()])
        .unwrap();
    let none = builtins.attr("None").unwrap();
    let call = |role: &str, epoch: i64, reason: &str| {
        let principal = new();
        principal.set("role", &py.text(role).unwrap()).unwrap();
        let body = py
            .json(&json!({"key":"demo:R","epoch":epoch,"reason":reason}))
            .unwrap();
        let done = verb
            .call_preserving_error(&[&store, &principal, &body, &none], || Ok(()))
            .unwrap()
            .is_some();
        (!done).then(|| py.exception_summary().unwrap())
    };
    let count = |mock: &Object<'_>| {
        mock.attr("call_count")
            .unwrap()
            .decode_json::<u64>()
            .unwrap()
    };
    for (role, epoch, reason, refusal) in [
        ("worker", 2, "no review ran", "may not"),
        ("router", 2, "two\nlines", "one-line reason"),
        ("router", 1, "no review ran", "no longer in this review"),
    ] {
        let found = call(role, epoch, reason).unwrap();
        assert!(found.contains(refusal), "{found}");
    }
    assert_eq!((count(&append), count(&release)), (0, 0));
    assert_eq!(call("router", 2, "no review ran"), None);
    assert_eq!(count(&release), 1);
    let noted = append
        .attr("call_args")
        .unwrap()
        .attr("args")
        .unwrap()
        .tuple_at(3)
        .unwrap()
        .decode_json::<Value>()
        .unwrap();
    assert_eq!(noted["note"], "Back to open: no review ran");
}

/// Drive the registered verb on a real Store with an item in review; needs the test database.
#[cfg(test)]
pub(super) fn exercise_review_return(py: &Python) {
    install(py).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let util = py.module("keeper_util").unwrap();
    let world = util
        .method("World", &[&py.text(dir.path().to_str().unwrap()).unwrap()])
        .unwrap();
    let store = world.attr("store").unwrap();
    let principal = |name: &str| world.method("p", &[&py.text(name).unwrap()]).unwrap();
    let (router, worker) = (principal("router"), principal("workerA"));
    let key = py.text("demo:RETURN").unwrap();
    let lanes = py.json(&json!([["RETURN", []]])).unwrap();
    util.method("seed", &[&world, &lanes]).unwrap();
    let claimed: Value = store
        .method("claim", &[&worker, &key])
        .unwrap()
        .decode_json()
        .unwrap();
    let reference = py.json(&json!({"id":"D-1"})).unwrap();
    store
        .method(
            "add_evidence_router",
            &[&router, &key, &py.text("decision").unwrap(), &reference],
        )
        .unwrap();
    let epoch = py.json(&claimed["epoch"]).unwrap();
    store.method("submit", &[&worker, &key, &epoch]).unwrap();
    let state = || {
        store
            .method("show", &[&principal("reader"), &key])
            .unwrap()
            .decode_json::<Value>()
            .unwrap()
    };
    assert_eq!(state()["state"], "in_review");

    let verb = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROLE_CHECKED_VERBS")
        .unwrap()
        .method("__getitem__", &[&py.text(VERB).unwrap()])
        .unwrap();
    let body = py
        .json(&json!({"key":"demo:RETURN","epoch":claimed["epoch"],"reason":"no review ran"}))
        .unwrap();
    let none = py.module("builtins").unwrap().attr("None").unwrap();
    let call = |principal: &Object<'_>| {
        let done = verb
            .call_preserving_error(&[&store, principal, &body, &none], || Ok(()))
            .unwrap()
            .is_some();
        (!done).then(|| py.exception_summary().unwrap())
    };
    assert!(call(&worker).unwrap().contains("may not"));
    assert_eq!(state()["state"], "in_review");
    assert_eq!(call(&router), None);
    let returned = state();
    assert_eq!(returned["state"], "open", "{returned}");
    let note = returned["note"].as_str().unwrap();
    assert!(note.ends_with("\nBack to open: no review ran"), "{note}");
    assert!(call(&router).unwrap().contains("no longer in this review"));
    world.method("close", &[]).unwrap();
}
