//! `lift`: take the owner's mark off the items of a list that he answered on his own page.
//!
//! The router writes the list of a question with `lift-list`, the owner service reads it with
//! `lift_list` and stores its hash with the answer through `lift-answer`, and
//! `lift --answer SEQ` takes exactly those items. The verbs exist only with `lift.owner_login` in the Keeper configuration.
//! Reference: `docs/keeper/lift.md`.
mod apply;
mod list;
#[cfg(test)]
pub(super) mod tests;

use super::{
    batch::{invoke, method},
    delivery::refused,
    part_reconcile::AUDITED,
    MethodDef, Object, Python, Raw, Result,
};
use serde_json::{json, Value};

const READ: &str = "lift_list";
const WRITE: &str = "lift-list";
const LIFT: &str = "lift";
const ANSWER: &str = "lift-answer";
static WRITE_ENDPOINT: MethodDef = method(c"lift_list_write", write_endpoint);
static LIFT_ENDPOINT: MethodDef = method(c"lift", lift_endpoint);
static ANSWER_ENDPOINT: MethodDef = method(c"lift_answer", answer_endpoint);
static READ_ROUTE: MethodDef = method(c"lift_list_route", read_route);
static READ_AUDITED: MethodDef = method(c"lift_list", read_audited);

/// Register the four verbs, when the configuration names the login of the owner.
pub(super) fn install(py: &Python, config: &Value) -> Result<()> {
    let Some(owner) = config["lift"]["owner_login"]
        .as_str()
        .filter(|login| !login.is_empty())
    else {
        if !config["lift"].is_null() {
            eprintln!("keeper: lift.owner_login is not usable; the lift verbs are not served");
        }
        return Ok(());
    };
    let inbox = py.module("plangraph.inbox.routes")?;
    let reads = inbox.attr("READ_VERBS")?;
    let name = py.text(READ)?;
    if reads.method("__contains__", &[&name])?.truth()? {
        return Ok(());
    }
    let module = py.module("plangraph.keeper.api_routes")?;
    let checked = module.attr("ROLE_CHECKED_VERBS")?;
    let none = py.module("builtins")?.attr("None")?;
    let login = py.text(owner)?;
    for (verb, endpoint, data) in [
        (WRITE, &WRITE_ENDPOINT, &none),
        (LIFT, &LIFT_ENDPOINT, &login),
        (ANSWER, &ANSWER_ENDPOINT, &none),
    ] {
        let key = py.text(verb)?;
        let handler = py.scoped_callable(endpoint, data)?;
        let payload = py.arguments(&[&key, &handler])?;
        checked.method(
            "__setitem__",
            &[&key, &py.scoped_callable(&AUDITED, &payload)?],
        )?;
        module.attr("WRITE_VERBS")?.method("add", &[&key])?;
    }
    // The read takes a query, so it goes through the route table that hands one over.
    module.attr("READ_VERBS")?.method("add", &[&name])?;
    reads.method("add", &[&name])?;
    let route = py.scoped_callable(&READ_ROUTE, &inbox.attr("read")?)?;
    inbox.set("read", &route)?;
    let policy = py.module("plangraph.keeper.worker_policy")?;
    let added = py.module("builtins")?.method("set", &[])?;
    added.method("add", &[&name])?;
    for scope in ["VERBS", "ACTIONS"] {
        let wider = policy.attr(scope)?.method("union", &[&added])?;
        policy.set(scope, &wider)?;
    }
    Ok(())
}

/// Arguments: store, principal, name, query. Every other name keeps the original route.
unsafe extern "C" fn read_route(original: Raw, arguments: Raw) -> Raw {
    invoke(original, arguments, |py, original, args| {
        if py.decode(&args.tuple_at(2)?)? != READ {
            return original.forward_preserving_error(&args, || Ok(()));
        }
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let query: Value = args.tuple_at(3)?.decode_json()?;
        let question = py.json(&query["key"][0])?;
        let data = py.arguments(&[&store, &principal, &question])?;
        let callback = py.scoped_callable(&READ_AUDITED, &data)?;
        // No key here: the Store would check it before it is resolved, and name its project.
        let none = py.module("builtins")?.attr("None")?;
        store
            .attr("_run")?
            .call_preserving_error(&[&principal, &py.text(READ)?, &none, &callback], || Ok(()))
    })
}

/// The Store's clocked callback of the read.
unsafe extern "C" fn read_audited(data: Raw, arguments: Raw) -> Raw {
    invoke(data, arguments, |py, data, _| {
        let question: Value = data.tuple_at(2)?.decode_json()?;
        list::read(
            py,
            &data.tuple_at(0)?,
            &data.tuple_at(1)?,
            question.as_str(),
        )
    })
}

/// Arguments: store, principal, body, need.
unsafe extern "C" fn write_endpoint(data: Raw, arguments: Raw) -> Raw {
    invoke(data, arguments, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        if !router(py, &store, &principal)? {
            return Ok(None);
        }
        let (Some(question), Some(keys)) = (body["key"].as_str(), names(&body["keys"])) else {
            return refused(
                py,
                "validation",
                "a question key and a list of keys are needed",
            );
        };
        let option = body["option"].as_str();
        transaction(py, &store, || {
            list::write(py, &store, &principal, question, option, &keys)
        })
    })
}

/// Arguments: store, principal, body, need.
unsafe extern "C" fn lift_endpoint(owner: Raw, arguments: Raw) -> Raw {
    invoke(owner, arguments, |py, owner, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        if !router(py, &store, &principal)? {
            return Ok(None);
        }
        let (Some(answer), Some(named)) = (body["answer"].as_i64(), names(&body["keys"])) else {
            return refused(
                py,
                "validation",
                "the number of an answer and keys are needed",
            );
        };
        let owner = py.decode(&owner)?;
        transaction(py, &store, || {
            apply::lift(py, &store, &principal, &owner, answer, &named)
        })
    })
}

/// Arguments: store, principal, body, need. Who may post is `post_message`'s rule.
unsafe extern "C" fn answer_endpoint(data: Raw, arguments: Raw) -> Raw {
    invoke(data, arguments, |py, _, args| {
        let store = args.tuple_at(0)?;
        let principal = args.tuple_at(1)?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        let message = &body["message"];
        let only_message_fields = message.as_object().is_some_and(|fields| {
            let known = ["from", "to", "trace_id", "key", "body", "msg_id"];
            fields.keys().all(|name| known.contains(&name.as_str()))
        });
        let (true, Some(key), Some(shown)) = (
            only_message_fields,
            message["key"].as_str(),
            message["body"]["lift_sha256"].as_str(),
        ) else {
            return refused(
                py,
                "validation",
                "an answer with a key and a list hash is needed",
            );
        };
        transaction(py, &store, || {
            list::answer(py, &store, &principal, message, key, shown)
        })
    })
}

/// Only the router writes a list or lifts; `false` leaves the Store's refusal set.
fn router(py: &Python, store: &Object<'_>, principal: &Object<'_>) -> Result<bool> {
    let role = py.text("router")?;
    Ok(store
        .attr("_require_role")?
        .call_preserving_error(&[principal, &role], || Ok(()))?
        .is_some())
}

fn names(value: &Value) -> Option<Vec<String>> {
    value
        .as_array()?
        .iter()
        .map(|name| name.as_str().map(str::to_owned))
        .collect()
}

/// Run `work` in one Store write transaction and give back its reply.
fn transaction<'py>(
    py: &'py Python,
    store: &Object<'py>,
    work: impl FnOnce() -> Result<Option<Value>>,
) -> Result<Option<Object<'py>>> {
    let mut reply = Value::Null;
    let done = super::review_return::transaction(py, store, || match work() {
        Ok(value) => Ok(value.map(|value| reply = value)),
        // A pending Python exception is a refusal or a lost connection: roll back with it.
        Err(_) if py.pending() => Ok(None),
        Err(error) => Err(error),
    })?;
    match done {
        Some(()) => py.json(&reply).map(Some),
        None => Ok(None),
    }
}

/// The rows of one query as values, in the order of `columns`.
fn select<'py>(
    py: &'py Python,
    store: &Object<'py>,
    sql: &str,
    parameters: Value,
    columns: &[&str],
) -> Result<Vec<Vec<Value>>> {
    let parameters = py.json(&parameters)?;
    let rows = store
        .attr("conn")?
        .raising("execute", &[&py.text(sql)?, &parameters])?
        .raising("fetchall", &[])?;
    let count: usize = rows.method("__len__", &[])?.decode_json()?;
    (0..count)
        .map(|at| {
            let row = rows.method("__getitem__", &[&py.json(&json!(at))?])?;
            columns
                .iter()
                .map(|column| {
                    row.method("__getitem__", &[&py.text(column)?])?
                        .decode_json()
                })
                .collect()
        })
        .collect()
}

/// The live key of a key or an old name.
fn resolve<'py>(py: &'py Python, store: &Object<'py>, key: &str) -> Result<String> {
    py.decode(&store.raising("resolve_key", &[&py.text(key)?])?)
}

/// The item of a live key; `Null` for none.
fn item<'py>(py: &'py Python, store: &Object<'py>, key: &str) -> Result<Value> {
    store.raising("_item", &[&py.text(key)?])?.decode_json()
}

/// The item as `show` gives it, so that the digest of a question is the owner service's.
fn shown<'py>(py: &'py Python, store: &Object<'py>, key: &str) -> Result<Value> {
    store.raising("_show", &[&py.text(key)?])?.decode_json()
}
