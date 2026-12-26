//! Pin the real Keeper routes to a disposable PostgreSQL database without an HTTP listener.
use super::super::claim::tests::keeper_postgres;
use super::*;
use crate::{
    decision_ledger::digest,
    keeper_policy::refresh_preview::{
        daemon::test_support::interpreter_with, deployment::verify_decisions,
    },
    land::finish_row::DECISIONS_LOG,
};
use serde_json::{json, Value};
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

const HEADER: &str = "| id | project | decision | by | why |\n|---|---|---|---|---|\n";

/// Run only against the test suite's disposable Unix-socket Postgres.
fn interpreter(name: &str) -> Option<Python> {
    interpreter_with(module_path!(), name, |child| {
        child.env_remove("PG_DSN");
        let runtime = keeper_postgres::runtime()?;
        crate::test_python::copy_command_env(&runtime, child);
        Some(runtime)
    })
}

/// Call the registered Keeper verb with a real store and principal.
fn send<'py>(
    py: &'py Python,
    store: &Object<'py>,
    principal: &Object<'py>,
    verb: &str,
    body: Value,
) -> Result<Value> {
    let route = py
        .module("plangraph.keeper.api_routes")?
        .attr("ROUTER_VERBS")?
        .method("__getitem__", &[&py.text(verb)?])?;
    let none = py.module("builtins")?.attr("None")?;
    route
        .call_preserving_error(&[store, principal, &py.json(&body)?, &none], || Ok(()))?
        .ok_or_else(|| {
            let error = py.exception_summary().unwrap_or_default();
            py.clear_exception();
            error
        })?
        .decode_json()
}

/// Set up a local remote and return the exact commit holding the supplied log bytes.
fn commit(repo: &Path, body: &str) -> String {
    fs::create_dir_all(repo.join(DECISIONS_LOG).parent().unwrap()).unwrap();
    fs::write(repo.join(DECISIONS_LOG), body).unwrap();
    for args in [
        &["add", DECISIONS_LOG][..],
        &["commit", "-qm", "fixture row"],
        &["push", "-q", "origin", "main"],
    ] {
        assert!(pg_worker_core::git_test_support::command(repo)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    crate::land::git::out(repo, &["rev-parse", "HEAD"]).unwrap()
}

/// Stage in line order and close via the production import handler.
fn publish(
    py: &Python,
    store: &Object<'_>,
    principal: &Object<'_>,
    head: &str,
    log: &str,
) -> Result<Value> {
    let hash = digest(log.as_bytes());
    let parts = log.split_inclusive('\n').count();
    for (index, line) in log.split_inclusive('\n').enumerate() {
        send(
            py,
            store,
            principal,
            "decision_import",
            json!({
                "blob_sha256":hash,"part":index+1,"parts":parts,"content":line
            }),
        )?;
    }
    send(
        py,
        store,
        principal,
        "decision_import",
        json!({"blob_sha256":hash,"parts":parts,
        "commit_sha":head,"next_id":9001}),
    )
}

/// X3, X5, X9, X11 and X13 exercise a complete switch cycle without a public socket.
#[test]
fn switch_cycle_and_readback_use_the_real_ledger_routes() {
    let Some(py) = interpreter("switch_cycle_and_readback_use_the_real_ledger_routes") else {
        return;
    };
    let Some(dsn) = std::env::var_os("PG_DSN") else {
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    let remote = temp.path().join("remote.git");
    fs::create_dir(&repo).unwrap();
    fs::create_dir(&remote).unwrap();
    for (directory, args) in [
        (&repo, vec!["init", "-qb", "main"]),
        (&remote, vec!["init", "-q", "--bare"]),
        (&repo, vec!["remote", "add", "origin", "../remote.git"]),
    ] {
        assert!(pg_worker_core::git_test_support::command(directory)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let original =
        format!("{HEADER}| D-1701b | demo | historical |\nstray line without final newline");
    let sha = commit(&repo, &original);
    let file = temp.path().join("keeper.json");
    fs::write(
        &file,
        json!({
            "pg_schema":"ledger_native_test",
            "decisions_file":repo.join(DECISIONS_LOG),
            "repos":{"decisions":{"path":repo},"demo":{"path":repo}}
        })
        .to_string(),
    )
    .unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    let config = py
        .module("plangraph.keeper.config")
        .unwrap()
        .method("load_config", &[&py.text(file.to_str().unwrap()).unwrap()])
        .unwrap();
    let db = py
        .module("plangraph.keeper.db")
        .unwrap()
        .attr("open_db")
        .unwrap();
    let options = config.attr("db_options").unwrap();
    let schema = options
        .method("get", &[&py.text("schema").unwrap()])
        .unwrap();
    let yes = py.module("builtins").unwrap().attr("True").unwrap();
    let conn = db
        .call(
            &[&config.attr("db").unwrap()],
            &[("create", &yes), ("schema", &schema)],
        )
        .unwrap();
    let mut admin = postgres::Client::connect(dsn.to_str().unwrap(), postgres::NoTls).unwrap();
    admin
        .batch_execute("SET search_path TO ledger_native_test")
        .unwrap();
    for &(_, _, sql) in crate::keeper_deployment_schema::INSTALLS {
        admin.batch_execute(sql).unwrap();
    }
    let class = py
        .module("plangraph.keeper.store")
        .unwrap()
        .attr("Store")
        .unwrap();
    let store = class.method("__call__", &[&conn]).unwrap();
    let auth = py.module("plangraph.keeper.auth").unwrap();
    let router = auth
        .method(
            "Principal",
            &[
                &py.text("fixture-router").unwrap(),
                &py.text("router").unwrap(),
            ],
        )
        .unwrap();
    let principal = auth
        .method(
            "Principal",
            &[
                &py.text("fixture-l1").unwrap(),
                &py.text("l1").unwrap(),
                &py.json(&["demo"]).unwrap(),
            ],
        )
        .unwrap();
    install(&py, &config).unwrap();
    let set = |source: &str| {
        config
            .attr("_data")
            .unwrap()
            .method(
                "__setitem__",
                &[
                    &py.text("decision_source").unwrap(),
                    &py.text(source).unwrap(),
                ],
            )
            .unwrap();
    };
    let document = || store::document(&py, &conn, &store::head(&py, &conn).unwrap()).unwrap();
    let archived = publish(&py, &store, &router, &sha, &original).unwrap();
    assert_eq!(document(), original);
    assert_eq!(
        publish(&py, &store, &router, &sha, &original).unwrap(),
        archived
    );

    let forward = original.replacen(
        HEADER,
        &format!("{HEADER}| D-1900 | demo | after import |\n"),
        1,
    );
    let sha = commit(&repo, &forward);
    set("keeper");
    assert!(verify_decisions(&py, &config)
        .unwrap_err()
        .contains("D-1900"));
    publish(&py, &store, &router, &sha, &forward).unwrap();
    verify_decisions(&py, &config).unwrap();

    let refs = crate::land::git::out(&remote, &["show-ref"]).unwrap();
    let request =
        json!({"project":"demo","by":"holder","text":"ordinary","why":"","kind":"decision"});
    let saved = send(&py, &store, &principal, "decision_rows", request.clone()).unwrap();
    assert_eq!(saved["id"], 9001);
    assert_eq!(
        send(&py, &store, &principal, "decision_rows", request.clone()).unwrap(),
        saved
    );
    for field in [
        "Source: operator",
        "Waives-seats: demo:ITEM",
        "Closes: other:ITEM",
        "withdraws D-1999",
    ] {
        let mut invalid = request.clone();
        invalid["text"] = json!(field);
        assert!(send(&py, &store, &principal, "decision_rows", invalid)
            .unwrap_err()
            .contains("only router"));
    }
    let go = send(&py,&store,&router,"decision_rows",
        json!({"project":"demo","by":"operator","text":"GO #9 GO-KEYS [demo:ITEM]","why":"","kind":"go"})).unwrap();
    assert_eq!(go["id"], 9002);
    assert_eq!(crate::land::git::out(&remote, &["show-ref"]).unwrap(), refs);

    super::super::decision_reads::install(&py, &config).unwrap();
    fs::rename(&remote, temp.path().join("offline")).unwrap();
    let module = py.module("plangraph.keeper.store_decision_close").unwrap();
    let result: (String, String) = module
        .method(
            "_fetch_row",
            &[&py.text("unused").unwrap(), &py.text("D-9001").unwrap()],
        )
        .unwrap()
        .decode_json()
        .unwrap();
    assert_eq!(result.0, "keeper:1");
    assert!(result.1.contains("ordinary"));
    fs::rename(temp.path().join("offline"), &remote).unwrap();

    set("log");
    assert!(verify_decisions(&py, &config)
        .unwrap_err()
        .contains("D-9001"));
    let exported = document();
    commit(&repo, &exported);
    verify_decisions(&py, &config).unwrap();
    let returned = exported.replacen(
        HEADER,
        &format!("{HEADER}| D-9004b | demo | historical letter ID |\n| D-9004 | demo | second Git row |\n| D-9003 | demo | first Git row |\n"),
        1,
    );
    let sha = commit(&repo, &returned);
    set("keeper");
    assert!(verify_decisions(&py, &config)
        .unwrap_err()
        .contains("D-9004"));
    publish(&py, &store, &router, &sha, &returned).unwrap();
    verify_decisions(&py, &config).unwrap();
    assert_eq!(document(), returned);
    let carried: Vec<Option<i64>> = admin
        .query(
            "SELECT id FROM decision_rows WHERE kind='carried' ORDER BY seq",
            &[],
        )
        .unwrap()
        .into_iter()
        .map(|row| row.get(0))
        .collect();
    assert_eq!(carried, [Some(9003), Some(9004), None]);
    super::super::decision_reads::assert_keeper_commit_fence(&py, &conn);

    let grant = send(
        &py,
        &store,
        &router,
        "decision_rows",
        json!({
            "project":"demo","by":"operator","text":"Feeder-Live: fixture-host fixture revision",
            "why":"","kind":"decision"
        }),
    )
    .unwrap();
    let id = format!("D-{}", grant["id"]);
    let retired = send(
        &py,
        &store,
        &router,
        "decision_rows",
        json!({
            "project":"demo","by":"operator","text":format!("withdraws {id}"),
            "why":"","kind":"decision"
        }),
    )
    .unwrap();
    let document = py.text(&document()).unwrap();
    use crate::keeper_policy::refresh_preview::decision_row::check_row;
    assert_eq!(
        check_row(&py, &document, &id),
        Ok(Err("decision_withdrawn"))
    );
    let tail = since(
        &py,
        &conn,
        grant["seq"].as_i64().unwrap(),
        retired["seq"].as_i64().unwrap(),
    )
    .unwrap();
    assert_eq!(tail.len(), 1);
    assert!(tail[0].line.contains(&format!("withdraws {id}")));
}
