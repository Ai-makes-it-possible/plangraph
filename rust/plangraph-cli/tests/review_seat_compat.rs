//! Compare the compatibility seat picker with Keeper's per-writer coverage.
#![cfg(unix)]

use pyo3::{prelude::*, types::PyDict};
use serde_json::json;
use std::path::Path;

/// Import the compatibility code from this checkout.
fn use_checkout_python(py: Python<'_>) -> PyResult<()> {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
    py.import("sys")?
        .getattr("path")?
        .call_method1("insert", (0, src.to_str().expect("UTF-8 checkout path")))?;
    Ok(())
}

/// Both independently eligible parts can be covered by the admitted legs together.
#[test]
fn sensitive_picker_keeps_legs_that_only_cover_writers_together() {
    Python::attach(|py| -> PyResult<()> {
        use_checkout_python(py)?;
        let namespace = py.import("types")?.getattr("SimpleNamespace")?;
        let leg = |id, family| {
            let fields = PyDict::new(py);
            fields.set_item("id", id)?;
            fields.set_item("family", family)?;
            namespace.call((), Some(&fields))
        };
        let sol = leg("gpt-6.2-sol-medium", "gpt")?;
        let muse = leg("opencode-go-muse-ember", "muse")?;
        let sonnet = leg("claude-sonnet-5-5-high", "claude")?;
        let flags = PyDict::new(py);
        flags.set_item("high", true)?;
        flags.set_item("smart_first", false)?;
        let result = py
            .import("plangraph.planner.seats")?
            .getattr("pick_native_review_seats")?
            .call((vec![sonnet, sol, muse], ["openai", "muse"]), Some(&flags))?;
        for index in [0, 1] {
            let ids = result
                .get_item(index)?
                .try_iter()?
                .map(|leg| leg?.getattr("id")?.extract::<String>())
                .collect::<PyResult<Vec<_>>>()?;
            assert_eq!(ids, ["gpt-6.2-sol-medium", "opencode-go-muse-ember"]);
        }
        assert!(result.get_item(3)?.extract::<Vec<String>>()?.is_empty());
        Ok(())
    })
    .unwrap();
}

/// Keeper reads the serving attempt's plain verdict through the run citation.
#[test]
fn keeper_accepts_the_plain_codex_serving_attempt() {
    use pg_worker_core::run::{record::new_run_id, record_io::atomic_write_private};
    let directory = tempfile::tempdir().unwrap();
    let run = new_run_id();
    let item = "test:REVIEW";
    let head = "a".repeat(40);
    let model = pg_worker_core::review_split::CODEX_REVIEW_MODEL;
    let answer = format!("HEAD: {head}\nFILES READ: fixture.rs\nTEST-GAMING: no\nVERDICT: PASS\n");
    let record = json!({
        "item_key":item,"run_id":run,"role":"review","host":"fixture",
        "status":"completed","exit_code":0,"head_sha":head,
        "served_model":model,"served_family":"openai","witness_kind":"codex_session",
        "finish_reason":"stop","completion":{"head_sha":head,"finish_reason":"stop"},
        "attempts":[
            {"status":"failed","stderr_tail":"Error: HTTP 429 rate limit reached"},
            {"status":"completed","served_model":model,"stdout_tail":answer,"finish_reason":"stop"},
        ],
    });
    atomic_write_private(
        &directory.path().join(&run).join("record.json"),
        record.to_string().as_bytes(),
    )
    .unwrap();
    Python::attach(|py| -> PyResult<()> {
        use_checkout_python(py)?;
        let options = PyDict::new(py);
        options.set_item("local_runs", directory.path().to_str().unwrap())?;
        options.set_item("local_host", "fixture")?;
        let adapter = py
            .import("plangraph.keeper.evidence_spawner")?
            .getattr("SpawnerRecordAdapter")?
            .call((py.None(),), Some(&options))?;
        let card = PyDict::new(py);
        card.set_item("key", item)?;
        card.set_item("run_ids", json!([run]).to_string())?;
        let options = PyDict::new(py);
        options.set_item("require_diff_head", true)?;
        let seats = adapter.call_method("review_seats", (card, &head, ""), Some(&options))?;
        let seat = seats.get_item(0)?;
        assert_eq!(seat.get_item("model")?.extract::<String>()?, model);
        assert_eq!(seat.get_item("run_id")?.extract::<String>()?, run);
        assert_eq!(seat.get_item("verdict")?.extract::<String>()?, "pass");
        Ok(())
    })
    .unwrap();
}
