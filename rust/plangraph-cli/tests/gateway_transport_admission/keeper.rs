use serde_json::{json, Value};
use std::process::{Command, Stdio};

fn routing_policy(action: &str, input: &Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["routing-policy", action])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    serde_json::to_writer(child.stdin.take().unwrap(), input).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn phase_assembly_defers_later_overlaps_and_preserves_candidate_evidence() {
    let a = json!({"key":"fixture:A","ready":true,"route":{"legs":["writer"]},
        "start_allowed":true,"findings":[],"write_set":["src/*"]});
    let b = json!({"key":"fixture:B","ready":true,"route":{"legs":["writer"]},
        "start_allowed":true,"shadow_id":11,"write_set":["src/main.rs"]});
    let unavailable = json!({"key":"fixture:C","ready":true,"route":null,
        "start_allowed":true,"route_error":"no candidate"});
    let denied = json!({"key":"fixture:D","ready":true,"route":{"legs":["writer"]},
        "start_allowed":false,"start_reason":"at capacity"});
    let invalid = json!({"key":"fixture:E","ready":false,"route":{"legs":["writer"]},
        "start_allowed":true,"findings":[{"code":"no_check"}]});
    let overlap = json!({"a":"fixture:A","b":"fixture:B","path_a":"src/*","path_b":"src/main.rs"});
    let mut input = json!({
        "phase":"fixture:phase","review_method":{"mode":"batch"},"review_scope":"batch",
        "leg_count":1,"cards":[a,b,unavailable,denied,invalid],"overlaps":[overlap],
        "skipped":[{"key":"fixture:done","why":"already_done"}],
        "busy":[{"key":"fixture:busy","state":"running"}],
    });
    let plan = routing_policy("phase-plan", &input);
    assert_eq!(plan["overlaps"], json!([overlap]));
    assert_eq!(plan["cards"][0]["deferred"], false);
    assert_eq!(plan["cards"][1]["deferred"], true);
    assert_eq!(plan["cards"][1]["shadow_id"], 11);
    assert_eq!(plan["cards"][2]["route_error"], "no candidate");
    assert_eq!(plan["cards"][3]["start_reason"], "at capacity");
    assert_eq!(plan["cards"][4]["findings"], invalid["findings"]);
    assert_eq!(plan["skipped"], input["skipped"]);
    assert_eq!(plan["busy"], input["busy"]);
    assert_eq!(plan["ready"], true);
    assert_eq!(
        routing_policy("phase-startable", &plan),
        json!(["fixture:A"])
    );
    input["cards"] = json!([unavailable, denied, invalid]);
    let idle = routing_policy("phase-plan", &input);
    assert_eq!(idle["blocked"], json!([]));
    assert_eq!(idle["ready"], false);
    input["leg_count"] = json!(0);
    let blocked = routing_policy("phase-plan", &input);
    assert_eq!(blocked["ready"], false);
    assert_eq!(blocked["blocked"], json!(["no opencode leg"]));
}

#[test]
fn installed_benchmark_reader_preserves_catalog_cells_and_legacy_rows() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("catalog.db");
    let request = |path: &std::path::Path| {
        json!({"path":path,
        "columns":[["catalog_benchmarks",{}],["model_benchmarks",{"intelligence":"aa_intelligence","tok_per_s":"verified_tok_per_s"}]],
        "legs":[["fixture","codex"],["unmeasured","codex"]]})
    };
    let absent = routing_policy("benchmark-rows", &request(&path));
    assert!(absent[1][0]
        .as_str()
        .unwrap()
        .contains("cannot read benchmark database"));
    assert!(!path.exists());
    let conn = rusqlite::Connection::open(&path).unwrap();
    conn.execute_batch(
        "CREATE TABLE model_benchmarks(model_id TEXT,intelligence REAL,tok_per_s REAL);
        INSERT INTO model_benchmarks VALUES ('codex/fixture',40,70),('codex/fixture',10,20);",
    )
    .unwrap();
    let legacy = routing_policy("benchmark-rows", &request(&path));
    assert_eq!(legacy[1], json!([]));
    assert_eq!(legacy[0]["codex/fixture"]["benchmark_row_count"], 2);
    assert_eq!(legacy[0]["fixture"]["aa_intelligence"], 40.0);
    assert_eq!(legacy[0]["fixture"]["verified_tok_per_s"], 70.0);
    assert!(legacy[0].get("unmeasured").is_none());
    conn.execute_batch("CREATE TABLE catalog_benchmarks(model_id TEXT,coding_index REAL);
        INSERT INTO catalog_benchmarks VALUES ('codex/fixture',84);
        CREATE VIEW catalog_benchmark_rows AS
         SELECT 'codex/fixture' AS model_id,'high' AS effort,'codex' AS harness,75.0 AS score,0 AS legacy,0.2 AS cost_per_task_usd
         UNION ALL SELECT 'codex/fixture','medium','codex',50.0,1,NULL;").unwrap();
    let current = routing_policy("benchmark-rows", &request(&path));
    let row = &current[0]["fixture"];
    assert_eq!(row["aa_intelligence"], 50.0);
    assert_eq!(row["coding_index"], 84.0);
    assert_eq!(row["benchmark_row_count"], 2);
    assert!(row.get("cost_per_task_usd").is_none());
    assert_eq!(row["benchmark_rows"][0]["effort"], "high");
    assert_eq!(row["benchmark_rows"][0]["score"], 75.0);
}
