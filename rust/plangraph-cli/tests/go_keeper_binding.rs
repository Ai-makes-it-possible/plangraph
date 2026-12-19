use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};

/// Exercise the same stdin and stdout protocol as Keeper's Python bindings.
fn request(mode: &str, input: &str) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["go-statement", mode])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// The live authority cache preserves duplicate decisions and excludes examples.
#[test]
fn decision_document_preserves_duplicate_rows_and_hides_examples() {
    let first = "| D-0042 | demo | GO demo:A |";
    let second = "| D-42 | demo | WAIT |";
    let document =
        format!("{first}\n```text\n| D-9 | demo | GO |\n```\n    | D-11 | demo | GO |\n{second}\n");
    assert_eq!(
        request("--decision-rows", &document),
        json!({"D-42":[first,second]})
    );
    assert_eq!(
        request(
            "--close-rows",
            &json!([
                "| D-42 | demo | Closes: demo:A@abc1234, demo:B |",
                "| D-42 | demo | Closes: demo:A@abc123456, demo:C@abc1234 |",
                "| D-42 | demo | Closes: demo:C@def1234; \"Closes: demo:D\" |"
            ])
            .to_string()
        ),
        json!({"demo:A":"abc123456","demo:B":null})
    );
    live_adapter(first, second);
}

/// The live adapter reads native row facts and keeps its per-request snapshot stable.
fn live_adapter(first: &str, second: &str) {
    use pyo3::{prelude::*, types::*};
    let file = tempfile::NamedTempFile::new().unwrap();
    std::fs::write(
        file.path(),
        format!("{first}\n{second}\n| D-43 | demo | Closes: demo:A@abcdef0 |\n"),
    )
    .unwrap();
    Python::attach(|py| -> PyResult<()> {
        let sys = py.import("sys")?.getattr("path")?.cast_into::<PyList>()?;
        sys.insert(0, concat!(env!("CARGO_MANIFEST_DIR"), "/../../src"))?;
        let env = py.import("os")?.getattr("environ")?;
        env.set_item("PG_KEEPER_POLICY_BIN", env!("CARGO_BIN_EXE_plangraph"))?;
        let adapter = py
            .import("plangraph.keeper.evidence_decisions")?
            .getattr("DecisionsAdapter")?
            .call1((file.path().to_str().unwrap(),))?;
        let snapshot = adapter.call_method0("snapshot")?;
        snapshot.call_method0("__enter__")?;
        let rows = adapter.call_method0("_rows_strict")?;
        assert_eq!(
            rows.get_item("D-42")?.extract::<Vec<String>>()?,
            [first, second]
        );
        std::fs::write(file.path(), "| D-44 | demo | GO demo:B |\n").unwrap();
        let closes = adapter.call_method1("closes_with_commits", ("D-43",))?;
        assert_eq!(closes.get_item("demo:A")?.extract::<String>()?, "abcdef0");
        snapshot.call_method1("__exit__", (py.None(), py.None(), py.None()))?;
        assert!(adapter.call_method1("has", ("D-44",))?.is_truthy()?);
        assert!(!adapter.call_method1("has", ("D-43",))?.is_truthy()?);
        sys.del_item(0)?;
        env.del_item("PG_KEEPER_POLICY_BIN")?;
        Ok(())
    })
    .unwrap();
}

/// Explicit scope wins, the recorded project binds, and duplicate rows refuse.
#[test]
fn merged_go_only_authorizes_the_recorded_project_and_scope() {
    let scope = |rows: &[&str], key, required| {
        request("--scope", &json!({"rows":rows,"key":key,"project":"demo","merge_project":"forge","require_key":required}).to_string())
    };
    let row = "| D-42 | forge | GO demo:A; GO-KEYS [demo:B] |";
    assert_eq!(scope(&[row], "demo:A", true), json!([false, null]));
    assert_eq!(scope(&[row], "demo:B", true), json!([true, null]));
    assert_eq!(scope(&[row, row], "demo:B", true), json!([false, null]));
    assert_eq!(
        scope(&["| D-42 | wrong | GO demo:A |"], "demo:A", false),
        json!([false, null])
    );
    assert_eq!(
        scope(
            &["| D-42 | forge | GO foreign:LANE; A approved |"],
            "demo:A",
            true
        ),
        json!([true, null])
    );
    assert_eq!(
        scope(&["| D-42 | demo | GO #12 |"], "demo:A", false),
        json!([true, null])
    );
    let head = "a".repeat(40);
    assert_eq!(
        request(
            "--landing-rows",
            &json!({
                "key":"demo:B","projects":["demo","forge"],
                "candidates":[["D-42",format!("GO forge PR #12 GO-HEAD {head}; GO-KEYS [demo:B]")],
                    ["D-43",format!("GO forge PR #12 GO-HEAD {head}; GO-KEYS [demo:C]")]],
                "proofs":[[12,head],[13,head]]
            })
            .to_string()
        ),
        json!([{"decision_id":"D-42","pr":12}])
    );
}

/// Part proof only uses tokens in the accepted ruling, including scoped ready rows.
#[test]
fn part_evidence_is_bound_to_the_go_and_the_named_item() {
    let head = "a".repeat(40);
    let cell = format!("RULINGS (1) WAIT Batch 4, head 1234567 (2) GO demo PR #9 GO-HEAD {head}; Batch 7, heads `fedcba9` and fix 89abcde, keys [demo:A]; Batch 8, head bcdecba, keys demo:B");
    assert_eq!(
        request("--parts", &cell),
        json!([[head], ["fedcba9", "89abcde", "bcdecba"]])
    );
    assert_eq!(
        request(
            "--part-scope",
            &json!({"cell":cell,"key":"demo:A","project":"demo"}).to_string()
        ),
        json!([9, head, [["fedcba9", "89abcde"]]])
    );
    assert_eq!(
        request(
            "--part-scope",
            &json!({"cell":cell,"key":"demo:C","project":"demo"}).to_string()
        ),
        Value::Null
    );
}
