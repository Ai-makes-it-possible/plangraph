use super::*;
use pg_worker_core::git_test_support;

const LIVE: &str = ".config/plangraph/feeder-live.toml";
const REVISION: &str = "2026-01-01T00:00:00Z";
const ORIGIN: &str = "https://example.invalid/demo/project";

#[path = "picks/hand_start.rs"]
mod hand_start;
#[path = "picks/selection.rs"]
mod selection;

/// Configure a trial with the same landed spec, ready list and provider inputs as the timer.
fn trial_feeder() -> Feeder {
    let feeder = Feeder::new(HOST);
    git(&feeder, &["remote", "add", "origin", ORIGIN]);
    feeder.write("plan.yaml", "items: [{id: AAA-1, title: Fixture, evidence_after_deploy: fixture, files: [src/one.rs], checks: [{test: 'cargo target fixture::sample', entry: src/one.rs, result: Sample, command: sample}]}]");
    for suffix in ["md", "card.yaml"] {
        fs::remove_file(feeder.at(&format!("docs/specs/AAA-1.{suffix}"))).unwrap();
    }
    response(
        feeder
            .command()
            .args(["spec", "start", "plangraph:AAA-1", ".", "plan.yaml"]),
    );
    land(&feeder);
    let row = json!({"key":"plangraph:AAA-1", "project":"plangraph", "state":"open", "priority":20, "epoch":10,
        "updated_at":REVISION, "wish":"WISH-TRIAL-WRITER"});
    feeder.write("ready.json", json!({"items":[row]}).to_string());
    feeder.write(
        "snapshot.json",
        json!({"items":[row,
            {"key":"plangraph:OWNER-WISHES","depends_on":["plangraph:WISH-TRIAL-WRITER"]},
            {"key":"plangraph:WISH-TRIAL-WRITER"}
        ]})
        .to_string(),
    );
    feeder.write(
        "show-plangraph%3AAAA-1",
        r#"{"key":"plangraph:AAA-1","risk_tags":[]}"#,
    );
    feeder.write(
        LIVE,
        "live = false\nstarts_per_hour = 1\nwriters = 1\nprojects = []\n",
    );
    for name in ["ci-provider", "landing-provider"] {
        std::os::unix::fs::symlink("git", feeder.at(&format!("bin/{name}"))).unwrap();
    }
    feeder
}

/// Land the fixture packet and launch rules at the remote-tracking tip.
fn land(feeder: &Feeder) {
    git(feeder, &["add", "--", "rules.md", "docs/specs"]);
    git(feeder, &["commit", "-qm", "fixture packet and rules"]);
    git(feeder, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
}

/// Set an effective origin with the real Git configuration reader.
fn git(feeder: &Feeder, args: &[&str]) {
    let output = git_test_support::command(&feeder.at(""))
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
}

/// Run the trial through the dry timer entry point using the regular fixture observations.
fn trial(feeder: &Feeder) -> Command {
    let mut command = feeder.feed_command();
    command
        .args(["--dry-run", "--record-shadow"])
        .arg("--live-facts")
        .env(
            "PLANGRAPH_BATCH_CI_CLASS_COMMAND",
            feeder.at("bin/ci-provider"),
        )
        .env(
            "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND",
            feeder.at("bin/landing-provider"),
        );
    command
}

/// Capture a feeder JSON response and verify it preserved its ordinary exit status.
fn response(command: &mut Command) -> Value {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// Land a Markdown example and run the regular dry timer against the packet.
fn trial_with_landed_body(body: &str) -> Value {
    let feeder = trial_feeder();
    let path = "docs/specs/AAA-1.md";
    let spec = fs::read_to_string(feeder.at(path)).unwrap();
    feeder.write(path, format!("{spec}\n{body}\n"));
    land(&feeder);
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["decision"], "would_spawn", "{tick}");
    assert_eq!(
        tick["would_start"][0]["item_keys"],
        json!(["plangraph:AAA-1"]),
        "{tick}"
    );
    tick
}

#[path = "picks/landed_packet.rs"]
mod landed_packet;

/// The trial records the complete selection, and readback has no launch side effects.
#[test]
fn trial_stores_and_shows_the_pinned_pick() {
    let service = include_str!("../../../../deploy/systemd/pg-feeder.service");
    let invocation = service
        .lines()
        .find(|line| line.starts_with("ExecStart="))
        .unwrap();
    assert_eq!(
        invocation.split_once(" feed ").unwrap().1,
        "--once --dry-run --record-shadow --live-facts"
    );
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["decision"], "would_spawn", "{tick}");
    assert!(tick["waiting_pick"]["id"].is_string(), "{tick}");
    let stored: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("waiting-pick")).unwrap()).unwrap();
    let pick = &stored["pick"];
    assert_eq!(pick["id"], tick["waiting_pick"]["id"]);
    assert_eq!(
        pick["items"],
        json!([{"key":"plangraph:AAA-1","epoch":10,"revision":REVISION}])
    );
    assert_eq!(pick["spec"]["path"], "docs/specs/AAA-1.md");
    assert_eq!(pick["spec"]["digest"].as_str().unwrap().len(), 64);
    let base = git_test_support::command(&feeder.at(""))
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let base = String::from_utf8(base.stdout).unwrap();
    assert_eq!(pick["spec"]["commit"], base.trim());
    let card = &pick["card"];
    assert_eq!(card["run_kind"], "native-codex");
    assert_eq!(card["writer_cap"], 1);
    assert_eq!(card["effort"], "medium");
    assert_eq!(card["item_keys"], json!(["plangraph:AAA-1"]));
    assert_eq!(card["batch_reason"], "no-related-ready-item");
    assert_eq!(card["files"], json!(["src/one.rs"]));
    assert_eq!(
        card["batch_steps"],
        json!({
            "base":base.trim(), "batch_key":pick["id"], "repo":"demo/project",
            "origin":ORIGIN, "origin_urls":{"fetch":[ORIGIN],"push":[ORIGIN]},
            "writer_cap":1, "ci_class_command":feeder.at("bin/ci-provider"),
            "train_join_command":feeder.at("bin/landing-provider"),
        })
    );
    assert_eq!(
        pick["valid_until"].as_i64().unwrap() - pick["made"].as_i64().unwrap(),
        3600
    );
    let read = response(feeder.feed_command().arg("--readback").args(FIXED_FACTS));
    assert_eq!(read["waiting_pick"], tick["waiting_pick"]);
    let supplied = response(
        feeder
            .feed_command()
            .args(["--dry-run", "--record-shadow"])
            .args(FIXED_FACTS),
    );
    assert_eq!(supplied["decision"], "would_spawn", "{supplied}");
    assert!(supplied["waiting_pick"].is_null(), "{supplied}");
    let replayed: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("waiting-pick")).unwrap()).unwrap();
    assert_eq!(replayed, stored);
    assert!(!feeder.at("claims").exists());
    assert!(!feeder.at("spawns").exists());
    assert!(!feeder.at(STATE).join("starts.jsonl").exists());
}

/// Add a second ready member, with its own landed spec packet, to the related proposal.
fn add_second_member(feeder: &Feeder) {
    feeder.write("plan.yaml", "items: [{id: AAA-2, title: Fixture, evidence_after_deploy: fixture, files: [src/two.rs], checks: [{test: 'cargo target fixture::sample', entry: src/two.rs, result: Sample, command: sample}]}]");
    for suffix in ["md", "card.yaml"] {
        let _ = fs::remove_file(feeder.at(&format!("docs/specs/AAA-2.{suffix}")));
    }
    response(
        feeder
            .command()
            .args(["spec", "start", "plangraph:AAA-2", ".", "plan.yaml"]),
    );
    land(feeder);
    let member = json!({"key":"plangraph:AAA-2","project":"plangraph","state":"open","priority":10,
        "epoch":10,"updated_at":REVISION,"wish":"WISH-TRIAL-WRITER"});
    for file in ["ready.json", "snapshot.json"] {
        let mut inventory: Value =
            serde_json::from_slice(&fs::read(feeder.at(file)).unwrap()).unwrap();
        inventory["items"]
            .as_array_mut()
            .unwrap()
            .push(member.clone());
        feeder.write(file, inventory.to_string());
    }
    feeder.write(
        "show-plangraph%3AAAA-2",
        r#"{"key":"plangraph:AAA-2","risk_tags":[]}"#,
    );
}

/// A related proposal is sealed whole: every member is pinned and the card names them all.
#[test]
fn a_related_proposal_is_sealed_with_its_whole_roster() {
    let feeder = trial_feeder();
    add_second_member(&feeder);
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["decision"], "would_spawn", "{tick}");
    let keys = json!(["plangraph:AAA-1", "plangraph:AAA-2"]);
    assert_eq!(tick["would_start"][0]["item_keys"], keys, "{tick}");
    assert_eq!(tick["waiting_pick"]["items"], keys, "{tick}");
    let stored: Value =
        serde_json::from_slice(&fs::read(feeder.at(STATE).join("waiting-pick")).unwrap()).unwrap();
    let pick = &stored["pick"];
    assert_eq!(
        pick["items"],
        json!([{"key":"plangraph:AAA-1","epoch":10,"revision":REVISION},
               {"key":"plangraph:AAA-2","epoch":10,"revision":REVISION}])
    );
    let card = &pick["card"];
    assert_eq!(card["item_keys"], keys);
    assert_eq!(card["files"], json!(["src/one.rs", "src/two.rs"]));
    assert_eq!(card["batch_reason"], "no-related-ready-item");
}

/// One member that cannot be pinned holds the whole proposal; no smaller pick is made of it.
#[test]
fn a_roster_with_an_unpinnable_member_is_held_whole() {
    let feeder = trial_feeder();
    add_second_member(&feeder);
    let mut snapshot: Value =
        serde_json::from_slice(&fs::read(feeder.at("snapshot.json")).unwrap()).unwrap();
    for row in snapshot["items"].as_array_mut().unwrap() {
        if row["key"] == "plangraph:AAA-2" {
            row["epoch"] = json!(11);
        }
    }
    feeder.write("snapshot.json", snapshot.to_string());
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["trial_reason"], "item_changed", "{tick}");
    assert!(tick["waiting_pick"].is_null(), "{tick}");
}

/// Readback refuses to show a valid-looking selection with a changed sealed field.
#[test]
fn readback_refuses_a_modified_pick() {
    let feeder = trial_feeder();
    let tick = response(&mut trial(&feeder));
    assert!(tick["waiting_pick"]["id"].is_string(), "{tick}");
    let store = feeder.at(STATE).join("waiting-pick");
    let mut saved: Value = serde_json::from_slice(&fs::read(&store).unwrap()).unwrap();
    saved["pick"]["items"][0]["epoch"] = json!(11);
    fs::write(store, saved.to_string()).unwrap();
    let output = feeder
        .feed_command()
        .arg("--readback")
        .args(FIXED_FACTS)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    let row: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(row["pick_state_error"], "pick_digest_changed", "{row}");
    assert!(row["waiting_pick"].is_null(), "{row}");
}

/// Report real read failures from the timer to the shadow consumer.
#[test]
fn torn_or_unreadable_pick_preserves_the_ordinary_decision() {
    for torn in [true, false] {
        let feeder = trial_feeder();
        let store = feeder.at(STATE).join("waiting-pick");
        if torn {
            fs::write(&store, b"{").unwrap();
        } else {
            fs::create_dir(&store).unwrap();
        }
        let tick = response(&mut trial(&feeder));
        assert_eq!(tick["decision"], "would_spawn", "{tick}");
        assert_ne!(tick["error"], true, "{tick}");
        assert_eq!(tick["pick_state_error"], "pick_store_invalid", "{tick}");
        let samples: Value =
            serde_json::from_slice(&fs::read(feeder.at(STATE).join("shadow.json")).unwrap())
                .unwrap();
        assert_eq!(samples[0]["outcome"], "proposed", "{samples}");
        assert_eq!(samples[0]["reason_code"], "eligible", "{samples}");
        assert_eq!(samples[0]["pick_state_error"], "pick_store_invalid");
        assert_eq!(
            samples[0]["batches"],
            json!([["plangraph:AAA-1"]]),
            "{samples}"
        );
        assert_eq!(samples[0]["error"], false, "{samples}");
    }
}

/// Newer same-second definitions, registry misses and card risks each withdraw a waiting pick.
#[test]
fn trial_withdraws_pick_when_keeper_evidence_changes() {
    for (file, pointer, replacement, reason) in [
        (
            "snapshot.json",
            "/items/0",
            json!({"description":"Edited within the same second."}),
            "item_changed",
        ),
        (
            "snapshot.json",
            "/items/0",
            json!({"wish":"WISH-TYPO"}),
            "pick_wish_missing",
        ),
        (
            "show-plangraph%3AAAA-1",
            "",
            json!({"risk_tags":["secrets"]}),
            "touches_secrets",
        ),
    ] {
        let feeder = trial_feeder();
        let first = response(&mut trial(&feeder));
        assert!(first["waiting_pick"]["id"].is_string(), "{first}");
        let mut revised: Value =
            serde_json::from_slice(&fs::read(feeder.at(file)).unwrap()).unwrap();
        let target = revised
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap();
        target.extend(replacement.as_object().unwrap().clone());
        feeder.write(file, revised.to_string());
        for row in [
            response(&mut trial(&feeder)),
            response(feeder.feed_command().arg("--readback").args(FIXED_FACTS)),
        ] {
            assert!(row["waiting_pick"].is_null(), "{row}");
            assert_eq!(row["trial_reason"], reason, "{row}");
        }
    }
}

/// Require the full landed packet and a native batch repository.
#[test]
fn trial_refuses_an_incomplete_packet_or_unusable_repository() {
    let feeder = trial_feeder();
    for origin in ["/fixture/repo", "https://example.invalid/demo/sub/project"] {
        git(&feeder, &["remote", "set-url", "origin", origin]);
        let tick = response(&mut trial(&feeder));
        assert_eq!(tick["trial_reason"], "pick_repository_ineligible", "{tick}");
    }
    git(&feeder, &["remote", "set-url", "origin", ORIGIN]);
    fs::remove_file(feeder.at("docs/specs/AAA-1.tree.tsv")).unwrap();
    land(&feeder);
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["trial_reason"], "spec_not_on_main", "{tick}");
    assert_eq!(tick["decision"], "would_spawn", "{tick}");
}

/// An absent trial setting leaves the ordinary timer and readback untouched.
#[test]
fn no_setting_ignores_the_pick_store() {
    let feeder = trial_feeder();
    fs::remove_file(feeder.at(LIVE)).unwrap();
    let store = feeder.at(STATE).join("waiting-pick");
    fs::write(&store, b"{").unwrap();
    let tick = response(&mut trial(&feeder));
    let read = response(feeder.feed_command().arg("--readback").args(FIXED_FACTS));
    for row in [tick, read] {
        assert_eq!(row["decision"], "would_spawn", "{row}");
        for field in ["waiting_pick", "pick_state_error", "trial_reason"] {
            assert!(row.get(field).is_none(), "{row}");
        }
    }
    assert_eq!(fs::read(store).unwrap(), b"{");
}

/// An unlanded spec edit holds the trial while the ordinary planner remains available.
#[test]
fn trial_refuses_an_unlanded_spec() {
    let feeder = trial_feeder();
    feeder.write("docs/specs/AAA-1.md", "# AAA-1\n\nUnlanded edit.\n");
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["trial_reason"], "spec_not_on_main", "{tick}");
    assert_eq!(tick["decision"], "would_spawn", "{tick}");
    assert!(tick["waiting_pick"].is_null(), "{tick}");
}

/// The stop file holds the trial even though the ordinary dry planner ignores it.
#[test]
fn stop_file_holds_trial_publication() {
    let feeder = trial_feeder();
    feeder.write(feeder_safety_support::MARKER, "");
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["trial_reason"], "kill_switch", "{tick}");
    assert_eq!(tick["decision"], "would_spawn", "{tick}");
    assert!(tick["waiting_pick"].is_null(), "{tick}");
}

/// Refuse every credential-bearing configured address and each missing provider.
#[test]
fn trial_refuses_incomplete_or_credential_bearing_configuration() {
    for (key, address) in [
        (
            "remote.origin.url",
            "https://sample@example.invalid/demo/project",
        ),
        (
            "remote.origin.pushurl",
            "https://sample@example.invalid/demo/project",
        ),
        (
            "remote.origin.pushurl",
            "sample@example.invalid:demo/project",
        ),
        // The parsed username catches what the authority text does not show.
        (
            "remote.origin.url",
            "https:////sample@example.invalid/demo/project",
        ),
        (
            "remote.origin.pushurl",
            "https:////sample@example.invalid/demo/project",
        ),
        (
            "remote.origin.url",
            "https://example.invalid/demo/project?token=sample",
        ),
        (
            "remote.origin.url",
            "https://example.invalid/demo/project#sample",
        ),
    ] {
        let feeder = trial_feeder();
        if key.ends_with("pushurl") {
            git(&feeder, &["config", "--add", key, ORIGIN]);
        }
        git(&feeder, &["config", "--add", key, address]);
        let tick = response(&mut trial(&feeder));
        assert_eq!(tick["trial_reason"], "touches_secrets", "{tick}");
        assert!(!tick.to_string().contains(address), "{tick}");
        assert!(tick["waiting_pick"].is_null(), "{tick}");
    }
    for provider in [
        "PLANGRAPH_BATCH_CI_CLASS_COMMAND",
        "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND",
    ] {
        let feeder = trial_feeder();
        let tick = response(trial(&feeder).env_remove(provider));
        assert_eq!(
            tick["trial_reason"], "pick_batch_provider_unavailable",
            "{tick}"
        );
        assert!(tick["waiting_pick"].is_null(), "{tick}");
    }
}

/// Each of the two provider commands must be present, absolute, unredacted and executable.
#[test]
fn trial_selection_requires_runnable_providers() {
    let hex = "ab".repeat(20);
    for provider in [
        "PLANGRAPH_BATCH_CI_CLASS_COMMAND",
        "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND",
    ] {
        for case in ["missing", "relative", "redacted", "not executable"] {
            let feeder = trial_feeder();
            std::os::unix::fs::symlink("git", feeder.at(&format!("bin/{hex}"))).unwrap();
            feeder.write("bin/plain", "not a program");
            let mut command = trial(&feeder);
            match case {
                "missing" => command.env_remove(provider),
                "relative" => command.env(provider, "bin/ci-provider"),
                "redacted" => command.env(provider, feeder.at(&format!("bin/{hex}"))),
                _ => command.env(provider, feeder.at("bin/plain")),
            };
            let tick = response(&mut command);
            assert_eq!(
                tick["trial_reason"], "pick_batch_provider_unavailable",
                "{provider} {case}: {tick}"
            );
            assert!(tick["waiting_pick"].is_null(), "{provider} {case}: {tick}");
        }
    }
}
