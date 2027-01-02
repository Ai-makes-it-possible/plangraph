//! Regression tests through the native Keeper and the decision CLI.
use super::*;
use std::os::unix::fs::PermissionsExt;

/// A quoted finished GO still reserves its binding before a new ID can be allocated.
#[test]
fn quoted_finished_go_refuses_another_allocation() {
    let head = "a".repeat(40);
    let go = format!("GO #7 GO-HEAD {head} merged as {head} (CI 8 green) GO-KEYS [demo:ITEM]");
    let log = format!("{HEADER}~~~\n| D-42 | demo | {go} | fixture | |\n~~~\n");
    let (root, commit) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &log))) else {
        return;
    };
    let mut request = decision(&go.replace("CI 8", "CI 9"));
    request["kind"] = json!("go");
    keeper.refusal(
        "decision_rows",
        request,
        false,
        409,
        "different finished GO",
    );
    assert_eq!(keeper.json("decision_document?since=0", None)["seq"], 0);
}

/// Occurrences reserved by the physical base remain reserved when a new row is carried.
#[test]
fn carry_forward_refuses_reuse_of_an_id_from_a_fenced_base_row() {
    let base = format!("{HEADER}~~~\n| D-42 | demo | Example only. | fixture | |\n~~~\n");
    let (root, commit) = log_repo(base.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &base))) else {
        return;
    };
    let saved = keeper.json("decision_rows", Some(decision("Keep the native row.")));
    let old = keeper.json("decision_document", None);
    let candidate = old["document"].as_str().unwrap().replacen(
        HEADER,
        &format!("{HEADER}| D-042 | demo | Reused ID. | fixture | |\n"),
        1,
    );
    let commit = protect(root.path(), &candidate);
    keeper.refusal(
        "decision_import",
        stage(&keeper, &commit, &candidate),
        false,
        409,
        "D-42",
    );
    assert_eq!(keeper.json("decision_document", None), old);
    assert_eq!(old["seq"], saved["seq"]);
}

/// A malformed historical receipt refuses both reads and admits an exact delimiter repair.
#[test]
fn exact_fence_repair_preserves_native_rows_and_restores_incremental_reads() {
    let stable = "| D-42 | demo | Historical bytes. | fixture | |\n";
    let good = format!("{HEADER}~~~\n{stable}~~~\n");
    let (root, commit) = log_repo(good.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&commit, &good))) else {
        return;
    };
    let saved = keeper.json("decision_rows", Some(decision("Keep the native row.")));
    let snapshot = keeper.json("decision_document", None);
    let expected = snapshot["document"].as_str().unwrap();
    let seq = saved["seq"].as_i64().unwrap();
    let caught_up = format!("decision_document?since={seq}");
    assert_eq!(keeper.json(&caught_up, None)["rows"], json!([]));
    assert_eq!(keeper.json(&caught_up, None)["rows"], json!([]));
    let broken = format!("{HEADER}~~~\n{stable}");
    let historical: i64 = keeper.admin.query_one(
        "INSERT INTO decision_imports (commit_sha,blob_sha256,line_count,next_id,imported_by,highest_seq)
         VALUES ($1,$2,$3,9100,'fixture-router',$4) RETURNING id",
        &[&commit, &hash(&broken), &(broken.lines().count() as i64), &seq],
    ).unwrap().get(0);
    for (no, line) in (1i64..).zip(broken.split_inclusive('\n')) {
        keeper
            .admin
            .execute(
                "INSERT INTO decision_import_lines VALUES ($1,$2,$3)",
                &[&historical, &no, &line],
            )
            .unwrap();
    }
    for query in ["decision_document", "decision_document?since=0", &caught_up] {
        let mut result = keeper.call(query, None, None, false);
        assert_eq!(result.status(), 503);
        let response: Value = result.body_mut().read_json().unwrap();
        assert!(
            response["msg"]
                .as_str()
                .unwrap()
                .contains("unclosed code fence"),
            "{response}"
        );
    }
    let edited = expected.replace("Historical bytes.", "Changed history.");
    let edited_commit = protect(root.path(), &edited);
    keeper.refusal(
        "decision_import",
        stage(&keeper, &edited_commit, &edited),
        false,
        409,
        "D-42",
    );
    let bad = format!("Extra prose\n{expected}");
    let bad_commit = protect(root.path(), &bad);
    keeper.refusal(
        "decision_import",
        stage(&keeper, &bad_commit, &bad),
        false,
        409,
        "bytes preceding the unclosed fence",
    );
    let activated = expected.replace("~~~\n", "");
    let activated_commit = protect(root.path(), &activated);
    keeper.refusal(
        "decision_import",
        stage(&keeper, &activated_commit, &activated),
        false,
        409,
        "operator disposition",
    );
    let repaired_commit = protect(root.path(), expected);
    let receipt = keeper.json(
        "decision_import",
        Some(stage(&keeper, &repaired_commit, expected)),
    );
    assert_eq!(receipt["next_id"], 9100);
    assert_ne!(receipt["import_id"], historical);
    let after = keeper.json("decision_document", None);
    assert_eq!(after["seq"], seq);
    assert_eq!(after["document"], expected);
    assert_eq!(
        keeper.json("decision_document?since=0", None)["rows"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let native = keeper
        .admin
        .query_one(
            "SELECT id,kind,recorded_by FROM decision_rows WHERE seq=$1",
            &[&seq],
        )
        .unwrap();
    assert_eq!(native.get::<_, i64>(0), saved["id"].as_i64().unwrap());
    assert_eq!(native.get::<_, String>(1), "decision");
    assert_eq!(native.get::<_, String>(2), "fixture-router");
}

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

/// A new row forces retries after merge preview, and a receipt-only move forces a retry too.
#[test]
fn a_row_written_during_a_request_repeats_it() {
    let log = format!("{HEADER}| D-15 | demo | Approve demo:A. | fixture | |\n");
    let (root, head) = log_repo(log.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&head, &log))) else {
        return;
    };
    let evidence = claim_with_decision(&keeper, "A", "D-15");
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
    fence::receipt_moves_without_a_row();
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

/// The import preview counts a quoted ID for allocation and leaves it out of the row count.
#[test]
fn import_preview_allocates_above_the_highest_quoted_id() {
    let log = format!("{HEADER}~~~\n| D-9100 | demo | Quoted example. | fixture | |\n~~~\n");
    let (root, head) = log_repo(log.as_bytes());
    let output = preview(root.path(), &head);
    assert!(output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["next_id"], 9101);
    assert_eq!(report["rows"], 0);
}

/// Keeper recomputes the floor from the protected log even when a client sends a lower one.
#[test]
fn keeper_import_allocates_above_the_highest_quoted_id() {
    let log = format!("{HEADER}~~~\n| D-9100 | demo | Quoted example. | fixture | |\n~~~\n");
    let (root, head) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "log", None) else {
        return;
    };
    let request = stage(&keeper, &head, &log);
    let receipt = keeper.json("decision_import", Some(request));
    assert_eq!(receipt["next_id"], 9101);
}

/// An all-project L1 may archive the protected floor but cannot raise it.
#[test]
fn only_the_router_may_raise_the_protected_import_floor() {
    let (root, head) = log_repo(HEADER.as_bytes());
    let Some(keeper) = ledger(root.path(), "log", None) else {
        return;
    };
    let token = keeper.add_principal("fixture-importer", "l1", "demo,other");
    let post = |body: Value| {
        let mut reply = keeper.call_as("decision_import", Some(&body), None, &token);
        (
            reply.status().as_u16(),
            reply.body_mut().read_json::<Value>().unwrap(),
        )
    };
    let blob = hash(HEADER);
    let (code, reply) = post(json!({
        "blob_sha256":blob,"part":1,"parts":1,"content":HEADER
    }));
    assert_eq!(code, 200, "{reply}");
    let close = |next_id| {
        json!({
            "commit_sha":head,"blob_sha256":blob,"parts":1,"next_id":next_id
        })
    };
    let (code, reply) = post(close(9002));
    assert_eq!(code, 403, "{reply}");
    assert!(reply["msg"]
        .as_str()
        .unwrap()
        .contains("only router may reserve IDs"));
    assert!(keeper.json("decision_document", None)["import_id"].is_null());
    let (code, reply) = post(close(9001));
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
        let head = protect(root.path(), &log);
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
