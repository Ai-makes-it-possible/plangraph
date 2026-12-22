use super::*;

#[test]
fn batch_fix_checkout_adapter_refuses_a_nonstring_leg_before_spawning() {
    let state = tempfile::tempdir().unwrap();
    let args = serde_json::json!({
        "card":{"cwd":"fixture-checkout"}, "prompt":"fixture",
        "leg":{"id":"fixture-leg"}, "wait_seconds":1e200
    });
    let error = checkout_spawn(state.path(), args.as_object().unwrap())
        .expect_err("the checkout adapter cannot pass a non-string leg")
        .into_error_data();
    assert!(error.message.contains("leg"), "{}", error.message);
}

#[test]
fn batch_fix_route_adapter_refuses_an_invalid_lab_profile_before_admission() {
    const FIXTURE: &str = "PG_INVALID_LAB_CONFIG_FIXTURE";
    let Some(state) = std::env::var_os(FIXTURE) else {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("site.toml");
        std::fs::write(&path, "[lab]\nenabled = true\ndeny_paths = [5]").unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(FIXTURE, temp.path())
            .env("PLANGRAPH_SITE_CONFIG", path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let args = serde_json::json!({
        "card":{"cwd":"fixture-checkout"}, "prompt":"fixture", "wait_seconds":1e200
    });
    let error = checkout_spawn(Path::new(&state), args.as_object().unwrap())
        .expect_err("checkout admission must fail before invoking the adapter")
        .into_error_data();
    assert_eq!(error.message, "invalid lab site config");
}

/// Use placement's real route entry with controlled adapter candidates and Git comparisons.
#[cfg(unix)]
#[test]
fn route_keeps_planner_order_for_sensitive_or_unreadable_diff() {
    use serde_json::json;
    const FIXTURE: &str = "PG_REVIEW_COMPARISON_FIXTURE";
    let Some(root) = std::env::var_os(FIXTURE) else {
        let temp = tempfile::tempdir().unwrap();
        let adapter = temp.path().join("adapter");
        let hydrogen = json!({"id":"agy-gemini-4-hydrogen-high","harness":"agy",
                              "model":"gemini-4-hydrogen-high","family":"gemini"});
        let sonnet = json!({"id":"claude-sonnet-5-5-high","harness":"claude",
                            "model":"claude-sonnet-5-5-high","family":"claude"});
        pg_worker_core::executable_test_support::write_private_executable(
            &adapter,
            format!(
                "#!/bin/sh\nprintf '%s' '{}'\n",
                json!({"first_leg":sonnet,"legs":[sonnet,hydrogen]})
            ),
        );
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                std::thread::current().name().unwrap(),
                "--nocapture",
            ])
            .env(FIXTURE, temp.path())
            .env("PG_SPAWND_ADAPTER", adapter)
            .env(
                "PYTHONPATH",
                concat!(env!("CARGO_MANIFEST_DIR"), "/../../src"),
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    };
    let root = Path::new(&root);
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    let commit = |message| {
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "--allow-empty",
            "-qm",
            message,
        ])
    };
    commit("base");
    let base = git(&["rev-parse", "HEAD"]);
    std::fs::write(root.join("change.rs"), "changed").unwrap();
    git(&["add", "change.rs"]);
    commit("clean\n\nWriter: cx-gpt-6.2-sol");
    let clean = git(&["rev-parse", "HEAD"]);
    std::fs::write(root.join("credentials.rs"), "changed").unwrap();
    git(&["add", "credentials.rs"]);
    commit("sensitive\n\nWriter: cx-gpt-6.2-sol");
    let sensitive = git(&["rev-parse", "HEAD"]);
    let run = root.join("runs/run-fixture");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::write(
        run.join("record.json"),
        json!({
            "run_id":"run-fixture","given_writer_families":["gpt"]
        })
        .to_string(),
    )
    .unwrap();
    for (base, head, writers, expected) in [
        (
            base.as_str(),
            clean.as_str(),
            json!(["sonnet"]),
            "agy-gemini-helium-high",
        ),
        (
            base.as_str(),
            clean.as_str(),
            json!([]),
            "claude-sonnet-5-5-high",
        ),
        (
            base.as_str(),
            sensitive.as_str(),
            json!(["sonnet"]),
            "claude-sonnet-5-5-high",
        ),
        (
            "invalid-ref",
            clean.as_str(),
            json!(["sonnet"]),
            "claude-sonnet-5-5-high",
        ),
    ] {
        let args = json!({"role":"review","writer_families":writers,"card":{
            "estimate_tokens":1000,"diff_ref":{"repo":root,"base":base,"head":head}
        }});
        let output = route(root, args.as_object().unwrap())
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let plan: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(plan["first_leg"]["id"], expected, "{plan}");
    }
    for (writers, expected) in [
        (json!([]), "claude-sonnet-5-5-high"),
        (json!(["sonnet"]), "agy-gemini-helium-high"),
    ] {
        let args = json!({"role":"review","review_of":"run-fixture",
            "writer_families":writers,"card":{"estimate_tokens":1000}});
        let output = route(root, args.as_object().unwrap())
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let plan: Value = serde_json::from_str(&output).unwrap();
        assert_eq!(plan["first_leg"]["id"], expected, "{plan}");
    }

    assert_partial_coverage_preserves_writer_guards(root);
    assert_review_order_accepts_registered_writer_aliases(root);
}

/// Check placement's guard and the native-pair projection when coverage omits a writer.
#[cfg(unix)]
fn assert_partial_coverage_preserves_writer_guards(state: &Path) {
    use serde_json::json;
    let hydrogen = json!({"id":"agy-gemini-4-hydrogen-high","harness":"agy",
        "model":"gemini-4-hydrogen-high","family":"gemini"});
    let sonnet = json!({"id":"claude-sonnet-5-5-high","harness":"claude",
        "model":"claude-sonnet-5-5-high","family":"claude"});
    let mut protected = json!({"first_leg":sonnet,"legs":[sonnet,hydrogen],
        "seat_coverage":[{"leg":"fixture","covers":["meta"]}]});
    let args = json!({"role":"review","card":{},"writer_families":["gpt","meta"]});
    let writers = prepare_review_order(state, &args, &args["card"], &mut protected)
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    assert!(writers.iter().any(|writer| writer == "openai"));
    assert!(crate::cli_review::policy::preserve_order(&protected));
    let output = crate::cli_review::select(args.as_object().unwrap(), protected.to_string())
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    let output: Value = serde_json::from_str(&output).unwrap();
    assert_eq!(output["first_leg"], sonnet);

    let mut pair = json!({"first_leg":hydrogen,"legs":[hydrogen,sonnet],
        "seat_coverage":[{"leg":"fixture","covers":["anthropic"]}]});
    let mut args = json!({"role":"review","card":{"required_review_pair":true},
        "writer_families":["omniroute/spark-1.3-contributor","sonnet"]});
    let writers = prepare_review_order(
        state,
        &args,
        &json!({"required_review_pair":false}),
        &mut pair,
    )
    .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
    args["writer_families"] = json!(writers);
    crate::muse::extend_route(&mut pair, args.as_object().unwrap(), true);
    assert_eq!(pair["first_leg"], hydrogen);
    assert_eq!(pair["skipped"][0]["reason"], "excluded_family");

    let unknown = json!({"writer_families":["unregistered-fixture"]});
    let mut plan = json!({"seat_coverage":[{"leg":"fixture","covers":["anthropic"]}]});
    let error = prepare_review_order(state, &unknown, &json!({}), &mut plan).unwrap_err();
    assert_eq!(error.into_error_data().message, "unresolved writer family");
}

/// Resolve the frozen planner's registered aliases independently of seat coverage.
#[cfg(unix)]
fn assert_review_order_accepts_registered_writer_aliases(state: &Path) {
    use serde_json::json;
    for writer in [
        "opencode-big-pickle",
        "opencode/big-pickle",
        "omniroute/spark-1.3-contributor",
    ] {
        let request = json!({"role":"review","writer_families":[writer,"gpt"],"card":{}});
        let family = if writer.contains("pickle") {
            "zhipu"
        } else {
            "meta"
        };
        let mut plan = json!({"seat_coverage":[{"leg":"fixture","covers":["anthropic"]}]});
        let output = prepare_review_order(state, &request, &json!({}), &mut plan)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        assert_eq!(
            output
                .iter()
                .map(String::as_str)
                .collect::<std::collections::BTreeSet<_>>(),
            std::collections::BTreeSet::from([family, "openai"])
        );
        assert!(crate::cli_review::policy::preserve_order(&plan));
    }
}

/// A malformed exclusion list refuses before it can be replaced by roster data.
#[test]
fn malformed_writer_exclusions_cannot_be_discarded() {
    use serde_json::json;
    let state = tempfile::tempdir().unwrap();
    for malformed in [
        json!("openai"),
        json!({"openai":true}),
        json!(17),
        json!([false]),
    ] {
        let request = json!({"role":"review","writer_families":malformed,"card":{}});
        assert!(
            crate::launch::prepare_writers(state.path(), &request, &Default::default()).is_err()
        );
        let mut plan = json!({"seat_coverage":[{"leg":"fixture","covers":["openai"]}]});
        assert!(prepare_review_order(state.path(), &request, &json!({}), &mut plan).is_err());
    }
}
