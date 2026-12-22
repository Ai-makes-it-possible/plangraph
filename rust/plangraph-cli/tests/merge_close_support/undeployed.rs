use plangraph_cli::{feeder::Transport, merge_close::undeployed};
use serde_json::{json, Value};

struct Scoped;

impl Transport for Scoped {
    /// Pin the filter encoding and require one authenticated GET.
    fn call(&self, verb: &str, body: Option<Value>) -> Result<Value, String> {
        assert_eq!(
            verb,
            "undeployed?fmt=json&host=worker-a&project=demo&unit=bin%3Aworker"
        );
        assert!(body.is_none());
        Ok(json!({"items":1,"pair_count":1,"pairs":[
            {"project":"demo","key":"demo:A","host":"worker-a","unit":"bin:worker"}
        ],"holds":[]}))
    }
}

/// Pass all filters to the Keeper and preserve its count and hold output.
#[test]
fn undeployed_view_uses_scoped_obligations() {
    let args = [
        "--json",
        "--project",
        "demo",
        "--host",
        "worker-a",
        "--unit",
        "bin:worker",
    ]
    .map(str::to_owned);
    let report = undeployed::read(&Scoped, &args).unwrap();
    assert_eq!(report["pairs"][0]["key"], "demo:A");
    assert_eq!(report["items"], 1);
    assert_eq!(report["pair_count"], 1);
    assert_eq!(report["holds"], json!([]));
    assert!(undeployed::read(&Scoped, &["--json".into(), "--unit".into()]).is_err());
}

/// Apply scope before filtering and count each outstanding key once.
#[cfg(unix)]
#[test]
fn scoped_obligations_exclude_unknown_and_no_install_and_report_holds() {
    use pg_worker_core::test_postgres::{self, Fixture};
    use plangraph_cli::keeper_deployment_schema::OUTSTANDING;
    use postgres::{Client, NoTls};
    use std::{
        process::Command,
        time::{Duration, Instant},
    };

    let path = std::env::var_os("PATH").unwrap_or_default();
    let authorized = test_postgres::authorized_dsn();
    let fixture = if authorized.is_some() {
        None
    } else {
        let Some(tools) = test_postgres::tools(&path) else {
            eprintln!("SKIP scoped duty query fixture: no local PostgreSQL server tools or authorized test DSN");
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
    let mut tx = db.transaction().unwrap();
    tx.batch_execute(r#"
        CREATE TEMP TABLE items(key TEXT,project TEXT);
        CREATE TEMP TABLE keeper_current_deployment(key TEXT,disposition TEXT,duties JSONB);
        INSERT INTO items VALUES ('demo:A','demo'),('demo:B','demo'),('demo:C','demo'),('other:A','other');
        INSERT INTO keeper_current_deployment VALUES
          ('demo:A','pending','[{"host":"a","unit":"one.service"},{"host":"b","unit":"two.service"},
            {"host":"a","unit":"held.service","disposition":"held","hold":"owner_hold"}]'),
          ('demo:B','unknown','[{"host":"a","unit":"one.service"}]'),
          ('demo:C','nothing_to_deploy','[]'),
          ('other:A','pending','[{"host":"a","unit":"one.service"}]');
    "#).unwrap();
    let mut sql = OUTSTANDING.to_owned();
    for i in 1..=4 {
        sql = sql.replacen('?', &format!("${i}"), 1);
    }
    let scope = "[\"demo\"]";
    let none: Option<&str> = None;
    let report = |tx: &mut postgres::Transaction<'_>,
                  params: &[&(dyn postgres::types::ToSql + Sync)]| {
        let row = tx.query_one(&sql, params).unwrap();
        serde_json::from_str::<Value>(&row.get::<_, String>(0)).unwrap()
    };
    let result = report(&mut tx, &[&scope, &none, &none, &none]);
    assert_eq!(result["items"], 1);
    assert_eq!(result["pair_count"], 2);
    assert_eq!(result["holds"][0]["unit"], "held.service");
    let result = report(&mut tx, &[&scope, &"demo", &"a", &"one.service"]);
    assert_eq!(result["items"], 1);
    assert_eq!(result["pair_count"], 1);
    assert_eq!(result["pairs"][0]["key"], "demo:A");
    assert_eq!(result["holds"], json!([]));
    let result = report(&mut tx, &[&scope, &"other", &none, &none]);
    assert_eq!(result["items"], 0);
}
