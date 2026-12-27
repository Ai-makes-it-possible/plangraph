//! Pin the real Keeper routes to a disposable PostgreSQL database without an HTTP listener.
use super::*;
use crate::{
    decision_ledger::digest,
    keeper_policy::refresh_preview::{
        daemon::test_support::interpreter_for, deployment::verify_decisions,
    },
    land::finish_row::DECISIONS_LOG,
};
use serde_json::{json, Value};
use std::fs;
#[path = "tests/fixtures.rs"]
mod fixtures;
use fixtures::*;

const HEADER: &str = "| id | project | decision | by | why |\n|---|---|---|---|---|\n";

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
    let (config, conn, mut schema) = open_ledger(&py, temp.path(), &repo, dsn.to_str().unwrap());
    let admin = &mut schema.admin;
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

/// A failed COMMIT returns the original exception before reading protected main.
#[test]
fn failed_prepare_commit_leaves_the_exception_and_skips_git() {
    let Some(py) = interpreter_for(
        module_path!(),
        "failed_prepare_commit_leaves_the_exception_and_skips_git",
    ) else {
        return;
    };
    let log = "| D-42 | demo | Prepared decision. | fixture | |\n";
    let mock = py.module("unittest.mock").unwrap();
    let store = mock.method("MagicMock", &[]).unwrap();
    let write = store.attr("_write").unwrap();
    let manager = mock.method("MagicMock", &[]).unwrap();
    write.set("return_value", &manager).unwrap();
    let exit = manager.attr("__exit__").unwrap();
    let builtins = py.module("builtins").unwrap();
    let failure = builtins
        .method(
            "RuntimeError",
            &[&py.text("fixture commit rejected").unwrap()],
        )
        .unwrap();
    exit.set("side_effect", &failure).unwrap();
    let execute = store.attr("conn").unwrap().attr("execute").unwrap();
    let cursor = execute.attr("return_value").unwrap();
    let rows = json!([
        ["true"],
        [json!(log).to_string()],
        [json!({"import_id": null, "seq": 0}).to_string()]
    ]);
    cursor
        .attr("fetchone")
        .unwrap()
        .set("side_effect", &py.json(&rows).unwrap())
        .unwrap();
    let principal = py
        .module("types")
        .unwrap()
        .attr("SimpleNamespace")
        .unwrap()
        .call(
            &[],
            &[
                ("role", &py.text("router").unwrap()),
                ("name", &py.text("fixture-router").unwrap()),
                ("projects", &py.json(&json!([])).unwrap()),
            ],
        )
        .unwrap();
    let outside = mock.method("Mock", &[]).unwrap();
    py.module("plangraph.keeper.timing")
        .unwrap()
        .set("outside_request_lock", &outside)
        .unwrap();
    let request = py
        .json(&json!({
            "commit_sha": "a".repeat(40), "blob_sha256": digest(log.as_bytes()),
            "parts": 1, "next_id": 43
        }))
        .unwrap();
    let none = builtins.attr("None").unwrap();
    let receive = py.scoped_callable(&IMPORT, &none).unwrap();
    assert!(receive
        .call_preserving_error(&[&store, &principal, &request], || Ok(()))
        .unwrap()
        .is_none());
    let (_, error, _) = py.take_exception().unwrap();
    let message = builtins.method("str", &[&error]).unwrap();
    assert_eq!(py.decode(&message).unwrap(), "fixture commit rejected");
    exit.method("assert_called_once_with", &[&none, &none, &none])
        .unwrap();
    write.method("assert_called_once", &[]).unwrap();
    outside.method("assert_not_called", &[]).unwrap();
}
