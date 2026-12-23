//! Run the protected migration command with real psycopg and a disposable schema.
#[path = "migration/fixture.rs"]
mod fixture;

use super::{fs, json};
use fixture::Protected;
use postgres::{Client, NoTls};
use std::process::Output;

fn succeeded(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn refused(output: Output, reason: &str) {
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(reason), "{stderr}");
}

const DEPLOYMENT: [&str; 2] = ["--deployment-state", "--apply"];
const UP: [&str; 2] = ["--revert-close", "--apply"];
const DOWN: [&str; 2] = ["--revert-close", "--rollback"];

#[test]
fn deployment_migration_apply_uses_real_psycopg_connection_info() {
    let Some(protected) = Protected::new() else {
        return;
    };
    refused(
        protected.restart(DEPLOYMENT, "D-43", false),
        "superseded or withdrawn",
    );
    fs::remove_file(protected.marker()).unwrap();
    refused(
        protected.restart(DEPLOYMENT, "D-42", false),
        "hold marker is required",
    );
    fs::write(protected.marker(), "").unwrap();
    succeeded(protected.restart(DEPLOYMENT, "D-42", false));
    let archive = protected.keeper.root.path().join("archive");
    assert!(fs::read_to_string(archive.join("keeper-schema-ledger.txt"))
        .unwrap()
        .contains("verified=yes"));
    assert!(fs::read_to_string(archive.join("contents"))
        .unwrap()
        .contains("schema_migrations"));
    let mut reader = Client::connect(&protected.runtime_dsn, NoTls).unwrap();
    let version = reader
        .query_one(
            &format!(
                "SELECT MAX(version) FROM {}.schema_migrations",
                protected.keeper.schema
            ),
            &[],
        )
        .unwrap()
        .get::<_, i32>(0);
    assert_eq!(version, 30);
    reader
        .query_one(
            &format!(
                "SELECT count(*) FROM {}.keeper_current_deployment",
                protected.keeper.schema
            ),
            &[],
        )
        .unwrap();
    let failed = protected.restart(DEPLOYMENT, "D-42", true);
    assert!(!failed.status.success());
    let stderr = String::from_utf8_lossy(&failed.stderr);
    for reason in [
        "start Keeper after native migration",
        "keep Keeper quiesced after failed migration startup",
        "Keeper may still be running",
    ] {
        assert!(stderr.contains(reason), "{stderr}");
    }
    assert!(protected
        .keeper
        .root
        .path()
        .join("stop-attempted")
        .is_file());
}

#[test]
fn close_reversal_migration_goes_up_and_down_around_a_reverted_item() {
    let Some(mut protected) = Protected::new() else {
        return;
    };
    refused(
        protected.restart(UP, "D-45", false),
        "preceding schema version",
    );
    succeeded(protected.restart(DEPLOYMENT, "D-42", false));
    assert!(succeeded(protected.restart(DOWN, "D-45", false)).contains("not_installed"));
    refused(protected.restart(UP, "D-42", false), "MIGRATION 31");
    // After a failed start the Keeper is stopped before the receipt is written.
    let receipt = protected.keeper.root.path().join("receipt");
    let failed = protected
        .command("reversal", UP, "D-45", true)
        .env("KEEPER_FIXTURE_RECEIPT", &receipt)
        .stdout(fs::File::create(&receipt).unwrap())
        .status()
        .unwrap();
    assert!(!failed.success(), "{failed}");
    assert!(fs::read_to_string(&receipt)
        .unwrap()
        .contains("\"installed\""));
    let stopped = protected.keeper.root.path().join("stop-attempted");
    assert_eq!(fs::read_to_string(stopped).unwrap().trim(), "0");

    // A decision added without an event: the dump of the apply cannot restore it, so the
    // rollback makes its own, although one of the same event number is there.
    protected
        .keeper
        .db
        .execute(
            "INSERT INTO decisions(id,ts,actor,kind,text,closes,waives) VALUES
             ('D-77','2026-01-01T00:00:00Z','fixture','operator','added since','[]','[]')",
            &[],
        )
        .unwrap();
    let down = protected
        .command("reversal", DOWN, "D-45", false)
        .output()
        .unwrap();
    assert!(succeeded(down).contains("rolled_back"));
    let archive = protected.keeper.root.path().join("reversal");
    let ledger = fs::read_to_string(archive.join("keeper-schema-ledger.txt")).unwrap();
    let kept: Vec<_> = ledger
        .lines()
        .map(|line| {
            let (_, dump) = line.split_once(" file=").unwrap();
            let mut restore = super::Command::new("pg_restore");
            protected.keeper.python_env(&mut restore);
            let output = restore
                .args(["--data-only", "--table=decisions", "--file=-"])
                .arg(archive.join(dump))
                .output()
                .unwrap();
            succeeded(output).contains("D-77")
        })
        .collect();
    assert_eq!(kept, [false, true], "{ledger}");

    // A receipt that cannot be written still leaves the service started.
    let started = protected.keeper.root.path().join("start-attempted");
    fs::remove_file(&started).unwrap();
    let full = fs::OpenOptions::new()
        .write(true)
        .open("/dev/full")
        .unwrap();
    let status = protected
        .command("again", UP, "D-45", false)
        .stdout(full)
        .status()
        .unwrap();
    assert!(status.success() && started.is_file(), "{status}");
    assert!(succeeded(protected.restart(UP, "D-45", false)).contains("already_installed"));
    assert_eq!(protected.version(), 31);
    assert!(succeeded(protected.restart(DEPLOYMENT, "D-42", false)).contains("already_installed"));

    let keeper = &mut protected.keeper;
    keeper.start();
    keeper.define(json!([
        {"project":"demo","id":"ASK","title":"Asked","kind":"question","done_criteria":"Question is answered","note":"no deploy needed: fixture answer"},
        {"project":"demo","id":"GOAL","title":"Finish","kind":"goal","depends_on":["ASK"]}
    ]));
    let answer = json!({"key":"demo:ASK","text":"yes","decision_id":"D-50"});
    let revert = json!({"key":"demo:ASK","decision_id":"D-44","reason":"answered too early"});
    keeper.post("/v1/answer", answer.clone());
    keeper.post("/v1/revert_close", revert.clone());
    keeper.stop();
    refused(protected.restart(DOWN, "D-45", false), "demo:ASK");
    assert_eq!(protected.version(), 31);

    protected.keeper.start();
    protected.keeper.post("/v1/answer", answer.clone());
    protected.keeper.stop();
    assert!(succeeded(protected.restart(DOWN, "D-45", false)).contains("rolled_back"));
    assert_eq!(protected.version(), 30);
    // The closed item stays locked and the route says that its migration is gone.
    protected.keeper.start();
    let (status, refusal) = protected.keeper.request(
        "POST",
        "/v1/revert_close",
        Some(&protected.keeper.router),
        revert.clone(),
    );
    assert_eq!(status, 503, "{refusal}");
    assert_eq!(refusal["msg"], "close reversal migration required");
    protected.keeper.stop();

    succeeded(
        protected
            .command("last", UP, "D-45", false)
            .output()
            .unwrap(),
    );
    assert_eq!(protected.version(), 31);
    protected.keeper.start();
    // The decision has taken this item back once; the next reversal needs another one.
    let mut next = revert;
    next["decision_id"] = json!("D-46");
    let reply = protected.keeper.post("/v1/revert_close", next);
    assert_eq!(reply["already"], false, "{reply}");
}
