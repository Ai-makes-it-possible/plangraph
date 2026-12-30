use super::go_land::{step, Mode};
use super::go_verify::Computed;
use super::go_verify_tests::{green, pins};

/// Projecting a Git migration approval cannot remove the previous green-main refusal.
#[test]
fn git_migration_go_retains_the_original_green_main_check() {
    use serde_json::json;
    use std::collections::BTreeMap;

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("go.md");
    let evidence = green();
    let head = "b".repeat(40);
    let row = format!(
        "| D-42 | name | GO #45 GO-HEAD {head}; MIGRATION {} | router | |",
        evidence.keeper_schema.head
    );
    let land =
        serde_json::from_value(json!({"batch":"fixture","approval":"approval.md","go_row":file}))
            .unwrap();
    let env = BTreeMap::new();
    let read = || super::go_land::migration_row(dir.path(), &env, &land, &evidence, 45, &head);
    std::fs::write(&file, format!("{row}\r\n")).unwrap();
    assert_eq!(read().unwrap(), row);
    std::fs::write(&file, format!("{row}\n~~~\nEXCEPTION:main-red-fix\n~~~\n")).unwrap();
    assert_eq!(read().unwrap_err(), "computed landing requires green main");
}

/// The Keeper's migration approval must belong to this batch rather than a train or foreign scope.
#[test]
fn keeper_migration_go_matches_only_the_batch_head_and_project() {
    let evidence = green();
    let batch_head = "b".repeat(40);
    let approval = |id, project, pr, head: &str| {
        format!(
        "| D-{id} | {project} | GO #{pr} GO-HEAD {head}; MIGRATION {}; GO-KEYS [name:ITEM] | router | |\n",
        evidence.keeper_schema.head
    )
    };
    let train = approval(1, "name", evidence.pr, &evidence.head);
    let foreign = approval(2, "other", 45, &batch_head);
    let wrong_head = approval(3, "name", 45, &evidence.head);
    let wrong = train + &foreign + &wrong_head;
    let router_gos = [1, 2, 3, 4, 5, 7].map(|id| format!("D-{id}")).into();
    let select = |text: &str| {
        super::go_land::ledger_migration_row(text, &router_gos, &evidence, 45, &batch_head)
    };
    assert!(select(&wrong)
        .unwrap_err()
        .contains("bound to the batch PR and head"));
    let batch = approval(4, "name", 45, &batch_head);
    let old_l1 = approval(8, "name", 45, &batch_head);
    assert!(select(&old_l1).is_err());
    assert_eq!(
        select(&format!("{wrong}{batch}{old_l1}")).unwrap(),
        batch.trim_end()
    );
    assert!(
        select(&format!("{batch}{}", approval(5, "name", 45, &batch_head)))
            .unwrap_err()
            .contains("multiple")
    );
    let quoted = approval(5, "name", 45, &batch_head);
    assert!(select(&format!("{batch}~~~\n```\n{quoted}```\n~~~\n"))
        .unwrap_err()
        .contains("multiple"));
    assert!(select(&format!("~~~\n{quoted}~~~\n")).is_err());
    let retired = format!("{batch}| D-6 | name | Withdraws D-1 and D-4. | router | |\n");
    assert!(select(&retired)
        .unwrap_err()
        .contains("bound to the batch PR and head"));
    let corrected = approval(7, "name", 45, &batch_head);
    assert_eq!(
        select(&(retired + &corrected)).unwrap(),
        corrected.trim_end()
    );
}

/// A migration GO requires the whole decision source to be readable.
#[test]
fn keeper_migration_go_fails_closed_on_unclosed_fences() {
    let evidence = green();
    let head = "b".repeat(40);
    let approval = format!(
        "| D-40 | name | GO #45 GO-HEAD {head}; MIGRATION {}; GO-KEYS [name:ITEM] | router | |\n",
        evidence.keeper_schema.head
    );
    let withdrawal = "| D-41 | name | Withdraws D-40 | router | |\n";
    let router_gos = ["D-40".to_owned()].into();
    let select =
        |text: &str| super::go_land::ledger_migration_row(text, &router_gos, &evidence, 45, &head);

    for fence in ["~~~\n", "~~~\n```\n", "````\n```\n", "```\n``` text\n"] {
        let error = select(&format!("{approval}{fence}{withdrawal}")).unwrap_err();
        assert_eq!(error, "unclosed code fence in decision log at line 2");
        assert_eq!(
            select(&format!("{fence}{approval}")).unwrap_err(),
            "unclosed code fence in decision log at line 1"
        );
    }
    for (line, log) in crate::decision_ledger::open_fence_positions(approval.trim_end()) {
        assert_eq!(
            select(&log).unwrap_err(),
            format!("unclosed code fence in decision log at line {line}")
        );
    }
    assert!(select(&format!("{approval}~~~\n```\n{withdrawal}~~~\n")).is_err());
    assert_eq!(
        select(&format!("{approval}~~~\n{withdrawal}~~~\n")).unwrap(),
        approval.trim_end()
    );
}

/// A legacy GO and a computed GO for another test attempt cannot authorize a landing.
#[test]
fn scheduled_landing_requires_the_computed_go_for_the_exact_tested_candidate() {
    let mut evidence = green();
    let pins = pins();
    let mut land = |_: &_| panic!("a refused train reached the merge operation");
    assert!(step(&evidence, &pins, Mode::Apply, 123, &mut land).is_err());

    evidence.approvals[0].computed = Some(Computed {
        base: evidence.base.clone(),
        tree: evidence.tree.clone(),
        manifest: evidence.manifest.clone(),
        run: evidence.ci.run_id,
        attempt: evidence.ci.attempt + 1,
    });
    assert!(step(&evidence, &pins, Mode::Apply, 123, &mut land).is_err());

    evidence.approvals[0].computed.as_mut().unwrap().attempt = evidence.ci.attempt;
    let observed = step(&evidence, &pins, Mode::Shadow, 123, &mut land).unwrap();
    assert_eq!(observed["outcome"], "would_land");
    assert_eq!(observed["head"], evidence.head);
    assert_eq!(observed["tree"], evidence.tree);
    assert_eq!(observed["at"], 123);

    let mut calls = 0;
    let applied = step(&evidence, &pins, Mode::Apply, 124, &mut |candidate| {
        calls += 1;
        assert_eq!(candidate, &evidence);
        Ok(())
    })
    .unwrap();
    assert_eq!(calls, 1);
    assert_eq!(applied["outcome"], "landed");
}

/// A separate exact-head migration authorization is valid alongside a computed GO.
#[test]
fn scheduled_landing_preserves_separate_migration_approval() {
    let mut evidence = green();
    evidence.keeper_schema.head += 1;
    let mut migration = evidence.approvals[0].clone();
    migration.migration = Some(evidence.keeper_schema.head);
    evidence.approvals[0].computed = Some(Computed {
        base: evidence.base.clone(),
        tree: evidence.tree.clone(),
        manifest: evidence.manifest.clone(),
        run: evidence.ci.run_id,
        attempt: evidence.ci.attempt,
    });
    evidence.approvals.push(migration);
    let mut land = |_: &_| Ok(());
    assert!(step(&evidence, &pins(), Mode::Apply, 123, &mut land).is_ok());
    evidence.approvals[0].computed = None;
    assert!(step(&evidence, &pins(), Mode::Apply, 123, &mut land).is_err());
}

/// A pushed batch derives its authority from the exact recorded train part and tree.
#[test]
fn scheduled_landing_binds_the_pushed_batch_and_its_train_part() {
    use super::build_tests::{g, Fx};
    use serde_json::json;

    let fixture = Fx::new();
    let repo = fixture.path();
    let mut evidence = green();
    evidence.observed.main_tip = fixture.base();
    evidence.head = fixture.commit(&evidence.observed.main_tip, "train", "train");
    evidence.tree = g(repo, &["rev-parse", &format!("{}^{{tree}}", evidence.head)]);
    g(
        repo,
        &["merge", "--no-ff", "-m", "Fold the train", &evidence.head],
    );
    let head = g(repo, &["rev-parse", "HEAD"]);
    let mut state = json!({
        "repo": evidence.repo, "base": "main", "base_head": evidence.observed.main_tip,
        "status": "pushed", "pr": 45, "head": head,
        "merged": [{"pr": evidence.pr, "head": evidence.head}],
    });
    let binding = |state: &serde_json::Value| {
        super::go_land::batch_candidate(repo, state, &evidence)
            .map(|(pr, head)| (pr, head.to_owned()))
    };
    assert_ne!(head, evidence.head);
    assert_eq!(binding(&state).unwrap(), (45, head.clone()));
    state["merged"][0]["pr"] = json!(99);
    assert!(binding(&state).is_err());
    state["merged"][0]["pr"] = json!(evidence.pr);
    state["head"] = json!(fixture.commit(&head, "unreviewed", "unreviewed"));
    assert!(binding(&state).is_err());
}

/// A caller-supplied file cannot authorize a migration when Keeper supplies no batch GO.
#[test]
fn keeper_migration_ignores_the_supplied_go_file() {
    use crate::decision_ledger::tests::with_replies;
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let evidence = green();
    let head = "b".repeat(40);
    let file = dir.path().join("go.md");
    std::fs::write(
        &file,
        format!(
        "| D-42 | name | GO #45 GO-HEAD {head}; MIGRATION {}; GO-KEYS [name:ITEM] | router | |\n",
        evidence.keeper_schema.head
    ),
    )
    .unwrap();
    let land =
        serde_json::from_value(json!({"batch":"fixture","approval":"approval.md","go_row":file}))
            .unwrap();
    with_replies(
        dir.path(),
        &[(
            "GET /v1/decision_document?router_gos=1",
            json!({
                "source":"keeper", "withheld":0, "partial":false, "document":"", "router_gos":[]
            }),
        )],
        |env| {
            let error = super::go_land::migration_row(dir.path(), env, &land, &evidence, 45, &head)
                .unwrap_err();
            assert!(error.contains("bound to the batch PR and head"), "{error}");
        },
    );
}
