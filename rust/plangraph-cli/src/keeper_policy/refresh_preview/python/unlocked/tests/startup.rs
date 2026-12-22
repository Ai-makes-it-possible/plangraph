//! The daemon's own start: a write that arrives before the `ready` hook has run.
use super::super::super::super::daemon::serve_through;
use super::super::super::{
    batch::{invoke, method},
    MethodDef, Object, Python, Raw,
};
use super::fixture::{config, interpreter, Keeper, Schema};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Mutex};

static GATED: MethodDef = method(c"test_gated_ready", gated);
/// The fixture directory, the tools and the first commit, for the hook.
static HANDOVER: Mutex<Option<(tempfile::TempDir, PathBuf, String)>> = Mutex::new(None);
/// The reply, the `git` calls and what started under the lock.
type Seen = (u16, Value, Vec<String>, Vec<String>);
static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
/// The fixture directory, to remove once the daemon has stopped.
static KEPT: Mutex<Option<tempfile::TempDir>> = Mutex::new(None);

/// Hold `ready` back until a write has been answered, then run it and stop the daemon.
unsafe extern "C" fn gated(data: Raw, args: Raw) -> Raw {
    invoke(data, args, |py, ready, args| {
        let server = args.tuple_at(0)?;
        let (root, shims, sha) = HANDOVER.lock().unwrap().take().ok_or("ran twice")?;
        let mut keeper = Keeper::attach(py, root, shims, sha, server.owned());
        let mut batch = keeper.close_batch();
        // A stray field of another verb changes nothing.
        batch["refresh"] = json!("status");
        keeper.calls();
        keeper.under_lock();
        let (status, reply) = keeper.post("router", "apply_ops", &batch);
        *SEEN.lock().unwrap() = Some((status, reply, keeper.calls(), keeper.under_lock()));
        ready.call(&[&server], &[])?;
        // Inside the root, so that forgetting it below leaves nothing behind.
        let empty = tempfile::tempdir_in(keeper.root.path()).map_err(|error| error.to_string())?;
        *KEPT.lock().unwrap() = Some(std::mem::replace(&mut keeper.root, empty));
        // The daemon stops on the signal, as `systemctl stop` sends it.
        let signal = py.module("signal")?;
        signal.method("raise_signal", &[&signal.attr("SIGTERM")?])?;
        // The daemon closes the server itself.
        std::mem::forget(keeper);
        py.module("builtins")?.attr("None").map(Some)
    })
}

fn gate<'py>(py: &'py Python, ready: Object<'py>) -> Result<Object<'py>, String> {
    py.scoped_callable(&GATED, &ready)
}

#[test]
fn a_write_sent_before_the_ready_hook_starts_nothing_under_the_lock() {
    let Some((py, shims)) =
        interpreter("startup::a_write_sent_before_the_ready_hook_starts_nothing_under_the_lock")
    else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let (path, sha) = config(root.path(), &json!({}));
    let text = |value: &str| py.text(value).unwrap();
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    let cfg = py
        .module("plangraph.keeper.config")
        .unwrap()
        .method("load_config", &[&text(path.to_str().unwrap())])
        .unwrap();
    // The daemon opens a database that exists, as an installed one does.
    let conn = py
        .module("plangraph.keeper.db")
        .unwrap()
        .attr("open_db")
        .unwrap()
        .call(&[&cfg.attr("db").unwrap()], &[("create", &yes)])
        .unwrap();
    let schema = Schema::of(&py, &conn);
    conn.method("close", &[]).unwrap();
    let cursor = root.path().join("cursor.json");
    let python = crate::test_python::command()
        .get_program()
        .to_string_lossy()
        .into_owned();
    let args: Vec<String> = [
        "--config",
        path.to_str().unwrap(),
        "--cursor-state",
        cursor.to_str().unwrap(),
        "--python",
        &python,
    ]
    .map(str::to_owned)
    .into();
    *HANDOVER.lock().unwrap() = Some((root, shims, sha));
    assert_eq!(serve_through(&args, gate), 0);
    let (status, reply, calls, held) = SEEN.lock().unwrap().take().expect("ready never ran");
    assert_eq!(status, 200, "{reply}");
    assert!(!calls.is_empty());
    assert_eq!(held, Vec::<String>::new());
    drop(schema);
    drop(KEPT.lock().unwrap().take());
}
