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
    stored_other["items"][0]["key"] = json!("plangraph:AAA-2");
    fs::write(&receipt_path, stored_other.to_string()).unwrap();
    let output = batch_admission(card, |_| {});
    fs::write(&receipt_path, stored).unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

/// Both placed admission boundaries require the carried pick's roster and batch steps.
pub(super) fn check_placed_pick(state: &Path, launch: &Value) {
    let card = &launch["card"];
    let output = batch_admission(card, |_| {});
    assert!(output.status.success(), "{output:?}");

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
    for invalid in [no_steps, changed_steps, two_items, no_receipt, other_item] {
        let result = lane_request_with(state, invalid, |cmd| configure_owner(cmd, state, KEY));
        assert!(result.is_err(), "{result:?}");
    }
    assert!(!state.join("claims").exists());
}
