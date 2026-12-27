//! Assertions at the controller and placed batch admission boundaries.
use super::*;

/// Submit the staged card to the same batch admission that the spawn transport invokes.
fn batch_admission(card: &Value, configure: impl FnOnce(&mut Command)) -> std::process::Output {
    let mut command = fixture_child();
    command
        .env("PICK_FIXTURE_ADMIT", "1")
        .current_dir(card["repo"].as_str().unwrap())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure(&mut command);
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(card.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// The controller requires its stored authorization even when another host is marked placed.
pub(super) fn check_origin_pick(root: &Path, card: &Value) {
    let output = batch_admission(card, |_| {});
    assert!(output.status.success(), "{output:?}");
    assert!(card["batch_reason"].is_null());
    let key = card["batch_id"].as_str().unwrap();
    let receipt_path = root
        .join(crate::feeder_safety_support::STATE)
        .join("runs")
        .join(key)
        .join("chain/pick.json");
    let stored = fs::read(&receipt_path).unwrap();
    fs::remove_file(&receipt_path).unwrap();
    for placed in [None, Some(OWNER)] {
        let output = batch_admission(card, |cmd| {
            if let Some(host) = placed {
                cmd.env("PLANGRAPH_PLACED_HOST", host);
            }
        });
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(String::from_utf8_lossy(&output.stderr).contains("no stored trial pick"));
    }
    fs::write(&receipt_path, &stored).unwrap();
    let mut stored_other: Value = serde_json::from_slice(&stored).unwrap();
    stored_other["start_given_by"] = json!("different-coordinator");
    fs::write(&receipt_path, stored_other.to_string()).unwrap();
    let mut marked = card.clone();
    let placement = placement_ref();
    let base = card["batch_steps"]["base"].as_str().unwrap();
    assert!(
        git_test_support::command(Path::new(card["repo"].as_str().unwrap()))
            .args(["update-ref", &placement, base])
            .status()
            .unwrap()
            .success()
    );
    marked["base_ref"] = json!(placement);
    marked["pick_sender_host"] = json!(OWNER);
    let output = batch_admission(&marked, |cmd| {
        cmd.env("PLANGRAPH_PLACED_HOST", HOST);
    });
    fs::write(&receipt_path, stored).unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("differs from the stored trial pick"));
}

/// Both placed admission boundaries require the carried pick's roster and batch steps.
pub(super) fn check_placed_pick(state: &Path, launch: &Value) {
    let card = &launch["card"];
    let output = batch_admission(card, |_| {});
    assert!(output.status.success(), "{output:?}");

    for (field, value, reason) in [
        ("pick_sender_host", Value::Null, "missing pick sender host"),
        ("pick_sender_host", json!(OWNER), "pick sender is this host"),
        (
            "base_ref",
            card["batch_steps"]["base"].clone(),
            "placement branch",
        ),
        (
            "base_ref",
            json!(format!("refs/heads/plangraph-placement/{}", "b".repeat(32))),
            "cannot resolve pick placement branch",
        ),
    ] {
        let mut invalid = card.clone();
        invalid[field] = value;
        let output = batch_admission(&invalid, |_| {});
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{output:?}"
        );
    }
    let mut invalid = card.clone();
    invalid["chain_pick"]["writer_run_id"] = json!("run-other-dispatch");
    let output = batch_admission(&invalid, |_| {});
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("dispatch ID"),
        "{output:?}"
    );
    let mut sender_only = card.clone();
    sender_only.as_object_mut().unwrap().remove("chain_pick");
    sender_only.as_object_mut().unwrap().remove("pick_digest");
    sender_only["batch_reason"] = json!("fix-round: fixture");
    let output = batch_admission(&sender_only, |_| {});
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid chain_pick"));

    let mut supplied = card.clone();
    supplied["claim_epochs"] = json!({KEY: 7});
    let output = batch_admission(&supplied, |_| {});
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot carry supplied claim epochs"));

    let checkout = Path::new(card["repo"].as_str().unwrap());
    let branch = card["base_ref"].as_str().unwrap();
    let pin = card["batch_steps"]["base"].as_str().unwrap();
    for args in [
        &["commit", "--allow-empty", "-qm", "different commit"][..],
        &["update-ref", branch, "HEAD"],
    ] {
        assert!(git_test_support::command(checkout)
            .args(args)
            .status()
            .unwrap()
            .success());
    }
    let output = batch_admission(card, |_| {});
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stderr)
        .contains("placement branch resolves to a different commit"));
    assert!(git_test_support::command(checkout)
        .args(["update-ref", branch, pin])
        .status()
        .unwrap()
        .success());

    let mut no_steps = launch.clone();
    no_steps["card"]
        .as_object_mut()
        .unwrap()
        .remove("batch_steps");
    let mut changed_steps = launch.clone();
    changed_steps["card"]["batch_steps"]["train_join_command"] = json!("/fixture/changed");
    let mut two_items = launch.clone();
    two_items["card"]["item_keys"] = json!([KEY, "plangraph:AAA-2"]);
    for invalid in [&no_steps, &changed_steps, &two_items] {
        let output = batch_admission(&invalid["card"], |_| {});
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    }
    let mut no_receipt = launch.clone();
    no_receipt["card"]
        .as_object_mut()
        .unwrap()
        .remove("chain_pick");
    let mut other_item = launch.clone();
    let mut other_pick: chain_record::Receipt<chain_record::Pick> =
        serde_json::from_value(card["chain_pick"].clone()).unwrap();
    other_pick.common.items[0].key = "plangraph:AAA-2".into();
    other_item["card"]["pick_digest"] = json!(other_pick.pick_digest());
    other_item["card"]["chain_pick"] = json!(other_pick);
    let mut sender_only_launch = launch.clone();
    sender_only_launch["card"] = sender_only;
    for invalid in [
        no_steps,
        changed_steps,
        two_items,
        no_receipt,
        other_item,
        sender_only_launch,
    ] {
        let result = lane_request_with(state, invalid, |cmd| configure_owner(cmd, state, KEY));
        assert!(result.is_err(), "{result:?}");
    }
    assert!(!state.join("claims").exists());
}

/// Repeating a transfer with a fresh placement branch reuses the owner's registration.
#[test]
fn reforwarded_pick_reuses_registered_run() {
    let launch = Placed::new();
    let pin = launch.card["batch_steps"]["base"].as_str().unwrap();
    let first_ref = placement_ref();
    let retry_ref = format!("refs/heads/plangraph-placement/{}", "b".repeat(32));
    let point_at = |branch, commit| {
        assert!(git_test_support::command(launch.repo.path())
            .args(["update-ref", branch, commit])
            .status()
            .unwrap()
            .success());
    };
    let mut card = launch.card.clone();
    card["pick_sender_host"] = json!(HOST);
    point_at(first_ref.as_str(), pin);
    card["base_ref"] = json!(first_ref);
    let first = launch.register(RUN, &card).unwrap();
    assert_eq!(first["registration"][1], true);
    point_at(retry_ref.as_str(), pin);
    card["base_ref"] = json!(&retry_ref);
    let retry = launch.register("run-retry", &card).unwrap();
    assert_eq!(
        retry["registration"],
        json!([first["registration"][0], false])
    );

    assert!(git_test_support::command(launch.repo.path())
        .args(["commit", "--allow-empty", "-qm", "another commit"])
        .status()
        .unwrap()
        .success());
    point_at(retry_ref.as_str(), "HEAD");
    let error = launch.register("run-retry", &card).unwrap_err();
    assert!(error.contains("resolves to a different commit"), "{error}");
    let state = launch.state.path();
    assert_eq!(fs::read_to_string(state.join("claims")).unwrap(), "claim\n");
    assert!(!state.join("runs/run-retry/record.json").exists());
}

/// A stalled base lookup refuses registration before either lock or any Keeper claim.
#[test]
fn hanging_pick_base_ref_refuses_before_claim_and_registration() {
    let launch = Placed::new();
    let state = launch.state.path();
    write_ready_script(
        state,
        "git",
        r#"#!/bin/sh
case "$*" in
  *fixture-hanging-ref*)
    touch "$FIXTURE_STATE/git-started"
    exec sleep 10
    ;;
esac
exec /usr/bin/git "$@"
"#,
    );
    let mut card = launch.card.clone();
    card["base_ref"] = json!("refs/heads/fixture-hanging-ref");
    let error = launch.register(RUN, &card).unwrap_err();
    assert!(
        error.contains("pick base ref") && error.contains("timed out"),
        "{error}"
    );
    assert!(state.join("git-started").is_file());
    assert!(!state.join("run-lifecycle/batch-admission-locks").exists());
    assert!(!state.join(pg_spawnd::state::WRITER_ADMISSION_LOCK).exists());
    assert!(!state.join("claims").exists());
    assert!(lifecycle::page(state, 0).unwrap()["rows"]
        .as_array()
        .unwrap()
        .is_empty());
}
