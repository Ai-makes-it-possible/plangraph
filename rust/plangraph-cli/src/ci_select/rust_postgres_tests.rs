//! The keeper report parity job: what selects it and what the gate asks of it.
use serde_json::{json, Value};

use super::{gate, selection};

const JOB: &str = "rust-postgres";

/// The outputs a pull-request selection of one changed path writes.
fn pull_request_outputs(path: &str) -> Value {
    let changed = [path.to_owned()];
    let selected = selection::pr_suites(Some(&changed), selection::select(&changed));
    let mut outputs = json!({});
    for (key, on) in selection::KEYS.into_iter().zip(selected) {
        outputs[key] = json!(on.to_string());
    }
    outputs
}

#[test]
fn keeper_schema_and_telemetry_select_rust_postgres() {
    for (path, expected) in [
        ("src/plangraph/keeper/schema_pg_baseline.py", true),
        ("rust/pg-telemetry/src/lib.rs", true),
        ("rust/pg-telemetry/tests/postgres.rs", true),
        ("ui/src/app.ts", false),
        ("docs/guide.md", false),
    ] {
        let outputs = pull_request_outputs(path);
        assert_eq!(
            gate::parity_selected(&outputs),
            expected,
            "{path}: {outputs}"
        );
    }
}

/// The parity job's problems for one selection and one job result.
fn problems(outputs: &Value, full: bool, result: Option<&str>) -> Vec<String> {
    let mut needs = json!({"select": {"result": "success", "outputs": outputs}});
    for job in gate::ALWAYS
        .into_iter()
        .chain(selection::SUITES)
        .chain(["rust-test", "postgres-fixtures"])
    {
        needs[job] = json!({"result": "success"});
    }
    if let Some(result) = result {
        needs[JOB] = json!({"result": result});
    }
    gate::problems(&needs, full, "pull_request")
}

/// Every suite off, except what the case selects.
fn outputs(on: &[&str], affected: bool) -> Value {
    let mut outputs = json!({"full": "false"});
    for suite in selection::SUITES {
        outputs[suite] = json!(on.contains(&suite).to_string());
    }
    if affected {
        outputs["affected"] = json!("true");
    }
    outputs
}

#[test]
fn ci_gate_requires_selected_rust_postgres() {
    for affected in [false, true] {
        for suite in ["pytest-postgres", "rust"] {
            let selected = outputs(&[suite], affected);
            for result in [None, Some("failure"), Some("skipped"), Some("cancelled")] {
                let found = problems(&selected, false, result);
                let expected = format!("{JOB}: {}", result.unwrap_or("missing"));
                assert!(found.contains(&expected), "{selected}: {found:?}");
            }
            assert!(!problems(&selected, false, Some("success"))
                .iter()
                .any(|problem| problem.starts_with(JOB)));
        }
        let unselected = outputs(&["pytest"], affected);
        assert!(problems(&unselected, false, Some("skipped")).is_empty());
    }
    let mut full = outputs(&[], false);
    full["full"] = json!("true");
    assert_eq!(problems(&full, true, None), [format!("{JOB}: missing")]);
}
