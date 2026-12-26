//! Regression tests through the native Keeper and the decision CLI.
use super::*;
use std::os::unix::fs::PermissionsExt;

/// A finished GO is idempotent across clocks and blocks changed evidence until withdrawal.
#[test]
fn two_finished_go_requests_at_different_minutes_reuse_the_same_row() {
    let (root, head) = log_repo(HEADER.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&head, HEADER))) else {
        return;
    };
    let go = |minute, run| {
        let mut request = decision(&format!(
            "({minute}Z, date -u) GO #7 GO-HEAD {head} merged as {head} (CI {run} green) GO-KEYS [demo:ITEM]"
        ));
        request["kind"] = json!("go");
        request
    };
    let requests = ["09:00", "09:01"].map(|time| {
        let post = keeper.poster();
        let row = go(time, 8);
        std::thread::spawn(move || post("decision_rows", row))
    });
    let [(first, a), (second, b)] = requests.map(|request| request.join().unwrap());
    assert_eq!((first, second), (200, 200), "{a} {b}");
    assert_eq!(a, b);
    keeper.refusal(
        "decision_rows",
        go("09:02", 9),
        false,
        409,
        "different finished GO",
    );
    assert_eq!(
        keeper.json("decision_document?since=0", None)["rows"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    keeper.json(
        "decision_rows",
        Some(decision(&format!("withdraws D-{}", a["id"]))),
    );
    let replacement = keeper.json("decision_rows", Some(go("09:03", 9)));
    assert_ne!(replacement["id"], a["id"]);
    keeper.refusal(
        "decision_rows",
        go("09:04", 10),
        false,
        409,
        "different finished GO",
    );
}

/// An L1 page can pass a withheld row and then receive one of its own rows.
#[test]
fn scoped_since_reports_the_import_boundary_and_keeps_advancing() {
    let (root, commit) = log_repo(HEADER.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, HEADER))) else {
        return;
    };
    let mut initial = keeper.call("decision_document", None, None, true);
    let initial: Value = initial.body_mut().read_json().unwrap();
    assert_eq!(initial["withheld"], 0);
    assert_eq!(initial["partial"], true);
    assert_eq!(initial["document"], "");
    let saved = keeper.json("decision_rows", Some(decision("Project-local append.")));
    let mut other = decision("Visible to the other scope.");
    other["project"] = json!("other");
    let other = keeper.json("decision_rows", Some(other));
    let head = keeper.json("decision_document?head=1", None);
    assert_eq!(head["switch_seq"], 0);
    assert_eq!(head["import_commit"], commit);
    assert_eq!(head["seq"], other["seq"]);
    let mut reply = keeper.call("decision_document?since=0", None, None, true);
    let page: Value = reply.body_mut().read_json().unwrap();
    assert_eq!(page["withheld"], 1);
    assert_eq!(page["seq"], other["seq"]);
    assert_eq!(page["rows"][0]["seq"], other["seq"]);
    assert_ne!(saved["seq"], other["seq"]);
    assert_eq!(page["rows"].as_array().unwrap().len(), 1);

    let exported = keeper.json("decision_document", None);
    let imported = exported["document"].as_str().unwrap().replacen(
        HEADER,
        &format!("{HEADER}| D-9010 | demo | Written during the log interval. | fixture | |\n"),
        1,
    );
    let repo = root.path().join("data");
    fs::write(repo.join(DECISIONS_LOG), imported).unwrap();
    git(&repo, &["commit", "-qam", "protected rollback export"]);
    git(&repo, &["push", "-q", "origin", "main"]);
    let imported_head = git(&repo, &["rev-parse", "HEAD"]);
    let output = cli(
        root.path(),
        &keeper,
        &[
            "decision",
            "import",
            "--data-repo",
            "data",
            "--commit",
            &imported_head,
            "--apply",
        ],
        fixture_gh(root.path(), ""),
    );
    assert!(output.status.success(), "{output:?}");
    let imported_through = keeper.json("decision_document?head=1", None);
    assert!(imported_through["seq"].as_u64() > other["seq"].as_u64());
    let appended = keeper.json(
        "decision_rows",
        Some(decision("Recorded after the switch.")),
    );
    let boundary = keeper.json("decision_document?head=1", None);
    assert_eq!(boundary["import_commit"], imported_head);
    assert_eq!(boundary["switch_seq"], imported_through["seq"]);
    assert_eq!(boundary["seq"], appended["seq"]);
}

/// A scoped writer cannot close or retire existing foreign work or undo operator authority.
#[test]
fn scoped_decisions_cannot_affect_existing_foreign_items_or_operator_rows() {
    let log = format!(
        "{HEADER}| D-14 | other | Foreign decision. | fixture | |\n\
         | D-15 | demo | Local operator decision. | operator | |\n\
         | D-16 | demo | Local holder decision. | fixture-holder | |\n"
    );
    let (root, head) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&head, &log))) else {
        return;
    };
    let mut foreign = daemon::lane("ITEM");
    foreign["project"] = json!("other");
    keeper.json(
        "create_items",
        Some(json!({"items":[daemon::lane("ITEM"), foreign]})),
    );
    for (text, expected) in [
        ("Closes: other:ITEM", 403),
        ("Supersedes: other:ITEM", 403),
        ("withdraws D-14", 403),
        ("withdraws D-15", 403),
        ("withdraws D-16", 200),
        ("`HOLD idle-claim demo:ITEM 1 2027-03-01T00:00:00Z`", 200),
        ("`HOLD idle-claim other:ITEM 1 2027-03-01T00:00:00Z`", 403),
        ("HOLD idle-claim demo:ITEM old 2027-03-01T00:00:00Z", 400),
    ] {
        let (code, response) = keeper.post_as_holder("decision_rows", decision(text));
        assert_eq!(code, expected, "{text}: {response}");
    }
    assert!(keeper.json("decision_document", None)["document"]
        .as_str()
        .unwrap()
        .contains("withdraws D-16"));

    for (repo, key, expected) in [
        ("demo", "other:ITEM", 403),
        ("other", "demo:ITEM", 403),
        ("demo", "demo:ITEM", 200),
    ] {
        let mut request = decision(&format!(
            "GO {repo} PR #7 GO-HEAD {head}; MIGRATION 31; GO-KEYS [{key}]"
        ));
        request["kind"] = json!("go");
        let (code, response) = keeper.post_as_holder("decision_rows", request);
        assert_eq!(code, expected, "{repo} {key}: {response}");
    }
}

/// An incomplete import must prevent the native HTTP server from becoming ready.
#[test]
fn native_startup_refuses_a_ledger_missing_a_protected_row() {
    let log = format!("{HEADER}| D-15 | demo | Protected. | fixture | |\n");
    let (root, head) = log_repo(log.as_bytes());
    let Some(result) = try_ledger(root.path(), "keeper", Some((&head, HEADER))) else {
        return;
    };
    let Err(error) = result else {
        panic!("native Keeper served a ledger missing D-15");
    };
    assert_eq!(
        error.to_string(),
        "native Keeper exited during each startup attempt"
    );
    let keeper = ledger(root.path(), "keeper", Some((&head, &log))).unwrap();
    assert_eq!(keeper.json("decision_document", None)["document"], log);
}

/// A native merge preview leaves the live adapter and its commit fence registered once.
#[test]
fn daemon_preview_preserves_the_moved_decision_head_refusal() {
    let log = format!("{HEADER}| D-15 | demo | Approve demo:A. | fixture | |\n");
    let (root, head) = log_repo(log.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&head, &log))) else {
        return;
    };
    let mut item = daemon::lane("A");
    item["evidence_kinds"] = json!(["decision"]);
    keeper.json("create_items", Some(json!({"items":[item]})));
    keeper.json(
        "apply_ops",
        Some(json!({
            "ops":[{"op":"legacy_state","key":"demo:A","state":"claimed"}]
        })),
    );
    let evidence = json!({"key":"demo:A","kind":"decision","ref":{"id":"D-15"}});
    keeper.json("add_evidence_router", Some(evidence.clone()));
    let preview = keeper.json(
        "close_merged_auto",
        Some(json!({
            "refresh":{"apply":false,"full":false,"require_seats":false}
        })),
    );
    assert!(preview.get("error").is_none(), "{preview}");

    // Each retry changes the head after verification. Rolling back evidence must also roll back
    // the fixture's appended row, so all three attempts encounter a moved head.
    keeper.admin.batch_execute("
        CREATE FUNCTION move_decisions() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            INSERT INTO decision_rows(id,project,line,kind,recorded_by)
            VALUES (9001,'demo','| D-9001 | demo | withdraws D-15 | fixture | |','decision','fixture-router');
            RETURN NEW;
        END $$;
        CREATE TRIGGER move_decisions BEFORE INSERT ON evidence
            FOR EACH ROW EXECUTE FUNCTION move_decisions();
    ").unwrap();
    keeper.refusal(
        "add_evidence_router",
        evidence,
        false,
        409,
        "changed three times",
    );
    assert_eq!(
        keeper.json("decision_document?since=0", None)["rows"],
        json!([])
    );
}

/// With only the site profile configured, recording posts and confirms the exact stored line.
#[test]
fn decision_record_publishes_and_reads_back_through_the_router_profile() {
    let (root, head) = log_repo(HEADER.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&head, HEADER))) else {
        return;
    };
    let (address, authorization) = keeper.endpoint();
    let token = root.path().join("token");
    fs::write(&token, authorization.strip_prefix("Bearer ").unwrap()).unwrap();
    fs::set_permissions(&token, fs::Permissions::from_mode(0o600)).unwrap();
    let config = root.path().join(".config/plangraph/site.toml");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(
        &config,
        format!(
            "[keeper]\nurl = \"http://{address}\"\ndecision_source = \"keeper\"\n\
             [keeper.profiles.router]\ntoken_file = \"{}\"\n",
            token.display()
        ),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .current_dir(root.path())
        .env("HOME", root.path())
        .env("PLANGRAPH_SITE_CONFIG", "")
        .env("PLANGRAPH_ENV_FILE", root.path().join("fixture.env"))
        .env_remove("PG_URL")
        .env_remove("PG_TOKEN_FILE")
        .args([
            "decision",
            "record",
            "--project",
            "demo",
            "--by",
            "fixture-writer",
            "--text",
            "A fixture decision.",
            "--why",
            "Read-back evidence.",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, b"D-9001 in the Keeper seq 1\n");
    assert_eq!(
        keeper.json("decision_document?since=0", None)["rows"],
        json!([{"seq":1,"line":"| D-9001 | demo | A fixture decision. | fixture-writer | Read-back evidence. |"}])
    );
    assert_eq!(
        git(
            &root.path().join("data"),
            &["rev-parse", "refs/remotes/origin/main"]
        ),
        head
    );
}

/// A decision import can preview a remote with more than 1 MiB of reservations.
#[test]
fn remote_reservation_floor_includes_large_ref_listings() {
    let (root, head) = log_repo(HEADER.as_bytes());
    pack_reservations(root.path(), &head, 10000..28000);
    let output = preview(root.path(), &head);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["next_id"], 28000);
}

/// An all-project L1 may archive the protected floor but cannot raise it.
#[test]
fn only_the_router_may_raise_the_protected_import_floor() {
    let (root, head) = log_repo(HEADER.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "log", None) else {
        return;
    };
    keeper
        .admin
        .execute(
            "UPDATE principals SET projects=$1 WHERE name='fixture-holder'",
            &[&r#"["demo","other"]"#],
        )
        .unwrap();
    let blob = hash(HEADER);
    let (code, reply) = keeper.post_as_holder(
        "decision_import",
        json!({
            "blob_sha256":blob,"part":1,"parts":1,"content":HEADER
        }),
    );
    assert_eq!(code, 200, "{reply}");
    let close = |next_id| {
        json!({
            "commit_sha":head,"blob_sha256":blob,"parts":1,"next_id":next_id
        })
    };
    let (code, reply) = keeper.post_as_holder("decision_import", close(9002));
    assert_eq!(code, 403, "{reply}");
    assert!(reply["msg"]
        .as_str()
        .unwrap()
        .contains("only router may reserve IDs"));
    assert!(keeper.json("decision_document", None)["import_id"].is_null());
    let (code, reply) = keeper.post_as_holder("decision_import", close(9001));
    assert_eq!(code, 200, "{reply}");
    assert_eq!(reply["next_id"], 9001);
}

/// Invalid newly carried IDs refuse the close without publishing any part of the document.
#[test]
fn import_refuses_zero_and_repeated_carried_ids() {
    let (root, head) = log_repo(HEADER.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&head, HEADER))) else {
        return;
    };
    keeper.json("decision_rows", Some(decision("Existing native row.")));
    let before = keeper.json("decision_document", None);
    let document = before["document"].as_str().unwrap();
    for (id, extra) in [
        (0, "| D-0 | demo | Zero. | fixture | |\n"),
        (
            88,
            "| D-88 | demo | First. | fixture | |\n| D-88 | demo | Second. | fixture | |\n",
        ),
    ] {
        let log = format!("{document}{extra}");
        let blob = hash(&log);
        keeper.json(
            "decision_import",
            Some(json!({
                "blob_sha256":blob,"part":1,"parts":1,"content":log
            })),
        );
        keeper.refusal(
            "decision_import",
            json!({"commit_sha":head,"blob_sha256":blob,"parts":1,"next_id":9002}),
            false,
            409,
            &format!("invalid or repeated carried row D-{id}"),
        );
        assert_eq!(keeper.json("decision_document", None), before);
    }
}

/// A backend lost while reading the ledger returns a read-specific 503.
#[test]
fn decision_document_reports_a_lost_read_connection() {
    let (root, head) = log_repo(HEADER.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&head, HEADER))) else {
        return;
    };
    let (code, reply) = lose_decision_read(&mut keeper);
    assert_eq!(code, 503, "{reply}");
    assert_eq!(reply["msg"], "keeper read connection unavailable");
    assert_eq!(keeper.json("decision_document", None)["document"], HEADER);
}
