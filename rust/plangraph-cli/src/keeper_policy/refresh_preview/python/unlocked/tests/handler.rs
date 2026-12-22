//! The production handler around a verb body the test supplies, for the endings no verb of the
//! table reaches.
use super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Raw,
};
use super::super::record::{keywords, REQUESTS};
use super::super::READS;
use super::fixture::{interpreter, Keeper};
use super::{commit_on_origin, git, share_repository};
use serde_json::{json, Value};
use std::{
    fs,
    path::Path,
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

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
/// before the row, read with the two readers that always fetch (`readers`) or through the
/// ref-refresh helper (`refresh`), or make the read fail (`fail`). It rolls back as
/// `Store._write` does.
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
        let started = subprocess.attr("Popen")?;
        if body["fail"] == true {
            let process = py.scoped_callable(&BROKEN, &modules)?;
            subprocess.set("Popen", &process)?;
        }
        let directory = body["fetch"].as_str().unwrap_or(".");
        let command = ["git", "-C", directory, "version"];
        let readers = || {
            let store = args.tuple_at(0)?.attr("server")?.attr("store")?;
            let adapter = |name| store.method("_adapter", &[&py.text(name)?]);
            let document = adapter("decisions")?.attr("_read_document")?;
            if document.call_preserving_error(&[], || Ok(()))?.is_none() {
                return Ok(None);
            }
            let listing = py
                .module("plangraph.keeper.context_sources")?
                .attr("plan_item_commits")?;
            let key = py.text("demo:C")?;
            let asked = [&adapter("git")?, &py.text("demo")?, &key];
            listing.call_preserving_error(&asked, || Ok(()))
        };
        let refresh = || {
            let store = args.tuple_at(0)?.attr("server")?.attr("store")?;
            let git = store.method("_adapter", &[&py.text("git")?])?;
            let refresh = store.attr("_refresh_merged_default_ref")?;
            refresh.call_preserving_error(&[&git, &py.text("demo")?], || Ok(()))
        };
        let mut failed = None;
        for _ in 0..body["reads"].as_u64().unwrap_or(1) {
            let answer = if body["readers"] == true {
                readers()?
            } else if body["refresh"] == true {
                refresh()?
            } else {
                read(&command)?
            };
            if answer.is_none() {
                failed = Some(py.raised()?);
                break;
            }
        }
        // Background threads start processes too, so the broken one does not stay.
        subprocess.set("Popen", &started)?;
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
                let lock = args.tuple_at(0)?.attr("server")?.attr("lock")?;
                let held = lock.method("_is_owned", &[])?.truth()?;
                py.json(&json!({"failed": py.decode(&name)?, "held": held}))
                    .map(Some)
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

/// The verb body's own reads since the last look: background threads log their calls too.
fn versions(keeper: &Keeper<'_>) -> usize {
    versions_in(&keeper.calls())
}

fn versions_in(calls: &[String]) -> usize {
    let own = calls.iter().filter(|call| call.starts_with("version\t"));
    own.count()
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
    assert_eq!(versions(&keeper), 3);
    // Three attempts unwound after the write; only the last one's row is kept.
    assert_eq!(rows(&keeper), 1);
    assert_eq!(keeper.post("system", "reap", &json!({"reads": 4})), busy());
    assert_eq!(versions(&keeper), 3);
    assert_eq!(rows(&keeper), 1);
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
}

#[test]
fn reads_that_together_take_longer_than_the_request_has_are_asked_to_retry() {
    let Some((py, shims)) = interpreter(
        "handler::reads_that_together_take_longer_than_the_request_has_are_asked_to_retry",
    ) else {
        return;
    };
    let keeper = Keeper::configured_recorded(&py, shims.clone(), &json!({"claim_preflight_s": 8}));
    keeper.ready();
    replace_verb(&keeper);
    fs::write(shims.join("delay-version"), "5").unwrap();
    assert_eq!(keeper.post("system", "reap", &json!({})), read());
    keeper.calls();
    assert_eq!(keeper.post("system", "reap", &json!({"reads": 2})), busy());
    assert_eq!(rows(&keeper), 1);
    // The second process got only the time the first one left.
    let calls = keeper.calls();
    let slept = calls
        .iter()
        .filter(|call| *call == "slept\tversion")
        .count();
    assert_eq!(slept, 1, "{calls:#?}");
}

#[test]
fn a_process_of_a_reader_ends_with_the_time_of_the_request() {
    let Some((py, shims)) =
        interpreter("handler::a_process_of_a_reader_ends_with_the_time_of_the_request")
    else {
        return;
    };
    let keeper = Keeper::configured_recorded(&py, shims.clone(), &json!({"claim_preflight_s": 6}));
    keeper.ready();
    // The decisions read may take 130 seconds of its own; the request has 6.
    fs::write(shims.join("delay-fetch"), "9").unwrap();
    keeper.calls();
    let answer = keeper.post("router", "apply_ops", &keeper.close_batch());
    assert_eq!(answer, busy());
    let calls = keeper.calls();
    assert!(super::fixture::fetches(&calls) > 0, "{calls:#?}");
    assert!(!calls.contains(&"slept\tfetch".to_owned()), "{calls:#?}");
}

#[test]
fn the_first_wait_on_a_process_gets_exactly_the_time_that_is_left() {
    let Some((py, _)) =
        interpreter("handler::the_first_wait_on_a_process_gets_exactly_the_time_that_is_left")
    else {
        return;
    };
    crate::keeper_policy::refresh_preview::daemon::before_listening(&py).unwrap();
    let subprocess = py.module("subprocess").unwrap();
    let popen = subprocess.attr("Popen").unwrap();
    // The context variable of the recorder, from the payload of the installed wait.
    let shared = popen
        .attr("__dict__")
        .unwrap()
        .method("__getitem__", &[&py.text("communicate").unwrap()])
        .unwrap()
        .attr("func")
        .unwrap()
        .attr("__self__")
        .unwrap()
        .tuple_at(0)
        .unwrap();
    let variable = shared.tuple_at(0).unwrap();
    let outcomes = py.dict().unwrap();
    let pending = py.module("builtins").unwrap().method("list", &[]).unwrap();
    let id = 7;
    REQUESTS.insert(id);
    let token = py.enter(&variable, id, &outcomes, &pending).unwrap();
    let none = py.arguments(&[]).unwrap();
    let ten = py.json(&json!({"timeout": 10})).unwrap();
    let pipe = subprocess.attr("PIPE").unwrap();
    for left in [Duration::from_millis(100), Duration::ZERO] {
        let command = py.json(&["sleep", "5"]).unwrap();
        let child = popen.call(&[&command], &[("stdout", &pipe)]).unwrap();
        REQUESTS.with(id, |request| request.deadline = Some(Instant::now() + left));
        let communicate = child.attr("communicate").unwrap();
        let started = Instant::now();
        let waited = communicate.forward_keywords(&none, ten.value).unwrap();
        let took = started.elapsed();
        assert!(waited.is_none(), "the child was waited for");
        py.clear_exception();
        assert!(took < Duration::from_millis(450), "{left:?} left: {took:?}");
        // With nothing left, the killed child is still collected.
        child.method("kill", &[]).unwrap();
        child.method("communicate", &[]).unwrap();
        let code = child.attr("returncode").unwrap();
        assert_eq!(code.decode_json::<i64>().unwrap(), -9);
    }
    variable.method("reset", &[&token]).unwrap();
    REQUESTS.remove(id);
}

#[test]
fn a_slow_credential_lookup_ends_with_the_time_of_the_request() {
    let Some((py, shims)) =
        interpreter("handler::a_slow_credential_lookup_ends_with_the_time_of_the_request")
    else {
        return;
    };
    let keeper = Keeper::configured_recorded(&py, shims.clone(), &json!({"claim_preflight_s": 4}));
    keeper.ready();
    // The decisions reader starts the lookup with `Popen` and gives it 10 seconds.
    fs::write(shims.join("hang-config"), "30").unwrap();
    keeper.calls();
    let started = Instant::now();
    let answer = keeper.post("router", "apply_ops", &keeper.close_batch());
    let took = started.elapsed();
    assert_eq!(answer, busy());
    assert!(took < Duration::from_secs(10), "the request took {took:?}");
    assert!(ended(&shims, "config"), "the lookup outlived the request");
}

/// Whether the process the recording `git` noted for `subcommand` is gone, collected too.
fn ended(shims: &Path, subcommand: &str) -> bool {
    let noted = fs::read_to_string(shims.join(format!("pid-{subcommand}"))).unwrap();
    let alive = unsafe { libc::kill(noted.parse().unwrap(), 0) } == 0;
    !alive && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
}

#[test]
fn a_slow_ref_refresh_ends_with_its_git() {
    let Some((py, shims)) = interpreter("handler::a_slow_ref_refresh_ends_with_its_git") else {
        return;
    };
    let keeper = Keeper::configured_recorded(&py, shims.clone(), &json!({"claim_preflight_s": 4}));
    keeper.ready();
    replace_verb(&keeper);
    // Origin moves on, so a fetch that lived would move the tracking branch.
    let root = keeper.root.path();
    commit_on_origin(&keeper);
    let tracking = || {
        git(
            &root.join("code"),
            &["rev-parse", "refs/remotes/origin/main"],
        )
    };
    let before = tracking();
    fs::write(shims.join("delay-fetch"), "20").unwrap();
    keeper.calls();
    let answer = keeper.post("system", "reap", &json!({"refresh": true}));
    assert_eq!(answer, busy());
    assert!(ended(&shims, "fetch"), "the helper's Git outlived it");
    let calls = keeper.calls();
    assert_eq!(super::fixture::fetches(&calls), 1, "{calls:#?}");
    assert!(!calls.contains(&"slept\tfetch".to_owned()), "{calls:#?}");
    assert_eq!(tracking(), before);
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
    assert_eq!(versions_in(&calls), 2, "{calls:#?}");
}

#[test]
fn two_fetching_readers_of_one_repository_end() {
    let Some((py, shims)) = interpreter("handler::two_fetching_readers_of_one_repository_end")
    else {
        return;
    };
    let keeper = Keeper::start(&py, shims);
    keeper.ready();
    share_repository(&keeper);
    replace_verb(&keeper);
    // Each fetch drops the other reader's answer; only the record ends this.
    READS.store(10, Ordering::Relaxed);
    keeper.calls();
    assert_eq!(
        keeper.post("system", "reap", &json!({"readers": true})),
        read()
    );
    let calls = keeper.calls();
    assert_eq!(super::fixture::fetches(&calls), 2, "{calls:#?}");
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
    assert_eq!(versions(&keeper), 1);
    // A repeat after the commit would have written a second row.
    assert_eq!(rows(&keeper), 1);
    assert_eq!(keeper.under_lock(), Vec::<String>::new());
    // A transaction opened after the commit cannot wait for a read without the lock.
    let again = json!({"commit": true, "again": true});
    assert_eq!(keeper.post("system", "reap", &again), busy());
    assert_eq!(versions(&keeper), 0);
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
    assert_eq!(answer, (200, json!({"failed": "OSError", "held": true})));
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
