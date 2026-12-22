//! Exercise the same report renderer that serves the installed landing CLI.
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, TcpListener},
    process::{Command, Stdio},
    time::Duration,
};

/// Give the CLI an isolated stdin fixture and parse its report.
fn replay(fixture: &Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "landing",
            "report",
            "example/repo",
            "--telemetry",
            "--fixture",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(fixture.to_string().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

/// A trace without observed timing keeps elapsed and idle explicitly unknown.
#[test]
fn telemetry_replays_duplicate_pending_and_terminal_observations_once() {
    let head = "a".repeat(40);
    let row = json!({"repo":"example/repo","batch_key":"one","head":head,
        "stage":"review","attempt":1,"started_at_ms":1000,"ended_at_ms":null,"result":"pending"});
    let mut done = row.clone();
    done["ended_at_ms"] = json!(2000);
    done["result"] = json!("ok");
    let mut conflict = done.clone();
    conflict["ended_at_ms"] = json!(2100);
    let fixture = json!({
        "version":1,"repo":"example/repo","index":{"version":1,"traces":[
            {"batch_key":"one","heads":[head],"receipts":[]}
        ]},"landing":{"one":{"stages":[row,row,done,conflict],"jobs":[],"accepts":[]}},
        "attempts":{"rows":[]},"receipts":[]
    });
    let report = replay(&fixture);
    let trace = &report["traces"][0];
    assert_eq!(trace["conflicts"], 1);
    assert_eq!(trace["known_stage_ms"], Value::Null);
    assert_eq!(trace["ready_to_green_ms"], Value::Null);
    assert_eq!(trace["idle_ms"], Value::Null);
}

/// Preserve historical CI attempt identities and compare both recorded-plan work modes.
#[test]
fn telemetry_replays_historical_attempts_and_both_current_work_modes() {
    let mut historical: Value =
        serde_json::from_str(include_str!("fixtures/landing_report_historical.json")).unwrap();
    for run in ["45581988751", "45588099867", "45591011901"] {
        let fixtures = concat!(env!("CARGO_MANIFEST_DIR"), "/src/land/fixtures");
        let source = std::fs::read_to_string(format!("{fixtures}/go-ci-{run}.json")).unwrap();
        let record: Value = serde_json::from_str(&source).unwrap();
        let batch = format!("train-{}", record["pr"]);
        let jobs = historical["landing"][&batch]["jobs"]
            .as_array_mut()
            .unwrap();
        for job in record["jobs"].as_array().unwrap() {
            let run_conclusion = record["jobs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["name"] == "ci-gate")
                .map(|row| row["conclusion"].clone());
            jobs.push(
                json!({"repo":"example/repo","batch_key":batch,"head":record["head"],
                "run_id":record["run"],"attempt":record["attempt"],"job_id":job["id"],
                "name":job["name"],"conclusion":job["conclusion"],"run_conclusion":run_conclusion,
                "started_at_ms":null,"ended_at_ms":null}),
            );
        }
    }
    let history = replay(&historical);
    let traces = history["traces"].as_array().unwrap();
    assert_eq!(traces.len(), 2);
    assert!(traces
        .iter()
        .all(|row| row["ready_to_green_ms"].is_null() && row["work_mode"].is_null()));
    let repaired = traces.iter().find(|row| row["train_pr"] == 1304).unwrap();
    let attempts = repaired["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|job| {
            (
                job["run_id"].as_u64().unwrap(),
                job["run_conclusion"].as_str().unwrap(),
            )
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        attempts,
        [(45588099867, "failure"), (45591011901, "success")].into()
    );

    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/landing_report_work_modes.json")).unwrap();
    let result = replay(&fixture);
    let traces = result["traces"].as_array().unwrap();
    assert_eq!(traces[0]["work_mode"], "piecewise");
    assert_eq!(traces[1]["work_mode"], "batch");
    assert_eq!(result["uncovered_modes"], json!([]));
    for row in traces {
        assert_eq!(row["ready_to_green_ms"], 4000);
        assert_eq!(row["known_stage_ms"], 4000);
        assert_eq!(row["ci_critical_path"][0]["jobs"][0]["name"], "ci-gate");
        assert_eq!(row["alerts"][0]["action"], "notify");
        assert_eq!(row["slowest_stage"], json!(["ci", 2500]));
    }
    let mut no_usage = fixture;
    no_usage["attempts"]["rows"] = json!([]);
    let without_usage = replay(&no_usage);
    assert_eq!(without_usage["traces"][0]["work_mode"], "piecewise");
    assert_eq!(without_usage["traces"][0]["attempts"], json!([]));
}

/// Restrict last-ten aggregation to dated landed traces and leave absent evidence visible.
#[test]
fn telemetry_scopes_live_reads_and_last_ten_landed_traces() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/landing_report_work_modes.json")).unwrap();
    assert_eq!(replay_live(&fixture), replay(&fixture));
    check_last_ten(fixture);
}

/// Exercise the same ordering and coverage even without a fixture HTTP listener.
#[test]
fn telemetry_replays_last_ten_landed_traces_offline() {
    let fixture: Value =
        serde_json::from_str(include_str!("fixtures/landing_report_work_modes.json")).unwrap();
    check_last_ten(fixture);
}

/// Check dated landing order and null coverage using the offline entry point.
fn check_last_ten(mut fixture: Value) {
    fixture["receipts"] = json!([]);
    let trace = fixture["index"]["traces"][0].clone();
    let rows = fixture["landing"]["current-batch"].clone();
    for index in 10..22 {
        let key = format!("extra-{index}");
        let mut trace = trace.clone();
        trace["batch_key"] = json!(key);
        trace["receipts"] = json!([]);
        fixture["index"]["traces"]
            .as_array_mut()
            .unwrap()
            .push(trace);
        let mut rows = rows.clone();
        rows["train"]["batch_key"] = json!(key);
        rows["train"]["landed_at"] = json!(format!("2026-01-01T00:00:{index}Z"));
        for record in ["stages", "jobs"] {
            for row in rows[record].as_array_mut().unwrap() {
                row["batch_key"] = json!(key);
            }
        }
        fixture["landing"][&key] = rows;
    }
    let result = replay(&fixture);
    assert_eq!(result["latest_landed_count"], 10);
    assert_eq!(result["traces"][0]["batch_key"], "extra-21");
    assert_eq!(result["latest_landed_slowest"], json!(["ci", 25000]));
    assert!(result["traces"][0]["alerts"].as_array().unwrap().is_empty());
    assert!(result["traces"][0]["work_mode"].is_null());
}

/// Serve the existing landing and attempt HTTP requests through the real transports.
fn replay_live(fixture: &Value) -> Value {
    let root = tempfile::tempdir().unwrap();
    let write = |name: &str, data: &[u8]| {
        let path = root.path().join(name);
        std::fs::write(&path, data).unwrap();
        path
    };
    let index = write("trace.json", fixture["index"].to_string().as_bytes());
    for source in ["owners.json", "alerts.json"] {
        let scoped = fixture["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|receipt| receipt["source"] == source)
            .collect::<Vec<_>>();
        write(source, json!(scoped).to_string().as_bytes());
    }
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let facts = fixture.clone();
    let server = std::thread::spawn(move || {
        for n in 0..3 {
            let (mut writer, _) = listener.accept().unwrap();
            writer
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&mut writer);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let request = line.clone();
            let mut token = String::new();
            let mut length = 0;
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((key, value)) = line.split_once(':') {
                    if key.eq_ignore_ascii_case("authorization") {
                        token = value.trim().to_owned();
                    }
                    if key.eq_ignore_ascii_case("content-length") {
                        length = value.trim().parse().unwrap();
                    }
                }
            }
            let body = if n == 2 {
                assert!(request.starts_with("GET /v1/attempts?scope=telemetry&since="));
                assert_eq!(token, "Bearer fixture-reader");
                facts["attempts"].clone()
            } else {
                assert!(request.starts_with("POST /v1/land "));
                assert_eq!(token, "Bearer fixture-router");
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let query: Value = serde_json::from_slice(&body).unwrap();
                assert_eq!(query["repo"], "example/repo");
                assert_eq!(query["action"], "timeline");
                facts["landing"][query["batch_key"].as_str().unwrap()].clone()
            }
            .to_string();
            write!(writer, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",body.len(),body).unwrap();
        }
    });
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "landing",
            "report",
            "example/repo",
            "--telemetry",
            "--trace",
        ])
        .arg(index)
        .env("PG_URL", format!("http://{address}"))
        .env("NO_PROXY", "127.0.0.1")
        .env("PG_TOKEN_FILE", write("primary", b"fixture-router"))
        .env(
            "PG_TELEMETRY_TOKEN_FILE",
            write("reader", b"fixture-reader"),
        )
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    server.join().unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}
