use super::*;
use pg_worker_core::git_test_support;

const LIVE: &str = ".config/plangraph/feeder-live.toml";
const REVISION: &str = "2026-01-01T00:00:00Z";
const ORIGIN: &str = "https://example.invalid/demo/project";

/// Configure a trial with the same landed spec, ready list and provider inputs as the timer.
fn trial_feeder() -> Feeder {
    let feeder = Feeder::new(HOST);
    git(&feeder, &["remote", "add", "origin", ORIGIN]);
    git(&feeder, &["add", "--", "rules.md"]);
    git(&feeder, &["commit", "-qm", "fixture house rules"]);
    git(&feeder, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let row = json!({"key":"plangraph:AAA-1", "state":"open", "priority":20, "epoch":10,
        "updated_at":REVISION, "wish":"WISH-TRIAL-WRITER"});
    let inventory = json!({"items":[row]}).to_string();
    feeder.write("ready.json", &inventory);
    feeder.write("snapshot.json", &inventory);
    feeder.write(
        LIVE,
        "live = false\nstarts_per_hour = 1\nwriters = 1\nprojects = []\n",
    );
    for name in ["ci-provider", "landing-provider"] {
        std::os::unix::fs::symlink("git", feeder.at(&format!("bin/{name}"))).unwrap();
    }
    feeder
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
        .args(FIXED_FACTS)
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

/// The trial records the complete selection, and readback has no launch side effects.
#[test]
fn trial_stores_and_shows_the_pinned_pick() {
    let feeder = trial_feeder();
    let mut inventory: Value =
        serde_json::from_slice(&fs::read(feeder.at("ready.json")).unwrap()).unwrap();
    let mut related = inventory["items"][0].clone();
    related["key"] = json!("plangraph:AAA-2");
    related["priority"] = json!(10);
    inventory["items"].as_array_mut().unwrap().push(related);
    for file in ["ready.json", "snapshot.json"] {
        feeder.write(file, inventory.to_string());
    }
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["decision"], "would_spawn", "{tick}");
    assert_eq!(
        tick["would_start"][0]["item_keys"],
        json!(["plangraph:AAA-1", "plangraph:AAA-2"])
    );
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
    assert!(!feeder.at("claims").exists());
    assert!(!feeder.at("spawns").exists());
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
        assert_eq!(samples[0]["outcome"], "unavailable", "{samples}");
        assert_eq!(samples[0]["reason_code"], "pick_state_error", "{samples}");
        assert_eq!(
            samples[0]["batches"],
            json!([["plangraph:AAA-1"]]),
            "{samples}"
        );
        assert_eq!(samples[0]["error"], false, "{samples}");
    }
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
    assert!(!feeder.at(STATE).join("waiting-pick").exists());
}

/// The stop file holds the trial even though the ordinary dry planner ignores it.
#[test]
fn stop_file_holds_trial_publication() {
    let feeder = trial_feeder();
    feeder.write(feeder_safety_support::MARKER, "");
    let tick = response(&mut trial(&feeder));
    assert_eq!(tick["trial_reason"], "kill_switch", "{tick}");
    assert_eq!(tick["decision"], "would_spawn", "{tick}");
    assert!(!feeder.at(STATE).join("waiting-pick").exists());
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
    ] {
        let feeder = trial_feeder();
        if key.ends_with("pushurl") {
            git(&feeder, &["config", "--add", key, ORIGIN]);
        }
        git(&feeder, &["config", "--add", key, address]);
        let tick = response(&mut trial(&feeder));
        assert_eq!(tick["trial_reason"], "touches_secrets", "{tick}");
        assert!(!tick.to_string().contains(address), "{tick}");
        assert!(!feeder.at(STATE).join("waiting-pick").exists());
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
        assert!(!feeder.at(STATE).join("waiting-pick").exists());
    }
}
