//! Decision import and authorization through the CLI and the authenticated Keeper routes.
#![cfg(unix)]

#[allow(dead_code)]
#[path = "keeper_merge_refresh/prerequisites/daemon.rs"]
mod daemon;
#[allow(dead_code)]
#[path = "keeper_merge_refresh/prerequisites/fixture.rs"]
mod fixture;
#[path = "../../test_support/keeper_postgres.rs"]
mod keeper_postgres;
#[path = "../../test_support/python.rs"]
mod test_python;

use daemon::{Keeper, Setup};
#[path = "keeper_decision_rows/authority.rs"]
mod authority;
#[path = "keeper_decision_rows/cutover.rs"]
mod cutover;
#[path = "keeper_decision_rows/fence.rs"]
mod fence;
#[path = "keeper_decision_rows/import_proof.rs"]
mod import_proof;
#[path = "keeper_decision_rows/repair.rs"]
mod repair;
#[path = "keeper_decision_rows/support.rs"]
mod support;
use fixture::git;
use plangraph_cli::land::finish_row::DECISIONS_LOG;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use support::*;

/// X3. Large input, legacy rows and either final delimiter survive the import and its retry.
#[test]
fn an_import_gives_back_the_same_bytes() {
    for ending in ["", "\n"] {
        let log = format!(
            "| ID | project | decision |\n|---|---|---|\n| D-1701b | demo | old |\n\
             | D-25 | demo |\n| D-24 | demo | some | other | cells | are | here | too |\n\
             stray line\n```\n| D-15 | demo | example |\n```\n{}last{ending}",
            "historical context ☃\n".repeat(130_000)
        );
        assert!(log.len() > 2 * 1024 * 1024);
        let (root, head) = log_repo(log.as_bytes());
        let report = preview(root.path(), &head);
        assert!(report.status.success(), "{report:?}");
        let out = String::from_utf8(report.stdout).unwrap();
        assert!(out.contains(&format!("{:x}", Sha256::digest(&log))));
        assert!(out.contains("9001"), "{out}");
        let Some(mut keeper) = ledger(root.path(), "log", None) else {
            continue;
        };
        assert_eq!(keeper.json("decision_document", None)["document"], "");
        let args = [
            "decision",
            "import",
            "--data-repo",
            "data",
            "--commit",
            &head,
            "--apply",
        ];
        let path = fixture_gh(root.path(), "");
        let imported = cli(root.path(), &keeper, &args, path.clone());
        assert!(imported.status.success(), "{imported:?}");
        let repeat = cli(root.path(), &keeper, &args, path.clone());
        assert!(repeat.status.success(), "{repeat:?}");
        assert_eq!(imported.stdout, repeat.stdout);
        assert_eq!(
            keeper
                .admin
                .query_one(
                    "SELECT count(*) FROM decision_imports WHERE commit_sha=$1 AND blob_sha256=$2",
                    &[&head, &hash(&log)]
                )
                .unwrap()
                .get::<_, i64>(0),
            1
        );
        let exported = cli(root.path(), &keeper, &["decision", "export"], path);
        assert!(exported.status.success(), "{exported:?}");
        assert_eq!(exported.stdout, log.as_bytes());
    }
}

/// X4. Invalid input is rejected at its original line before any transfer.
#[test]
fn a_broken_import_leaves_nothing() {
    for bad in [
        b"ok\nbad\rline".as_slice(),
        b"ok\nbad\xffline",
        b"ok\nbad\0line",
    ] {
        let (root, head) = log_repo(bad);
        let report = preview(root.path(), &head);
        assert!(!report.status.success(), "{report:?}");
        assert!(
            String::from_utf8_lossy(&report.stderr).contains("line 2"),
            "{report:?}"
        );
    }
    let (root, commit) = log_repo(HEADER.as_bytes());
    let blocked = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root.path())
        .env("PLANGRAPH_ENV_FILE", root.path().join("fixture.env"))
        .env(
            "PLANGRAPH_SITE_CONFIG",
            root.path().join("fixture-site.toml"),
        )
        .env_remove("PG_URL")
        .env_remove("PG_TOKEN_FILE")
        .env(
            "PATH",
            fixture_gh(root.path(), "123\tland/computed-d123-go-4\n"),
        )
        .args([
            "decision",
            "import",
            "--data-repo",
            "data",
            "--commit",
            &commit,
            "--apply",
        ])
        .output()
        .unwrap();
    assert!(!blocked.status.success());
    assert!(
        String::from_utf8_lossy(&blocked.stderr).contains("pull request #123"),
        "{blocked:?}"
    );
    let Some(mut keeper) = ledger(root.path(), "log", None) else {
        return;
    };
    let blob = hash(HEADER);
    let mut lines = HEADER.split_inclusive('\n');
    let first = json!({"blob_sha256":blob,"part":1,"parts":2,"content":lines.next().unwrap()});
    let second = json!({"blob_sha256":blob,"part":2,"parts":2,"content":lines.next().unwrap()});
    let close = json!({"blob_sha256":blob,"commit_sha":commit,"parts":2,"next_id":9001});
    keeper.json("decision_import", Some(first.clone()));
    let mut changed = first;
    changed["content"] = json!("different\n");
    keeper.refusal("decision_import", changed, false, 409, "other content");
    keeper.refusal(
        "decision_import",
        close.clone(),
        false,
        400,
        "missing a part",
    );
    keeper.json("decision_import", Some(second));
    keeper
        .admin
        .batch_execute(
            "CREATE FUNCTION fixture_refuse_line() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN RAISE EXCEPTION 'fixture line refusal'; END; $$;
        CREATE TRIGGER fixture_refuse_line BEFORE INSERT ON decision_import_lines
        FOR EACH ROW WHEN (NEW.line_no=2) EXECUTE FUNCTION fixture_refuse_line()",
        )
        .unwrap();
    assert_eq!(
        keeper
            .call("decision_import", Some(&close), None, false)
            .status(),
        500
    );
    for table in ["decision_imports", "decision_import_lines"] {
        assert_eq!(
            keeper
                .admin
                .query_one(&format!("SELECT count(*) FROM {table}"), &[])
                .unwrap()
                .get::<_, i64>(0),
            0
        );
    }
    import_proof::reject_unverified_imports();
    import_proof::refuse_overlapping_import();
}

/// X5. A scoped principal may write for its own project with its own authority.
#[test]
fn only_router_and_l1_write_a_row() {
    let (root, commit) = log_repo(HEADER.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&commit, HEADER))) else {
        return;
    };
    let row = |text| json!({"project":"demo","by":"fixture-holder","text":text,"why":"","kind":"decision"});
    let (status, reply) = keeper.post_as_holder("decision_rows", row("ordinary decision"));
    assert_eq!(status, 200, "{reply}");
    let actor: String = keeper
        .admin
        .query_one("SELECT recorded_by FROM decision_rows", &[])
        .unwrap()
        .get(0);
    assert_eq!(actor, "fixture-holder");
    let mut router = row("Source: operator; Closes: other:UNKNOWN");
    router["by"] = json!("operator");
    keeper.json("decision_rows", Some(router));
    keeper.json(
        "decision_rows",
        Some(row("HOLD idle-claim other:UNKNOWN 1 2027-03-01T00:00:00Z")),
    );
    for role in ["worker", "reviewer", "spawner", "system"] {
        let token = keeper.add_principal(role, role, "demo");
        let reply = keeper.call_as("decision_rows", Some(&row("not authorized")), None, &token);
        assert_eq!(reply.status(), 403, "{role}");
    }
    for text in [
        "Source: operator",
        "Waiver: anything",
        "Waives: anything",
        "Waives-seats: anything",
        "Closes: other:UNKNOWN",
        "supersedes D-829",
        "withdraws D-830",
        "GO #6",
        "GO-KEYS [demo:ITEM]",
        "contains | a bar",
        "contains\na line break",
    ] {
        let (status, reply) = keeper.post_as_holder("decision_rows", row(text));
        assert!(matches!(status, 400 | 403), "{text}: {reply}");
    }
    for (field, value, expected, reason) in [
        (
            "by",
            json!("fixture-holder + Operator"),
            403,
            "operator authorship",
        ),
        (
            "project",
            json!("demo/other"),
            403,
            "outside the writer's project scope",
        ),
        (
            "recorded_by",
            json!("different-principal"),
            400,
            "recorded_by is reserved",
        ),
    ] {
        let mut body = row("A scoped decision.");
        body[field] = value;
        let (status, reply) = keeper.post_as_holder("decision_rows", body);
        assert_eq!(status, expected, "{field}: {reply}");
        assert!(
            reply["msg"].as_str().unwrap().contains(reason),
            "{field}: {reply}"
        );
    }
    keeper.refusal(
        "decision_rows",
        row("GO-KEYS [demo:ITEM]"),
        false,
        400,
        "text must be one line without '|', GO-KEYS or NO GO",
    );
}

/// X13. A complete cutover preserves saved row identities, order and the full base bytes.
#[test]
fn no_switch_loses_a_row() {
    let (root, head) =
        log_repo(b"| Id | project | decision |\n|---|---|---|\n| D-8 | demo | row |\n");
    let report = preview(root.path(), &head);
    assert!(report.status.success(), "{report:?}");
    assert!(String::from_utf8(report.stdout).unwrap().contains("9001"));
    cutover::cycle();
}

/// X6. Concurrent writes allocate distinct IDs and a retry returns the original receipt.
#[test]
fn two_writers_at_once_get_two_ids_and_a_repeat_gets_the_same() {
    let (root, commit) = log_repo(HEADER.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, HEADER))) else {
        return;
    };
    let post = keeper.poster();
    let first = std::thread::spawn(move || post("decision_rows", decision("first")));
    let second = keeper.json("decision_rows", Some(decision("second")));
    let (status, first) = first.join().unwrap();
    assert_eq!(status, 200, "{first}");
    assert_ne!(first["id"], second["id"]);
    assert!(first["id"].as_u64().unwrap() >= 9001);
    assert_eq!(keeper.json("decision_rows", Some(decision("first"))), first);
    assert_eq!(
        keeper.json("decision_document?since=0", None)["rows"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

/// X7. Append-only storage rejects UPDATE, DELETE and TRUNCATE even for the schema owner.
#[test]
fn a_stored_row_cannot_be_changed() {
    let Some(runtime) = keeper_postgres::runtime() else {
        return;
    };
    let dsn = runtime
        .get_envs()
        .find_map(|(key, value)| (key == "PG_DSN").then_some(value).flatten()?.to_str())
        .unwrap();
    let mut client = postgres::Client::connect(dsn, postgres::NoTls).unwrap();
    let mut txn = client.transaction().unwrap();
    txn.batch_execute(
        "CREATE SCHEMA ledger_immutability; SET LOCAL search_path TO ledger_immutability;
        CREATE ROLE ledger_runtime; GRANT USAGE ON SCHEMA ledger_immutability TO ledger_runtime;",
    )
    .unwrap();
    txn.batch_execute(plangraph_cli::keeper_deployment_schema::DECISION_ROWS)
        .unwrap();
    txn.batch_execute(
        &plangraph_cli::keeper_deployment_schema::grants(
            plangraph_cli::keeper_deployment_schema::LATEST,
            "ledger_runtime",
        )
        .unwrap(),
    )
    .unwrap();
    txn.batch_execute("SET LOCAL ROLE ledger_runtime;
        INSERT INTO decision_rows(id,project,line,kind,recorded_by) VALUES (1,'demo','line','decision','fixture-router');
        RESET ROLE;").unwrap();
    for (table, column) in [
        ("decision_imports", "line_count"),
        ("decision_import_lines", "line_no"),
        ("decision_import_parts", "part"),
        ("decision_rows", "line"),
    ] {
        for statement in [
            format!("UPDATE {table} SET {column} = {column}"),
            format!("DELETE FROM {table}"),
            format!("TRUNCATE {table} CASCADE"),
        ] {
            for role in ["CURRENT_USER", "ledger_runtime"] {
                let mut savepoint = txn.savepoint("immutable").unwrap();
                if role != "CURRENT_USER" {
                    savepoint
                        .batch_execute("SET LOCAL ROLE ledger_runtime")
                        .unwrap();
                }
                let error = savepoint.batch_execute(&statement).unwrap_err();
                let expected = if role == "ledger_runtime" {
                    "42501"
                } else {
                    "55000"
                };
                assert_eq!(
                    error.code().unwrap().code(),
                    expected,
                    "{role}: {statement}"
                );
                savepoint.rollback().unwrap();
            }
        }
    }
    assert_eq!(
        txn.query_one("SELECT count(*) FROM decision_rows", &[])
            .unwrap()
            .get::<_, i64>(0),
        1
    );
}

/// X8. The scoped GET withholds mixed and unknown projects, along with non-row lines.
#[test]
fn a_scoped_reader_sees_only_its_projects() {
    let log = format!("{HEADER}| D-9 | other | visible | holder | why |\n| D-8 | demo + other | mixed | holder | why |\n| D-7 | unknown | unknown | holder | why |\n~~~\n| D-6 | other | fenced example |\n~~~\n| D-5 | other | ambiguous line\u{2028}| D-4 | demo | embedded foreign line |\n");
    let (root, commit) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &log))) else {
        return;
    };
    let mut reply = keeper.call("decision_document", None, None, true);
    assert_eq!(reply.status(), 200);
    let value: Value = reply.body_mut().read_json().unwrap();
    assert_eq!(value["partial"], true);
    assert_eq!(value["withheld"], 4);
    assert_eq!(
        value["document"],
        "| D-9 | other | visible | holder | why |\n"
    );
}

/// A second byte-identical physical row must be withheld when only the strict view sees it.
#[test]
fn a_scoped_reader_withholds_the_exact_legacy_hidden_occurrence() {
    let row = "| D-9 | other | shared row | holder | why |\n";
    let log = format!("{HEADER}{row}~~~\n```\n~~~\n{row}");
    let (root, commit) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &log))) else {
        return;
    };
    let mut reply = keeper.call("decision_document", None, None, true);
    assert_eq!(reply.status(), 200);
    let value: Value = reply.body_mut().read_json().unwrap();
    assert_eq!(value["partial"], true);
    assert_eq!(value["withheld"], 1);
    assert_eq!(value["document"], row);
}

/// An old append that the full scoped export hides cannot leak through its sequence.
#[test]
fn a_scoped_reader_withholds_a_hidden_historical_append_from_since() {
    let log = format!("~~~\n```\n{HEADER}~~~\n");
    let (root, commit) = log_repo(log.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&commit, &log))) else {
        return;
    };
    let row = "| D-9001 | other | hidden historical append | holder | why |";
    let seq: i64 = keeper
        .admin
        .query_one(
            "INSERT INTO decision_rows(id,project,line,kind,recorded_by)
         VALUES (9001,'other',$1,'decision','fixture-router') RETURNING seq",
            &[&row],
        )
        .unwrap()
        .get(0);
    let mut full = keeper.call("decision_document", None, None, true);
    let full: Value = full.body_mut().read_json().unwrap();
    assert_eq!(full["document"], "");
    assert_eq!(full["withheld"], 1);
    assert_eq!(
        keeper.json("decision_document?since=0", None)["rows"][0]["line"],
        row
    );
    for _ in 0..2 {
        let mut reply = keeper.call("decision_document?since=0", None, None, true);
        assert_eq!(reply.status(), 200);
        let value: Value = reply.body_mut().read_json().unwrap();
        assert_eq!(value["seq"], seq);
        assert_eq!(value["partial"], true);
        assert_eq!(value["withheld"], 1);
        assert_eq!(value["rows"], json!([]));
    }
}
