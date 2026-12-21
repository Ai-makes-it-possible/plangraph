#[cfg(unix)]
use super::*;
use crate::launch::PreparedLaunch;

/// A spare with a fully reusable target needs a family join even when other scopes are covered.
#[cfg(unix)]
#[test]
fn review_part_spare_reports_join_for_its_complete_subset() {
    let state = tempfile::tempdir().unwrap();
    let runs = fixture_runs(state.path());
    let mut scopes = fixture_scopes();
    scopes.covered = [0].into();
    let args = json!({"card":{},"prompt":"review"})
        .as_object()
        .unwrap()
        .clone();
    let leg = json!({"id":"opencode-go-deepseek-v4-flash"});
    let route = json!({"first_leg":leg,"legs":[leg]});
    scopes.reused = vec![json!({"index":2,"run_id":"run-reused","record":{
        "run_id":"run-reused","chosen_leg":leg,"status":"completed","exit_code":0,
        "stdout_tail":"VERDICT: PASS\n",
    }})];
    let result = crate::review_part_executor::run::<PreparedLaunch>(
        &runs,
        state.path(),
        &args,
        "local",
        &json!("review"),
        &route,
        &leg,
        state.path(),
        false,
        &scopes,
        &mut |_, _| panic!("covered and reusable scopes should not launch a seat"),
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(result["reason"], "review_parts_need_family_join");
    assert_ne!(result["incomplete"], true);
}

/// S13. A spare persists the attempted launch's failure before returning the error.
#[cfg(unix)]
#[test]
fn review_part_s13_spare_executor_persists_hard_launch_errors() {
    let state = tempfile::tempdir().unwrap();
    let runs = fixture_runs(state.path());
    let mut scopes = fixture_scopes();
    scopes.spare = true;
    let args = json!({"card":{},"prompt":"review"})
        .as_object()
        .unwrap()
        .clone();
    let leg = json!({"id":"opencode-go-deepseek-v4-flash"});
    let route = json!({"first_leg":leg,"legs":[leg]});
    let result = crate::review_part_executor::run::<PreparedLaunch>(
        &runs,
        state.path(),
        &args,
        "local",
        &json!("review"),
        &route,
        &leg,
        state.path(),
        false,
        &scopes,
        &mut |_, _| {
            Err(crate::errors::ToolError::Internal(
                "launch adapter failed".into(),
            ))
        },
    );
    assert_eq!(
        result
            .expect_err("surface the adapter error")
            .into_error_data()
            .message,
        "launch adapter failed"
    );
    let path = std::fs::read_dir(state.path().join("review-parts"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "json"))
        .unwrap();
    let saved: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(saved["attempts"][0][0]["failure"], "launch adapter failed");
}

/// S12. Admission and launch refusals both reach the family dispatcher.
#[cfg(unix)]
#[test]
fn review_part_s12_spare_executor_reports_capacity_refusal() {
    let state = tempfile::tempdir().unwrap();
    let runs = fixture_runs(state.path());
    let mut scopes = fixture_scopes();
    scopes.spare = true;
    scopes.covered.insert(0);
    let args = json!({"card":{"review_parts":true},"prompt":"review"})
        .as_object()
        .unwrap()
        .clone();
    let leg = json!({"id":"opencode-go-deepseek-v4-flash"});
    let policy = json!({"legs":{(leg["id"].as_str().unwrap()):1}});
    let route = json!({"first_leg":leg,"legs":[leg],"seat_admission":policy});
    let slot = crate::seat_admission::reserve_now(state.path(), &leg, &policy)
        .ok()
        .flatten()
        .unwrap();
    for held in [Some(slot), None] {
        let result = crate::review_part_executor::run::<PreparedLaunch>(
            &runs,
            state.path(),
            &args,
            "local",
            &json!("review"),
            &route,
            &leg,
            state.path(),
            false,
            &scopes,
            &mut |_, _| {
                assert!(held.is_none(), "queued scope reached the launch adapter");
                Err(crate::errors::ToolError::Refused {
                    kind: crate::errors::RefusalKind::Spawn,
                    message: "seat_leg_limited: fixture capacity".into(),
                    legs: vec![],
                })
            },
        )
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let refusal = &result["spare_refusals"][0];
        assert_eq!(refusal["leg"], leg["id"]);
        let reason = refusal["reason"].as_str().unwrap();
        if held.is_some() {
            assert!(reason.starts_with("seat_queue_timeout:"), "{reason}");
        } else {
            assert_eq!(reason, "seat_leg_limited: fixture capacity");
        }
    }
}

/// Exercise the cards issued by the executor, including integration without Git paths.
#[cfg(unix)]
#[test]
fn split_executor_dry_run_uses_valid_cards_and_returns_full_preview_records() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join("state");
    let checkout = work.path().join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(&checkout)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    for path in ["a/x", "b/y"] {
        let file = checkout.join(path);
        std::fs::create_dir(file.parent().unwrap()).unwrap();
        std::fs::write(file, "sample\n").unwrap();
    }
    git(&["add", "a/x", "b/y"]);
    git(&["commit", "-qm", "head", "-m", "Writer: fixture-writer"]);
    let head = git(&["rev-parse", "HEAD"]);
    let runs = fixture_runs(&state);
    let mut scopes = fixture_scopes();
    scopes.plan.manifest.base = base;
    scopes.plan.manifest.head = head;
    let mut integration = scopes.plan.manifest.parts[0].clone();
    integration.name = Some("integration".into());
    integration.paths.clear();
    scopes.plan.manifest.parts.push(integration);
    scopes
        .plan
        .patches
        .push(b"Check the review criteria".to_vec());
    let leg = json!({"id":"fixture","harness":"opencode","model":"m","family":"f"});
    let route = json!({"first_leg":leg,"legs":[leg]});
    let args = json!({"role":"review","prompt":"review","wait_seconds":60,"dry_run":true,
        "card":{"review_parts":true,"review_checkout":checkout,
            "diff_ref":{"repo":checkout,"base":scopes.plan.manifest.base,
                "head":scopes.plan.manifest.head}}})
    .as_object()
    .unwrap()
    .clone();
    let seat_config = state.join("seat-config");
    std::fs::create_dir_all(&seat_config).unwrap();
    let spec = json!({"argv":["/bin/true"],"cwd":checkout,
        "env":{"OPENCODE_CONFIG_DIR":seat_config},"stdin":"review","prompt":"review"});
    std::fs::write(
        state.join("fixture-launch.json"),
        serde_json::to_vec(&spec).unwrap(),
    )
    .unwrap();
    let interpreter = work.path().join("launch-adapter");
    pg_worker_core::executable_test_support::write_private_executable(
        &interpreter,
        "#!/bin/sh\ncd \"$(dirname \"$0\")/state\" || exit 1\ncat > request.json\ncat fixture-launch.json\n",
    );
    let [legacy, custom] = ["PG_SPAWND_PYTHON", "PG_SPAWND_LAUNCH_CMD"].map(|setting| {
        crate::launch::LaunchAdapter::from_lookup(&|key| {
            (key == setting).then(|| interpreter.as_os_str().to_owned())
        })
    });
    let mut launched = 0;
    let mut launch = |state: &Path, request: &mut Value| {
        let reference = &request["card"]["diff_ref"];
        assert!(reference.get("repo_id").is_none(), "{reference}");
        assert_eq!(reference["base"], scopes.plan.manifest.base);
        assert_eq!(reference["head"], scopes.plan.manifest.head);
        if launched == 2 {
            assert!(reference.get("paths").is_none(), "{reference}");
        } else {
            assert_eq!(
                reference["paths"],
                json!(scopes.plan.manifest.parts[launched].paths)
            );
        }
        launched += 1;
        let prepare =
            |adapter: &crate::launch::LaunchAdapter| -> Result<_, crate::errors::ToolError> {
                let spec = adapter.request(state, request, std::time::Duration::from_secs(5))?;
                let forwarded: Value =
                    serde_json::from_slice(&std::fs::read(state.join("request.json")).unwrap())
                        .unwrap();
                assert_eq!(
                    forwarded["card"]["diff_ref"],
                    json!({"repo_id":"review-part"})
                );
                assert_eq!(forwarded["writer_families"], json!(["fixture-writer"]));
                assert!(forwarded.get("defer_inline_diff").is_none());
                assert_eq!(
                    spec.spec.env["OPENCODE_CONFIG"],
                    seat_config.join("opencode.json").to_str().unwrap()
                );
                Ok(spec)
            };
        let spec = prepare(&legacy)?;
        prepare(&custom)?;
        Ok(spec)
    };
    for _ in 0..2 {
        let result = crate::review_part_executor::run(
            &runs,
            &state,
            &args,
            "local",
            &json!("review"),
            &route,
            &leg,
            &checkout,
            true,
            &scopes,
            &mut launch,
        )
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(result["status"], "dry_run");
        assert_eq!(result["seats"][0]["review_group"]["paths"], json!(["a/x"]));
        assert_eq!(result["seats"][2]["review_group"]["name"], "integration");
        assert_eq!(result["seats"][2]["review_group"]["paths"], json!([]));
    }
    assert_eq!(launched, 3);
    let mut execute = args;
    execute.remove("dry_run");
    execute.insert("no_fallthrough".into(), json!(true));
    let result = crate::review_part_executor::run(
        &runs,
        &state,
        &execute,
        "local",
        &json!("review"),
        &route,
        &leg,
        &checkout,
        false,
        &scopes,
        &mut |state, request| {
            custom.request_for_launch(state, request, std::time::Duration::from_secs(5))
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(result["verdict"], "NOREVIEW");
    assert_eq!(result["passed"], false);
    assert_eq!(result["seats"].as_array().unwrap().len(), 3);
}

/// A pinned head that Git cannot read can be retried, while a malformed head is refused.
#[cfg(unix)]
#[test]
fn split_executor_local_writer_read_failure_can_retry() {
    let work = tempfile::tempdir().unwrap();
    assert!(pg_worker_core::git_test_support::command(work.path())
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    let adapter = crate::launch::LaunchAdapter::from_lookup(&|_| None);
    for (head, message, parameter_refused) in [
        (
            "0".repeat(40),
            "cannot read the Writer trailer of the local head",
            false,
        ),
        ("malformed".into(), "missing pinned local review head", true),
    ] {
        let request = json!({
            "role": "review",
            "defer_inline_diff": true,
            "card": {"diff_ref": {"repo": work.path(), "head": head}}
        });
        let error = adapter
            .request(work.path(), &request, std::time::Duration::from_secs(5))
            .err()
            .expect("unreadable head must stop before adapter launch")
            .into_error_data();
        assert_eq!(error.message, message);
        assert_eq!(
            error.code == rmcp::model::ErrorCode::INVALID_PARAMS,
            parameter_refused
        );
    }
}

/// A deterministic refusal is recorded once per part, even when dispatch resumes.
#[cfg(unix)]
#[test]
fn split_executor_does_not_retry_parameter_errors() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join("state");
    let runs = fixture_runs(&state);
    let scopes = fixture_scopes();
    let leg = json!({"id":"fixture","harness":"opencode","model":"m","family":"f"});
    let route = json!({"first_leg":leg,"legs":[leg]});
    let args = json!({"role":"review","prompt":"review","wait_seconds":60,"card":{}})
        .as_object()
        .unwrap()
        .clone();
    let mut launches = 0;
    for _ in 0..2 {
        let result = crate::review_part_executor::run(
            &runs,
            &state,
            &args,
            "local",
            &json!("review"),
            &route,
            &leg,
            work.path(),
            false,
            &scopes,
            &mut |_, _| {
                launches += 1;
                Err::<PreparedLaunch, _>(crate::placement::parameter("invalid fixture diff_ref"))
            },
        )
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(result["reason"], "invalid fixture diff_ref");
        assert_eq!(result["verdict"], "NOREVIEW");
        assert_eq!(result["part_attempts"][0].as_array().unwrap().len(), 1);
    }
    assert_eq!(launches, scopes.plan.manifest.parts.len());
}

/// A launch path that fails every part stops the group after a few attempts instead of retrying each part.
#[cfg(unix)]
#[test]
fn split_executor_stops_after_repeated_launch_failures() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join("state");
    let runs = fixture_runs(&state);
    let scopes = fixture_scopes();
    assert!(scopes.plan.manifest.parts.len() * scopes.limits.max_attempts_per_part > 3);
    let leg = json!({"id":"fixture","harness":"opencode","model":"m","family":"f"});
    let route = json!({"first_leg":leg,"legs":[leg]});
    let args = json!({"role":"review","prompt":"review","wait_seconds":60,"card":{}})
        .as_object()
        .unwrap()
        .clone();
    let mut launches = 0;
    let result = crate::review_part_executor::run(
        &runs,
        &state,
        &args,
        "local",
        &json!("review"),
        &route,
        &leg,
        work.path(),
        false,
        &scopes,
        &mut |_, _| {
            launches += 1;
            Err::<PreparedLaunch, _>(crate::errors::ToolError::Internal(
                "launch adapter failed (exit 1)".into(),
            ))
        },
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert_eq!(launches, 3);
    assert_eq!(result["reason"], "launch adapter failed (exit 1)");
    assert_eq!(result["passed"], false);
}

#[cfg(unix)]
pub(super) fn fixture_runs(state: &Path) -> crate::runs::Runs {
    use pg_worker_core::run::{group::Confinement, supervise::Config, supervisor::SupervisorCfg};
    let supervisor = pg_worker_core::run::supervisor::Supervisor::new(SupervisorCfg::new(Config {
        state_dir: state.to_owned(),
        confinement: Confinement::Plain,
        ..Config::default()
    }))
    .unwrap();
    crate::runs::Runs::new(std::sync::Arc::new(supervisor))
}

/// Native dispatch records exhausted parts even when a third leg is available.
#[cfg(unix)]
#[test]
fn native_split_dispatch_stops_after_two_missing_verdicts_per_part() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join("state");
    let runs = fixture_runs(&state);
    let scopes = fixture_scopes();
    let legs = [
        "opencode-go-muse-ember",
        "opencode-meta-muse-ember",
        "unused",
    ]
    .map(|id| json!({"id":id,"harness":"opencode","model":"m","family":"f"}));
    let route = json!({"first_leg":legs[0],"legs":legs});
    let mut args = json!({"role":"review","prompt":"review","wait_seconds":10,
        "card":{"native_writer_run":"run-fixture"}})
    .as_object()
    .unwrap()
    .clone();
    args.insert(crate::seat_fallback::FLAG.into(), json!(true));
    let mut launches = Vec::new();
    for start_leg in &legs[..2] {
        let mut route = route.clone();
        route["first_leg"] = start_leg.clone();
        let result = crate::review_part_executor::run(
            &runs,
            &state,
            &args,
            "local",
            &json!("review"),
            &route,
            start_leg,
            work.path(),
            false,
            &scopes,
            &mut |_, request| {
                launches.push(request["leg"]["id"].clone());
                Ok(LaunchSpec {
                    max_request_tokens: None,
                    split_inline_diff: false,
                    argv: vec!["/bin/false".into()],
                    cwd: work.path().into(),
                    env: Default::default(),
                    stdin: Some("review".into()),
                    prompt: Some("review".into()),
                    warnings: None,
                    events: None,
                })
            },
        )
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(result["exhausted_parts"], json!([1, 2]), "{result}");
        assert_eq!(result["part_attempts"][0].as_array().unwrap().len(), 2);
        assert_eq!(result["part_attempts"][1].as_array().unwrap().len(), 2);
    }
    assert_eq!(launches.len(), 4);
    assert!(launches.iter().all(|leg| leg != "unused"));
    assert_eq!(
        launches.iter().filter(|leg| **leg == legs[1]["id"]).count(),
        2
    );
}
