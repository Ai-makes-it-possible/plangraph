//! The production handler around a verb body the test supplies, for the endings no verb of the
//! table reaches.
use super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Raw,
};
use super::fixture::{interpreter, Keeper};
use serde_json::{json, Value};

static VERB: MethodDef = method(c"test_verb_body", verb);
static LOSE: MethodDef = method(c"test_lose_the_database", lose);

/// A verb that opens a transaction, commits it where the body says so (and opens another where
/// it says `again`), then reads with git, and rolls back on failure as `Store._write` does.
unsafe extern "C" fn verb(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, subprocess, args| {
        let conn = args
            .tuple_at(0)?
            .attr("server")?
            .attr("store")?
            .attr("conn")?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        let step = |sql: &str| conn.method("execute", &[&py.text(sql)?]);
        step("BEGIN IMMEDIATE")?;
        if body["commit"] == true {
            step("COMMIT")?;
            if body["again"] == true {
                step("BEGIN IMMEDIATE")?;
            }
        }
        let command = py.arguments(&[&py.json(&["git", "--version"])?])?;
        let run = subprocess.attr("run")?;
        let read = run.forward_keywords(&command, std::ptr::null_mut())?;
        let failed = match read {
            Some(_) => None,
            None => Some(py.raised()?),
        };
        if conn.attr("in_transaction")?.truth()? {
            let execute = conn.attr("execute")?;
            let rollback = py.text("ROLLBACK")?;
            if execute
                .call_preserving_error(&[&rollback], || Ok(()))?
                .is_none()
            {
                return Ok(None);
            }
        }
        match failed {
            Some(error) => {
                py.raise(&error)?;
                Ok(None)
            }
            None => py.json(&json!({"read": true})).map(Some),
        }
    })
}

/// End the database session at the first rollback, as a server restart would.
unsafe extern "C" fn lose(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, data, args| {
        let lost = data.tuple_at(1)?;
        if py.decode(&args.tuple_at(1)?)? == "rollback" && !lost.truth()? {
            lost.method("append", &[&args.tuple_at(1)?])?;
            let end = py.text("SELECT pg_terminate_backend(pg_backend_pid())")?;
            let execute = args.tuple_at(0)?.attr("_raw")?.attr("execute")?;
            if execute.call_preserving_error(&[&end], || Ok(()))?.is_none() {
                py.clear_exception();
            }
        }
        data.tuple_at(0)?
            .forward_keywords(&args, std::ptr::null_mut())
    })
}

/// Put `body` in the place of `owner.name`, as a method.
fn replace<'py>(
    keeper: &Keeper<'py>,
    owner: &Object<'py>,
    name: &str,
    body: &'static MethodDef,
    data: &Object<'py>,
) {
    let py = keeper.py;
    let native = py.scoped_callable(body, data).unwrap();
    let partial = py
        .module("functools")
        .unwrap()
        .method("partialmethod", &[&native])
        .unwrap();
    owner.set(name, &partial).unwrap();
}

fn replace_verb(keeper: &Keeper<'_>) {
    let py = keeper.py;
    let handler = py
        .module("plangraph.keeper.api")
        .unwrap()
        .attr("KeeperHandler")
        .unwrap();
    let subprocess = py.module("subprocess").unwrap();
    replace(keeper, &handler, "_write", &VERB, &subprocess);
}

fn lose_at_rollback(keeper: &Keeper<'_>) {
    let py = keeper.py;
    let owner = py
        .module("plangraph.keeper.db_pg")
        .unwrap()
        .attr("PgConnection")
        .unwrap();
    let once = py.module("builtins").unwrap().method("list", &[]).unwrap();
    let data = py
        .arguments(&[&owner.attr("_control").unwrap(), &once])
        .unwrap();
    replace(keeper, &owner, "_control", &LOSE, &data);
}

fn assert_unavailable(keeper: &Keeper<'_>, answer: (u16, Value)) {
    let unavailable = json!({"error": "unavailable", "msg": "keeper database unavailable"});
    assert_eq!(answer, (503, unavailable));
    keeper.wait_until_unlocked();
    let reason = keeper.server.attr("fatal_reason").unwrap();
    assert!(reason.truth().unwrap());
}

#[test]
fn a_read_after_a_commit_gives_the_lock_back_or_is_asked_to_retry() {
    let Some((py, shims)) =
        interpreter("handler::a_read_after_a_commit_gives_the_lock_back_or_is_asked_to_retry")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    replace_verb(&keeper);
    keeper.calls();
    keeper.under_lock();
    let done = keeper.post("system", "reap", &json!({"commit": true}));
    assert_eq!(done, (200, json!({"read": true})));
    assert_eq!(keeper.calls().len(), 1);
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    // A transaction opened after the commit cannot wait for a read without the lock.
    let busy = keeper.post("system", "reap", &json!({"commit": true, "again": true}));
    assert_eq!(
        busy,
        (
            409,
            json!({"error": "conflict", "msg": "keeper database is busy"})
        )
    );
    assert_eq!(keeper.calls(), Vec::<String>::new());
}

#[test]
fn a_database_lost_while_the_verb_unwinds_is_answered_503_and_stops_the_server() {
    let Some((py, shims)) = interpreter(
        "handler::a_database_lost_while_the_verb_unwinds_is_answered_503_and_stops_the_server",
    ) else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    lose_at_rollback(&keeper);
    let answer = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_unavailable(&keeper, answer);
}

#[test]
fn a_lost_database_starts_no_read_for_a_request_without_an_item() {
    let Some((py, shims)) =
        interpreter("handler::a_lost_database_starts_no_read_for_a_request_without_an_item")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    replace_verb(&keeper);
    lose_at_rollback(&keeper);
    keeper.calls();
    let answer = keeper.post("system", "reap", &json!({}));
    assert_unavailable(&keeper, answer);
    assert_eq!(keeper.calls(), Vec::<String>::new());
}
