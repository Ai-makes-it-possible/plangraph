use serde_json::{json, Value};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
fn native_acquire_maps_refusals_and_plans_one_statement() {
    let ticket = format!(
        "pg-fifo:{}",
        json!({
            "owner":"a".repeat(32), "ticket":{"batch_key":"fixture","head":"b".repeat(40),"ready":true}
        })
    );
    let acquire = |wire, role, rows| {
        policy(
            "merge-queue-acquire",
            json!({
                "repo":"demo","body":{"owner":wire,"ttl_s":10},"role":role,"principal":"fixture","now":5,"rows":rows
            }),
        )
    };
    for role in ["l1", "worker", "phase-worker", "spawner"] {
        assert_eq!(
            acquire(json!(ticket), role, json!([]))["refusal"][0],
            "forbidden"
        );
    }
    for wire in [
        json!(false),
        json!("pg-fifo:{}"),
        json!("  "),
        json!("a".repeat(257)),
    ] {
        assert_eq!(
            acquire(wire, "router", json!([]))["refusal"][0],
            "validation"
        );
    }
    let placeholder = "x".repeat(8);
    let refusal = acquire(
        json!(format!("login fixture/{placeholder}")),
        "router",
        json!([]),
    );
    assert_eq!(refusal["refusal"][0], "validation");
    assert!(!refusal.to_string().contains(&placeholder));
    let allowed = acquire(
        json!(format!("login docs/{placeholder}/guide.md")),
        "router",
        json!([]),
    );
    assert!(allowed["statement"].is_array());
    assert_eq!(
        acquire(json!(ticket), "router", json!([]))["statement"][1]
            .as_array()
            .unwrap()
            .len(),
        9
    );
    assert_eq!(
        acquire(json!("other"), "router", json!([["demo", 1, "held", 12]]))["refusal"][0],
        "conflict"
    );
    for body in [
        Value::Null,
        json!({"owner":"started","ttl_s":10,"extra":true}),
        json!({"owner":"started","ttl_s":true}),
    ] {
        assert_eq!(
            policy(
                "merge-queue-acquire",
                json!({
                    "repo":"demo","body":body,"role":"router","principal":"fixture","now":5,"rows":[]
                })
            )["refusal"][0],
            "validation"
        );
    }
}

#[allow(dead_code)]
#[path = "../../test_support/python.rs"]
mod test_python;

test_python::embedded_python_scope!(
    crate::test_python::checkout_source,
    "PG_KEEPER_POLICY_BIN" = env!("CARGO_BIN_EXE_plangraph")
);

/// Use the policy protocol that Keeper runs within a lease transaction.
fn policy(action: &str, request: Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["keeper-policy", action])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Retries cannot jump earlier tickets; stale and unready heads cannot block a grant.
#[test]
fn fifo_uses_first_wait_and_reports_each_grant() {
    let mut state = Value::Null;
    let mut step = |key: &str, head: char, now, held, ready| {
        let result = policy(
            "merge-queue",
            json!({
                "state": state, "now": now, "ttl": 10, "held": held, "same_owner": false,
                "ticket": {"batch_key":key, "head":head.to_string().repeat(40), "ready":ready}
            }),
        );
        state = result["state"].clone();
        result
    };
    assert_eq!(step("A", 'a', 100, true, true)["waiting"]["position"], 1);
    assert_eq!(step("B", 'b', 101, true, true)["waiting"]["position"], 2);
    assert_eq!(step("C", 'c', 102, true, true)["waiting"]["position"], 3);
    assert_eq!(step("C", 'c', 103, false, true)["waiting"]["position"], 3);
    assert_eq!(step("C", 'c', 104, false, true)["waiting"]["position"], 3);
    assert!(step("A", 'a', 105, false, true)["waiting"].is_null());
    assert!(step("B", 'b', 106, false, true)["waiting"].is_null());
    assert!(step("C", 'c', 107, false, true)["waiting"].is_null());
    step("OLD", 'd', 110, true, true);
    step("NOT-READY", 'e', 118, true, false);
    step("NEXT", 'f', 119, true, true);
    assert!(step("NEXT", 'f', 121, false, true)["waiting"].is_null());
    let report = policy("merge-queue-report", json!({"state":state,"now":121}));
    assert_eq!(report["longest_wait_s"], 5);
    assert_eq!(
        report["grants"]
            .as_array()
            .unwrap()
            .iter()
            .map(|grant| {
                (
                    grant["batch_key"].as_str().unwrap(),
                    grant["wait_s"].as_u64().unwrap(),
                )
            })
            .collect::<Vec<_>>(),
        [("A", 5), ("B", 5), ("C", 5), ("NEXT", 2)]
    );
    keeper_transaction();
    #[cfg(unix)]
    exact_ready_head();
}

/// Exercise the lander's forge checks at the ordinary CLI entry point.
#[cfg(unix)]
fn exact_ready_head() {
    let dir = tempfile::tempdir().unwrap();
    pg_worker_core::executable_test_support::write_executable(
        dir.path().join("gh"),
        r#"#!/bin/sh
case "$1 $2" in
  'pr view')
    head="$FIXTURE_HEAD"
    if [ -f "$FIXTURE_CHECKED" ] && [ "$FIXTURE_FLIP" = yes ]; then head="$FIXTURE_OTHER"; fi
    printf '{"state":"OPEN","isDraft":false,"headRefOid":"%s"}\n' "$head"
    ;;
  'pr checks')
    case " $* " in *' --json '*) exit 1 ;; esac
    : > "$FIXTURE_CHECKED"
    printf '%s\t%s\t%s\t%s\t%s\n' "$FIXTURE_CHECK_NAME" "$FIXTURE_BUCKET" 0 'https://example.invalid/run' ''
    ;;
  *) exit 23 ;;
esac
"#,
    );
    let head = "a".repeat(40);
    let run = |flip, batch_status: &str, name, bucket, checks: Option<&str>| {
        let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .args(["landing", "ready-lease"])
            .env("PATH", dir.path())
            .env("FIXTURE_HEAD", &head)
            .env("FIXTURE_OTHER", "b".repeat(40))
            .env("FIXTURE_FLIP", flip)
            .env("FIXTURE_CHECK_NAME", name)
            .env("FIXTURE_BUCKET", bucket)
            .env(
                "FIXTURE_CHECKED",
                dir.path().join(format!("{flip}-{batch_status}")),
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!([{"repo":"fixture/project","pr":12,"head":(batch_status == "pushed").then_some(&head),"name":"batch","plan":"stable","status":batch_status},12,checks]);
        child
            .stdin
            .take()
            .unwrap()
            .write_all(request.to_string().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    };
    let good = run("no", "pushed", "ci", "pass", None);
    assert!(
        good.status.success(),
        "{}",
        String::from_utf8_lossy(&good.stderr)
    );
    let ready: Value = serde_json::from_slice(&good.stdout).unwrap();
    assert_eq!(
        ready["ticket"],
        json!({"batch_key":"stable","head":head,"ready":true})
    );
    let changed = run("yes", "pushed", "ci", "pass", None);
    assert!(!changed.status.success());
    assert!(String::from_utf8_lossy(&changed.stderr).contains("changed while reading its checks"));
    let mut journal = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["landing", "journal-body"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    journal
        .stdin
        .take()
        .unwrap()
        .write_all(
            json!({"action":"acquire","repo":ready,"owner":"0".repeat(32)})
                .to_string()
                .as_bytes(),
        )
        .unwrap();
    let journal = journal.wait_with_output().unwrap();
    assert!(journal.status.success());
    let wire: Value = serde_json::from_slice(&journal.stdout).unwrap();
    assert_eq!(wire["repo"], "fixture/project");
    let ticket: Value = serde_json::from_str(
        wire["owner"]
            .as_str()
            .unwrap()
            .strip_prefix("pg-fifo:")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(ticket["ticket"], ready["ticket"]);
    let built = run("no", "built", "ci", "pass", None);
    assert!(!built.status.success());
    assert!(String::from_utf8_lossy(&built.stderr).contains("push it first"));
    assert!(!dir.path().join("no-built").exists());
    assert!(!run("no", "pushed", "ci\tpass", "fail", Some("ci"))
        .status
        .success());
    assert!(
        run("no", "pushed", "ci\textra", "skipping", Some("ci\textra"))
            .status
            .success()
    );
}

/// Drive the live Python adapter through the real Rust policy binary.
fn keeper_transaction() {
    use pyo3::{prelude::*, types::*};
    embedded_python::with_source(|py| {
        let sqlite = py.import("sqlite3")?;
        let conn = sqlite.call_method1("connect", (":memory:",))?;
        conn.setattr("row_factory", sqlite.getattr("Row")?)?;
        conn.call_method1("execute", ("CREATE TABLE merge_locks(repo TEXT PRIMARY KEY, token INTEGER, owner TEXT, expires_at INTEGER)",))?;
        let types = py.import("types")?.getattr("SimpleNamespace")?;
        let identity = PyDict::new(py);
        identity.set_item("name", "fixture")?;
        identity.set_item("role", "router")?;
        let principal = types.call((), Some(&identity))?;
        let fields = PyDict::new(py);
        let connection = conn.clone().unbind();
        let write = PyCFunction::new_closure(py, None, None, move |args, _| {
            connection.clone_ref(args.py())
        })?;
        let role = PyCFunction::new_closure(py, None, None, |_, _| ())?;
        fields.set_item("conn", conn)?;
        fields.set_item("_write", write)?;
        fields.set_item("_require_role", role)?;
        let store = types.call((), Some(&fields))?;
        let mixin = py
            .import("plangraph.keeper.store_merge_locks")?
            .getattr("MergeLocksMixin")?;
        let json = py.import("json")?;
        let body = |value: Value| json.call_method1("loads", (value.to_string(),));
        let repo = "fixture/project";
        let acquire = |owner: &str, now| -> PyResult<Bound<'_, PyAny>> {
            mixin.call_method1(
                "_lock_acquire",
                (
                    &store,
                    &principal,
                    repo,
                    body(json!({"owner":owner,"ttl_s":60}))?,
                    now,
                ),
            )
        };
        let release = |fence: &Bound<'_, PyAny>, now| -> PyResult<()> {
            mixin.call_method1("_lock_release", (&store, &principal, repo, fence, now))?;
            Ok(())
        };
        let ticket = |batch_key: &str, nonce: char| {
            format!(
                "pg-fifo:{}",
                json!({
                    "owner":nonce.to_string().repeat(32),
                    "ticket":{"head":"a".repeat(40),"batch_key":batch_key,"ready":true}
                })
            )
        };
        let active = acquire("legacy", 99)?;
        let first = ticket("first", 'a');
        let second = ticket("second", 'b');
        let refused = |principal: &Bound<'_, PyAny>, repo, owner, expected: &str| -> PyResult<()> {
            let result = mixin.call_method1(
                "_lock_acquire",
                (
                    &store,
                    principal,
                    repo,
                    body(json!({"owner":owner,"ttl_s":60}))?,
                    99,
                ),
            );
            let error = result.unwrap_err();
            assert_eq!(
                error.value(py).getattr("code")?.extract::<String>()?,
                expected
            );
            Ok(())
        };
        let worker = types.call((), Some(&identity))?;
        worker.setattr("role", "worker")?;
        refused(&worker, repo, first.as_str(), "forbidden")?;
        refused(&principal, repo, "pg-fifo:{}", "validation")?;
        refused(
            &principal,
            "@merge-waits/fixture/project",
            "normal",
            "validation",
        )?;
        let position = |response: Bound<'_, PyAny>| -> PyResult<u64> {
            response
                .get_item("waiting")?
                .get_item("position")?
                .extract()
        };
        assert_eq!(position(acquire(&first, 100)?)?, 1);
        assert_eq!(position(acquire(&second, 101)?)?, 2);
        release(&active, 102)?;
        assert_eq!(position(acquire(&second, 103)?)?, 2);
        let first = acquire(&first, 104)?;
        assert_eq!(first.get_item("token")?.extract::<u64>()?, 2);
        release(&first, 105)?;
        assert_eq!(
            acquire(&second, 106)?.get_item("token")?.extract::<u64>()?,
            3
        );
        let report = mixin.call_method1(
            "_land",
            (
                &store,
                &principal,
                body(json!({"action":"lock-waits","repo":repo}))?,
                107,
            ),
        )?;
        assert_eq!(report.get_item("longest_wait_s")?.extract::<u64>()?, 5);
        Ok(())
    });
}
