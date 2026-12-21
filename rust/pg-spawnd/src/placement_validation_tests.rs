use super::*;
use serde_json::json;

#[test]
fn changed_review_paths_and_unreadable_ranges_fence_native_muse() {
    let checkout = tempfile::tempdir().unwrap();
    let root = checkout.path();
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(root)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    let sonnet =
        json!({"id":"claude-sonnet-5-5-high","harness":"claude","model":"claude-sonnet-5-5-high"});
    let helium =
        json!({"id":"agy-gemini-helium-high","harness":"agy","model":"gemini-helium-high"});
    let muse = json!({"id":"opencode-go-muse-ember","harness":"opencode","family":"muse"});
    let plan = json!({"first_leg":sonnet,"legs":[sonnet,helium,muse],"skipped":[]});

    for (file, protected) in [("notes.md", false), ("session_token.rs", true), ("", true)] {
        let head = if file.is_empty() {
            "missing-fixture-ref".to_owned()
        } else {
            std::fs::write(root.join(file), "fixture\n").unwrap();
            git(&["add", file]);
            git(&["commit", "-qm", "change"]);
            git(&["rev-parse", "HEAD"])
        };
        let mut args = json!({"role":"review","card":{
            "estimate_tokens":1000,"diff_ref":{"repo":root,"base":base,"head":head}
        }})
        .as_object()
        .unwrap()
        .clone();
        protect_review_diff(&mut args);
        assert_eq!(
            args["card"]["privacy_sensitive"] == true,
            protected,
            "{file}"
        );
        let routed = project_muse_plan(plan.clone(), &args, true, false, || {
            panic!("ordinary route should not replan a required pair")
        })
        .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let routed = crate::cli_review::select(&args, routed)
            .unwrap_or_else(|error| panic!("{}", error.into_error_data().message));
        let routed: Value = serde_json::from_str(&routed).unwrap();
        if protected {
            assert_eq!(routed["first_leg"], sonnet, "{file}");
            assert_eq!(routed["legs"], plan["legs"], "{file}");
            assert_eq!(routed["skipped"][0]["reason"], "sensitive_material");
        } else {
            assert_eq!(routed["first_leg"]["id"], helium["id"]);
            assert_eq!(routed["legs"][1]["id"], "muse-ember-1.1");
        }
    }
}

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
