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
