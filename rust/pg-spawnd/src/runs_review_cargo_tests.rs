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

/// Run the real review finish hook with a reader that cannot supply host-wide evidence.
#[test]
fn native_review_reclaims_its_private_cargo_target_on_success_and_failure() {
    use std::os::unix::fs::MetadataExt;

    const FIXTURE: &str = "PG_REVIEW_REAP_FIXTURE_CHILD";
    if std::env::var_os(FIXTURE).is_none() {
        let dir = tempfile::tempdir().unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "runs::review_cargo_tests::native_review_reclaims_its_private_cargo_target_on_success_and_failure",
                "--nocapture",
            ])
            .env(FIXTURE, "1")
            .env("PG_PROCESS_INVENTORY", "reader")
            .env("PG_PROCESS_CWD_READER", dir.path().join("missing-reader"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        print!("{stdout}");
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed;"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    let probe = pg_worker_core::disk_runtime::hygiene_references(
        std::time::Instant::now() + Duration::from_secs(2),
    );
    println!("host-wide hygiene probe: {}", probe.unwrap_err());
    for (harness, family, exit, external, status) in [
        ("claude", "anthropic", Some(0), false, "completed"),
        ("claude", "anthropic", Some(0), false, "failed"),
        ("claude", "anthropic", Some(1), false, "failed"),
        ("agy", "gemini", Some(0), false, "completed"),
        ("agy", "gemini", Some(1), false, "failed"),
        ("claude", "anthropic", None, false, "failed"),
        ("claude", "anthropic", Some(1), true, "failed"),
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
        let mut unstarted_bytes = None;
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
                    std::fs::create_dir_all(&scratch).unwrap();
                    let cargo = if external {
                        unrelated.clone()
                    } else {
                        scratch.join("cargo-target")
                    };
                    std::fs::create_dir_all(&cargo).unwrap();
                    std::fs::write(scratch.join("keep"), "adapter artifact").unwrap();
                    let argv = if let Some(exit) = exit {
                        let verdict = if status == "completed" { "VERDICT: PASS" } else { "no verdict" };
                        vec![
                            "/bin/sh".into(),
                            "-c".into(),
                            format!("dd if=/dev/zero of=\"$CARGO_TARGET_DIR/output\" bs=4096 count=4 2>/dev/null && stat -c '%s %b' \"$CARGO_TARGET_DIR/output\" && printf '%s\\n' '{verdict}' && exit {exit}"),
                        ]
                    } else {
                        let artifact = cargo.join("output");
                        std::fs::write(&artifact, vec![0; 16384]).unwrap();
                        let metadata = std::fs::metadata(artifact).unwrap();
                        unstarted_bytes = Some((metadata.len(), metadata.blocks()));
                        vec![dir.path().join("missing-reviewer").display().to_string()]
                    };
                    target = Some((scratch.clone(), cargo.clone()));
                    let mut env = BTreeMap::from([("CARGO_TARGET_DIR".into(), cargo.display().to_string())]);
                    if harness == "claude" {
                        env.insert("CLAUDE_CODE_TMPDIR".into(), scratch.display().to_string());
                    }
                    Ok(crate::launch::LaunchSpec {
                        argv,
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
        assert_eq!(result["pid"].is_number(), exit.is_some(), "{result}");
        assert!(result["survivors"].is_null(), "{result}");
        if exit.is_some() && status == "failed" {
            assert_eq!(result["review_status"], "no_verdict", "{result}");
        }
        let (scratch, target) = target.unwrap();
        let (length, blocks) = unstarted_bytes.unwrap_or_else(|| {
            let mut sizes = result["stdout_tail"]
                .as_str()
                .unwrap()
                .lines()
                .next()
                .unwrap()
                .split_whitespace();
            (
                sizes.next().unwrap().parse::<u64>().unwrap(),
                sizes.next().unwrap().parse::<u64>().unwrap(),
            )
        });
        let before = blocks * 512;
        let after = std::fs::metadata(target.join("output")).map_or(0, |meta| meta.blocks() * 512);
        println!(
            "native review {status}: exit={}, survivors={}, events={}, allocated {before}B before exit, {after}B after terminal",
            result["exit_code"], result["survivors"], result["events"]
        );
        assert_eq!(length, 16384);
        assert_eq!(
            std::fs::read_to_string(scratch.join("keep")).unwrap(),
            "adapter artifact"
        );
        assert_eq!(
            std::fs::read_to_string(unrelated.join("keep")).unwrap(),
            "shared"
        );
        let keep = external || exit.is_none();
        assert_eq!(target.exists(), keep, "{result}");
        assert_eq!(after, if keep { before } else { 0 }, "{result}");
        let journal = dir.path().join("cleanup.ndjson");
        if keep {
            assert!(!journal.exists(), "{result}");
        } else {
            let journal = std::fs::read_to_string(journal).unwrap();
            assert!(journal.lines().any(|line| {
                let entry: Value = serde_json::from_str(line).unwrap();
                entry["event"] == "removed" && entry["rule"] == "reaped-review-cargo-target"
            }));
        }
        assert!(runs
            .supervisor
            .wait_finished(result["run_id"].as_str().unwrap(), Duration::from_secs(5)));
    }
}
