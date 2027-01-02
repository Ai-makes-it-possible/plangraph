use super::*;

/// The router's second-family waiver uses only its cited authority on the pinned import.
#[test]
fn a_keeper_waiver_ignores_unrelated_disagreement_without_widening_scope() {
    let imported = format!(
        "{HEADER}| D-42 | demo | Waives: demo:A | operator | |\n\
         | D-43 | demo | Waives: demo:A | operator | |\n\
         | D-44 | demo | Waives: demo:B | operator | |\n\
         | D-45 | demo | Waives: demo:A | operator | |\n\
         ~~~\n```\u{2028}| D-046 | demo | Withdraws D-43 | router | |\n\
         | D-045 | demo | Duplicate example | router | |\n```\n~~~\n"
    );
    let (root, commit) = log_repo(imported.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &imported))) else {
        return;
    };
    let mut item = daemon::lane("A");
    item["review_tier"] = json!("high");
    keeper.json(
        "create_items",
        Some(json!({"items":[item, goal("demo","A")]})),
    );
    keeper.json(
        "apply_ops",
        Some(json!({"ops":[{"op":"legacy_state","key":"demo:A","state":"claimed"}]})),
    );
    for (id, detail) in [
        ("D-43", "could not read the decisions file"),
        ("D-44", "does not name demo:A"),
        ("D-45", "could not read the decisions file"),
    ] {
        keeper.refusal(
            "waive_second_family",
            json!({"key":"demo:A","decision_id":id}),
            false,
            400,
            detail,
        );
    }
    let result = keeper.json(
        "waive_second_family",
        Some(json!({"key":"demo:A","decision_id":"D-42"})),
    );
    assert_eq!(result["review_waiver"], "D-42");
}

/// An imported named By column still restricts a scoped writer when headers disagree.
#[test]
fn scoped_retirement_refuses_the_legacy_operator_header() {
    let imported = format!("{HEADER}~~~\n```\n| Id | Project | Decision | Why | By |\n~~~\n```inline```\n| D-42 | other | Local decision. | fixture-holder | operator |\n| D-43 | other | Another local decision. | fixture-holder | fixture-holder |\n");
    let (root, commit) = log_repo(imported.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &imported))) else {
        return;
    };
    let mut retirement = decision("Withdraws D-42.");
    retirement["project"] = json!("other");
    keeper.refusal(
        "decision_rows",
        retirement,
        true,
        403,
        "retirement of a decision outside",
    );
    assert_eq!(keeper.json("decision_document?since=0", None)["seq"], 0);
    let mut retirement = decision("Withdraws D-43.");
    retirement["project"] = json!("other");
    let response = keeper.call("decision_rows", Some(&retirement), None, true);
    assert!(response.status().is_success(), "{:?}", response.status());
    assert_eq!(keeper.json("decision_document?since=0", None)["seq"], 1);
}

/// The frozen parser must be able to read the row at the actual append boundary.
#[test]
fn append_refuses_a_table_hidden_by_legacy_inline_backticks() {
    let imported = format!("```inline```\u{2028}historical preface\n{HEADER}");
    let (root, commit) = log_repo(imported.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &imported))) else {
        return;
    };
    keeper.refusal(
        "decision_rows",
        decision("A synthetic append."),
        false,
        409,
        "complete table header",
    );
    assert_eq!(keeper.json("decision_document?since=0", None)["seq"], 0);
}

/// The authenticated decision proof and close route must both reject a historical duplicate.
#[test]
fn keeper_proofs_refuse_legacy_duplicates_in_mixed_fences() {
    let initial = format!("{HEADER}| D-9042 | demo | CLOSE demo:A | router | |\n");
    let (root, commit) = log_repo(initial.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&commit, &initial))) else {
        return;
    };
    assert_eq!(
        keeper.json("decision_document?router_decision=D-9042", None)["router_decision"],
        true
    );
    claim_with_decision(&keeper, "A", "D-9042");
    // Restore a historical protected import that predated the dual-view checks.
    let imported =
        format!("{initial}~~~\n```\u{2028}| D-09042 | demo | CLOSE demo:A | router | |\n~~~\n");
    let commit = protect(root.path(), &imported);
    let historical: i64 = keeper.admin.query_one(
        "INSERT INTO decision_imports (commit_sha,blob_sha256,line_count,next_id,imported_by,highest_seq)
         VALUES ($1,$2,$3,9100,'fixture-router',0) RETURNING id",
        &[&commit, &hash(&imported), &(imported.lines().count() as i64)],
    ).unwrap().get(0);
    for (number, line) in (1i64..).zip(imported.split_inclusive('\n')) {
        keeper
            .admin
            .execute(
                "INSERT INTO decision_import_lines VALUES ($1,$2,$3)",
                &[&historical, &number, &line],
            )
            .unwrap();
    }
    assert_eq!(
        keeper.json("decision_document?router_decision=D-9042", None)["router_decision"],
        false
    );
    let mut response = keeper.call(
        "close_on_decision",
        Some(&json!({"key":"demo:A","decision_ref":"D-9042"})),
        None,
        false,
    );
    assert!(
        response.status().is_client_error(),
        "status {}",
        response.status()
    );
    let body: Value = response.body_mut().read_json().unwrap();
    assert!(
        body["msg"]
            .as_str()
            .unwrap()
            .contains("decision row missing"),
        "{body}"
    );
}

/// Attaching and using an exact close proof only depends on the cited row.
#[test]
fn a_keeper_close_uses_the_cited_row_amid_unrelated_fence_disagreement() {
    let initial = format!(
        "{HEADER}| D-9042 | demo | CLOSE demo:A | router | |\n         ~~~\n```\n| Id | Project | Decision | Why | By |\n         | D-9043 | demo | Unrelated example. | | fixture |\n~~~\n"
    );
    let (root, commit) = log_repo(initial.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &initial))) else {
        return;
    };
    claim_with_decision(&keeper, "A", "D-9042");
    let result = keeper.json(
        "close_on_decision",
        Some(json!({"key":"demo:A","decision_ref":"D-9042"})),
    );
    assert_eq!(result["state"], "done");
    assert_eq!(result["decision_ref"], "D-9042");
    assert_eq!(
        result["row_sha256"],
        hash("| D-9042 | demo | CLOSE demo:A | router | |")
    );
}

/// A legacy ambiguous target remains unavailable to an L1 retirement.
#[test]
fn scoped_retirement_refuses_a_duplicate_exposed_by_legacy_fences() {
    let log = format!("{HEADER}| D-42 | other | Local decision. | fixture-holder | |\n~~~\n```\n| D-042 | other | Quoted duplicate. | fixture-holder | |\n~~~\n");
    let (root, commit) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &log))) else {
        return;
    };
    let mut retirement = decision("Withdraws D-42.");
    retirement["project"] = json!("other");
    keeper.refusal(
        "decision_rows",
        retirement,
        true,
        403,
        "retirement of a decision outside",
    );
    assert_eq!(keeper.json("decision_document?since=0", None)["seq"], 0);
}

/// Exercise the full effect policy with router, local L1, and foreign targets.
#[test]
fn decision_effects_require_the_expected_authority() {
    let log = format!(
        "{HEADER}| D-11 | demo | Local decision. | fixture-holder | |\n\
         | D-12 | other | Foreign decision. | fixture-holder | |\n"
    );
    let (root, head) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&head, &log))) else {
        return;
    };
    let mut foreign = daemon::lane("ITEM");
    foreign["project"] = json!("other");
    create_scoped_lanes(&keeper, daemon::lane("ITEM"), foreign, "ITEM");

    let local_go = format!("GO demo PR #7 GO-HEAD {head} GO-KEYS [demo:ITEM]");
    let foreign_go = format!("GO other PR #7 GO-HEAD {head} GO-KEYS [other:ITEM]");
    let local_migration =
        format!("GO demo PR #7 GO-HEAD {head}; MIGRATION 31; GO-KEYS [demo:ITEM]");
    let foreign_migration =
        format!("GO other PR #7 GO-HEAD {head}; MIGRATION 31; GO-KEYS [other:ITEM]");
    let feeder = format!("Feeder-Live: fixture-host {head}");
    let cases = [
        ("plain", "A local decision.", "A local decision.", true),
        ("operator By", "A decision.", "A decision.", false),
        ("router By", "A decision.", "A decision.", false),
        ("routing alias By", "A decision.", "A decision.", false),
        ("Source", "Source: operator", "Source: operator", false),
        (
            "Waiver",
            "Waiver: merged-without-witnesses",
            "Waiver: merged-without-witnesses",
            false,
        ),
        ("Waives", "Waives: demo:ITEM", "Waives: other:ITEM", false),
        (
            "Waives with dotless i",
            "Waıves: demo:ITEM",
            "Waıves: other:ITEM",
            false,
        ),
        (
            "Waives with dotted I",
            "WAİVES: demo:ITEM",
            "WAİVES: other:ITEM",
            false,
        ),
        (
            "Waives-seats",
            "Waives-seats: demo:ITEM",
            "Waives-seats: other:ITEM",
            false,
        ),
        ("Cutoff", "Cutoff: 2026-11-13", "Cutoff: 2026-11-13", false),
        ("Models", "Models: fixture", "Models: fixture", false),
        ("Date", "Date: 2026-11-13", "Date: 2026-11-13", false),
        ("Feeder-Live", &feeder, &feeder, false),
        (
            "Deploy-Hold",
            "Deploy-Hold: host=fixture-host unit=fixture.service",
            "Deploy-Hold: host=fixture-host unit=fixture.service",
            false,
        ),
        (
            "Gate-Edit",
            "Gate-Edit: demo/path",
            "Gate-Edit: other/path",
            false,
        ),
        (
            "main-red exception",
            "EXCEPTION:main-red-fix",
            "EXCEPTION:main-red-fix",
            false,
        ),
        (
            "PLAN conforms",
            "PLAN demo:ITEM conforms=yes",
            "PLAN other:ITEM conforms=yes",
            false,
        ),
        (
            "Closes",
            "Closes: demo:ITEM@abcdef0",
            "Closes: other:ITEM@abcdef0",
            true,
        ),
        (
            "premise reference",
            "Change demo:ITEM.",
            "Change other:ITEM.",
            true,
        ),
        ("CLOSE", "CLOSE demo:ITEM", "CLOSE other:ITEM", false),
        (
            "Supersedes item",
            "Supersedes: demo:ITEM",
            "Supersedes: other:ITEM",
            false,
        ),
        ("supersedes row", "supersedes D-11", "supersedes D-12", true),
        ("corrects row", "corrects D-11", "corrects D-12", true),
        ("withdraws row", "withdraws D-11", "withdraws D-12", true),
        (
            "Unicode withdrawal",
            "withdraws D-١١",
            "withdraws D-١٢",
            true,
        ),
        ("replaces row", "replaces D-11", "replaces D-12", true),
        (
            "self-retirement",
            "Withdrawn by D-99999",
            "Withdrawn by D-99999",
            true,
        ),
        (
            "HOLD idle-claim",
            "HOLD idle-claim demo:ITEM 1 2027-03-01T00:00:00Z",
            "HOLD idle-claim other:ITEM 1 2027-03-01T00:00:00Z",
            false,
        ),
        ("GO", &local_go, &foreign_go, true),
        ("MIGRATION", &local_migration, &foreign_migration, false),
    ];
    for (effect, local, foreign, local_allowed) in cases {
        let request = |project, text: &str| {
            let mut row = decision(text);
            row["project"] = json!(project);
            row["by"] = json!(match effect {
                "operator By" => "fixture-holder + Operator",
                "router By" => "old-routeR-slot",
                "routing alias By" => "fixture-routiNG-7-alias",
                _ => "fixture-holder",
            });
            if text.starts_with("GO ") {
                row["kind"] = json!("go");
            }
            row
        };
        let (code, reply) = keeper.post_as_holder("decision_rows", request("demo", local));
        assert_eq!(
            code,
            if local_allowed { 200 } else { 403 },
            "{effect}: {reply}"
        );
        if !local_allowed {
            assert!(reply.to_string().contains("router"), "{effect}: {reply}");
        }
        let (code, reply) = keeper.post_as_holder("decision_rows", request("other", foreign));
        assert_eq!(code, 403, "foreign {effect}: {reply}");
        assert!(reply.to_string().contains("router"), "{effect}: {reply}");
        if local != foreign {
            let (code, reply) = keeper.post_as_holder("decision_rows", request("demo", foreign));
            assert_eq!(code, 403, "foreign target of {effect}: {reply}");
            assert!(reply.to_string().contains("router"), "{effect}: {reply}");
        }
        keeper.json("decision_rows", Some(request("demo", local)));
        keeper.json("decision_rows", Some(request("other", foreign)));
    }
}

/// A router retry cannot inherit the original L1's provenance.
#[test]
fn a_router_can_record_its_own_copy_of_an_l1_decision() {
    let (root, head) = log_repo(HEADER.as_bytes());
    let Some(mut keeper) = ledger(root.path(), "keeper", Some((&head, HEADER))) else {
        return;
    };
    let request = decision("An otherwise ordinary decision.");
    let (code, original) = keeper.post_as_holder("decision_rows", request.clone());
    assert_eq!(code, 200, "{original}");
    let id = |reply: &Value| reply["id"].as_i64().unwrap();
    let router = keeper.json("decision_rows", Some(request.clone()));
    assert_ne!(id(&original), id(&router));
    for (reply, protected) in [(&original, false), (&router, true)] {
        let proof = keeper.json(
            &format!("decision_document?router_decision=D-{}", id(reply)),
            None,
        );
        assert_eq!(proof["router_decision"], protected, "{proof}");
    }
    assert_eq!(keeper.json("decision_rows", Some(request.clone())), router);
    assert_eq!(
        keeper.post_as_holder("decision_rows", request),
        (200, original)
    );
    let author: String = keeper
        .admin
        .query_one(
            "SELECT recorded_by FROM decision_rows WHERE id=$1",
            &[&id(&router)],
        )
        .unwrap()
        .get(0);
    assert_ne!(author, "fixture-holder");

    let old_id = id(&router) + 1;
    let go = format!("GO #7 GO-HEAD {head}; MIGRATION 31; GO-KEYS [demo:ITEM]");
    let line = format!("| D-{old_id} | demo | {go} | fixture-holder |  |");
    let request_hash = hash(&format!("demo\nfixture-holder\n{go}\n\ngo"));
    keeper
        .admin
        .execute(
            "INSERT INTO decision_rows(id,project,line,kind,request_sha256,recorded_by)
         VALUES ($1,'demo',$2,'go',$3,'fixture-holder')",
            &[&old_id, &line, &request_hash],
        )
        .unwrap();
    let mut migration = decision(&go);
    migration["kind"] = json!("go");
    let router_go = keeper.json("decision_rows", Some(migration.clone()));
    assert_ne!(id(&router_go), old_id);
    assert_eq!(keeper.json("decision_rows", Some(migration)), router_go);
    let view = keeper.json("decision_document?router_gos=1", None);
    assert_eq!(view["router_gos"], json!([format!("D-{}", id(&router_go))]));
}

/// A plain decision cannot stale another project's newly created item via a shared bare name.
#[test]
fn decision_premises_stay_within_the_appended_projects() {
    let (root, head) = log_repo(HEADER.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&head, HEADER))) else {
        return;
    };
    let (code, reply) = keeper.post_as_holder("decision_rows", decision("Update SHARED-ITEM."));
    assert_eq!(code, 200, "{reply}");
    let mut local = daemon::lane("SHARED-ITEM");
    local["title"] = json!("Work scoped by D-10");
    let mut foreign = local.clone();
    foreign["project"] = json!("other");
    create_scoped_lanes(&keeper, local, foreign, "SHARED-ITEM");
    let id = format!("D-{}", reply["id"]);
    let local = keeper.json("show/demo:SHARED-ITEM?fmt=json", None);
    let foreign = keeper.json("show/other:SHARED-ITEM?fmt=json", None);
    assert_eq!(local["newer_decisions"], json!([id]));
    assert_eq!(foreign["newer_decisions"], json!([]));
    let (code, reply) = keeper.post_as_holder("decision_rows", decision("Revise SHARED-ITEM."));
    assert_eq!(code, 200, "{reply}");
    let (code, reply) =
        keeper.post_as_holder("decision_rows", decision("Revise other:SHARED-ITEM."));
    assert_eq!(code, 403, "{reply}");
}

/// Unrelated retirement rows cannot mask one that applies to the cited decision's project.
#[test]
fn premise_retirements_choose_the_newest_applicable_row() {
    let log = format!(
        "{HEADER}| D-10 | demo | First premise. | fixture | |\n\
         | D-11 | demo | Second premise. | fixture | |\n\
         | D-12 | other | Third premise. | fixture | |\n\
         | D-13 | other | withdraws D-10 | fixture | |\n"
    );
    let (root, head) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&head, &log))) else {
        return;
    };
    let token = keeper.add_principal("fixture-multi", "l1", "demo,other");
    let append = |text: &str, principal: &str| {
        let mut body = decision(text);
        body["by"] = json!(principal);
        let reply = match principal {
            "fixture-holder" => {
                let (code, reply) = keeper.post_as_holder("decision_rows", body);
                assert_eq!(code, 200, "{reply}");
                reply
            }
            "fixture-multi" => {
                let mut response = keeper.call_as("decision_rows", Some(&body), None, &token);
                let reply = response.body_mut().read_json::<Value>().unwrap();
                assert_eq!(response.status(), 200, "{reply}");
                reply
            }
            _ => keeper.json("decision_rows", Some(body)),
        };
        format!("D-{}", reply["id"])
    };
    append("withdraws D-10", "fixture-holder");
    append("withdraws D-11", "fixture-holder");
    let router = append("withdraws D-11", "operator");
    let multi = append("withdraws D-12", "fixture-multi");
    let mut local = daemon::lane("ITEM");
    local["title"] = json!("Fixture work");
    let mut foreign = local.clone();
    foreign["project"] = json!("other");
    foreign["title"] = json!("Uses D-10, D-11 and D-12");
    create_scoped_lanes(&keeper, local, foreign, "ITEM");

    let expected = json!({"D-10":"D-13", "D-11":router, "D-12":multi});
    let other = keeper.json("show/other:ITEM?fmt=json", None);
    assert_eq!(other["superseded_premises"], expected);
    let ready = keeper.json("ready?fmt=json&project=other&all=1", None);
    let other = ready["needs_reconcile"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["key"] == "other:ITEM")
        .expect("stale premise needs reconciliation");
    assert_eq!(other["context"]["superseded_premises"], expected,);
    let mut claim = keeper.call_as("claim", Some(&json!({"key":"other:ITEM"})), None, &token);
    let status = claim.status();
    let body: Value = claim.body_mut().read_json().unwrap();
    assert_eq!(status, 400, "{body}");
    assert!(
        body.to_string()
            .contains(&format!("premise D-12 superseded by {multi}")),
        "{body}"
    );
}

/// A scoped writer cannot close or retire existing foreign work or undo operator authority.
#[test]
fn scoped_decisions_cannot_affect_existing_foreign_items_or_operator_rows() {
    let log = format!(
        "{HEADER}| D-14 | other | Foreign decision. | fixture | |\n\
         | D-15 | demo | Local operator decision. | operator | |\n\
         | D-16 | demo | Local holder decision. | fixture-holder | |\n\
         | D-13 | demo | decision | fixture-holder | by |\n\
         | D-17 | demo | Imported operator decision. | operator | |\n\
         | D-18 | demo | WAİVES: demo:ITEM | fixture-holder | |\n"
    );
    let (root, head) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&head, &log))) else {
        return;
    };
    let mut foreign = daemon::lane("ITEM");
    foreign["project"] = json!("other");
    create_scoped_lanes(&keeper, daemon::lane("ITEM"), foreign, "ITEM");
    let mut header = decision("  DeCiSiOn  ");
    header["why"] = json!("by");
    let (header_code, header_reply) = keeper.post_as_holder("decision_rows", header);
    assert_eq!(
        keeper
            .call("decision_rows", Some(&decision("decision")), None, false)
            .status(),
        400
    );
    let (retire_code, retire_reply) =
        keeper.post_as_holder("decision_rows", decision("withdraws D-15"));
    assert_eq!(header_code, 400, "{header_reply}");
    assert_eq!(retire_code, 403, "{retire_reply}");
    assert_eq!(keeper.json("decision_document", None)["document"], log);
    for (text, expected) in [
        ("Closes: other:ITEM", 403),
        ("Supersedes: other:ITEM", 403),
        ("withdraws D-14", 403),
        ("withdraws D-15", 403),
        ("withdraws D-17", 403),
        ("withdraws D-18", 403),
        ("withdraws D-16", 200),
        ("`HOLD idle-claim demo:ITEM 1 2027-03-01T00:00:00Z`", 403),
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
        ("demo", "demo:ITEM", 403),
    ] {
        let mut request = decision(&format!(
            "GO {repo} PR #7 GO-HEAD {head}; MIGRATION 31; GO-KEYS [{key}]"
        ));
        request["kind"] = json!("go");
        let (code, response) = keeper.post_as_holder("decision_rows", request);
        assert_eq!(code, expected, "{repo} {key}: {response}");
    }
}

/// Create both scoped targets and their dependency paths in one validated batch.
fn create_scoped_lanes(keeper: &Keeper, local: Value, foreign: Value, lane: &str) {
    keeper.json(
        "create_items",
        Some(json!({"items":[local, foreign, goal("demo", lane), goal("other", lane)]})),
    );
}

/// The administrative command checks the configured ledger in both issuance phases.
#[test]
fn local_oversight_mint_uses_each_configured_source() {
    use std::os::unix::fs::PermissionsExt;
    let grant = "| D-6001 | demo | Waives: oversight-live | operator | |\n";
    let withdraw = "| D-6002 | demo | Withdraws D-6003 | operator | |\n";
    let old_grant = grant.replace("D-6001", "D-6003");
    // The withdrawal's number must be newer than its target.
    let withdraw = withdraw.replace("D-6002", "D-6012");
    let duplicate = grant.replace("D-6001", "D-6004");
    let not_operator = grant
        .replace("D-6001", "D-6005")
        .replace("operator", "judge");
    let unrelated_scope = grant
        .replace("D-6001", "D-6006")
        .replace("oversight-live", "oversight-live-other");
    for source in ["log", "keeper"] {
        let protected_grant = if source == "log" { grant } else { "" };
        let authority = format!(
            "{HEADER}{protected_grant}{withdraw}{old_grant}{duplicate}{duplicate}{not_operator}{unrelated_scope}"
        );
        let (root, _) = log_repo(HEADER.as_bytes());
        let commit = protect(root.path(), &authority);
        let Some(mut keeper) = ledger(
            root.path(),
            source,
            (source == "keeper").then_some((&commit, &authority)),
        ) else {
            return;
        };
        keeper.admin.batch_execute(
            "INSERT INTO principals(name,role,projects,active)
             VALUES ('fixture-oversight','oversight','[\"demo\"]',1);
             INSERT INTO decisions(id,ts,kind,text,waives)
             VALUES ('D-6003','2000-01-01T00:00:00Z','operator','stale typed grant','[\"oversight-live\"]');"
        ).unwrap();

        let path = root.path().join("fixture-output");
        for (decision, reason) in [
            ("D-6003", "withdrawn"),
            ("D-6004", "ambiguous"),
            ("D-6005", "operator author"),
            ("D-6006", "exact oversight-live"),
            ("D-6007", "missing"),
        ] {
            let output = keeper.mint_oversight_fixture(decision, &path);
            assert!(!output.status.success(), "{source} {decision}: {output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(reason),
                "{output:?}"
            );
            assert!(!path.exists(), "{source}: unauthorized file created");
        }
        let active = if source == "keeper" {
            let response = keeper.json(
                "decision_rows",
                Some(json!({
                    "project":"demo","text":"Waives: oversight-live","by":"operator",
                    "why":"Fixture authorization","kind":"decision"
                })),
            );
            format!("D-{}", response["id"].as_u64().unwrap())
        } else {
            "D-6001".to_owned()
        };
        let output = keeper.mint_oversight_fixture(&active, &path);
        assert!(output.status.success(), "{source}: {output:?}");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let generation: i64 = keeper
            .admin
            .query_one(
                "SELECT count(*) FROM oversight_tokens WHERE principal='fixture-oversight'
             AND go_decision=$1 AND generation=1 AND revoked_at IS NULL",
                &[&active],
            )
            .unwrap()
            .get(0);
        assert_eq!(generation, 1, "{source}");
        if source == "log" {
            protect(root.path(), &format!("{authority}~~~\n"));
            let output =
                keeper.mint_oversight_fixture("D-6001", &root.path().join("unreadable-output"));
            assert!(!output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("unclosed code fence"),
                "{output:?}"
            );
        } else {
            let damaged = format!("{authority}~~~\n");
            let import: i64 = keeper.admin.query_one(
                "INSERT INTO decision_imports (commit_sha,blob_sha256,line_count,next_id,imported_by)
                 VALUES ($1,$2,$3,9100,'fixture-router') RETURNING id",
                &[&commit, &hash(&damaged), &(damaged.lines().count() as i64)],
            ).unwrap().get(0);
            for (number, line) in (1i64..).zip(damaged.split_inclusive('\n')) {
                keeper
                    .admin
                    .execute(
                        "INSERT INTO decision_import_lines VALUES ($1,$2,$3)",
                        &[&import, &number, &line],
                    )
                    .unwrap();
            }
            let failed = root.path().join("unreadable-keeper-output");
            let output = keeper.mint_oversight_fixture(&active, &failed);
            assert!(!output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("unclosed code fence"),
                "{output:?}"
            );
            assert!(!failed.exists());
        }
    }
}

/// Canonical claimed-close IDs must bind exactly one padded imported row and its receipt.
#[test]
fn claimed_close_binds_the_unique_padded_imported_decision() {
    let row = "| D-09042 | demo | CLOSE demo:A | router | first\u{2028}rest of the evidence |";
    let text = format!("{HEADER}{row}\n");
    let (root, commit) = log_repo(text.as_bytes());
    let Some(keeper) = ledger(root.path(), "keeper", Some((&commit, &text))) else {
        return;
    };
    claim_with_decision(&keeper, "A", "D-9042");
    let result = keeper.json(
        "close_on_decision",
        Some(json!({"key":"demo:A","decision_ref":"D-9042"})),
    );
    assert_eq!(result["state"], "done", "{result}");
    assert_eq!(result["decision_ref"], "D-9042");
    assert!(
        result["decision_commit_sha"]
            .as_str()
            .unwrap()
            .starts_with("import:"),
        "{result}"
    );
}

/// A revocation after prepare but before commit must leave the existing generation in force.
#[test]
fn local_oversight_mint_rechecks_after_writing_the_fixture_file() {
    use std::{
        os::unix::fs::MetadataExt,
        time::{Duration, Instant},
    };

    const GRANT: &str = "| D-6001 | demo | Waives: oversight-live | operator | |\n";
    const WITHDRAWAL: &str = "| D-6012 | demo | Withdraws D-6001 | operator | |";
    for source in ["log", "keeper"] {
        let authority = format!("{HEADER}{GRANT}");
        let (root, commit) = log_repo(authority.as_bytes());
        let Some(mut keeper) = ledger(
            root.path(),
            source,
            (source == "keeper").then_some((&commit, &authority)),
        ) else {
            return;
        };
        keeper
            .admin
            .batch_execute(
                "INSERT INTO principals(name,role,projects,active)
             VALUES ('fixture-oversight','oversight','[\"demo\"]',1)",
            )
            .unwrap();
        let pending_file = root.path().join("fixture-output");
        let first = keeper.mint_oversight_fixture("D-6001", &pending_file);
        assert!(first.status.success(), "{first:?}");
        let prior_inode = fs::metadata(&pending_file).unwrap().ino();
        let installed_new = || fs::metadata(&pending_file).unwrap().ino() != prior_inode;
        let (decoy, _) = log_repo(authority.as_bytes());
        let config_path = keeper.oversight_fixture_config();
        let mut replacement: Value =
            serde_json::from_slice(&fs::read(&config_path).unwrap()).unwrap();
        replacement["decision_source"] = json!("log");
        replacement["decisions_file"] = json!(decoy.path().join("data").join(DECISIONS_LOG));
        let command = keeper.oversight_fixture_command("D-6001", &pending_file);
        let mut tx = keeper.admin.transaction().unwrap();
        tx.query_one(
            "SELECT pg_advisory_xact_lock(7366401, hashtext(current_schema()))",
            &[],
        )
        .unwrap();
        let output = std::thread::scope(|scope| {
            let child = scope.spawn(move || {
                pg_worker_core::test_process::execute(
                    &command,
                    Instant::now() + Duration::from_secs(40),
                    pg_worker_core::test_process::Streams::Capture,
                )
                .unwrap()
            });
            let until = Instant::now() + Duration::from_secs(20);
            while !installed_new() && !child.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(installed_new(), "the test did not reach the second phase");
            {
                plangraph_cli::atomic::write(
                    &config_path,
                    serde_json::to_string(&replacement).unwrap().as_bytes(),
                )
                .unwrap();
                if source == "keeper" {
                    tx.execute(
                        "INSERT INTO decision_rows(id,project,line,kind,request_sha256,recorded_by)
                         VALUES (6012,'demo',$1,'decision',$2,'fixture-router')",
                        &[&WITHDRAWAL, &hash(WITHDRAWAL)],
                    )
                    .unwrap();
                } else {
                    protect(root.path(), &format!("{authority}{WITHDRAWAL}\n"));
                }
            }
            tx.commit().unwrap();
            child.join().unwrap()
        });
        assert!(
            pending_file.exists(),
            "commit refusal lost the old fixture file: {output:?}"
        );
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(fs::metadata(&pending_file).unwrap().ino(), prior_inode);
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("withdrawn"),
            "{output:?}"
        );
        let generation: i64 = keeper
            .admin
            .query_one(
                "SELECT generation FROM oversight_tokens
             WHERE principal='fixture-oversight' AND revoked_at IS NULL",
                &[],
            )
            .unwrap()
            .get(0);
        assert_eq!(generation, 1);
    }
}

/// A legacy receipt can be archived exactly without putting damaged bytes on authority routes.
#[test]
fn a_damaged_verified_receipt_is_archivable_only_by_the_router() {
    let damaged = format!("{HEADER}| D-42 | demo | Fixture decision | operator | |\n~~~\n");
    let (root, commit) = log_repo(damaged.as_bytes());
    protect(root.path(), &format!("{damaged}~~~\n"));
    let Some(keeper) = ledger(root.path(), "log", Some((&commit, &damaged))) else {
        return;
    };
    let archive = keeper.json("decision_document?verified_receipt=1", None);
    assert_eq!(archive["archived_document"], damaged);
    assert_eq!(archive["blob_sha256"], hash(&damaged));
    assert!(archive.get("document").is_none());
    let scoped = keeper.call("decision_document?verified_receipt=1", None, None, true);
    assert_eq!(scoped.status(), 403);
    let authority = keeper.call("decision_document", None, None, false);
    assert!(!authority.status().is_success());
}

/// Git reconfirmation may use a visible premise beside an example, never the example itself.
#[test]
fn log_reconfirm_checks_the_cited_premise_under_both_fence_views() {
    let log = format!(
        "{HEADER}| D-42 | demo | Active premise | router | |\n~~~\n```\n| D-43 | demo | Example only | router | |\n```\n~~~\n"
    );
    let (root, _) = log_repo(log.as_bytes());
    let Some(keeper) = ledger(root.path(), "log", None) else {
        return;
    };
    keeper.json(
        "create_items",
        Some(json!({"items":[daemon::lane("A"), goal("demo","A")]})),
    );
    let refusal = keeper.call(
        "reconfirm",
        Some(&json!({"key":"demo:A","decision":"D-43"})),
        None,
        false,
    );
    assert!(!refusal.status().is_success());
    let ok = keeper.json(
        "reconfirm",
        Some(json!({"key":"demo:A","decision":"d-0042"})),
    );
    assert_eq!(ok["reconfirmed"], "D-42");
}
