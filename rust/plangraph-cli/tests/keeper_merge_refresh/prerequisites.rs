//! Exercise spec prerequisites through the native daemon and regular authenticated routes.
#[path = "prerequisites/fixture.rs"]
mod fixture;
#[path = "../../../test_support/keeper_postgres.rs"]
mod keeper_postgres;

#[path = "prerequisites/daemon.rs"]
mod daemon;
#[path = "prerequisites/graph.rs"]
mod graph;

use daemon::{lane, row, Keeper};
use fixture::{git, govern, repo, scaffold};
use graph::{assert_valid_seed, definition_seed, readiness_seed, with_goal, work_definition};
use serde_json::{json, Value};

/// Verify materialization, canonical aliasing, previews, retries and rollback using Keeper HTTP.
#[test]
fn definition_materializes_spec_edges() {
    let seed = definition_seed();
    let work = work_definition();
    assert_valid_seed(&seed, &work);
    let repo = repo();
    let root = repo.path();
    for (id, deps) in [
        ("WORK", vec!["demo:DEP", "other:OLD"]),
        ("BATCH", vec!["demo:NEW-DEP"]),
        ("SELF", vec!["other:SELF"]),
        ("CANCELLED", vec!["demo:STOPPED"]),
        ("SCOPED", vec!["other:ONLY"]),
        ("EDIT", vec!["demo:DEP"]),
        ("HOLDER", vec!["demo:HUMAN"]),
        ("CYCLE", vec!["demo:CYCLE-DEP"]),
        ("CAP", vec!["demo:DEP"]),
        ("FALSE", vec!["demo:DEP"]),
        ("ZERO", vec!["demo:DEP"]),
        ("EMPTY-OBJECT", vec!["demo:DEP"]),
        ("EMPTY-TEXT", vec!["demo:DEP"]),
    ] {
        scaffold(root, &format!("demo:{id}"));
        govern(root, id, &deps, &[], false);
    }
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "spec prerequisites"]);
    git(root, &["tag", "-am", "reviewed spec", "reviewed-spec"]);
    let Some(mut keeper) = Keeper::start_at(root, "refs/tags/reviewed-spec") else {
        return;
    };
    keeper.json("create_items", Some(json!({"items":seed})));
    keeper.json("apply_ops", Some(json!({"ops":[{"op":"rehome","key":"other:OLD","new_project":"demo"},{"op":"rehome","key":"other:SELF","new_project":"demo"}]})));
    keeper.json(
        "cancel",
        Some(json!({"key":"demo:STOPPED","reason":"Fixture cancellation"})),
    );
    let before = keeper.snapshot();
    keeper.preview(&work);
    keeper.preview(&work);
    assert_eq!(keeper.snapshot()["head_seq"], before["head_seq"]);
    keeper.json("create_items", Some(json!({"items":work})));
    let request = json!({"key":"demo:WORK","n":4});
    let mut first = keeper.call(
        "set_priority",
        Some(&request),
        Some("definition-fixture-1"),
        false,
    );
    let mut replay = keeper.call(
        "set_priority",
        Some(&request),
        Some("definition-fixture-1"),
        false,
    );
    assert!(first.status().is_success() && replay.status().is_success());
    let first: Value = first.body_mut().read_json().unwrap();
    assert_eq!(first, replay.body_mut().read_json::<Value>().unwrap());
    let committed = keeper.snapshot();
    assert_eq!(
        row(&committed, "demo:WORK")["depends_on"],
        json!(["demo:DEP", "demo:MANUAL", "demo:OLD"])
    );
    let edit = json!({"key":"demo:WORK","fields":{"depends_on":{"remove":["other:OLD"]}}});
    keeper.refusal("edit_definition", edit.clone(), true, 403, "demo");
    keeper.refusal(
        "edit_definition",
        edit,
        false,
        400,
        "mandatory spec prerequisite demo:OLD",
    );
    let ordered = vec![
        json!({"op":"create","item":lane("NEW-DEP")}),
        json!({"op":"create","item":with_goal("BATCH-GOAL", vec![lane("BATCH")])}),
    ];
    let mut operations = ordered.clone();
    operations.push(json!({"op":"remove_dep","key":"demo:WORK","dep":"demo:DEP"}));
    keeper.refusal(
        "apply_ops",
        json!({"ops":operations}),
        false,
        400,
        "mandatory spec prerequisite demo:DEP",
    );
    let after = keeper.snapshot();
    assert_eq!(after["head_seq"], committed["head_seq"]);
    assert_eq!(after["items"], committed["items"]);
    assert_eq!(after["aliases"], committed["aliases"]);
    keeper.json("apply_ops", Some(json!({"ops":ordered})));
    assert_eq!(
        row(&keeper.snapshot(), "demo:BATCH")["depends_on"],
        json!(["demo:NEW-DEP"])
    );
    keeper.json(
        "grant_apply",
        Some(json!({"principal":"fixture-foreign","project":"demo"})),
    );
    let scoped =
        json!({"ops":[{"op":"create","item":with_goal("SCOPED-GOAL", vec![lane("SCOPED")])}]});
    let mut refusal = keeper.call("apply_ops", Some(&scoped), None, true);
    assert_eq!(refusal.status().as_u16(), 403);
    assert!(refusal
        .body_mut()
        .read_to_string()
        .unwrap()
        .contains("other:ONLY"));
    keeper.refusal(
        "create_items",
        json!({"items":with_goal("CANCELLED-GOAL", vec![lane("CANCELLED")])}),
        false,
        400,
        "depends_on_cancelled",
    );
    keeper.refusal(
        "edit_definition",
        json!({"key":"demo:SELF","fields":{"title":"Still a fixture"}}),
        false,
        400,
        "resolves to itself",
    );
    for invalid in [json!(null), json!([]), json!({}), json!(19), json!(false)] {
        let reason = if invalid.is_null() {
            "missing field 'key'"
        } else {
            "key must be a string"
        };
        let body = json!({"key":invalid,"fields":{"title":"Still a fixture"}});
        keeper.refusal("edit_definition", body, false, 400, reason);
    }

    let false_inputs = [
        ("FALSE", json!(false)),
        ("ZERO", json!(0)),
        ("EMPTY-OBJECT", json!({})),
        ("EMPTY-TEXT", json!("")),
    ];
    let creations = false_inputs
        .iter()
        .map(|(id, raw)| {
            let mut value = lane(id);
            value["depends_on"] = raw.clone();
            value
        })
        .collect::<Vec<_>>();
    keeper.json(
        "create_items",
        Some(json!({"items":with_goal("FALSE-INPUTS-GOAL", creations)})),
    );
    let current = keeper.snapshot();
    for (id, _) in false_inputs {
        assert_eq!(
            row(&current, &format!("demo:{id}"))["depends_on"],
            json!(["demo:DEP"])
        );
    }

    let mut claimed = lane("EDIT");
    claimed["state"] = json!("claimed");
    keeper.json(
        "import_items",
        Some(json!({"items":with_goal("EDIT-GOAL", vec![claimed,lane("CYCLE")])})),
    );
    let claim_epoch = row(&keeper.snapshot(), "demo:EDIT")["epoch"]
        .as_u64()
        .unwrap();
    keeper.json(
        "edit_definition",
        Some(json!({"key":"demo:EDIT","fields":{"depends_on":{"add":["MANUAL"]}}})),
    );
    let snapshot = keeper.snapshot();
    assert_eq!(
        row(&snapshot, "demo:EDIT")["depends_on"],
        json!(["demo:DEP", "demo:MANUAL"])
    );
    assert!(row(&snapshot, "demo:EDIT")["epoch"].as_u64().unwrap() > claim_epoch);

    let mut human = lane("HUMAN");
    human["kind"] = json!("operator_task");
    let mut holder = lane("HOLDER");
    holder["state"] = json!("claimed");
    holder["owner"] = json!("fixture-holder");
    holder["depends_on"] = json!(["MANUAL"]);
    keeper.json(
        "import_items",
        Some(json!({"items":with_goal("HOLDER-GOAL", vec![human, holder])})),
    );
    keeper
        .admin
        .execute(
            "UPDATE items SET lease_until='2099-01-01T00:00:00Z' WHERE key='demo:HOLDER'",
            &[],
        )
        .unwrap();
    let mut reply = keeper.edit_as_holder("demo:HOLDER", json!(["MANUAL"]));
    assert!(
        reply.status().is_success(),
        "{:?}",
        reply.body_mut().read_to_string()
    );
    assert_eq!(
        row(&keeper.snapshot(), "demo:HOLDER")["depends_on"],
        json!(["demo:HUMAN", "demo:MANUAL"])
    );
    let saved = keeper.snapshot();
    for deps in [json!(["HUMAN"]), json!(["MANUAL"])] {
        let mut reply = keeper.edit_as_holder("demo:HOLDER", deps);
        assert_eq!(reply.status().as_u16(), 403);
        assert!(reply
            .body_mut()
            .read_to_string()
            .unwrap()
            .contains("additions only"));
    }
    let current = keeper.snapshot();
    assert_eq!(current["head_seq"], saved["head_seq"]);
    assert_eq!(
        row(&current, "demo:HOLDER")["depends_on"],
        row(&saved, "demo:HOLDER")["depends_on"]
    );

    keeper
        .admin
        .execute(
            "UPDATE items SET design_ref='docs/specs/EDIT.md' WHERE key='demo:HOLDER'",
            &[],
        )
        .unwrap();
    for (deps, reason) in [
        (json!("MANUAL"), "only adding open operator dependencies"),
        (
            json!({"add":["HUMAN"]}),
            "only adding open operator dependencies",
        ),
        (json!([]), "additions only"),
        (json!(["HUMAN", "MANUAL"]), "additions only"),
        (
            json!(["HUMAN", "MANUAL", "other:ONLY"]),
            "added dependencies must be open operator items",
        ),
    ] {
        let mut reply = keeper.edit_as_holder("demo:HOLDER", deps);
        let result: Value = reply.body_mut().read_json().unwrap();
        assert_eq!(reply.status().as_u16(), 403, "{result}");
        assert_eq!(result["error"], "forbidden");
        assert!(result["msg"].as_str().unwrap().contains(reason), "{result}");
    }

    let mut cycle_dep = lane("CYCLE-DEP");
    cycle_dep["depends_on"] = json!(["CYCLE"]);
    keeper.json(
        "create_items",
        Some(json!({"items":with_goal("CYCLE-DEP-GOAL", vec![cycle_dep])})),
    );
    keeper.refusal(
        "edit_definition",
        json!({"key":"demo:CYCLE","fields":{"title":"Try a cycle"}}),
        false,
        400,
        "cycle",
    );

    let cap_deps: Vec<_> = (0..200).map(|n| format!("CAP-{n}")).collect();
    for (batch, chunk) in cap_deps.chunks(40).enumerate() {
        let rows = with_goal(
            &format!("CAP-GOAL-{batch}"),
            chunk.iter().map(|id| lane(id)).collect(),
        );
        keeper.json("create_items", Some(json!({"items":rows})));
    }
    let mut cap = lane("CAP");
    cap["depends_on"] = json!(cap_deps);
    keeper.refusal(
        "create_items",
        json!({"items":with_goal("CAP-GOAL", vec![cap])}),
        false,
        400,
        "exceeds the limit of 200",
    );
}

/// Verify strict eligibility despite a train witness, and enforce the ready limit after gates.
#[test]
fn ready_excludes_open_spec_prerequisites() {
    let seed = readiness_seed();
    assert_valid_seed(&seed, &[]);
    let repo = repo();
    let root = repo.path();
    graph::compatibility_packets(root);
    for (id, deps, questions, hold) in [
        ("HOLD", &[][..], &["Q1"][..], true),
        ("TRAIN", &["demo:DEP"][..], &[][..], false),
        ("MISSING", &["demo:DONE"][..], &[][..], false),
        ("CANCEL-BLOCKED", &["demo:STOPPED"][..], &[][..], false),
    ] {
        scaffold(root, &format!("demo:{id}"));
        govern(root, id, deps, questions, hold);
    }
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "spec prerequisites"]);
    let mut keeper = match Keeper::start(root) {
        Some(keeper) => keeper,
        None => return,
    };
    keeper.json("import_items", Some(json!({"items":seed})));
    keeper
        .admin
        .execute("UPDATE items SET state='done' WHERE key='demo:DONE'", &[])
        .unwrap();
    keeper.json(
        "cancel",
        Some(json!({"key":"demo:STOPPED","reason":"Fixture cancellation"})),
    );
    let base = git(root, &["rev-parse", "HEAD"]);
    let manifest = json!({"batch_key":"fixture","parts":[{"pr":5,"head":base,"review_runs":{"demo:DEP":["review-run"]}}]}).to_string();
    keeper
        .admin
        .execute(
            "INSERT INTO landing_trains (repo,pr,base,head,manifest) VALUES ('demo',5,$1,$1,$2)",
            &[&base, &manifest],
        )
        .unwrap();
    let ready = keeper.json("ready?fmt=json&project=demo&n=1&mine=1", None);
    assert_eq!(ready["items"][0]["key"], "demo:GOES");
    assert_eq!(
        ready["spec_blocked"],
        json!([
            {"key":"demo:BAD-DECLARATION","reasons":[{"code":"unverified_packet"}]},
            {"key":"demo:CANCEL-BLOCKED","reasons":[{"code":"missing_edge","prerequisite":"demo:STOPPED","state":"cancelled"},{"code":"unmet_prerequisite","prerequisite":"demo:STOPPED","state":"cancelled"}]},
            {"key":"demo:HOLD","reasons":[{"code":"open_question","id":"Q1"},{"code":"held_at_dispatch"}]},
            {"key":"demo:INVALID","reasons":[{"code":"unverified_packet"}]},
            {"key":"demo:MISSING","reasons":[{"code":"missing_edge","prerequisite":"demo:DONE","state":"done"}]},
            {"key":"demo:TRAIN","reasons":[{"code":"unmet_prerequisite","prerequisite":"demo:DEP","state":"open"}]}
        ])
    );
    let uncapped = keeper.json("ready?fmt=json&project=demo&n=99999999999999999999", None);
    assert_eq!(
        uncapped["items"],
        keeper.json("ready?fmt=json&project=demo&all=1", None)["items"]
    );
    graph::check_legacy_ready(&keeper, &uncapped);
    let text = keeper
        .call("ready?project=demo&n=0", None, None, false)
        .body_mut()
        .read_to_string()
        .unwrap();
    assert!(text.starts_with("Spec blocked "));
    for blocker in [
        "demo:CANCEL-BLOCKED: unmet_prerequisite demo:STOPPED cancelled",
        "demo:TRAIN: unmet_prerequisite demo:DEP open",
        "demo:HOLD: open_question Q1",
        "demo:HOLD: held_at_dispatch",
        "demo:MISSING: missing_edge demo:DONE done",
        "demo:INVALID: unverified_packet",
    ] {
        assert!(text.contains(&format!("Spec blocked {blocker}")), "{text}");
    }
    govern(root, "HOLD", &[], &[], false);
    git(root, &["add", "docs"]);
    git(root, &["commit", "-qm", "authorized resolution"]);
    assert_eq!(
        keeper.json("ready?fmt=json&project=demo&n=1", None)["items"][0]["key"],
        "demo:HOLD"
    );
    git(root, &["update-ref", "-d", "refs/heads/main"]);
    let moved = keeper.json("ready?fmt=json&project=demo&all=1", None);
    let blocked = moved["spec_blocked"].as_array().unwrap();
    for id in ["CANCEL-BLOCKED", "HOLD", "INVALID", "MISSING", "TRAIN"] {
        let key = format!("demo:{id}");
        assert!(!moved["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["key"] == key));
        assert!(
            blocked.contains(&json!({"key":key,"reasons":[{"code":"unverified_packet"}]})),
            "{moved}"
        );
    }
}
