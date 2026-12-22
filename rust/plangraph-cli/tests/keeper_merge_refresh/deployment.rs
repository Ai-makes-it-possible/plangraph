use pg_worker_core::test_postgres::{self, Fixture};
use plangraph_cli::keeper_deployment_schema::INSTALL;
use postgres::{Client, NoTls};
use std::{
    process::Command,
    time::{Duration, Instant},
};

#[path = "deployment/native.rs"]
mod native;

/// Seed minimal legacy relations so the additive DDL and write fence run in PostgreSQL.
#[test]
fn deployed_edge_gates_ready_and_claim_database_fence() {
    let python = super::test_python::command();
    let path = python
        .get_envs()
        .find_map(|(name, value)| (name == "PATH").then_some(value).flatten());
    let authorized = test_postgres::authorized_dsn();
    let fixture = if authorized.is_some() {
        None
    } else {
        let Some(tools) = path.and_then(test_postgres::tools) else {
            eprintln!("SKIP deployed-edge fixture: no local PostgreSQL server tools or authorized test DSN");
            return;
        };
        Some(
            Fixture::start(&tools, Instant::now() + Duration::from_secs(90), |path| {
                Command::new(path)
            })
            .unwrap(),
        )
    };
    let dsn = authorized
        .as_deref()
        .or_else(|| fixture.as_ref().map(Fixture::dsn))
        .unwrap();
    let mut db = Client::connect(dsn, NoTls).unwrap();
    let mut transaction = db.transaction().unwrap();
    let identity = tempfile::tempdir().unwrap();
    let name = identity
        .path()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>();
    let schema = format!("keeper_deploy_fixture_{name}");
    transaction
        .batch_execute(&format!(
            r#"CREATE SCHEMA "{schema}"; SET LOCAL search_path TO "{schema}""#
        ))
        .unwrap();
    transaction.batch_execute(r#"
        CREATE TABLE items(key TEXT PRIMARY KEY, epoch BIGINT, state TEXT);
        CREATE TABLE edges(src TEXT,dst TEXT,PRIMARY KEY(src,dst));
        CREATE TABLE events(seq BIGINT PRIMARY KEY,key TEXT,type TEXT);
        INSERT INTO items VALUES ('demo:TARGET',1,'done'),('demo:LANE',0,'open'),('demo:LEGACY',0,'open');
        INSERT INTO edges VALUES ('demo:LANE','demo:TARGET'),('demo:LEGACY','demo:TARGET');
        INSERT INTO events VALUES (1,'demo:TARGET','review_passed');
    "#).unwrap();
    transaction.batch_execute(INSTALL).unwrap();
    let legacy: String = transaction
        .query_one("SELECT state FROM items WHERE key='demo:TARGET'", &[])
        .unwrap()
        .get(0);
    let historical: String = transaction
        .query_one(
            "SELECT disposition FROM keeper_current_deployment WHERE key='demo:TARGET'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(legacy, "done");
    assert_eq!(historical, "unknown");
    transaction
        .batch_execute("INSERT INTO keeper_deployed_edges VALUES ('demo:LANE','demo:TARGET')")
        .unwrap();
    transaction
        .batch_execute("UPDATE items SET state='claimed' WHERE key='demo:LEGACY'")
        .unwrap();
    let mut trial = transaction.transaction().unwrap();
    let refusal = trial
        .batch_execute("UPDATE items SET state='claimed' WHERE key='demo:LANE'")
        .unwrap_err();
    assert_eq!(
        refusal.as_db_error().unwrap().message(),
        "unfinished deployed dependency"
    );
    trial.rollback().unwrap();
    transaction
        .batch_execute(
            "UPDATE keeper_deployment SET disposition='deployed' WHERE key='demo:TARGET'",
        )
        .unwrap();
    transaction
        .batch_execute("UPDATE items SET state='claimed' WHERE key='demo:LANE'")
        .unwrap();
    transaction.rollback().unwrap();
}

/// Invalid named requests fail locally, before any network or apply can run.
#[test]
fn named_close_requires_explicit_mode() {
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["merge-close", "--key", "demo:A", "--decision", "D-42"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("requires exactly one"));
}
