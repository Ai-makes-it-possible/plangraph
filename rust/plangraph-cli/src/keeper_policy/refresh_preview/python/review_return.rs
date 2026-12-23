//! `review_return`: put an item that nobody reviews back to open, with the reason in its note.
//!
//! The Store has no verb that leaves `in_review` without a verdict or a recorded decision. The
//! request names the submission it saw, so an answer to an older snapshot releases nothing.

use super::{
    batch::{invoke, method},
    delivery::refused,
    part_note::{append_note, transaction},
    part_reconcile::AUDITED,
    MethodDef, Object, Python, Raw, Result,
};
use crate::keeper_policy::evidence_head;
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

/// What the caller saw when it decided that nobody reviews the item.
struct Seen<'a> {
    key: &'a str,
    epoch: i64,
    updated_at: &'a str,
    head: Option<&'a str>,
}

/// Arguments: store, principal, body, need.
unsafe extern "C" fn endpoint(data: Raw, arguments: Raw) -> Raw {
    invoke(data, arguments, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        let (Some(key), Some(epoch), Some(updated_at), true, Some(reason)) = (
            body["key"].as_str(),
            body["epoch"].as_i64(),
            body["updated_at"].as_str(),
            body["head"].is_null() || body["head"].is_string(),
            body["reason"].as_str().filter(|reason| {
                !reason.trim().is_empty()
                    && reason.len() <= REASON_MAX
                    && !reason.chars().any(char::is_control)
            }),
        ) else {
            return refused(
                py,
                "validation",
                "key, epoch, updated_at, head and a one-line reason are needed",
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
        let Some(found) = store
            .attr("_get_or_refuse")?
            .call_preserving_error(&[&py.text(key)?], || Ok(()))?
        else {
            return Ok(None);
        };
        let item: Value = found.decode_json()?;
        // The floor that an ordinary release records, read before the transaction as there.
        let Some(base) = store.attr("_ref_head")?.call_preserving_error(
            &[&py.text(item["project"].as_str().unwrap_or_default())?],
            || Ok(()),
        )?
        else {
            return Ok(None);
        };
        let git = store.method("_adapter", &[&py.text("git")?])?;
        let bases = py
            .module("plangraph.keeper.evidence_floor")?
            .method("record_bases", &[&found, &git])?;
        let mut payload = json!({ "reason": reason });
        let base: Value = base.decode_json()?;
        if !base.is_null() {
            payload["base"] = base;
        }
        let bases: Value = bases.decode_json()?;
        if bases.as_object().is_some_and(|map| !map.is_empty()) {
            payload["bases"] = bases;
        }
        let seen = Seen {
            key,
            epoch,
            updated_at,
            head: body["head"].as_str(),
        };
        if transaction(py, &store, || {
            give_back(py, &store, &principal, &seen, &payload)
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
    seen: &Seen<'_>,
    payload: &Value,
) -> Result<Option<()>> {
    let conflict =
        |message: &str| refused(py, "conflict", message).map(|refusal| refusal.map(|_| ()));
    let key = py.text(seen.key)?;
    let Some(found) = store
        .attr("_get_or_refuse")?
        .call_preserving_error(&[&key], || Ok(()))?
    else {
        return Ok(None);
    };
    let item: Value = found.decode_json()?;
    let evidence: Value = store.method("_evidence", &[&key])?.decode_json()?;
    // New evidence attaches a head without touching the item row, so compare both.
    if item["state"] != "in_review"
        || item["epoch"].as_i64() != Some(seen.epoch)
        || item["updated_at"] != seen.updated_at
        || evidence_head(&evidence, &item["epoch"]) != seen.head
    {
        return conflict("the item moved on since this review check");
    }
    // A passed or decided item is locked, so a late return cannot undo a verdict.
    if store
        .attr("_assert_unlocked")?
        .call_preserving_error(&[&found], || Ok(()))?
        .is_none()
    {
        return Ok(None);
    }
    let verdicts: Value = store.method("_round_verdicts", &[&found])?.decode_json()?;
    if verdicts.as_array().is_some_and(|passed| !passed.is_empty()) {
        return conflict("a reviewer has already judged this round");
    }
    let now = store.method("now", &[])?;
    let reason = payload["reason"].as_str().unwrap_or_default();
    let lines = [format!("Back to open (epoch {}): {reason}", seen.epoch)];
    if append_note(py, store, principal, &item, &lines, &now)?.is_none() {
        return Ok(None);
    }
    let payload = py.json(payload)?;
    if store
        .attr("_release_claim")?
        .call_preserving_error(&[principal, &found, &payload, &now], || Ok(()))?
        .is_none()
    {
        return Ok(None);
    }
    let epoch = py.json(&json!(seen.epoch))?;
    let none = py.module("builtins")?.attr("None")?;
    Ok(store
        .attr("_record_claim_train")?
        .call_preserving_error(&[&key, &epoch, &none], || Ok(()))?
        .map(|_| ()))
}

/// Stands in for `Store._run`: call the verb's callback, keeping its refusal.
#[cfg(test)]
unsafe extern "C" fn run_for_test(data: Raw, arguments: Raw) -> Raw {
    invoke(data, arguments, |py, _, args| {
        let none = py.module("builtins")?.attr("None")?;
        args.tuple_at(3)?.call_preserving_error(&[&none], || Ok(()))
    })
}

/// Drive the verb that the daemon registered over a mocked Store: the refusals write nothing.
#[cfg(test)]
pub(in super::super) fn exercise_return_verb(py: &Python) {
    static RUN: MethodDef = method(c"run_for_test", run_for_test);
    let mock = py.module("unittest.mock").unwrap().attr("Mock").unwrap();
    fn returns<'py>(mock: &Object<'py>, value: &Object<'py>) -> Object<'py> {
        mock.call(&[], &[("return_value", value)]).unwrap()
    }
    let builtins = py.module("builtins").unwrap();
    let none = builtins.attr("None").unwrap();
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
    let run = py.scoped_callable(&RUN, &none).unwrap();
    let context = py
        .module("contextlib")
        .unwrap()
        .attr("nullcontext")
        .unwrap();
    let head = "a".repeat(40);
    let item = py
        .json(&json!({"key":"demo:R","epoch":2,"state":"in_review","note":"","updated_at":"T1"}))
        .unwrap();
    let evidence = py
        .json(&json!([{"epoch":2,"kind":"commit+ci","ref":{"commit":head}}]))
        .unwrap();
    let new = || mock.call(&[], &[]).unwrap();
    let (append, release, train) = (new(), new(), new());
    let verdicts = returns(&mock, &py.json(&json!([{"reviewer":"r"}])).unwrap());
    for (name, value) in [
        ("_run", run),
        ("_write", context),
        ("_get_or_refuse", returns(&mock, &item)),
        ("_evidence", returns(&mock, &evidence)),
        ("_ref_head", returns(&mock, &py.text("floor").unwrap())),
        ("_adapter", new()),
        ("_assert_unlocked", new()),
        ("now", new()),
        ("conn", new()),
        ("_race_guard", new()),
        ("_iso", returns(&mock, &py.text("now").unwrap())),
    ] {
        store.set(name, &value).unwrap();
    }
    store.set("_round_verdicts", &verdicts).unwrap();
    store.set("_append", &append).unwrap();
    store.set("_release_claim", &release).unwrap();
    store.set("_record_claim_train", &train).unwrap();
    let verb = py
        .module("plangraph.keeper.api_routes")
        .unwrap()
        .attr("ROLE_CHECKED_VERBS")
        .unwrap()
        .method("__getitem__", &[&py.text(VERB).unwrap()])
        .unwrap();
    let good =
        json!({"key":"demo:R","epoch":2,"updated_at":"T1","head":head,"reason":"no review ran"});
    let call = |role: &str, field: &str, value: Value| {
        let principal = new();
        principal.set("role", &py.text(role).unwrap()).unwrap();
        let mut body = good.clone();
        body[field] = value;
        let body = py.json(&body).unwrap();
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
    let argument = |mock: &Object<'_>, at: isize| {
        mock.attr("call_args")
            .unwrap()
            .attr("args")
            .unwrap()
            .tuple_at(at)
            .unwrap()
            .decode_json::<Value>()
            .unwrap()
    };
    for (role, field, value, refusal) in [
        ("worker", "epoch", json!(2), "may not"),
        (
            "router",
            "reason",
            json!(
                "two
lines"
            ),
            "one-line reason",
        ),
        ("router", "updated_at", json!(null), "one-line reason"),
        ("router", "epoch", json!(1), "moved on"),
        ("router", "updated_at", json!("T0"), "moved on"),
        ("router", "head", json!(null), "moved on"),
        ("router", "head", json!("c".repeat(40)), "moved on"),
        ("router", "epoch", json!(2), "already judged"),
    ] {
        let found = call(role, field, value).unwrap();
        assert!(found.contains(refusal), "{found}");
    }
    assert_eq!((count(&append), count(&release)), (0, 0));
    verdicts
        .set("return_value", &py.json(&json!([])).unwrap())
        .unwrap();
    assert_eq!(call("router", "epoch", json!(2)), None);
    assert_eq!((count(&release), count(&train)), (1, 1));
    assert_eq!(
        argument(&release, 2),
        json!({"reason":"no review ran","base":"floor"})
    );
    assert_eq!(
        argument(&append, 3)["note"],
        "Back to open (epoch 2): no review ran"
    );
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
            .method("_item", &[&key])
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
    let shown = state();
    let body = py
        .json(
            &json!({"key":"demo:RETURN","epoch":claimed["epoch"],"updated_at":shown["updated_at"],
            "head":null,"reason":"no review ran"}),
        )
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
    let line = format!("\nBack to open (epoch {}): no review ran", claimed["epoch"]);
    assert!(note.ends_with(&line), "{note}");
    assert!(call(&router).unwrap().contains("moved on"));
    world.method("close", &[]).unwrap();
}
