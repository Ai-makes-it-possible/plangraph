//! The production handler around a verb body the test supplies, for the endings no verb of the
//! table reaches.
use super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Raw,
};
use super::super::record::keywords;
use super::super::READS;
use super::fixture::{interpreter, Keeper};
use serde_json::{json, Value};
use std::{fs, sync::atomic::Ordering};

static VERB: MethodDef = method(c"test_verb_body", verb);
static LOSE: MethodDef = method(c"test_lose_the_database", lose);
static BROKEN: MethodDef = keywords(c"test_broken_process", broken);
const ROW: &str = "INSERT INTO audit_log(ts,actor,role,action,key,ok,code,msg) \
                   VALUES('2026-01-01','t','system','probe','k',1,'','')";

/// A process that cannot start, after which the interpreter cannot import `builtins`: any
/// lookup made before the failure is saved would replace it.
unsafe extern "C" fn broken(data: Raw, args: Raw, _: Raw) -> Raw {
    invoke(data, args, |py, modules, _| {
        let kind = py.module("builtins")?.attr("OSError")?;
        let message = py.text("the process did not start")?;
        let none = py.module("builtins")?.attr("None")?;
        modules.method("__setitem__", &[&py.text("builtins")?, &none])?;
        unsafe { (py.0.set_exception)(kind.value, message.value) };
        Ok(None)
    })
}

/// A verb that writes one row in a transaction, then reads with git `reads` times. The body may
/// commit first (`commit`), open another transaction (`again`), fetch `fetch` outside the lock
/// before the row, or make the read fail (`fail`). It rolls back as `Store._write` does.
unsafe extern "C" fn verb(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, subprocess, args| {
        let conn = args
            .tuple_at(0)?
            .attr("server")?
            .attr("store")?
            .attr("conn")?;
        let body: Value = args.tuple_at(2)?.decode_json()?;
        let step = |sql: &str| conn.method("execute", &[&py.text(sql)?]);
        let read = |command: &[&str]| {
            let command = py.arguments(&[&py.json(&command)?])?;
            let run = subprocess.attr("run")?;
            run.forward_keywords(&command, std::ptr::null_mut())
        };
        if let Some(directory) = body["fetch"].as_str() {
            let timing = py.module("plangraph.keeper.timing")?;
            let manager = timing.method("outside_request_lock", &[])?;
            manager.method("__enter__", &[])?;
            let fetched = read(&["git", "-C", directory, "fetch", "-q", "origin"]);
            let none = py.module("builtins")?.attr("None")?;
            manager.method("__exit__", &[&none, &none, &none])?;
            fetched?.ok_or("the fixture fetch failed")?;
        }
        step("BEGIN IMMEDIATE")?;
        step(ROW)?;
        if body["commit"] == true {
            step("COMMIT")?;
            if body["again"] == true {
                step("BEGIN IMMEDIATE")?;
            }
        }
        let builtins = py.module("builtins")?;
        let modules = py.module("sys")?.attr("modules")?;
        if body["fail"] == true {
            let process = py.scoped_callable(&BROKEN, &modules)?;
            subprocess.set("Popen", &process)?;
        }
        let directory = body["fetch"].as_str().unwrap_or(".");
        let command = ["git", "-C", directory, "version"];
        let mut failed = None;
        for _ in 0..body["reads"].as_u64().unwrap_or(1) {
            if read(&command)?.is_none() {
                failed = Some(py.raised()?);
                break;
            }
        }
        modules.method("__setitem__", &[&py.text("builtins")?, &builtins])?;
        if conn.attr("in_transaction")?.truth()? {
            let sql = py.text(if failed.is_some() {
                "ROLLBACK"
            } else {
                "COMMIT"
            })?;
            let execute = conn.attr("execute")?;
            if execute.call_preserving_error(&[&sql], || Ok(()))?.is_none() {
                return Ok(None);
            }
        }
        match failed {
            Some(error) if body["fail"] == true => {
                let name = error.attr("__class__")?.attr("__name__")?;
                py.json(&json!({"failed": py.decode(&name)?})).map(Some)
            }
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

/// The event the server sets once it has been told to stop: after the reply is sent.
fn watch_fatal<'py>(keeper: &Keeper<'py>) -> Object<'py> {
    let threading = keeper.py.module("threading").unwrap();
    let stopped = threading.method("Event", &[]).unwrap();
    keeper
        .server
        .set("on_fatal", &stopped.attr("set").unwrap())
        .unwrap();
    stopped
}

fn assert_unavailable(keeper: &Keeper<'_>, stopped: &Object<'_>, answer: (u16, Value)) {
    let unavailable = json!({"error": "unavailable", "msg": "keeper database unavailable"});
    assert_eq!(answer, (503, unavailable));
    let wait = keeper.py.int(20).unwrap();
    assert!(stopped.method("wait", &[&wait]).unwrap().truth().unwrap());
    let reason = keeper.server.attr("fatal_reason").unwrap();
    assert!(reason.truth().unwrap());
}

/// The rows the verb body has left behind.
fn rows(keeper: &Keeper<'_>) -> u64 {
    let py = keeper.py;
    keeper.wait_until_unlocked();
    let query = py
        .text("SELECT COUNT(*) AS n FROM audit_log WHERE action='probe'")
        .unwrap();
    let count = keeper
        .store
        .attr("conn")
        .unwrap()
        .method("execute", &[&query])
        .unwrap()
        .method("fetchone", &[])
        .unwrap()
        .method("__getitem__", &[&py.text("n").unwrap()])
        .unwrap();
    count.decode_json().unwrap()
}

fn read() -> (u16, Value) {
    (200, json!({"read": true}))
}

fn busy() -> (u16, Value) {
    let busy = json!({"error": "conflict", "msg": "keeper database is busy"});
    (409, busy)
}

#[test]
fn a_request_defers_as_many_reads_as_the_limit_and_no_more() {
    let Some((py, shims)) =
        interpreter("handler::a_request_defers_as_many_reads_as_the_limit_and_no_more")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    replace_verb(&keeper);
    READS.store(3, Ordering::Relaxed);
    keeper.calls();
    keeper.under_lock();
    assert_eq!(keeper.post("system", "reap", &json!({"reads": 3})), read());
    assert_eq!(keeper.calls().len(), 3);
    // Three attempts unwound after the write; only the last one's row is kept.
    assert_eq!(rows(&keeper), 1);
    assert_eq!(keeper.post("system", "reap", &json!({"reads": 4})), busy());
    assert_eq!(keeper.calls().len(), 3);
    assert_eq!(rows(&keeper), 1);
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}

#[test]
fn a_request_whose_reads_take_longer_than_its_time_is_asked_to_retry() {
    let Some((py, shims)) =
        interpreter("handler::a_request_whose_reads_take_longer_than_its_time_is_asked_to_retry")
    else {
        return;
    };
    let keeper = Keeper::configured_recorded(&py, shims.clone(), &json!({"claim_preflight_s": 4}));
    keeper.ready();
    replace_verb(&keeper);
    assert_eq!(keeper.post("system", "reap", &json!({})), read());
    fs::write(shims.join("delay-version"), "5").unwrap();
    assert_eq!(keeper.post("system", "reap", &json!({})), busy());
    assert_eq!(rows(&keeper), 1);
}

#[test]
fn a_fetch_outside_the_lock_is_not_run_again_by_a_repeat() {
    let Some((py, shims)) =
        interpreter("handler::a_fetch_outside_the_lock_is_not_run_again_by_a_repeat")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    replace_verb(&keeper);
    READS.store(3, Ordering::Relaxed);
    keeper.calls();
    let body = json!({"fetch": keeper.root.path().join("code"), "reads": 2});
    assert_eq!(keeper.post("system", "reap", &body), read());
    let calls = keeper.calls();
    assert_eq!(super::fixture::fetches(&calls), 1, "{calls:#?}");
    assert_eq!(calls.len(), 3, "{calls:#?}");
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
    let commit = json!({"commit": true});
    assert_eq!(keeper.post("system", "reap", &commit), read());
    assert_eq!(keeper.calls().len(), 1);
    // A repeat after the commit would have written a second row.
    assert_eq!(rows(&keeper), 1);
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    // A transaction opened after the commit cannot wait for a read without the lock.
    let again = json!({"commit": true, "again": true});
    assert_eq!(keeper.post("system", "reap", &again), busy());
    assert_eq!(keeper.calls(), Vec::<String>::new());
    assert_eq!(rows(&keeper), 2);
}

#[test]
fn a_read_that_fails_after_a_commit_reaches_the_verb_and_the_lock_is_taken_back() {
    let Some((py, shims)) = interpreter(
        "handler::a_read_that_fails_after_a_commit_reaches_the_verb_and_the_lock_is_taken_back",
    ) else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    replace_verb(&keeper);
    let body = json!({"commit": true, "fail": true});
    let answer = keeper.post("system", "reap", &body);
    assert_eq!(answer, (200, json!({"failed": "OSError"})));
    assert_eq!(rows(&keeper), 1);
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
    let stopped = watch_fatal(&keeper);
    lose_at_rollback(&keeper);
    let answer = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_unavailable(&keeper, &stopped, answer);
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
    let stopped = watch_fatal(&keeper);
    lose_at_rollback(&keeper);
    keeper.calls();
    let answer = keeper.post("system", "reap", &json!({}));
    assert_unavailable(&keeper, &stopped, answer);
    assert_eq!(keeper.calls(), Vec::<String>::new());
}
