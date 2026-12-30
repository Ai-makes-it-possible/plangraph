use super::*;

/// Add the same item to the ready projection and the authoritative snapshot.
fn add_item(feeder: &Feeder, item: Value) {
    for file in ["ready.json", "snapshot.json"] {
        let mut inventory: Value =
            serde_json::from_slice(&fs::read(feeder.at(file)).unwrap()).unwrap();
        inventory["items"]
            .as_array_mut()
            .unwrap()
            .push(item.clone());
        feeder.write(file, inventory.to_string());
    }
}

/// A trial cannot turn a proposed batch or a capped related group into a singleton.
#[test]
fn trial_keeps_the_related_roster() {
    let feeder = trial_feeder();
    add_item(
        &feeder,
        json!({"key":"plangraph:AAA-2","state":"open","priority":10,"review_tier":"high"}),
    );
    for (prefix, keys, reason) in [
        (
            "",
            json!(["plangraph:AAA-1", "plangraph:AAA-2"]),
            "trial_roster_not_singleton",
        ),
        (
            "batch_max_items = 1\n",
            json!(["plangraph:AAA-1"]),
            "trial_related_ready_item",
        ),
    ] {
        policy(&feeder, prefix, 1);
        let tick = response(&mut trial(&feeder));
        assert_eq!(tick["decision"], "would_spawn", "{tick}");
        assert_eq!(tick["would_start"][0]["item_keys"], keys, "{tick}");
        if prefix.is_empty() {
            assert_eq!(tick["would_start"][0]["card"]["effort"], "high");
        }
        assert_eq!(tick["trial_reason"], reason, "{tick}");
        assert!(tick["waiting_pick"].is_null(), "{tick}");
    }
}

/// Set the ordinary dry policy while allowing a fixture to exercise two available slots.
fn policy(feeder: &Feeder, prefix: &str, cap: u64) {
    feeder.write("policy.toml", format!("{prefix}ram_per_run_bytes = 1\nram_floor_bytes = 0\nwindows_ram_floor_bytes = 0\ndisk_floor_bytes = 1\ncpu_pressure_max_percent = 100\n[max_writers]\n{HOST} = {cap}\n"));
}

/// The trial cap stays one when ordinary policy would permit more writers.
#[test]
fn trial_pins_a_single_writer_with_no_successful_attempt() {
    let feeder = trial_feeder();
    policy(&feeder, "", 3);
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["would_start"][0]["card"]["writer_cap"], 3, "{tick}");
    let stored: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("waiting-pick")).unwrap()).unwrap();
    assert_eq!(stored["pick"]["card"]["writer_cap"], 1, "{stored}");
    assert_eq!(stored["pick"]["card"]["batch_steps"]["writer_cap"], 1);
}

/// Skip an incomplete higher-priority pick while preserving the ordinary proposal order.
#[test]
fn trial_skips_missing_card_or_wish_and_uses_the_second_proposal() {
    for missing in ["card", "wish"] {
        let feeder = trial_feeder();
        policy(&feeder, "", 3);
        let now = chrono::Utc::now();
        feeder.write(
            "attempts.json",
            json!([{"role":"implement","host":HOST,
            "started_at":now.to_rfc3339(),"ended_at":now.to_rfc3339(),"exit_class":"ok"}])
            .to_string(),
        );
        packet(&feeder, "BBB-1", "other/three.rs");
        add_item(
            &feeder,
            json!({"key":"plangraph:BBB-1","project":"plangraph","state":"open",
            "priority":10,"epoch":12,"updated_at":REVISION,"wish":"WISH-TRIAL-WRITER"}),
        );
        feeder.write(
            "show-plangraph%3ABBB-1",
            r#"{"key":"plangraph:BBB-1","risk_tags":[]}"#,
        );
        if missing == "card" {
            feeder.write(
                "show-plangraph%3AAAA-1",
                r#"{"code":"not_found","message":"item_card_missing"}"#,
            );
        } else {
            let mut snapshot: Value =
                serde_json::from_slice(&fs::read(feeder.at("snapshot.json")).unwrap()).unwrap();
            snapshot["items"][0]["wish"] = json!("WISH-MISSING");
            feeder.write("snapshot.json", snapshot.to_string());
        }
        let tick = response(&mut trial(&feeder));
        assert_eq!(
            tick["would_start"][0]["item_keys"],
            json!(["plangraph:AAA-1"]),
            "{tick}"
        );
        assert_eq!(
            tick["would_start"][1]["item_keys"],
            json!(["plangraph:BBB-1"]),
            "{tick}"
        );
        assert_eq!(
            tick["waiting_pick"]["items"],
            json!(["plangraph:BBB-1"]),
            "{missing}: {tick}"
        );
        let reason = if missing == "card" {
            "item_risk_unreadable"
        } else {
            "pick_wish_missing"
        };
        assert_eq!(
            tick["trial_skipped"],
            json!([{"item_keys":["plangraph:AAA-1"],"reason":reason}]),
            "{tick}"
        );
        assert!(!feeder.at("claims").exists());
        assert!(!feeder.at("spawns").exists());
    }
}

/// Generate a valid packet and update the synthetic landed revision.
fn packet(feeder: &Feeder, key: &str, file: &str) {
    feeder.write("plan.yaml", format!("items: [{{id: {key}, title: Fixture, evidence_after_deploy: fixture, files: [{file}], checks: [{{test: 'cargo target fixture::sample', entry: {file}, result: Sample, command: sample}}]}}]"));
    for suffix in ["md", "card.yaml"] {
        fs::remove_file(feeder.at(&format!("docs/specs/{key}.{suffix}"))).unwrap();
    }
    let tree = feeder.at(&format!("docs/specs/{key}.tree.tsv"));
    if tree.exists() {
        fs::remove_file(tree).unwrap();
    }
    response(feeder.command().args([
        "spec",
        "start",
        &format!("plangraph:{key}"),
        ".",
        "plan.yaml",
    ]));
    land(feeder);
}

/// Plain Git SSH addresses are sealed in both supported spellings.
#[test]
fn trial_accepts_plain_ssh() {
    for origin in [
        "git@example.invalid:demo/project",
        "ssh://git@example.invalid/demo/project",
    ] {
        let feeder = trial_feeder();
        git(&feeder, &["remote", "set-url", "origin", origin]);
        let tick = response(&mut trial(&feeder));
        assert!(tick["waiting_pick"]["id"].is_string(), "{origin}: {tick}");
        let store: Value =
            serde_json::from_slice(&fs::read(feeder.at(STATE).join("waiting-pick")).unwrap())
                .unwrap();
        assert_eq!(store["pick"]["card"]["batch_steps"]["origin"], origin);
    }
}

/// Sealing uses the native proposal even without the obsolete shell-provider pins.
#[test]
fn trial_selects_without_obsolete_providers() {
    let feeder = trial_feeder();
    let tick = response(
        trial(&feeder)
            .env_remove("PLANGRAPH_BATCH_CI_CLASS_COMMAND")
            .env_remove("PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND"),
    );
    assert!(tick["waiting_pick"]["id"].is_string(), "{tick}");
}

/// A valid Setext open-questions section still holds an otherwise selectable item.
#[test]
fn trial_holds_for_setext_open_questions() {
    let feeder = trial_feeder();
    let relative = "docs/specs/AAA-1.md";
    let text = fs::read_to_string(feeder.at(relative)).unwrap();
    feeder.write(
        relative,
        format!("{text}\nOpen questions\n--------------\n\nWhich fixture?\n"),
    );
    land(&feeder);
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["trial_reason"], "waits_for_owner", "{tick}");
    assert!(tick["waiting_pick"].is_null(), "{tick}");
}

/// Planner path rules protect sensitive scopes even when the cards suggest no risk.
#[test]
fn trial_holds_untagged_sensitive_write_sets() {
    for (path, reason) in [
        ("src/update-token.rs", "touches_secrets"),
        ("units/demo.service", "waits_for_owner"),
        (".github/workflows/demo.yml", "waits_for_owner"),
    ] {
        let feeder = trial_feeder();
        packet(&feeder, "AAA-1", path);
        let tick = response(&mut trial(&feeder));
        assert_eq!(tick["decision"], "would_spawn", "{tick}");
        assert_eq!(tick["trial_reason"], reason, "{path}: {tick}");
        assert!(tick["waiting_pick"].is_null(), "{tick}");
    }
}

/// A provider stop, budget hold or rejected tool scope still prevents sealing a pick.
#[test]
fn trial_respects_ordinary_provider_and_budget_holds() {
    let feeder = trial_feeder();
    feeder.write("quota-left", "1\n");
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["decision"], "refused", "{tick}");
    assert_eq!(tick["trial_reason"], "provider_quota", "{tick}");
    assert!(tick["waiting_pick"].is_null(), "{tick}");

    feeder.write("quota-left", "80\n");
    feeder.write("backoff.json", r#"{"limits":{},"items":{"plangraph:AAA-1":{"eligible":false,"reason":"fixture_start_budget"}}}"#);
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["decision"], "idle", "{tick}");
    assert!(
        tick["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["reason"] == "fixture_start_budget"),
        "{tick}"
    );
    assert!(tick["waiting_pick"].is_null(), "{tick}");

    feeder.write("backoff.json", r#"{"limits":{},"items":{}}"#);
    let tick = response(trial(&feeder).env("GH_REPO", "demo/another-repo"));
    assert_eq!(tick["trial_reason"], "pick_repository_ineligible", "{tick}");
    assert!(tick["waiting_pick"].is_null(), "{tick}");
    assert!(!feeder.at("backoff-writes").exists());
}
