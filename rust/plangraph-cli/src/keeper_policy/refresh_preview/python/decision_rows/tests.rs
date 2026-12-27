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
#[path = "tests/fixtures.rs"]
mod fixtures;
use fixtures::*;

const HEADER: &str = "| id | project | decision | by | why |\n|---|---|---|---|---|\n";

/// Run only against the test suite's disposable Unix-socket Postgres.
fn interpreter(module: &str, name: &str) -> Option<Python> {
    interpreter_with(module, name, |child| {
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

/// X3, X5, X9, X11 and X13 exercise a complete switch cycle without a public socket.
#[test]
fn switch_cycle_and_readback_use_the_real_ledger_routes() {
    let Some(py) = interpreter(
        module_path!(),
        "switch_cycle_and_readback_use_the_real_ledger_routes",
    ) else {
        return;
    };
    let Some(dsn) = std::env::var_os("PG_DSN") else {
        return;
    };
    let temp = tempfile::tempdir().unwrap();
    let (repo, remote) = repositories(temp.path());
    let older = HEADER.to_owned();
    let older_sha = commit(&repo, &older);
    let original = format!(
        "{HEADER}| D-1701b | demo | historical |\n| 3.37 | 2026-11-19 |\nstray line without final newline"
    );
    let sha = commit(&repo, &original);
    crate::land::git::out(
        &repo,
        &["push", "-q", "origin", "HEAD:refs/decision-ids/D-9000"],
    )
    .unwrap();
    let mut random = [0; 8];
    getrandom::fill(&mut random).unwrap();
    let name = format!("ledger_native_{:016x}", u64::from_ne_bytes(random));
    let file = temp.path().join("keeper.json");
    fs::write(
        &file,
        json!({
            "pg_schema":name,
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
    let mut schema = Schema {
        admin: postgres::Client::connect(dsn.to_str().unwrap(), postgres::NoTls).unwrap(),
        name,
    };
    let admin = &mut schema.admin;
    admin
        .batch_execute(&format!("SET search_path TO {}", schema.name))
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
    let add_principal = |name: &str, role: &str, projects: &[&str]| {
        let name = py.text(name).unwrap();
        auth.method(
            "add_principal",
            &[
                &conn,
                &name,
                &py.text(role).unwrap(),
                &py.json(&projects).unwrap(),
            ],
        )
        .unwrap();
        auth.method("get_principal", &[&conn, &name]).unwrap()
    };
    let router = add_principal("fixture-router", "router", &[]);
    let principal = add_principal("fixture-l1", "l1", &["demo"]);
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
    let forged = original.replace("historical", "unprotected");
    assert!(publish(&py, &store, &principal, &sha, &forged)
        .unwrap_err()
        .contains("not the protected decision log"));
    let archived = publish(&py, &store, &principal, &sha, &original).unwrap();
    assert_eq!(document(), original);
    assert_eq!(
        publish(&py, &store, &router, &sha, &original).unwrap(),
        archived
    );
    assert!(send(
        &py,
        &store,
        &principal,
        "decision_import",
        json!({
            "commit_sha":sha,"blob_sha256":digest(original.as_bytes()),
            "parts":original.lines().count(),"next_id":9002
        })
    )
    .unwrap_err()
    .contains("only router may reserve IDs"));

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
    assert!(publish(&py, &store, &router, &older_sha, &older)
        .unwrap_err()
        .contains("freshly fetched tip"));
    verify_decisions(&py, &config).unwrap();

    let refs = crate::land::git::out(&remote, &["show-ref"]).unwrap();
    let request =
        json!({"project":"demo","by":"holder","text":"ordinary","why":"","kind":"decision"});
    auth.method("revoke", &[&conn, &py.text("fixture-l1").unwrap()])
        .unwrap();
    assert!(
        send(&py, &store, &principal, "decision_rows", request.clone())
            .unwrap_err()
            .contains("revoked or inactive")
    );
    assert!(send(
        &py,
        &store,
        &principal,
        "decision_import",
        json!({
            "blob_sha256":digest(forward.as_bytes()),"part":1,"parts":1,"content":forward
        })
    )
    .unwrap_err()
    .contains("revoked or inactive"));
    // The forged close, out-of-scope floor and two requests after revocation are audited.
    assert_eq!(
        admin
            .query_one(
                "SELECT count(*) FROM audit_log WHERE actor='fixture-l1' AND code='forbidden'",
                &[]
            )
            .unwrap()
            .get::<_, i64>(0),
        4
    );
    let principal = add_principal("fixture-active-l1", "l1", &["demo"]);
    let saved = send(&py, &store, &principal, "decision_rows", request.clone()).unwrap();
    assert_eq!(saved["id"], 9001);
    assert_eq!(
        send(&py, &store, &principal, "decision_rows", request.clone()).unwrap(),
        saved
    );
    for (field, effect) in [
        ("Source: operator", "Source: operator"),
        ("Waives-seats: demo:ITEM", "Waives-seats:"),
        (
            "Closes: other:ITEM",
            "Closes: outside the writer's project scope",
        ),
        (
            "withdraws D-1999",
            "retirement of a decision outside the writer's authority",
        ),
        (
            "withdraws D-9001 and D-1999",
            "retirement of a decision outside the writer's authority",
        ),
    ] {
        let mut invalid = request.clone();
        invalid["text"] = json!(field);
        assert_eq!(
            send(&py, &store, &principal, "decision_rows", invalid).unwrap_err(),
            format!("forbidden: Only the router may record {effect}."),
            "{field}",
        );
    }
    let go = send(&py,&store,&router,"decision_rows",
        json!({"project":"demo","by":"operator","text":"GO #9 GO-KEYS [demo:ITEM]","why":"","kind":"go"})).unwrap();
    assert_eq!(go["id"], 9002);
    assert_eq!(crate::land::git::out(&remote, &["show-ref"]).unwrap(), refs);

    super::super::decision_reads::install(&py, &config).unwrap();
    fs::rename(&remote, temp.path().join("offline")).unwrap();
    verify_decisions(&py, &config).unwrap();
    fs::write(repo.join(DECISIONS_LOG), "| 3.37 | 2030-01-01 |\n").unwrap();
    let adapter = py
        .module("plangraph.keeper.config")
        .unwrap()
        .method("verifier_context", &[&config])
        .unwrap()
        .attr("decisions")
        .unwrap();
    let cutoff = adapter.method("seat_waiver_cutoff", &[]).unwrap();
    assert_eq!(py.decode(&cutoff).unwrap(), "2026-11-19");
    let adapter_rows: std::collections::BTreeMap<String, Vec<String>> = adapter
        .method("_rows_strict", &[])
        .unwrap()
        .decode_json()
        .unwrap();
    assert!(adapter_rows.contains_key("D-9001"));
    let checked = super::super::decision_reads::head::read_at_a_commit(&py, &adapter)
        .unwrap()
        .ok()
        .unwrap();
    assert!(checked.is_current().unwrap());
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
    for broken in [
        exported.replace("| D-1900 | demo | after import |\n", ""),
        exported.replace("after import", "rewritten"),
    ] {
        let broken_sha = commit(&repo, &broken);
        assert!(publish(&py, &store, &router, &broken_sha, &broken)
            .unwrap_err()
            .contains("D-1900"));
    }
    commit(&repo, &exported);
    verify_decisions(&py, &config).unwrap();
    let offline = temp.path().join("offline");
    fs::rename(&remote, &offline).unwrap();
    verify_decisions(&py, &config).unwrap();
    fs::rename(&offline, &remote).unwrap();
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
    assert!(!checked.is_current().unwrap());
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
    super::super::decision_reads::assert_keeper_commit_session_loss(&py, &conn, |pid| {
        assert!(admin
            .query_one("SELECT pg_terminate_backend($1, 3000)", &[&(pid as i32)])
            .unwrap()
            .get::<_, bool>(0));
    });
}
