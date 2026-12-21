use super::*;
use pg_worker_core::run::{group::Confinement, supervise::Config, supervisor::SupervisorCfg};

/// Use the normal adapter transport with a deterministic reply and an actual private target.
fn review_adapter(state: &Path) -> crate::launch::LaunchAdapter {
    let program = state.join("fixture-python");
    pg_worker_core::executable_test_support::write_private_executable(
        &program,
        r#"#!/bin/sh
set -eu
case "$(cat)" in
    *'"repo_id":"review-part"'*) split=false ;;
    *'"review_parts":true'*) split=true ;;
    *) split=false ;;
esac
printf '{"argv":["/bin/true"],"cwd":"%s","stdin":"review","prompt":"review","split_inline_diff":%s,"env":{"CARGO_TARGET_DIR":"%s","OPENCODE_CONFIG_DIR":"%s"}}\n' "${0%/*}" "$split" "$CARGO_TARGET_DIR" "${CARGO_TARGET_DIR%/*}"
"#,
    );
    crate::launch::LaunchAdapter::from_lookup(&|key| match key {
        "PG_SPAWND_PYTHON" => Some(program.clone().into_os_string()),
        "PLANGRAPH_BUILD_MOUNTS" => Some(state.as_os_str().to_owned()),
        _ => None,
    })
}

/// An invalid start must release the private target even after launch spec preparation.
#[test]
fn rejected_review_start_reclaims_the_prepared_cargo_target() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let runs = Runs::new(Arc::new(
        Supervisor::new(SupervisorCfg::new(Config {
            state_dir: state.into(),
            confinement: Confinement::Plain,
            ..Config::default()
        }))
        .unwrap(),
    ));
    let run_id = new_run_id();
    let launch = review_adapter(state)
        .request(
            state,
            &json!({"role":"review", "run_id":run_id}),
            Duration::from_secs(5),
        )
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let target = PathBuf::from(&launch.spec.env["CARGO_TARGET_DIR"]);
    assert!(target.is_dir());
    let args = json!({"card":{}});
    let error = runs
        .start_prepared(
            state,
            args.as_object().unwrap(),
            "fixture",
            &json!("review"),
            &Value::Null,
            &Value::Null,
            &run_id,
            "invalid-job-id",
            launch,
            None,
            &json!({}),
            false,
            None,
        )
        .unwrap_err();
    assert_eq!(error.into_error_data().message, "could not start run");
    assert!(
        !target.exists(),
        "a rejected start retained its private target"
    );
}

/// A live split discards the planning launch before it prepares its first review part.
#[test]
fn split_review_reclaims_the_parent_target_before_preparing_parts() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(state)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    std::fs::write(state.join("review.txt"), "sample\n").unwrap();
    git(&["add", "review.txt"]);
    git(&["commit", "-qm", "head"]);
    let head = git(&["rev-parse", "HEAD"]);
    let runs = Runs::new(Arc::new(
        Supervisor::new(SupervisorCfg::new(Config {
            state_dir: state.into(),
            confinement: Confinement::Plain,
            ..Config::default()
        }))
        .unwrap(),
    ));
    let adapter = review_adapter(state);
    let mut parent_target: Option<PathBuf> = None;
    let mut part_prepared = false;
    let args = json!({"role":"review", "prompt":"review", "wait_seconds":10,
        "card":{"review_parts":true,"diff_ref":{"repo":state,"base":base,"head":head}}});
    let leg = json!({"id":"fixture","harness":"opencode","model":"m","family":"f"});
    runs.spawn_using(
        state,
        args.as_object().unwrap(),
        "fixture",
        json!("review"),
        json!({"first_leg":leg,"legs":[leg]}),
        |state, request| {
            if let Some(parent) = &parent_target {
                assert!(!parent.exists(), "split retained its parent Cargo target");
                part_prepared = true;
            }
            let launch = adapter.request_for_launch(state, request, Duration::from_secs(5))?;
            if parent_target.is_none() {
                let parent = PathBuf::from(&launch.spec.env["CARGO_TARGET_DIR"]);
                assert!(parent.is_dir());
                parent_target = Some(parent);
            }
            Ok(launch)
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert!(part_prepared);
}

#[test]
fn native_review_reclaims_its_private_cargo_target_on_success_and_failure() {
    use std::os::unix::fs::MetadataExt;

    let mut retained = Vec::new();
    for (harness, family, exit, status) in [
        ("claude", "anthropic", 0, "completed"),
        ("claude", "anthropic", 1, "failed"),
        ("agy", "gemini", 0, "completed"),
        ("agy", "gemini", 1, "failed"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let runs = Runs::new(Arc::new(
            Supervisor::new(SupervisorCfg::new(Config {
                state_dir: dir.path().into(),
                confinement: Confinement::Plain,
                ..Config::default()
            }))
            .unwrap(),
        ));
        let unrelated = dir.path().join("shared-target");
        std::fs::create_dir(&unrelated).unwrap();
        std::fs::write(unrelated.join("keep"), "shared").unwrap();
        let mut target = None;
        let args = json!({"prompt":"fixture","card":{},"wait_seconds":10});
        let result = runs
            .spawn_using(
                dir.path(),
                args.as_object().unwrap(),
                "local",
                json!("review"),
                json!({"first_leg":{"harness":harness,"family":family}}),
                |state, request| {
                    let scratch = state
                        .join("launch")
                        .join(request["run_id"].as_str().unwrap())
                        .join("plangraph-claude-review-fixture");
                    let cargo = scratch.join("cargo-target");
                    std::fs::create_dir_all(&cargo).unwrap();
                    std::fs::write(scratch.join("keep"), "adapter artifact").unwrap();
                    target = Some(cargo.clone());
                    let mut env = BTreeMap::from([("CARGO_TARGET_DIR".into(), cargo.display().to_string())]);
                    if harness == "claude" {
                        env.insert("CLAUDE_CODE_TMPDIR".into(), scratch.display().to_string());
                    }
                    Ok(crate::launch::LaunchSpec {
                        argv: vec![
                            "/bin/sh".into(),
                            "-c".into(),
                            format!("dd if=/dev/zero of=\"$CARGO_TARGET_DIR/output\" bs=4096 count=4 2>/dev/null && stat -c '%b' \"$CARGO_TARGET_DIR/output\" && printf 'VERDICT: PASS\\n' && exit {exit}"),
                        ],
                        cwd: dir.path().into(),
                        env,
                        stdin: Some("fixture".into()),
                        prompt: Some("fixture".into()),
                        warnings: None,
                        events: None,
                        max_request_tokens: None,
                        split_inline_diff: false,
                    })
                },
            )
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(result["status"], status, "{result}");
        let target = target.unwrap();
        let before = result["stdout_tail"]
            .as_str()
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            * 512;
        let after = std::fs::metadata(target.join("output")).map_or(0, |meta| meta.blocks() * 512);
        println!("native review {status}: allocated payload {before}B before exit, {after}B after terminal");
        assert!(before >= 16384);
        assert_eq!(
            std::fs::read_to_string(target.parent().unwrap().join("keep")).unwrap(),
            "adapter artifact"
        );
        assert_eq!(
            std::fs::read_to_string(unrelated.join("keep")).unwrap(),
            "shared"
        );
        if target.exists() {
            retained.push((harness, status));
        }
        assert!(runs
            .supervisor
            .wait_finished(result["run_id"].as_str().unwrap(), Duration::from_secs(5)));
    }
    assert!(
        retained.is_empty(),
        "terminal reviews retained cargo-target: {retained:?}"
    );
}
