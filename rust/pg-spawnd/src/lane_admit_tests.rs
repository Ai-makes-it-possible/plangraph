use super::*;
use serde_json::json;
use std::fs;

#[test]
fn only_batches_without_supplied_epochs_register_on_linux() {
    let card = json!({"batch_steps":{},"claim_epochs":null});
    assert!(claims_at_launch(&card, "linux"));
    assert!(!claims_at_launch(&card, "macos"));
    let supplied = json!({"batch_steps":{},"claim_epochs":{"demo:ONE":7}});
    assert!(!claims_at_launch(&supplied, "linux"));
    assert!(!claims_at_launch(&json!({}), "linux"));
}

/// A host hint carried by a local adapter cannot look like an incoming dispatch.
#[test]
fn batch_placement_ignores_a_local_host_marker_without_dispatch_reason() {
    const FIXTURE: &str = "PG_TEST_BATCH_LOCAL_HOST_MARKER";
    if std::env::var_os(FIXTURE).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(FIXTURE, "1")
            .env("PLANGRAPH_PLACED_HOST", "fixture")
            .env_remove("PLANGRAPH_PLACEMENT_REASON")
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        return;
    }
    assert!(
        check_batch_placement(&json!({"batch_steps":{}}), Some("fixture"), None, false).is_ok()
    );
}

/// Run the lane check with the standard deadline and the fixture's Keeper response.
fn admit_with(
    state: &Path,
    args: &Args,
    keeper: impl FnOnce(
        &[String],
        Option<&Path>,
        Option<&str>,
    ) -> Result<bool, pg_spawnd::lane_guard::Refusal>,
) -> Result<Args, ToolError> {
    super::admit_with(state, args, None, keeper)
}

/// Refuse an empty writer roster before any local state or Keeper admission is needed.
#[test]
fn admitted_writer_roster_rejects_an_unassigned_start() {
    let state = tempfile::tempdir().unwrap();
    let args = json!({"prompt":"A brief without an item statement", "card":{}});
    let result = admit_with(state.path(), args.as_object().unwrap(), |_, _, _| {
        panic!("an empty roster must be refused before Keeper admission")
    });
    assert_eq!(
        result.unwrap_err().into_error_data().message,
        "native writer requires at least one plan item in the card or brief"
    );
    assert_eq!(fs::read_dir(state.path()).unwrap().count(), 0);
}

/// Consult Keeper for the same keys the local guard found free, and report its refusal.
#[test]
fn keeper_checks_free_keys_only_after_local_admission() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let args = json!({"prompt":"### demo:FREE | fixture\n", "card":{"repo":repo.path(),"item_key":"demo:EXTRA"}});
    let args = args.as_object().unwrap();
    let result = admit_with(state.path(), args, |keys, _, _| {
        assert_eq!(keys, ["demo:FREE", "demo:EXTRA"]);
        Err(pg_spawnd::lane_guard::Refusal {
            code: "keeper_lanes_unknown",
            message: "keeper_lanes_unknown: fixture unavailable".into(),
        })
    });
    let error = result.unwrap_err().into_error_data();
    assert_eq!(error.data.unwrap()["reason"], "keeper_lanes_unknown");

    let run = state.path().join("runs/run-held");
    fs::create_dir_all(&run).unwrap();
    fs::write(
        run.join("record.json"),
        json!({"run_id":"run-held","status":"running","role":"implement","item_key":"demo:FREE"})
            .to_string(),
    )
    .unwrap();
    let result = admit_with(state.path(), args, |_, _, _| {
        panic!("local collision must stop before consulting Keeper")
    });
    let error = result.unwrap_err().into_error_data();
    assert_eq!(error.data.unwrap()["reason"], "lane_collision");
}

#[test]
fn matching_push_destination_does_not_authorize_a_legacy_held_lane() {
    let state = tempfile::tempdir().unwrap();
    let branch = "refs/heads/lane/fixture";
    let prompt = include_str!("../tests/fixtures/feeder-batch-input.txt");
    let members = pg_spawnd::batch_writer_brief::typed_keys(prompt)
        .unwrap()
        .unwrap();
    let run = state.path().join("runs/run-legacy");
    fs::create_dir_all(&run).unwrap();
    let record = run.join("record.json");
    let saved = json!({"status":"unknown", "role":"implement", "item_key":members[0],
        "push_ref":branch})
    .to_string();
    fs::write(&record, &saved).unwrap();

    let cli = ["--state".into(), state.path().to_str().unwrap().into()];
    let repo = pg_worker_core::git_test_support::main_checkout();
    let card = json!({"repo":repo.path(),"push_ref":branch, "lane_override_reason":"previously held branch",
        "lane_admitted":true, "item_keys":[]});
    let admit = |prompt| {
        let request = json!({"prompt":prompt, "card":card}).to_string();
        let mut out = Vec::new();
        execute_with(&cli, request.as_bytes(), &mut out, |state, args, _, _| {
            admit_fixture(state, args)
        })?;
        Ok::<Value, String>(serde_json::from_slice(&out).unwrap())
    };
    let error = admit(prompt).unwrap_err();
    assert!(error.starts_with(&format!(
        "lane_collision: {} is held by live lane run-legacy",
        members[0]
    )));
    let free = admit("### demo:FREE | fixture\n").unwrap();
    assert!(free["item_keys"]
        .as_array()
        .unwrap()
        .contains(&json!("demo:FREE")));
    let args = json!({"card":{"item_key":"demo:FREE"}});
    assert!(crate::round_progress::admit(state.path(), args.as_object().unwrap()).is_ok());
    assert_eq!(fs::read_to_string(record).unwrap(), saved);
    assert_eq!(fs::read_dir(state.path().join("runs")).unwrap().count(), 1);
}

#[test]
fn native_submit_requires_and_keeps_an_explicit_keeper_lane_override() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let args = |mut card: Value| {
        card["repo"] = json!(repo.path());
        json!({"prompt":"### demo:ONE | fixture", "card":card})
    };
    let admit = |args: Value| {
        admit_with(state.path(), args.as_object().unwrap(), |_, _, reason| {
            if reason == Some("approved parallel repair") {
                return Ok(true);
            }
            Err(pg_spawnd::lane_guard::Refusal {
                code: "lane_collision",
                message: "lane_collision: demo:ONE is held by live lane lane/held".into(),
            })
        })
    };
    let unapproved = args(json!({"lane_override":"forged reason"}));
    let error = admit(unapproved).unwrap_err().into_error_data();
    assert!(error.message.contains("live lane lane/held"));
    let blank = args(json!({"lane_override_reason":"  "}));
    let error = admit(blank).unwrap_err().into_error_data();
    assert!(error
        .message
        .contains("requires a nonblank single-line reason"));
    let approved = args(json!({"lane_override_reason":"approved parallel repair"}));
    let admitted = admit(approved).unwrap_or_else(|error| {
        panic!("override was refused: {}", error.into_error_data().message);
    });
    let mut record = json!({});
    pg_spawnd::lane_guard::publish_marker(&json!(admitted), &mut record);
    assert_eq!(record["lane_override"], "approved parallel repair");
}

/// A restart on the lane branch of its own card is not held by that branch.
#[test]
fn the_push_ref_branch_does_not_refuse_its_own_launch() {
    let state = tempfile::tempdir().unwrap();
    let repo = pg_worker_core::git_test_support::main_checkout();
    let git = |args: &[&str]| {
        let mut command = pg_worker_core::git_test_support::command(repo.path());
        let output = command.args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let commit = git(&["commit-tree", "HEAD^{tree}", "-p", "HEAD", "-m", "side"]);
    git(&["update-ref", "refs/remotes/origin/lane/one", &commit]);
    let admit = |card: Value| {
        let args = json!({"prompt":"### demo:ONE | fixture", "card":card});
        admit_with(state.path(), args.as_object().unwrap(), |_, _, _| Ok(false))
    };
    let own = json!({"repo":repo.path(),"push_ref":"refs/heads/lane/one"});
    assert!(admit(own).is_ok());
    let error = admit(json!({"repo":repo.path()}))
        .unwrap_err()
        .into_error_data();
    assert_eq!(error.data.unwrap()["reason"], "lane_collision");
}

/// A keyless fixture request uses the checkout interpreter without a spec tree pin.
#[test]
fn keyless_postgres_request_probes_the_checkout_root() {
    let repo = tempfile::tempdir().unwrap();
    let out = pg_worker_core::git_test_support::command(repo.path())
        .args(["init", "-q"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let subdir = repo.path().join("subdir");
    fs::create_dir(&subdir).unwrap();
    let card = json!({"requires_postgres_test_fixture":true});
    check_postgres_fixture(Some(&subdir), &card, &[], None, |project| {
        assert_eq!(
            project.canonicalize().unwrap(),
            repo.path().canonicalize().unwrap()
        );
        Status::Present
    })
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
}

/// A mixed batch with an affirmative trusted card refuses before Keeper admission.
#[test]
fn postgres_requirement_refuses_destination_before_admission() {
    const CHILD: &str = "PLANGRAPH_TEST_NO_WRITER_FIXTURE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "lane_admit::tests::postgres_requirement_refuses_destination_before_admission",
            ])
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env("USERPROFILE", home.path())
            .current_dir(home.path())
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}"
        );
        return;
    }
    let fixture = tempfile::tempdir().unwrap();
    let repo = fixture.path();
    for args in [
        &["init", "-q"][..],
        &["add", "docs/specs"][..],
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-qm",
            "trusted",
        ][..],
        &["update-ref", "refs/remotes/origin/main", "HEAD"][..],
    ] {
        if args[0] == "add" {
            fs::create_dir_all(repo.join("docs/specs")).unwrap();
            fs::write(
                repo.join("docs/specs/REQUIRED.card.yaml"),
                r#"{"cards":{"REQUIRED":{"check_cmd":"test -n \"$PLANGRAPH_TEST_PG_DSN\""}}}"#,
            )
            .unwrap();
        }
        assert!(std::process::Command::new("git")
            .args(args)
            .current_dir(repo)
            .status()
            .unwrap()
            .success());
    }
    fs::remove_file(repo.join("docs/specs/REQUIRED.card.yaml")).unwrap();
    let subdir = repo.join("docs/specs");
    let args = json!({"prompt":"", "card":{"repo":subdir, "item_keys":["plangraph:ORDINARY","plangraph:plangraph:REQUIRED"],
        "requires_postgres_test_fixture":false}});
    let result = admit_with(repo, args.as_object().unwrap(), |_, _, _| {
        panic!("required fixture must be checked before Keeper admission")
    });
    let error = result.unwrap_err().into_error_data();
    assert_eq!(
        error.data.unwrap()["reason"],
        "postgres_test_fixture_unavailable"
    );
    for invalid in [json!(repo.join("missing")), json!(7)] {
        let mut invalid_args = args.clone();
        invalid_args["card"]["repo"] = invalid;
        let result = admit_with(repo, invalid_args.as_object().unwrap(), |_, _, _| {
            panic!("an invalid checkout must stop before Keeper admission");
        });
        assert!(result.is_err());
    }
    let mut absent = args.clone();
    absent["card"].as_object_mut().unwrap().remove("repo");
    let result = admit_with(repo, absent.as_object().unwrap(), |_, _, _| {
        panic!("an unresolved checkout must stop before Keeper admission");
    });
    let error = result.unwrap_err().into_error_data();
    assert!(error
        .message
        .contains("trusted spec repository unavailable"));
    assert!(!repo.join("runs").exists());
}
