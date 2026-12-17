#![cfg(unix)]

#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::process::Command;

const CAP: &str = "PG_RULE_HOST_WORKER_CAP_COUNT";
const MEMORY: &str = "PG_RULE_HOST_MEMORY_FLOOR_MIB";

// The Python door remains the entry point for the store. Rust owns the fixture
// inputs and assertions, and each invocation gets an explicit disposable schema.
const STORE: &str = r#"
import contextlib, json, os, sys
import psycopg
from psycopg import sql
from plangraph.keeper import auth, db, placement_rules_bridge, placement_rules_report
from plangraph.keeper import store_placement_rules
from plangraph.keeper.errors import Refused
from plangraph.keeper.store import Store

schema, operations = sys.argv[1], json.loads(sys.argv[2])
dsn = os.environ['PG_DSN']
result = []
try:
    with contextlib.closing(db.open_db('unused', backend='postgres', dsn=dsn, schema=schema, create=True)) as conn:
        store = Store(conn)
        auth.add_principal(conn, 'router', 'router', ['project'])
        auth.add_principal(conn, 'reader', 'worker', ['project'])
        router = auth.Principal('router', 'router', ['project'])
        reader = auth.Principal('reader', 'worker', ['project'])
        in_write = []
        original_write = store._write
        @contextlib.contextmanager
        def tracked_write():
            in_write.append(True)
            try:
                with original_write():
                    yield
            finally:
                in_write.pop()
        for op, arg in operations:
            try:
                if op == 'report':
                    result.append(store.placement_rules_report(router))
                elif op == 'raw':
                    result.append(store.placement_rules(router))
                elif op == 'edit':
                    result.append(store.edit_placement_rule(router, arg))
                elif op == 'specs':
                    result.append([store.placement_rule_specs(reader), placement_rules_bridge.call_rules({'op': 'specs'})['specs']])
                elif op == 'audit':
                    result.append(store.placement_rule_audit(router, since=arg))
                elif op == 'insert':
                    conn.execute('INSERT INTO placement_rule_values(scope,host,key,value) VALUES(?,?,?,?)', arg)
                    result.append(None)
                elif op == 'max_bytes':
                    placement_rules_report.MAX_SNAPSHOT_BYTES = arg
                    result.append(None)
                elif op == 'internal':
                    with store._write():
                        result.append(store._placement_rules_projection())
                elif op == 'principals':
                    for principal in [reader, auth.RunPrincipal('run:fixture', 'worker'),
                                      auth.OversightPrincipal('reader', 'worker', ['project']),
                                      auth.Principal('system', 'system')]:
                        for method in [store.placement_rule_specs, store.placement_rules_report]:
                            try:
                                method(principal)
                                result.append(True)
                            except Refused:
                                result.append(False)
                elif op == 'observe':
                    requests = []
                    call = placement_rules_report.call_rules
                    def observe(request):
                        requests.append([bool(in_write), request['process'], request['env_file']])
                        return call(request)
                    store._write = tracked_write
                    placement_rules_report.call_rules = observe
                    build = store_placement_rules.build_report
                    def update_after_snapshot(snapshot):
                        store.edit_placement_rule(router, arg)
                        return build(snapshot)
                    store_placement_rules.build_report = update_after_snapshot
                    result.append([store.placement_rules_report(router), requests, store.placement_rules(router)])
            except Refused as error:
                result.append({'refused': str(error)})
    print(json.dumps(result))
finally:
    with psycopg.connect(dsn, autocommit=True) as admin:
        admin.execute(sql.SQL('DROP SCHEMA IF EXISTS {} CASCADE').format(sql.Identifier(schema)))
"#;

fn run(command: &mut Command) -> Option<Value> {
    let output = command.output().unwrap();
    if output.status.code() == Some(77) {
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        return None;
    }
    assert!(
        output.status.success(),
        "fixture failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Some(serde_json::from_slice(&output.stdout).unwrap())
}

fn fixture(operations: Value) -> Option<Value> {
    let dir = tempfile::Builder::new()
        .prefix("placement_report_")
        .tempdir()
        .unwrap();
    let schema = dir
        .path()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .to_ascii_lowercase();
    let binary = std::env::var_os("NEXTEST_BIN_EXE_pg-placement-rules")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_pg-placement-rules").into());
    let mut command = keeper_postgres::command()?;
    command
        .args([STORE, &schema, &operations.to_string()])
        .env("PG_PLACEMENT_RULES_BIN", binary)
        .env(CAP, "99")
        .env("PLACEMENT_REPORT_TEST_SECRET", "private-fixture-data");
    run(&mut command)
}

fn edit(revision: usize, key: &str, value: &str, scope: Value) -> Value {
    json!({"key":key, "value":value, "scope":scope, "expected_revision":revision, "rollback_of":null})
}

/// Exercise the authorization and exact serialized-size contracts without PostgreSQL.
#[test]
fn keeper_placement_report_offline_contract() {
    placement_report_auth_door_is_registered();
    non_ascii_host_fits_the_exact_projection_request_limit();
}

/// Exercise the projection across edits, observations, refusals and the audit log.
#[test]
fn keeper_placement_report_postgres_contract() {
    keeper_placement_report_reads_seeded_and_overridden_values();
    keeper_placement_reports_observe_auth_transactions_and_empty_host_env();
    keeper_placement_report_refuses_malformed_stored_or_submitted_values();
    keeper_placement_report_edit_boundaries_are_atomic();
}

/// Check every class cap independently of the order of the report's keys.
fn assert_class_caps(report: &Value, expected: [i64; 2]) {
    let mut caps: Vec<_> = report["classes"]
        .as_object()
        .unwrap()
        .values()
        .map(|class| class["values"][CAP].as_i64().unwrap())
        .collect();
    caps.sort_unstable();
    assert_eq!(caps, expected);
}

#[test]
fn keeper_placement_report_reads_seeded_and_overridden_values() {
    let Some(rows) = fixture(json!([
        ["report", null],
        ["edit", edit(0, CAP, "7", json!("Fleet"))],
        ["edit", edit(1, CAP, "8", json!({"Host":"dispatch_vm"}))],
        ["edit", edit(2, MEMORY, "7000", json!({"Host":"other"}))],
        ["report", null],
        ["internal", null],
        ["specs", null],
    ])) else {
        return;
    };
    let defaults = &rows[0];
    assert_eq!(defaults["fleet"]["values"], json!({(MEMORY):6144, (CAP):6}));
    assert_eq!(defaults["classes"]["dispatch_vm"]["values"][CAP], 4);
    assert_class_caps(defaults, [4, 5]);
    assert_eq!(defaults["hosts"], json!({}));
    assert!(defaults["specs"]
        .as_array()
        .unwrap()
        .iter()
        .any(|spec| spec["name"] == "HostMemoryFloor" && spec["alarm"] == 3000));
    let report = &rows[4];
    assert_eq!(report["context"], "keeper_only");
    assert_eq!(report["source"], "keeper");
    assert_eq!(report["revision"], 3);
    assert_eq!(report["fleet"]["values"][CAP], 7);
    assert_class_caps(report, [7, 7]);
    assert_eq!(report["hosts"]["dispatch_vm"]["values"][CAP], 8);
    assert_eq!(
        report["hosts"]["dispatch_vm"]["sources"][CAP],
        "keeper_host"
    );
    assert_eq!(report["hosts"]["other"]["values"][CAP], 7);
    assert_eq!(report["hosts"]["other"]["sources"][CAP], "keeper_fleet");
    assert_eq!(report, &rows[5]);
    assert_eq!(report["specs"], rows[6][0]);
    assert_eq!(report["specs"], rows[6][1]);
}

#[test]
fn keeper_placement_report_refuses_malformed_stored_or_submitted_values() {
    let mut inputs = vec![];
    for host in ["", "   ", "\0", "\u{85}", &"a".repeat(65), &"é".repeat(33)] {
        inputs.push(json!(["edit", edit(0, CAP, "4", json!({"Host":host}))]));
        inputs.push(json!(["raw", null]));
    }
    let Some(rows) = fixture(json!(inputs)) else {
        return;
    };
    for pair in rows.as_array().unwrap().as_chunks::<2>().0 {
        assert!(pair[0]["refused"]
            .as_str()
            .unwrap()
            .contains("rules_invalid"));
        assert_eq!(pair[1]["revision"], 0);
    }
    for (scope, host, key, value) in [
        ("fleet", "", CAP, "bad"),
        ("host", "fixture", CAP, "bad"),
        ("host", "fixture", "UNKNOWN", "4"),
        ("host", "\u{7f}", CAP, "4"),
    ] {
        let rows = fixture(json!([
            ["insert", [scope, host, key, value]],
            ["report", null]
        ]))
        .unwrap();
        assert!(rows[1]["refused"]
            .as_str()
            .unwrap()
            .contains("rules_invalid"));
    }
}

#[test]
fn keeper_placement_reports_observe_auth_transactions_and_empty_host_env() {
    let Some(rows) = fixture(json!([
        ["principals", null],
        [
            "observe",
            edit(0, MEMORY, "7000", json!({"Host":"dispatch_vm"}))
        ]
    ])) else {
        return;
    };
    assert_eq!(
        &rows.as_array().unwrap()[..8],
        &[true, true, false, false, false, false, false, false].map(Value::from)
    );
    let observed = &rows[8];
    assert_eq!(observed[0]["revision"], 0);
    assert_eq!(observed[0]["fleet"]["values"][CAP], 6);
    assert_class_caps(&observed[0], [4, 5]);
    assert_eq!(
        observed[1],
        json!([[false, {}, {}], [false, {}, {}], [false, {}, {}]])
    );
    assert_eq!(observed[2]["revision"], 1);
    assert!(!rows.to_string().contains("private-fixture-data"));
}

#[test]
fn keeper_placement_report_edit_boundaries_are_atomic() {
    let mut operations: Vec<_> = (0..128)
        .map(|index| {
            json!([
                "edit",
                edit(index, CAP, "4", json!({"Host":format!("fixture-{index}")}))
            ])
        })
        .collect();
    let hosts = (0..128)
        .map(|index| (format!("fixture-{index}"), json!({(CAP):"4"})))
        .collect::<serde_json::Map<_, _>>();
    let exact = json!({"revision":129,"fleet":{(CAP):"4"},"hosts":hosts})
        .to_string()
        .len();
    operations.extend([
        json!(["raw", null]),
        json!(["edit", edit(128, CAP, "4", json!({"Host":"overflow"}))]),
        json!(["raw", null]),
        json!(["audit", 128]),
        json!(["max_bytes", exact - 1]),
        json!(["edit", edit(128, CAP, "4", json!("Fleet"))]),
        json!(["raw", null]),
        json!(["max_bytes", exact]),
        json!(["edit", edit(128, CAP, "4", json!("Fleet"))]),
    ]);
    let Some(rows) = fixture(json!(operations)) else {
        return;
    };
    assert!(rows[129]["refused"]
        .as_str()
        .unwrap()
        .contains("rules_invalid"));
    assert_eq!(rows[128], rows[130]);
    assert_eq!(rows[131]["events"], json!([]));
    assert!(rows[133]["refused"]
        .as_str()
        .unwrap()
        .contains("rules_invalid"));
    assert_eq!(rows[128], rows[134]);
    assert_eq!(rows[136]["revision"], 129);
}

#[test]
fn placement_report_auth_door_is_registered() {
    let mut command = test_python::command();
    command.current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).args([
        "-c", "import json; from tools.ci_commit_gate import AUTH_DOOR_PATHS; print(json.dumps(AUTH_DOOR_PATHS))",
    ]);
    let paths = run(&mut command).unwrap();
    assert!(paths.as_array().unwrap().iter().any(|path| path
        .as_str()
        .is_some_and(|pattern| pattern.trim_end_matches('*')
            == "src/plangraph/keeper/placement_rules_report.py"
            || pattern == "src/plangraph/keeper/*")));
}

#[test]
fn non_ascii_host_fits_the_exact_projection_request_limit() {
    use std::process::Stdio;

    let host = "é".repeat(32);
    let mut snapshot = json!({"revision":0,"fleet":{},"hosts":{(&host):{}},"padding":""});
    let request = json!({"op":"report","snapshot":snapshot,"host_class":"dispatch_vm",
        "host_id":host,"process":{},"env_file":{}});
    // Python's ASCII JSON expands each é from two to six bytes. It appears
    // in the host map and in the report envelope's host_id.
    let escaped = request.to_string().len() + 2 * 32 * 4 + 1;
    snapshot["padding"] = json!("x".repeat(1024 * 1024 - escaped));
    for expected in [0, 2] {
        let mut child = test_python::command()
            .args([
                "-c",
                r#"
import json, sys
from plangraph.keeper.placement_rules_report import bounded_snapshot
from plangraph.keeper.errors import Refused
try:
    bounded_snapshot(json.load(sys.stdin))
except Refused:
    raise SystemExit(2)
"#,
            ])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        serde_json::to_writer(child.stdin.take().unwrap(), &snapshot).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(expected));
        snapshot["padding"] = json!(format!("{}x", snapshot["padding"].as_str().unwrap()));
    }
}
