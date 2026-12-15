use super::*;

/// Exercise the cards issued by the executor, including integration without Git paths.
#[cfg(unix)]
#[test]
fn split_executor_dry_run_uses_valid_cards_and_returns_full_preview_records() {
    let work = tempfile::tempdir().unwrap();
    let state = work.path().join("state");
    let runs = fixture_runs(&state);
    let mut scopes = fixture_scopes();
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
        "card":{"review_parts":true,"review_checkout":work.path(),
            "diff_ref":{"repo":work.path(),"base":scopes.plan.manifest.base,
                "head":scopes.plan.manifest.head}}})
    .as_object()
    .unwrap()
    .clone();
    let mut launched = 0;
    let mut launch = |_: &Path, request: &Value| {
        let reference = &request["card"]["diff_ref"];
        assert!(reference.get("repo_id").is_none(), "{reference}");
        assert_eq!(reference["base"], scopes.plan.manifest.base);
        assert_eq!(reference["head"], scopes.plan.manifest.head);
        crate::launch::with_head_writers(request, &Default::default())?;
        let route_args = json!({"role": "review", "card": request["card"]});
        crate::placement::route_args(route_args.as_object().unwrap())?;
        if launched == 2 {
            assert!(reference.get("paths").is_none(), "{reference}");
        } else {
            assert_eq!(
                reference["paths"],
                json!(scopes.plan.manifest.parts[launched].paths)
            );
        }
        launched += 1;
        Ok(LaunchSpec {
            max_request_tokens: None,
            split_inline_diff: false,
            argv: vec!["/bin/true".into()],
            cwd: work.path().into(),
            env: Default::default(),
            stdin: Some("review".into()),
            prompt: Some("review".into()),
            warnings: None,
            events: None,
        })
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
            work.path(),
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
                Err(crate::placement::parameter("invalid fixture diff_ref"))
            },
        )
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(result["reason"], "invalid fixture diff_ref");
        assert_eq!(result["part_attempts"][0].as_array().unwrap().len(), 1);
    }
    assert_eq!(launches, scopes.plan.manifest.parts.len());
}

#[cfg(unix)]
fn fixture_runs(state: &Path) -> crate::runs::Runs {
    use pg_worker_core::run::{group::Confinement, supervise::Config, supervisor::SupervisorCfg};
    let supervisor = pg_worker_core::run::supervisor::Supervisor::new(SupervisorCfg::new(Config {
        state_dir: state.to_owned(),
        confinement: Confinement::Plain,
        ..Config::default()
    }))
    .unwrap();
    crate::runs::Runs::new(std::sync::Arc::new(supervisor))
}
