use pg_worker_core::test_postgres::{self, Fixture};
use plangraph_cli::{keeper_deployment_schema::INSTALL, keeper_install_fault as sql};
use postgres::{Client, NoTls};
use serde_json::Value;
use std::time::{Duration, Instant};

/// Number the `?` placeholders of the Keeper's statements; a JSON text parameter is cast.
fn numbered(statement: &str) -> String {
    let mut out = String::new();
    let mut n = 0;
    let mut rest = statement;
    while let Some(at) = rest.find('?') {
        n += 1;
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        match rest.strip_prefix("::jsonb") {
            Some(after) => {
                out.push_str(&format!("${n}::text::jsonb"));
                rest = after;
            }
            None => out.push_str(&format!("${n}")),
        }
    }
    out + rest
}

fn list(db: &mut Client, statement: &str) -> Vec<Value> {
    let text: String = db.query_one(statement, &[]).unwrap().get(0);
    serde_json::from_str::<Value>(&text)
        .unwrap()
        .as_array()
        .unwrap()
        .clone()
}

fn keys(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .map(|row| row["key"].as_str().unwrap().to_owned())
        .collect()
}

/// A failed watch is recorded once per close, only for closes made on an install proof, and the
/// report ends when an open regression item answers it. Runs only where PostgreSQL tools exist.
pub(crate) fn install_fault_rows_are_written_once_and_end_with_their_answer() {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let Some(tools) = test_postgres::tools(&path) else {
        eprintln!("SKIP install fault rows: no local PostgreSQL server tools");
        return;
    };
    let fixture = Fixture::start(&tools, Instant::now() + Duration::from_secs(90), |path| {
        std::process::Command::new(path)
    })
    .unwrap();
    let mut db = Client::connect(fixture.dsn(), NoTls).unwrap();
    db.batch_execute(
        r#"
        CREATE TABLE items(key TEXT PRIMARY KEY,epoch BIGINT,state TEXT,corrects TEXT);
        CREATE TABLE edges(src TEXT,dst TEXT,PRIMARY KEY(src,dst));
        CREATE TABLE events(seq BIGINT PRIMARY KEY,key TEXT,type TEXT);
        CREATE TABLE evidence(key TEXT,kind TEXT,verified INT);
        CREATE TABLE schema_migrations(version INT PRIMARY KEY);
        INSERT INTO schema_migrations VALUES (29);
        INSERT INTO items VALUES ('demo:A',2,'done',NULL),('demo:B',2,'done',NULL),
            ('demo:C',2,'done',NULL);
        INSERT INTO events VALUES (31,'demo:A','review_passed'),(32,'demo:B','review_passed'),
            (33,'demo:C','review_passed');
    "#,
    )
    .unwrap();
    db.batch_execute(INSTALL).unwrap();
    let proof = r#"{"run":"run-a","merge_commit":"c"}"#;
    for key in ["demo:A", "demo:C"] {
        db.execute(&numbered(sql::PROOF), &[&proof, &key]).unwrap();
    }
    // B was closed by hand, without a proof: never listed.
    assert_eq!(keys(&list(&mut db, sql::CLOSED)), ["demo:A", "demo:C"]);
    let note = r#"{"item":"demo:A","reason":"waits"}"#;
    let record = numbered(sql::RECORD);
    let (key, seq): (&str, i64) = ("demo:A", 31);
    assert_eq!(
        db.execute(&record, &[&key, &seq, &note, &key, &seq])
            .unwrap(),
        1
    );
    assert_eq!(
        db.execute(&record, &[&key, &seq, &note, &key, &seq])
            .unwrap(),
        0
    );
    let faults: i64 = db
        .query_one(
            "SELECT count(*) FROM keeper_deployment_audit WHERE kind='install_fault'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(faults, 1);
    assert_eq!(keys(&list(&mut db, sql::CLOSED)), ["demo:C"]);
    let open = list(&mut db, sql::UNANSWERED);
    assert_eq!(keys(&open), ["demo:A"]);
    assert_eq!(open[0]["fault"]["reason"], "waits");
    // A session files the incident: its open regression item ends the report.
    db.batch_execute("INSERT INTO items VALUES ('demo:A-REGRESSION-1',0,'open','demo:A')")
        .unwrap();
    assert!(list(&mut db, sql::UNANSWERED).is_empty());
    db.batch_execute("UPDATE items SET state='done' WHERE key='demo:A-REGRESSION-1'")
        .unwrap();
    assert_eq!(keys(&list(&mut db, sql::UNANSWERED)), ["demo:A"]);
}
