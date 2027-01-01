// Disposable graph data and SQL observation for the embedded Keeper tests.
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyDictMethods, PyTuple},
};
use serde_json::{json, Value};
use std::{
    sync::{Arc, Mutex},
    time::Instant,
};

pub(super) use super::database::Database;

pub(super) mod statements {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/keeper_batch_graph/statements.rs"
    ));
}

/// Seed the same graph for either database adapter.
pub(super) fn seed(conn: &Bound<'_, PyAny>, n: usize, groups: usize) -> PyResult<()> {
    conn.call_method1("execute", ("BEGIN IMMEDIATE",))?;
    let items = [("GOAL".to_owned(), "goal"), ("ROOT".to_owned(), "lane")];
    let lanes = (0..n - 2).map(|i| (format!("K{i:04}"), if i < groups { "gate" } else { "lane" }));
    for (key, kind) in items.into_iter().chain(lanes) {
        conn.call_method1(
            "execute",
            (
                "INSERT INTO items (key,project,id,kind,title,track,owner,done_criteria,\
             evidence_kinds,estimate_h) VALUES (?, 'demo', ?, ?, ?, 'T0', 'fixture', \
             'Fixture complete.', '[\"any\"]', 1)",
                (format!("demo:{key}"), &key, kind, &key),
            ),
        )?;
    }
    conn.call_method1(
        "execute",
        ("INSERT INTO edges(src,dst) VALUES ('demo:GOAL','demo:ROOT')",),
    )?;
    for i in 0..n - 2 {
        let parent = if (2 * groups..3 * groups).contains(&i) {
            format!("K{:04}", i - groups)
        } else {
            "ROOT".to_owned()
        };
        conn.call_method1(
            "execute",
            (
                "INSERT INTO edges(src,dst) VALUES (?,?)",
                (format!("demo:{parent}"), format!("demo:K{i:04}")),
            ),
        )?;
    }
    conn.call_method1("execute", ("COMMIT",))?;
    Ok(())
}

/// Use the same definition fields for benchmark and HTTP fixtures.
pub(super) fn definition(id: &str) -> Value {
    json!({
        "project": "demo", "id": id, "title": id, "kind": "lane", "track": "T0",
        "owner": "fixture", "done_criteria": "Fixture complete.",
        "evidence_kinds": ["any"], "estimate_h": 1
    })
}

/// Authenticate the fixture's router through Keeper's real auth code.
pub(super) fn router<'py>(conn: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let auth = conn.py().import("plangraph.keeper.auth")?;
    let token = auth.call_method1(
        "add_principal",
        (conn, "router", "router", Vec::<String>::new()),
    )?;
    auth.call_method1("authenticate", (conn, token))
}

/// Convert fixture request data into Python without executing fixture source.
pub(super) fn payload(py: Python<'_>, value: Value) -> PyResult<Bound<'_, PyAny>> {
    py.import("json")?
        .call_method1("loads", (value.to_string(),))
}

/// Build a Store with the fixed fixture clock.
pub(super) fn store<'py>(conn: &Bound<'py, PyAny>) -> PyResult<Bound<'py, PyAny>> {
    let py = conn.py();
    let options = PyDict::new(py);
    let clock = PyCFunction::new_closure(py, None, None, |_, _| Ok::<_, PyErr>(1700000000))?;
    options.set_item("clock", clock)?;
    py.import("plangraph.keeper.store")?
        .getattr("Store")?
        .call((conn,), Some(&options))
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Counts {
    pub(super) sql: usize,
    pub(super) items: usize,
    pub(super) edges: usize,
    pub(super) locked_items: usize,
    pub(super) locked_edges: usize,
}

#[derive(Default)]
pub(super) struct Observed {
    pub(super) counts: Counts,
    pub(super) before: Option<Instant>,
    pub(super) begin: Option<Instant>,
    pub(super) committing: Option<Instant>,
    pub(super) commit: Option<Instant>,
}

pub(super) struct Counted<'py> {
    pub(super) connection: Bound<'py, PyAny>,
    pub(super) observed: Arc<Mutex<Observed>>,
}

impl<'py> Counted<'py> {
    /// Observe adapter calls after the native batch hook has rewritten them.
    pub(super) fn install(py: Python<'_>) -> PyResult<()> {
        let class = py
            .import("plangraph.keeper.db_pg")?
            .getattr("PgConnection")?;
        if class.hasattr("_batch_test_observer_installed")? {
            return Ok(());
        }
        let original = class.getattr("execute")?.unbind();
        let execute =
            PyCFunction::new_closure(py, None, None, move |args: &Bound<'_, PyTuple>, kwargs| {
                let py = args.py();
                let conn = args.get_item(0)?;
                if let Ok(observe) = conn.getattr("_batch_test_observe") {
                    return observe.call(args, kwargs).map(Bound::unbind);
                }
                original.bind(py).call(args, kwargs).map(Bound::unbind)
            })?;
        let original = class.getattr("execute")?;
        class.setattr("_batch_test_execute", original)?;
        let descriptor = py
            .import("functools")?
            .call_method1("partialmethod", (execute,))?;
        class.setattr("execute", descriptor)?;
        class.setattr("_batch_test_observer_installed", true)
    }

    /// Count SQL on the adapter below the native writer hook.
    pub(super) fn new(
        conn: &Bound<'py, PyAny>,
        lock: Option<&Bound<'py, PyAny>>,
    ) -> PyResult<Self> {
        let py = conn.py();
        let lock = lock.cloned().map(Bound::unbind);
        let observed = Arc::new(Mutex::new(Observed::default()));
        let measurement = Arc::clone(&observed);
        let execute = PyCFunction::new_closure(py, None, None, move |args, kwargs| {
            let py = args.py();
            let conn = args.get_item(0)?;
            let original = conn.get_type().getattr("_batch_test_execute")?;
            let sql = args.get_item(1)?.extract::<String>()?;
            let locked = match &lock {
                Some(lock) => lock.bind(py).call_method0("_is_owned")?.is_truthy()?,
                None => false,
            };
            let control = sql.trim().trim_end_matches(';').to_ascii_uppercase();
            measure(&measurement, &sql, &control, locked);
            let result = original.call(args, kwargs)?;
            let mut observed = measurement.lock().unwrap();
            if control == "BEGIN IMMEDIATE" {
                observed.begin = Some(Instant::now());
            }
            if control == "COMMIT" {
                observed.commit = Some(Instant::now());
            }
            Ok::<_, PyErr>(result.unbind())
        })?;
        conn.setattr("_batch_test_observe", execute)?;
        Ok(Self {
            connection: conn.clone(),
            observed,
        })
    }
}

/// Count reads at the SQL boundary, regardless of which graph reader made them.
fn measure(measurement: &Mutex<Observed>, sql: &str, control: &str, locked: bool) {
    let (items, edges) = statements::full_reads(sql);
    let mut observed = measurement.lock().unwrap();
    observed.counts.sql += 1;
    observed.counts.items += items;
    observed.counts.edges += edges;
    if locked {
        observed.counts.locked_items += items;
        observed.counts.locked_edges += edges;
    }
    if control == "BEGIN IMMEDIATE" {
        observed.before = Some(Instant::now());
    }
    if control == "COMMIT" {
        observed.committing = Some(Instant::now());
    }
}

/// Mint an oversight grant through the same authority as a live request.
pub(super) fn oversight<'py>(
    raw: &Bound<'py, PyAny>,
    store: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyAny>> {
    let py = raw.py();
    let auth = py.import("plangraph.keeper.auth")?;
    auth.call_method1("add_oversight_principal", (raw, "oversight", ["demo"]))?;
    let root = tempfile::tempdir()?;
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(root.path())
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["init", "-q", "--bare", "origin.git"]);
    let log = root.path().join("router/docs/decisions-log.md");
    std::fs::create_dir_all(log.parent().unwrap())?;
    std::fs::write(
        &log,
        concat!(
            "| Id | Project | Decision | By | Why |\n|---|---|---|---|---|\n",
            "| D-900 | demo | Waives: oversight-live | operator | |\n",
        ),
    )?;
    git(&["add", "router/docs/decisions-log.md"]);
    git(&["commit", "-qm", "fixture oversight grant"]);
    git(&["remote", "add", "origin", "origin.git"]);
    git(&["push", "-q", "origin", "main"]);
    let site = root.path().join("site.toml");
    std::fs::write(&site, "[keeper]\ndecision_source = \"log\"\n")?;
    let bin = std::path::Path::new(env!("CARGO_BIN_EXE_plangraph"))
        .parent()
        .unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.to_owned())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let settings = PyDict::new(py);
    settings.set_item("HOME", root.path())?;
    settings.set_item("PATH", path.to_str().unwrap())?;
    settings.set_item("PG_DATA_DIR", root.path())?;
    settings.set_item("PG_OVERSIGHT_LIVE", "1")?;
    settings.set_item("PLANGRAPH_SITE_CONFIG", site)?;
    settings.set_item("GIT_ALLOW_PROTOCOL", "file")?;
    settings.set_item("GIT_CONFIG_GLOBAL", "/dev/null")?;
    let patch = py
        .import("unittest.mock")?
        .getattr("patch")?
        .call_method1("dict", ("os.environ", &settings))?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("go_decision", "D-900")?;
    kwargs.set_item("reason", "Fixture grant")?;
    let token = super::in_context(&patch, || {
        store.call_method("mint_oversight_token", ("oversight",), Some(&kwargs))
    })?;
    kwargs.clear();
    kwargs.set_item("now", store.call_method0("now")?)?;
    auth.call_method(
        "authenticate",
        (raw, token.get_item("token")?),
        Some(&kwargs),
    )
}
