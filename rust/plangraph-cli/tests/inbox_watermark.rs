#![cfg(unix)]

#[path = "../../test_support/python.rs"]
mod test_python;

use postgres::{Client, NoTls};
use serde_json::{json, Value};
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

struct Schema {
    db: Client,
    name: String,
}

impl Drop for Schema {
    fn drop(&mut self) {
        let _ = self
            .db
            .batch_execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.name));
    }
}

struct Keeper(Child);

impl Drop for Keeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Wait for the daemon to publish its ephemeral port, or report early startup failure.
fn bound_port(keeper: &mut Keeper, ready: &Path) -> u64 {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        match std::fs::read(ready) {
            Ok(data) => {
                return serde_json::from_slice::<Value>(&data).unwrap()["port"]
                    .as_u64()
                    .unwrap()
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => panic!("read keeper readiness file: {error}"),
        }
        assert!(
            keeper.0.try_wait().unwrap().is_none(),
            "keeper exited before binding"
        );
        assert!(
            Instant::now() < deadline,
            "keeper did not bind within 15 seconds"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A live missing relation returns the public 503 response without database details.
#[test]
fn unreadable_projection_tables_return_service_unavailable() {
    let Some(dsn) = std::env::var_os("PLANGRAPH_TEST_PG_DSN") else {
        eprintln!("SKIP inbox watermark fixture: no PostgreSQL test DSN");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let ready = dir.path().join("ready.json");
    let config = dir.path().join("keeper.json");
    let mut schema = Schema {
        db: Client::connect(dsn.to_str().unwrap(), NoTls).expect("connect to PostgreSQL fixture"),
        name: format!("inbox_{}", hex_nonce()),
    };
    let config_file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&config)
        .unwrap();
    serde_json::to_writer(
        config_file,
        &json!({"backend": "postgres", "pg_schema": schema.name}),
    )
    .unwrap();
    let init = test_python::command()
        .args(["-m", "plangraph.keeper.cli", "--config"])
        .arg(&config)
        .args(["admin", "init", "--router", "fixture"])
        .env("PG_DSN", &dsn)
        .output()
        .unwrap();
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );
    let stdout = String::from_utf8(init.stdout).unwrap();
    let token = stdout
        .lines()
        .find_map(|line| line.strip_prefix("router fixture token (shown once): "))
        .expect("fixture router token");
    let mut keeper = Keeper(
        test_python::command()
            .args(["-m", "plangraph.keeper.daemon", "--config"])
            .arg(&config)
            .args(["--port", "0", "--ready-file"])
            .arg(&ready)
            .env("PG_DSN", &dsn)
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let base = format!("http://127.0.0.1:{}", bound_port(&mut keeper, &ready));
    let agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(5)))
        .build()
        .new_agent();
    let get = |route| {
        agent
            .get(format!("{base}/v1/{route}"))
            .header("Authorization", format!("Bearer {token}"))
            .call()
            .unwrap()
    };
    assert_eq!(get("projector_watermark").status().as_u16(), 200);
    for table in ["projector_watermark", "projector_alarms"] {
        let name = &schema.name;
        schema
            .db
            .batch_execute(&format!(
                "ALTER TABLE {name}.{table} RENAME TO unavailable_table"
            ))
            .unwrap();
        let mut response = get("projector_watermark");
        let body = response.body_mut().read_json::<Value>().unwrap();
        assert_eq!(response.status().as_u16(), 503, "{table}: {body}");
        assert_eq!(
            body,
            json!({"error": "unavailable", "msg": "projector watermark unavailable"})
        );
        if table == "projector_alarms" {
            let mut alarms = get("alarms");
            assert_eq!(alarms.status().as_u16(), 200);
            let body: Value = alarms.body_mut().read_json().unwrap();
            assert_eq!(body["alarms"], json!([]));
            let error = body["error"].as_str().unwrap();
            let kind = error.strip_prefix("alarms unreadable: ").unwrap();
            assert!(!kind.is_empty() && kind.bytes().all(|byte| byte.is_ascii_alphabetic()));
            assert_eq!(body.as_object().unwrap().len(), 2);
        }
        schema
            .db
            .batch_execute(&format!(
                "ALTER TABLE {name}.unavailable_table RENAME TO {table}"
            ))
            .unwrap();
    }
    assert_eq!(get("projector_watermark").status().as_u16(), 200);
}

/// Use a unique valid SQL identifier for each fixture schema.
fn hex_nonce() -> String {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).unwrap();
    format!("{:016x}", u64::from_ne_bytes(bytes))
}
