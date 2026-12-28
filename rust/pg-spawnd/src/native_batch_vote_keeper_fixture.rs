//! Run the native batch's merge close on a disposable Keeper database.
use super::{ITEM, fixture_plangraph};
use pg_worker_core::test_postgres::{self, Fixture};
use pyo3::{
    prelude::*,
    types::{PyCFunction, PyDict, PyList, PyTuple},
};
use serde_json::{Value, json};
use std::{
    env, fs,
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

pub(super) fn close(root: &Path, repo: &Path, runs: &Path, mirror: &Path, head: &str) {
    let authorized = test_postgres::authorized_dsn();
    let fixture = if authorized.is_none() {
        test_postgres::tools(&env::var_os("PATH").unwrap_or_default()).map(|tools| {
            Fixture::start(&tools, Instant::now() + Duration::from_secs(120), |path| {
                Command::new(path)
            })
            .expect("start disposable PostgreSQL")
        })
    } else {
        None
    };
    let Some(dsn) = authorized
        .as_deref()
        .or_else(|| fixture.as_ref().map(Fixture::dsn))
    else {
        eprintln!("SKIP PostgreSQL merge close: no server tools or authorized test DSN");
        return;
    };
    Python::attach(|py| exercise(py, root, repo, runs, mirror, head, dsn)).unwrap();
}

fn exercise(
    py: Python<'_>,
    root: &Path,
    repo: &Path,
    runs: &Path,
    mirror: &Path,
    head: &str,
    dsn: &str,
) -> PyResult<()> {
    let sys_path = py.import("sys")?.getattr("path")?;
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    for path in env::var_os("PLANGRAPH_TEST_PG_PYTHONPATH")
        .iter()
        .flat_map(env::split_paths)
    {
        sys_path.call_method1("insert", (0, path.into_os_string()))?;
    }
    sys_path.call_method1("insert", (0, source.into_os_string()))?;
    let db_path = root.join("keeper.db");
    let schema = py
        .import("plangraph.keeper.db_pg")?
        .call_method1("derive_schema", (&db_path,))?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("create", true)?;
    kwargs.set_item("backend", "postgres")?;
    kwargs.set_item("dsn", dsn)?;
    kwargs.set_item("schema", schema)?;
    let conn = py
        .import("plangraph.keeper.db")?
        .getattr("open_db")?
        .call((db_path,), Some(&kwargs))?;
    let auth = py.import("plangraph.keeper.auth")?;
    let token = auth.call_method1(
        "add_principal",
        (&conn, "router", "router", PyList::empty(py)),
    )?;
    let router = auth.call_method1("authenticate", (&conn, token))?;
    let store = py
        .import("plangraph.keeper.store")?
        .getattr("Store")?
        .call1((&conn,))?;
    let json = py.import("json")?;
    let from_json = |value: Value| json.call_method1("loads", (value.to_string(),));
    let project = "plangraph";
    store.call_method1("create_items", (&router, from_json(json!([{
        "project":project,"id":ITEM.split_once(':').unwrap().1,"title":"fixture","kind":"lane",
        "track":"T0","owner":"writer","estimate_h":1,"depends_on":[],"done_criteria":"criteria",
        "evidence_kinds":["any"],"review_tier":"standard","operator":false
    },{
        "project":project,"id":"FIXTURE-GOAL","title":"fixture goal","kind":"goal",
        "track":"T0","owner":"writer","estimate_h":0,"done_criteria":"criteria",
        "depends_on":[ITEM]
    }]))?))?;

    let namespace = py.import("types")?.getattr("SimpleNamespace")?;
    let git = namespace.call0()?;
    returns(&git, "repo_path", &repo.into_pyobject(py)?.into_any())?;
    let decisions = namespace.call0()?;
    returns(&decisions, "text", &from_json(json!(format!("GO {head}")))?)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item("local_runs", runs)?;
    kwargs.set_item("local_host", "keeper")?;
    let records = py
        .import("plangraph.keeper.evidence_spawner")?
        .getattr("SpawnerRecordAdapter")?
        .call((mirror,), Some(&kwargs))?;
    store.setattr(
        "ctx",
        PyDict::from_sequence(
            &PyList::new(
                py,
                [
                    ("git", git),
                    ("decisions", decisions),
                    ("spawner_records", records),
                ],
            )?
            .into_any(),
        )?,
    )?;

    let proofs = from_json(
        json!([{"pr":1,"head":head,"merge_sha":head,"merged_at":"2020-01-01T00:00:00Z","decision_id":"D-1"}]),
    )?;
    let empty = py.import("builtins")?.getattr("set")?.call0()?;
    let deploy = PyTuple::new(py, [PyTuple::new(py, [head])?.into_any(), empty])?.into_any();
    returns(&store, "_auto_deploy_scan", &deploy)?;
    returns(&store, "_merged_auto_proofs", &proofs)?;
    for (name, value) in [
        ("_landing_floor", json!(0)),
        ("_deploy_pending", json!([])),
        ("_deploy_scan_current", json!(true)),
        ("_landing_evidence", json!({"flags":[]})),
        ("_merged_cited_parts", json!({})),
        ("_live_status", Value::Null),
    ] {
        returns(&store, name, &from_json(value)?)?;
    }
    let writers = pyo3::types::PySet::new(py, ["openai"])?;
    returns(&store, "_merged_writer_families", &writers)?;

    let settings = PyDict::new(py);
    settings.set_item("PG_KEEPER_POLICY_BIN", fixture_plangraph().into_os_string())?;
    let mock = py.import("unittest.mock")?;
    let patcher = mock
        .getattr("patch")?
        .getattr("dict")?
        .call1((py.import("os")?.getattr("environ")?, settings))?;
    patcher.call_method0("start")?;
    let verified = (|| -> PyResult<()> {
        let row = || store.call_method1("_get_or_refuse", (ITEM,));
        let backfill = |item, decision| {
            store.call_method1(
                "_merged_backfill",
                (item, decision, head, 1_700_000_000_i64, &proofs),
            )
        };
        let no_decision = py.None().into_bound(py);
        let go = from_json(json!("D-1"))?;
        let passing = backfill(row()?, &no_decision)?;
        assert_eq!(
            passing
                .get_item(0)?
                .get_item("run_id")?
                .extract::<String>()?,
            "run-reviewer"
        );

        let card = |tags| {
            store.call_method1(
                "put_card",
                (
                    &router,
                    ITEM,
                    from_json(json!({
                        "outcome":"fixture","risk_tags":tags,
                    }))?,
                ),
            )
        };
        let manual = row()?;
        manual.set_item("run_ids", r#"["run-fixture"]"#)?;
        for risk in [json!(["auth"]), json!(["secrets"]), json!(["money"])] {
            card(risk)?;
            refused(backfill(manual.clone(), &go))?;
        }
        card(json!([]))?;
        assert_eq!(
            backfill(manual, &go)?
                .get_item(0)?
                .get_item("run_id")?
                .extract::<String>()?,
            "run-reviewer"
        );

        let path = mirror.join("owner/run-reviewer/record.json");
        let bytes = fs::read(&path).unwrap();
        let record: Value = serde_json::from_slice(&bytes).unwrap();
        for (field, value) in [
            ("item_keys", json!(["plangraph:OTHER"])),
            ("item_keys", Value::Null),
            ("host", json!("foreign")),
            ("status", json!("running")),
            ("overflow_remote", json!(true)),
        ] {
            let mut changed = record.clone();
            changed[field] = value;
            fs::write(&path, changed.to_string()).unwrap();
            refused(backfill(row()?, &no_decision))?;
        }
        fs::write(&path, &bytes).unwrap();
        let missing = row()?;
        missing.set_item("run_ids", r#"["run-missing"]"#)?;
        refused(backfill(missing, &no_decision))?;
        let wrong = row()?;
        let mut binding = record["review_binding"].clone();
        binding["diff_sha256"] = json!("0".repeat(64));
        wrong.set_item("review_binding", from_json(binding)?)?;
        refused(backfill(wrong, &no_decision))?;

        let kwargs = PyDict::new(py);
        kwargs.set_item("wraps", py.import("subprocess")?.getattr("run")?)?;
        let command = mock
            .getattr("patch")?
            .call(("subprocess.run",), Some(&kwargs))?;
        let calls = command.call_method0("start")?;
        let closed = store.call_method1(
            "_auto_close_one",
            (&router, row()?, true, true, 1_700_000_000_i64),
        );
        command.call_method0("stop")?;
        let closed = closed?;
        assert_eq!(closed.get_item("state")?.extract::<String>()?, "done");
        assert_eq!(
            closed.get_item("seats")?.extract::<Vec<String>>()?,
            ["anthropic"]
        );
        let mut lookups = 0;
        for call in calls.getattr("call_args_list")?.try_iter()? {
            let args = call?.getattr("args")?;
            if !args.is_empty()? && args.get_item(0)?.contains("batch-merge-vote")? {
                lookups += 1;
            }
        }
        assert_eq!(lookups, 1);
        Ok(())
    })();
    patcher.call_method0("stop")?;
    conn.call_method0("close")?;
    verified
}

fn refused(result: PyResult<Bound<'_, PyAny>>) -> PyResult<()> {
    let error = result.expect_err("the merge close accepted ineligible evidence");
    Python::attach(|py| {
        assert_eq!(
            error.value(py).getattr("code")?.extract::<String>()?,
            "evidence_unverified"
        );
        Ok(())
    })
}

fn returns(object: &Bound<'_, PyAny>, name: &str, value: &Bound<'_, PyAny>) -> PyResult<()> {
    let value = value.clone().unbind();
    object.setattr(
        name,
        PyCFunction::new_closure(
            object.py(),
            None,
            None,
            move |args: &Bound<'_, PyTuple>, _kwargs: Option<&Bound<'_, PyDict>>| {
                value.clone_ref(args.py())
            },
        )?,
    )
}
