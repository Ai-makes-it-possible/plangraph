use super::{tests::*, *};
use pg_worker_core::{
    cargo_build_target::Placement, executable_test_support::write_private_executable,
};
use serde_json::json;
use std::fs;

/// Provide Keeper configuration without changing the environment of concurrent tests.
pub(super) fn isolate_keeper_fixture() -> bool {
    const CHILD: &str = "PG_BATCH_KEEPER_FIXTURE";
    if std::env::var_os(CHILD).is_some() {
        return false;
    }
    let fixture = tempfile::tempdir().unwrap();
    let token = fixture.path().join("token");
    fs::write(&token, "fixture-token").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("PG_URL", "http://127.0.0.1")
        .env("PG_TOKEN_FILE", token)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    true
}

#[test]
fn closing_round_reuses_a_standalone_checkout_before_the_worktree_step_is_saved() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let worktree = root.path().join("worktree");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--detach",
            worktree.to_str().unwrap(),
            &base,
        ],
    );
    let disk = run.join("cargo");
    fs::create_dir(&disk).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
        "repo":repo,"cwd":worktree,"review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()),"base_ref":"refs/heads/main",
        "base_admitted":true,"admitted_base_sha":base,"cargo_build":Placement::legacy(disk),
    });
    let path = run.join("record.json");
    fs::write(&path, record.to_string()).unwrap();
    let args = args(&run, &repo, &root.path().join("brief"), &base);
    let mut actions = Actions::new(
        Host::from_request(&request(), &record, path).unwrap(),
        record,
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    let claim = actions.claim(&args.items).unwrap();
    let sample = |_: &mut Host| Ok(DiskSample::fixture(64));
    let result = actions
        .worktree_with_disk(&claim.claim, &base, sample)
        .unwrap();
    assert_eq!(Path::new(&result.worktree), worktree);
    git(&worktree, &["commit", "--allow-empty", "-qm", "moved"]);
    let error = actions
        .worktree_with_disk(&claim.claim, &base, sample)
        .unwrap_err();
    assert!(error.contains("detached reservation"), "{error}");
}

#[test]
/// The worktree action can resume an admitted reservation whose push was already accepted.
fn worktree_action_reuses_a_reserved_checkout_after_restart() {
    exercise_worktree_reservation(false);
}

/// A claim lost during the forge lookup stops the initial branch and receipt push.
#[test]
fn claim_loss_during_initial_reservation_prevents_push() {
    exercise_worktree_reservation(true);
}

/// Start an absent reservation or resume the recorded reservation in the same run fixture.
fn exercise_worktree_reservation(lose_claim: bool) {
    use pg_worker_core::{
        fast_check_stamp,
        run::chain_record::{self, Admission, Common, Item, Receipt},
    };
    if isolate_keeper_fixture() {
        return;
    }
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let worktree = root.path().join("worktree");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--detach",
            worktree.to_str().unwrap(),
            &base,
        ],
    );
    let branch = "refs/heads/lane/fixture";
    let directory = run.join("cargo");
    fs::create_dir(&directory).unwrap();
    let record = json!({
        "run_id":"run-fixture", "run_kind":"native-codex", "host":"fixture", "status":"running",
        "repo":repo, "cwd":worktree, "review_dir":run.join("reviews"),
        "tool_path":format!("{}:/usr/bin:/bin", tools.display()), "base_ref":"refs/heads/main",
        "base_admitted":true, "admitted_base_sha":base, "cargo_build":Placement::legacy(directory),
    });
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let mut services = services(root.path(), &run, &tools, &base);
    services.claim_path = run.join("chain/admission.json");
    let receipt = Receipt {
        common: Common {
            schema: 1,
            batch_id: "fixture".into(),
            writer_run_id: "run-fixture".into(),
            repository: "demo/repo".into(),
            time: chrono::Utc::now(),
            attempt: 1,
            items: ITEMS
                .map(|key| Item {
                    key: key.into(),
                    revision: "r1".into(),
                })
                .to_vec(),
            state: "admitted".into(),
            reason: None,
        },
        detail: Admission {
            launch_claimed: Some(ITEMS.map(str::to_owned).into()),
            implicit_launch: None,
            claimant: "fixture".into(),
            epochs: ITEMS.map(|key| (key.into(), 7)).into(),
            computer: "fixture".into(),
            branch: branch.into(),
            base_commit: base.clone(),
            reserved_head: (!lose_claim).then(|| base.clone()),
        },
    };
    chain_record::write(root.path(), &receipt).unwrap();
    write_private_executable(
        tools.join("curl"),
        r#"#!/bin/sh
lease=2099-01-01T00:00:00Z
test ! -e "${0%/*}/claim-ended" || lease=2000-01-01T00:00:00Z
printf '{"key":"demo:ONE","state":"claimed","claimed_by":"fixture","epoch":7,"lease_until":"%s"}\n' "$lease"
"#,
    );
    fast_check_stamp::publish(
        &worktree,
        &base,
        &[fast_check_stamp::Check {
            label: "fixture".into(),
            rc: 0,
            seconds: 0.0,
        }],
    )
    .unwrap();
    if lose_claim {
        write_private_executable(
            tools.join("git"),
            r#"#!/bin/sh
if [ "$1" = ls-remote ]; then touch "${0%/*}/claim-ended"; fi
PATH=/usr/bin:/bin exec git "$@"
"#,
        );
    } else {
        fast_check_stamp::reserve_lane(
            &worktree,
            &base,
            branch,
            Some(&base),
            || unreachable!(),
            |args| pg_worker_core::git::git(&worktree, args).map_err(|error| error.to_string()),
        )
        .unwrap();
    }
    let args = args(&run, &repo, &root.path().join("brief.md"), &base);
    let mut host = host(root.path(), &run, &repo, &tools);
    host.cwd = worktree.clone();
    let mut actions = Actions::new(host, record, services, &args, "lane/fixture".into());
    let claim = actions.claim(&args.items).unwrap();
    let outcome = actions.worktree_with_disk(&claim.claim, &base, |_| Ok(DiskSample::fixture(64)));
    let remote = root.path().join("origin.git");
    if lose_claim {
        let error = outcome.unwrap_err();
        assert!(error.contains("lease is missing or expired"), "{error}");
        assert!(tools.join("claim-ended").is_file());
        assert!(git(
            &remote,
            &[
                "for-each-ref",
                branch,
                &fast_check_stamp::receipt_ref_for(branch)
            ]
        )
        .is_empty());
        return;
    }
    assert_eq!(outcome.unwrap().worktree, worktree.to_str().unwrap());
    let forged_head = git(
        &remote,
        &["rev-parse", &fast_check_stamp::receipt_ref_for(branch)],
    );
    git(&remote, &["update-ref", branch, &forged_head]);
    assert!(actions
        .worktree_with_disk(&claim.claim, &base, |_| Ok(DiskSample::fixture(64)))
        .unwrap_err()
        .contains("branch already reserved"));
}

fn ledger_host(root: &Path, run: &Path) -> Host {
    Host {
        cargo_slot: Default::default(),
        fixture_build: Default::default(),
        lab: Default::default(),
        repo: root.into(),
        run_id: "run-fixture".into(),
        cwd: root.into(),
        reviews: run.join("reviews"),
        record_path: run.join("record.json"),
        base_ref: "refs/heads/main".into(),
        merge_other: None,
        tool_path: std::env::var("PATH").unwrap(),
        effort: crate::native_writer_host::WRITER_EFFORT.into(),
        state: root.into(),
        brief: "brief".into(),
        push_ref: None,
        fast_checks_stand_in: None,
        reviews_started: 0,
        review_override: None,
        review_cli: vec!["false".into()],
        python_src: None,
    }
}

/// The batch start floor applies before and after checkout creation.
#[test]
fn worktree_start_checks_the_disk_floor_before_and_after_prepare() {
    // The pre-check refuses before a worktree exists; the post-check catches the disk a
    // worktree creation consumed. Reverting either check leaves one row below green.
    for (first_gb, second_gb, created) in [(4, 10, false), (10, 4, true)] {
        let (root, run, tools) = fixture();
        let repo = root.path().join("repo");
        let worktree = root.path().join("worktree");
        let brief = root.path().join("brief.md");
        fs::write(&brief, "fixture prompt\n").unwrap();
        let base = git(&repo, &["rev-parse", "HEAD"]);
        fs::create_dir_all(run.join("cargo")).unwrap();
        let record = json!({
            "run_id":"run-fixture","run_kind":"native-codex","host":"fixture","status":"running",
            "repo":repo,"cwd":worktree,"review_dir":run.join("reviews"),
            "tool_path":format!("{}:/usr/bin:/bin", tools.display()),
            "base_ref":"refs/heads/main",
            "cargo_build": Placement::legacy(run.join("cargo")),
        });
        fs::write(run.join("record.json"), record.to_string()).unwrap();
        let args = args(&run, &repo, &brief, &base);
        let items: Vec<String> = ITEMS.map(str::to_owned).into();
        let mut actions = Actions::new(
            Host::from_request(&request(), &record, run.join("record.json")).unwrap(),
            record.clone(),
            services(root.path(), &run, &tools, &base),
            &args,
            "lane/fixture".into(),
        );
        let claim = actions.claim(&items).unwrap();
        let mut samples = [first_gb, second_gb].into_iter();
        let error = actions
            .worktree_with_disk(&claim.claim, &base, |_| {
                Ok(DiskSample::fixture(samples.next().unwrap()))
            })
            .unwrap_err();
        assert_eq!(
            error,
            format!(
                "disk_low: need 5 GiB free at fixture-worktree; available_bytes={}",
                4_u64 << 30
            )
        );
        assert_eq!(worktree.exists(), created);
        actions.finish(4, Some(&error)).unwrap();
        let saved: Value =
            serde_json::from_slice(&fs::read(run.join("record.json")).unwrap()).unwrap();
        assert_eq!(saved["reason"], error);
        actions.require_disk(DiskSample::fixture(64)).unwrap();
        assert!(actions.record.get("reason").is_none());
    }
}

#[test]
fn failed_batch_finish_then_restart_appends_the_next_resume_number() {
    let (root, run, _) = fixture();
    let base = "1".repeat(40);
    let args = args(
        &run,
        &root.path().join("repo"),
        &root.path().join("brief.md"),
        &base,
    );
    fs::create_dir_all(run.join("reviews")).unwrap();
    let record = json!({
        "run_id":"run-fixture","run_kind":"native-codex","host":"fixture",
        "status":"running","started":0,"repo":root.path(),"cwd":root.path(),
        "review_dir":run.join("reviews"),"tool_path":"/usr/bin:/bin",
        "base_ref":"refs/heads/main"
    });
    let mut first = Actions::new(
        ledger_host(root.path(), &run),
        record,
        services(root.path(), &run, &root.path().join("tools"), &base),
        &args,
        "lane/fixture".into(),
    );
    first.finish(4, Some("fixture failed")).unwrap();

    let mut saved: Value =
        serde_json::from_slice(&fs::read(run.join("record.json")).unwrap()).unwrap();
    saved["batch_steps_file"] = json!(args.steps.clone());
    let mut second = Actions::new(
        ledger_host(root.path(), &run),
        saved,
        services(root.path(), &run, &root.path().join("tools"), &base),
        &args,
        "lane/fixture".into(),
    );
    second.finish(0, None).unwrap();

    let rows: Vec<Value> = fs::read_to_string(run.join("ledger.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["resume_number"], Value::Null);
    assert_eq!(rows[1]["resume_number"], json!(1));
    assert_eq!(rows[1]["exit_code"], json!(0));
}

/// A new action instance can publish the receipt for an already completed writer turn.
#[test]
fn native_batch_write_recovers_after_receipt_publication_fails() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let args = args(&run, &repo, &root.path().join("brief"), &base);
    let record = json!({"run_id":"run-fixture","run_kind":"native-codex","host":"fixture",
        "status":"running","role":"implement","cwd":repo,"repo":repo});
    fs::write(run.join("record.json"), record.to_string()).unwrap();
    let open = |record| {
        Actions::new(
            host(root.path(), &run, &repo, &tools),
            record,
            services(root.path(), &run, &tools, &base),
            &args,
            "lane/fixture".into(),
        )
    };
    let _stand_in = crate::native_writer_host::test_seam::install(Some(node("turn_stand_in")));
    let mut actions = open(record);
    actions.claim(&args.items).unwrap();
    seed_write_admission(root.path(), &run, &base);
    let chain = run.join("chain");
    let parked = run.join("parked-chain");
    fs::rename(&chain, &parked).unwrap();
    fs::write(&chain, "").unwrap();
    let error = actions
        .write(repo.to_str().unwrap(), "fixture")
        .unwrap_err();
    assert!(error.contains("chain path is not a directory"), "{error}");
    let saved = git(&repo, &["rev-parse", "HEAD"]);
    assert_ne!(saved, base);
    fs::remove_file(&chain).unwrap();
    fs::rename(parked, chain).unwrap();
    let mut reopened = open(commands::read_record(&run.join("record.json")).unwrap());
    reopened.claim(&args.items).unwrap();
    let written = reopened.write(repo.to_str().unwrap(), "fixture").unwrap();
    assert_eq!(written.head, saved);
    assert_eq!(written.session, SESSION);
    assert_eq!(
        fs::read_to_string(root.path().join("turn-count")).unwrap(),
        "1"
    );
    let receipt =
        pg_worker_core::run::chain_record::read::<pg_worker_core::run::chain_record::Write>(
            root.path(),
            "run-fixture",
        )
        .unwrap()
        .unwrap();
    assert_eq!(receipt.detail.head, saved);
}

#[test]
fn a_stop_after_writer_completion_reuses_the_original_turn() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    git(
        &repo,
        &["commit", "--allow-empty", "-qm", "Saved writer turn"],
    );
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let args = args(&run, &repo, &root.path().join("brief.md"), &base);
    fs::write(
        run.join("native.log"),
        [
            r#"{"type":"thread.started","thread_id":"fixture-other-turn"}"#,
            r#"{"type":"turn.completed"}"#,
        ]
        .join("\n")
            + "\n",
    )
    .unwrap();
    let length = fs::metadata(run.join("native.log")).unwrap().len();
    use std::io::Write;
    writeln!(
        fs::OpenOptions::new()
            .append(true)
            .open(run.join("native.log"))
            .unwrap(),
        "{}\n{}",
        json!({"type":"thread.started","thread_id":"fixture-original-turn"}),
        json!({"type":"turn.completed"})
    )
    .unwrap();
    let record = json!({"run_id":"run-fixture","status":"running","host":"fixture",
        "batch_turn_intent":{"step":"write","from":base,"log_offset":length}});
    let mut actions = Actions::new(
        host(root.path(), &run, &repo, &tools),
        record,
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    let _stand_in = crate::native_writer_host::test_seam::install(Some(node("turn_stand_in")));
    actions.claim(&args.items).unwrap();
    seed_write_admission(root.path(), &run, &base);

    let refused = actions.write(repo.to_str().unwrap(), "").unwrap_err();
    assert!(refused.contains("no saved gate outcome"), "{refused}");
    actions.record["writer_turns"] = json!([{"guard_passed":true}]);
    actions.record["batch_turn_intent"]["writer_turn"] = json!(0);

    let written = actions.write(repo.to_str().unwrap(), "").unwrap();
    assert_eq!(written.head, head);
    assert_eq!(written.session, "fixture-original-turn");
    assert!(!root.path().join("turn-count").exists());
}

#[test]
fn a_follow_up_saved_before_launch_ignores_the_previous_completion() {
    let (root, run, tools) = fixture();
    let repo = root.path().join("repo");
    let base = git(&repo, &["rev-parse", "HEAD"]);
    let args = args(&run, &repo, &root.path().join("brief.md"), &base);
    fs::write(
        run.join("native.log"),
        format!("native writer launching Codex\n{{\"type\":\"thread.started\",\"thread_id\":\"{SESSION}\"}}\n{{\"type\":\"turn.completed\"}}\n"),
    ).unwrap();
    let record = json!({"run_id":"run-fixture","status":"running","host":"fixture",
        "writer_turns":[{"guard_passed":true}, {}],
        "batch_turn_intent":{"step":"write","from":base,"session":SESSION,
            "log_offset":0,"launch_marker":true,"writer_turn":0,"follow_up_turn":1,
            "follow_up":"Port the fixture to Rust."}});
    let mut actions = Actions::new(
        host(root.path(), &run, &repo, &tools),
        record,
        services(root.path(), &run, &tools, &base),
        &args,
        "lane/fixture".into(),
    );
    let _stand_in = crate::native_writer_host::test_seam::install(Some(node("turn_stand_in")));
    actions.host.prepare_turn(&mut actions.record).unwrap();
    actions.record["batch_turn_intent"]["writer_turn"] = json!(1);
    actions.host.save(&actions.record).unwrap();
    actions.claim(&args.items).unwrap();
    seed_write_admission(root.path(), &run, &base);
    assert_eq!(
        actions.write(repo.to_str().unwrap(), "").unwrap().session,
        SESSION
    );
    assert_eq!(
        fs::read_to_string(root.path().join("turn-prompt")).unwrap(),
        "Port the fixture to Rust."
    );
}
