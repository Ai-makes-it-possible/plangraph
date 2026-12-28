use super::*;
use feeder_safety_support::checkout::{land_files, land_specs};

const REVISION: &str = "2026-01-01T00:00:00Z";
const WISH: &str = "WISH-TRIAL-WRITER";

/// Set up the checkout policy, house rules, and inventory for a trial pick.
fn trial_feeder() -> Feeder {
    let feeder = Feeder::new(HOST).with_spawner_login("claim-token");
    let repo = feeder.at("");
    let remote = pg_worker_core::git_test_support::command(&repo)
        .args([
            "remote",
            "add",
            "origin",
            "https://example.invalid/demo/project",
        ])
        .status()
        .unwrap();
    assert!(remote.success());
    fs::create_dir_all(feeder.at("deploy/feeder")).unwrap();
    feeder.write(
        "deploy/feeder/policy.toml",
        fs::read(feeder.at("policy.toml")).unwrap(),
    );
    feeder.write(
        "deploy/feeder/house-rules.md",
        fs::read(feeder.at("rules.md")).unwrap(),
    );
    land_files(&repo, &["deploy/feeder/house-rules.md"]);
    inventory(&feeder, item());
    feeder.write(
        ".config/plangraph/feeder-live.toml",
        "live = false\nstarts_per_hour = 1\nwriters = 1\nprojects = [\"plangraph\"]\n",
    );
    feeder
}

fn item() -> Value {
    json!({"key":"plangraph:AAA-1", "state":"open", "priority":20,"epoch":10,
           "updated_at":REVISION, "note":format!("wish: \"{WISH}\"")})
}

fn inventory(feeder: &Feeder, row: Value) {
    let inventory = json!({"items":[row]}).to_string();
    feeder.write("ready.json", &inventory);
    feeder.write("snapshot.json", inventory);
}

fn trial(feeder: &Feeder) -> Value {
    let output = feeder
        .command()
        .args([
            "feed",
            "--once",
            "--live-facts",
            "--dry-run",
            "--record-shadow",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

fn pending(feeder: &Feeder) -> String {
    let row = trial(feeder);
    row["waiting_pick"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{row}"))
        .into()
}

/// Configure the public command with the named pick and fixture providers.
fn start_pick_command(feeder: &Feeder, id: &str) -> Command {
    let mut command = feeder.command();
    command
        .args(["feed", "--once", "--start-pick", id])
        .env(
            "PLANGRAPH_BATCH_CI_CLASS_COMMAND",
            feeder.at("bin/ci-provider"),
        )
        .env(
            "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND",
            feeder.at("bin/train-provider"),
        );
    command
}

fn start_pick(feeder: &Feeder, id: &str) -> (i32, Value) {
    let output = start_pick_command(feeder, id).output().unwrap();
    let row = serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    (output.status.code().unwrap(), row)
}

fn refuses_pick(feeder: &Feeder, id: &str, reason: &str) {
    let (code, row) = start_pick(feeder, id);
    assert_eq!(code, 2, "{row}");
    assert_eq!(row["reason"], reason, "{row}");
    assert!(!feeder.at("spawns").exists(), "{row}");
    assert!(!feeder.at("claims").exists(), "{row}");
}

/// A stored authorization still yields to a later placement decision for another host.
#[test]
fn named_pick_respects_the_current_shared_placement_winner() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let peer = "fixture-peer";
    let registry_host = |id| {
        json!({
            "id":id,"class":"worker","roles":["implement"],"aliases":[],"transport":"local","os":"linux",
            "state_dir":feeder.at(".local/state/plangraph"),
            "caps":{"max_runs":1,"max_writers":1,"max_seats":0,"max_sessions":1,"mem_floor_mb":1024},
            "warmup":{"warmup_s":1,"ramp_mb":{}},"session_mb":1,"repos":{}
        })
    };
    feeder.write(
        ".config/plangraph/hosts.json",
        json!({"version":1,"self":HOST,"hosts":[registry_host(HOST),registry_host(peer)]})
            .to_string(),
    );
    fs::create_dir_all(feeder.at(".local/state/plangraph/placement-shadow")).unwrap();
    let now = chrono::Utc::now().timestamp();
    feeder.write(
        ".local/state/plangraph/placement-shadow/implement.json",
        json!({"now":now,"class":"writer","demand":{"mem_mb":4096,"cores":1.0},"hosts":[{
            "host":peer,"ts":now,"reachable":true,"placement_open":true,
            "mem_total_mb":65536,"mem_available_mb":64000,"mem_floor_mb":1024,
            "cpus":8,"load1":0,"psi_cpu_avg10":0,"psi_mem_avg10":0,"swap_in_pages_per_s":0,
            "work_free_bytes":200_u64<<30,"cargo_free_bytes":190_u64<<30,"cargo_slots_free":1,
            "capabilities":{"checked_at":now,"sandbox_ok":true,"tools_ok":true,
                "tokens_ok":true,"trust_ok":true,"keeper_ok":true,"run_root_ok":true}
        }]})
        .to_string(),
    );
    let build = feeder.at("build-mount");
    fs::create_dir_all(build.join("plangraph/cargo-target")).unwrap();
    let ordinary = feeder
        .command()
        .args(["feed", "--once", "--dry-run", "--live-facts"])
        .env("PG_TEST_BUILD_MOUNT", &build)
        .env("PLANGRAPH_BUILD_MOUNTS", &build)
        .output()
        .unwrap();
    let row: Value = serde_json::from_slice(&ordinary.stdout).unwrap();
    assert_eq!(row["placement"]["winner"], peer, "{row}");
    assert_eq!(row["reason"], "another_host_ranked_first", "{row}");
    let named = start_pick_command(&feeder, &id)
        .env("PG_TEST_BUILD_MOUNT", &build)
        .env("PLANGRAPH_BUILD_MOUNTS", &build)
        .output()
        .unwrap();
    let row: Value = serde_json::from_slice(&named.stdout).unwrap();
    assert_eq!(named.status.code(), Some(2), "{row}");
    assert_eq!(row["reason"], "another_host_ranked_first", "{row}");
    assert!(!feeder.at("spawns").exists(), "{row}");
}

/// A named start requires the existing start bookings to be readable.
#[test]
fn named_pick_refuses_an_unreadable_start_journal() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let journal = format!("{STATE}/starts.jsonl");
    feeder.write(&journal, "damaged journal row\n");
    refuses_pick(&feeder, &id, "start_record_unreadable");
    assert_eq!(
        fs::read_to_string(feeder.at(&journal)).unwrap(),
        "damaged journal row\n"
    );
}

#[test]
fn a_pick_missing_from_this_computer_is_refused() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    fs::remove_file(feeder.at(&pick_path(&id))).unwrap();
    refuses_pick(&feeder, &id, "This pick is not stored on this computer.");
}

/// Fresh named admission requires an explicit, readable off setting.
#[test]
fn named_pick_refuses_any_setting_other_than_explicitly_off() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let setting = ".config/plangraph/feeder-live.toml";
    for (contents, reason) in [
        ("live = [", "setting_invalid"),
        (
            "live = true\nstarts_per_hour = 1\nwriters = 1\nprojects = []",
            "no_decision",
        ),
        (
            "live = true\ndecision = 'D-1'\nstarts_per_hour = 1\nwriters = 1\nprojects = []",
            "setting_live",
        ),
    ] {
        feeder.write(setting, contents);
        refuses_pick(&feeder, &id, reason);
    }
    fs::remove_file(feeder.at(setting)).unwrap();
    refuses_pick(&feeder, &id, "no_setting");
    fs::create_dir(feeder.at(setting)).unwrap();
    refuses_pick(&feeder, &id, "setting_unreadable");
}

/// Trial authorization still needs enough attempt history to judge the failure pause.
#[test]
fn named_pick_refuses_partial_attempt_history() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    feeder.write(
        "whoami.json",
        r#"{"name":"fixture","role":"worker","projects":["plangraph"]}"#,
    );
    let (code, row) = start_pick(&feeder, &id);
    assert_eq!(code, 2, "{row}");
    assert!(
        row["reason"]
            .as_str()
            .unwrap()
            .starts_with("attempt_history_unknown:"),
        "{row}"
    );
    assert!(!feeder.at("spawns").exists());
}

fn pick_path(id: &str) -> String {
    format!("{STATE}/runs/{id}/chain/pick.json")
}

#[test]
fn a_second_tick_keeps_the_waiting_pick() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    assert_eq!(pending(&feeder), id);
    assert_eq!(
        fs::read_dir(feeder.at(STATE).join("runs")).unwrap().count(),
        1
    );
    assert!(!feeder.at("spawns").exists());
    assert!(!feeder.at("claims").exists());
}

/// Move the remote ref during publication, after the candidate has been checked.
#[test]
fn a_pick_keeps_the_commit_checked_before_publication() {
    let feeder = trial_feeder();
    let repo = feeder.at("");
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let checked = git(&["rev-parse", "refs/remotes/origin/main"]);
    let spec = "docs/specs/AAA-1.md";
    let original = fs::read(feeder.at(spec)).unwrap();
    feeder.write(spec, "# Fixture\n\n## Open questions\n\nWho approves?\n");
    land_specs(&repo);
    let next = git(&["rev-parse", "refs/remotes/origin/main"]);
    feeder.write(spec, original);
    feeder.write("deploy/feeder/house-rules.md", "unlanded fixture rules");
    git(&["update-ref", "refs/remotes/origin/main", &checked]);
    fs::rename(feeder.at("bin/git"), feeder.at("bin/real-git")).unwrap();
    feeder.script(
        "git",
        &format!(
            r#"
case "$*" in
    *'remote get-url'*) "$HOME/bin/real-git" update-ref refs/remotes/origin/main {next} ;;
esac
exec "$HOME/bin/real-git" "$@"
"#
        ),
    );
    let id = pending(&feeder);
    let input: Value = serde_json::from_slice(
        &fs::read(feeder.at(&format!("{STATE}/runs/{id}/pick-input.json"))).unwrap(),
    )
    .unwrap();
    assert_eq!(git(&["rev-parse", "refs/remotes/origin/main"]), next);
    assert_eq!(input["card"]["base_ref"], "refs/heads/main");
    assert_eq!(input["card"]["batch_steps"]["base"], checked);
    let brief = input["brief"].as_str().unwrap();
    assert!(brief.contains("fixture rules"), "{brief}");
    assert!(!brief.contains("unlanded fixture rules"), "{brief}");
}

/// The shipped timer can record two disjoint batches while selecting one trial item.
#[test]
fn the_timer_keeps_two_shadow_batches_and_one_pick() {
    let feeder = trial_feeder();
    let policy = fs::read_to_string(feeder.at("deploy/feeder/policy.toml")).unwrap();
    feeder.write(
        "deploy/feeder/policy.toml",
        policy.replace("fixture-writer = 1", "fixture-writer = 2"),
    );
    let at = chrono::Utc::now().to_rfc3339();
    feeder.write(
        "attempts.json",
        json!([{"role":"implement","host":HOST,"started_at":at,
        "ended_at":at,"exit_class":"ok","tokens_in":1,"tokens_out":1}])
        .to_string(),
    );
    let mut other = item();
    other["key"] = json!("plangraph:BBB-1");
    other["priority"] = json!(10);
    let packet = json!({"items":[item(),other]}).to_string();
    feeder.write("ready.json", &packet);
    feeder.write("snapshot.json", packet);
    let row = trial(&feeder);
    assert_eq!(row["would_start"].as_array().unwrap().len(), 2, "{row}");
    assert_eq!(
        row["waiting_pick"]["items"],
        json!(["plangraph:AAA-1"]),
        "{row}"
    );
    let shadow: Value =
        serde_json::from_slice(&fs::read(feeder.at(&format!("{STATE}/shadow.json"))).unwrap())
            .unwrap();
    assert_eq!(
        shadow[0]["batches"].as_array().unwrap().len(),
        2,
        "{shadow}"
    );
}

/// A selected alternate writer supersedes that item's waiting native pick in the same tick.
#[test]
fn a_route_to_another_writer_kind_supersedes_the_waiting_pick() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let policy_path = "deploy/feeder/policy.toml";
    let policy = fs::read_to_string(feeder.at(policy_path)).unwrap();
    feeder.write(
        policy_path,
        format!(
            "{policy}\n[[writer_models]]\nmodel = 'fixture-alternate'\nquota_provider = 'codex'\nremaining_floor_percent = 10.0\n"
        ),
    );
    fs::rename(feeder.at("bin/python3"), feeder.at("bin/base-python3")).unwrap();
    feeder.script(
        "python3",
        r#"
case "$*" in
    *'cli route'*'--role implement'*) printf '{"legs":[{"model":"fixture-alternate","id":"alternate-leg","family":"alternate","harness":"fixture"}]}' ;;
    *'cli route'*'--role review'*) printf '{"legs":[{"family":"independent"}]}' ;;
    *) exec "$HOME/bin/base-python3" "$@" ;;
esac
"#,
    );

    let row = trial(&feeder);
    assert_eq!(
        row["writer_selection"]["chosen_model"], "fixture-alternate",
        "{row}"
    );
    assert!(row["waiting_pick"].is_null(), "{row}");
    let saved: Value =
        serde_json::from_slice(&fs::read(feeder.at(&pick_path(&id))).unwrap()).unwrap();
    assert_eq!(saved["state"], "expired");
    assert_eq!(saved["reason"], "pick_digest_changed");
    refuses_pick(&feeder, &id, "pick_digest_changed");
}

/// Trial routing can skip a candidate's refusal within the configured bound.
#[test]
fn trial_routes_the_next_item_after_an_item_route_refusal() {
    let feeder = trial_feeder();
    let mut second = item();
    second["key"] = json!("plangraph:AAA-2");
    second["priority"] = json!(10);
    let roster = json!({"items":[item(),second]}).to_string();
    for file in ["ready.json", "snapshot.json"] {
        feeder.write(file, &roster);
    }
    let policy_path = "deploy/feeder/policy.toml";
    let original = fs::read_to_string(feeder.at(policy_path)).unwrap();
    let policy = format!("{original}\n[[writer_models]]\nmodel = 'gpt-6.2-sol'\nquota_provider = 'codex'\nremaining_floor_percent = 10.0\n");
    fs::rename(feeder.at("bin/python3"), feeder.at("bin/base-python3")).unwrap();
    feeder.script("python3", r#"
case "$*" in
    *'cli route'*'AAA-1'*'--role review'*) printf '{"legs":[]}' ;;
    *'cli route'*'AAA-2'*'--role review'*) printf 'routed\n' >> "$HOME/second-route"; printf '{"legs":[{"family":"independent"}]}' ;;
    *) exec "$HOME/bin/base-python3" "$@" ;;
esac
"#);
    feeder.write(policy_path, format!("batch_max_items = 1\n{policy}"));
    assert!(trial(&feeder)["waiting_pick"].is_null());
    assert!(!feeder.at("second-route").exists());

    feeder.write(policy_path, original);
    let id = pending(&feeder);
    feeder.write(policy_path, format!("batch_max_items = 1\n{policy}"));
    feeder.write(".config/plangraph/feeder.off", "");
    assert_eq!(pending(&feeder), id);
    fs::remove_file(feeder.at(".config/plangraph/feeder.off")).unwrap();

    feeder.write(policy_path, format!("batch_max_items = 2\n{policy}"));
    let row = trial(&feeder);
    assert_eq!(
        row["waiting_pick"]["items"],
        json!(["plangraph:AAA-2"]),
        "{row}"
    );
    let saved: Value =
        serde_json::from_slice(&fs::read(feeder.at(&pick_path(&id))).unwrap()).unwrap();
    assert_eq!(saved["state"], "refused");
    assert_eq!(saved["reason"], "no_independent_reviewer");
    refuses_pick(&feeder, &id, "no_independent_reviewer");
    assert!(
        row["skipped"].as_array().unwrap().iter().any(|skip| {
            skip["item_key"] == "plangraph:AAA-1" && skip["reason"] == "no_independent_reviewer"
        }),
        "{row}"
    );
}

/// The bounded trial never reads the rest of a long roster or hides the ordinary decision.
#[test]
fn trial_budget_keeps_the_ordinary_shadow_decision() {
    let feeder = trial_feeder();
    let mut items = vec![item()];
    for number in 2..=40 {
        let mut row = item();
        let stem = format!("AAA-{number}");
        row["key"] = json!(format!("plangraph:{stem}"));
        row["priority"] = json!(10);
        feeder.write(&format!("docs/specs/{stem}.md"), "# Fixture\n");
        feeder.write(
            &format!("docs/specs/{stem}.card.yaml"),
            json!({"cards":{stem:{"write_set":["src/other.rs"]}}}).to_string(),
        );
        items.push(row);
    }
    land_specs(&feeder.at(""));
    let roster = json!({"items":items}).to_string();
    for file in ["ready.json", "snapshot.json"] {
        feeder.write(file, &roster);
    }
    let policy_path = "deploy/feeder/policy.toml";
    let policy = fs::read_to_string(feeder.at(policy_path)).unwrap();
    feeder.write(policy_path, format!("batch_max_items = 5\n{policy}\n[[writer_models]]\nmodel = 'gpt-6.2-sol'\nquota_provider = 'codex'\nremaining_floor_percent = 10.0\n"));
    fs::rename(feeder.at("bin/git"), feeder.at("bin/real-git")).unwrap();
    feeder.script(
        "git",
        r#"
printf '%s\n' "$*" >> "$HOME/git-calls"
exec "$HOME/bin/real-git" "$@"
"#,
    );
    fs::rename(feeder.at("bin/python3"), feeder.at("bin/base-python3")).unwrap();
    feeder.script(
        "python3",
        r#"
case "$*" in
    *'cli route'*'src/other.rs'*) printf '{"legs":[{"family":"independent"}]}' ;;
    *'cli route'*) printf 'started\n' > "$HOME/trial-route"; exec /bin/sleep 8 ;;
    *) exec "$HOME/bin/base-python3" "$@" ;;
esac
"#,
    );

    let (ordinary, _) = dry(feeder.command().args(["feed", "--once"]), &["--live-facts"]);
    let call_count = || {
        fs::read_to_string(feeder.at("git-calls"))
            .unwrap_or_default()
            .lines()
            .count()
    };
    let ordinary_calls = call_count();
    assert!(
        ordinary["would_start"][0]["item_keys"].is_array(),
        "{ordinary}"
    );
    assert!(ordinary_calls > 0);
    let row = trial(&feeder);
    assert_eq!(
        row["would_start"][0]["item_keys"], ordinary["would_start"][0]["item_keys"],
        "{row}"
    );
    assert_eq!(row["trial_reason"], "trial_budget", "{row}");
    assert!(row["waiting_pick"].is_null(), "{row}");
    assert!(feeder.at("trial-route").is_file());
    assert!(call_count() <= 2 * ordinary_calls + 4);
    let shadow: Value =
        serde_json::from_slice(&fs::read(feeder.at(&format!("{STATE}/shadow.json"))).unwrap())
            .unwrap();
    assert_eq!(
        shadow[0]["batches"][0],
        ordinary["would_start"][0]["item_keys"]
    );
}

/// The trial skips an alternate writer and still respects the candidate limit.
#[test]
fn trial_routes_the_next_item_after_selecting_an_alternate_writer() {
    let feeder = trial_feeder();
    let mut second = item();
    second["key"] = json!("plangraph:AAA-2");
    second["priority"] = json!(10);
    let roster = json!({"items":[item(),second]}).to_string();
    for file in ["ready.json", "snapshot.json"] {
        feeder.write(file, &roster);
    }
    let policy_path = "deploy/feeder/policy.toml";
    let policy = fs::read_to_string(feeder.at(policy_path)).unwrap();
    let policy = format!(
        "{policy}\n[[writer_models]]\nmodel = 'fixture-alternate'\nquota_provider = 'codex'\nremaining_floor_percent = 10.0\n\
        [[writer_models]]\nmodel = 'gpt-6.2-sol'\nquota_provider = 'codex'\nremaining_floor_percent = 10.0\n"
    );
    fs::rename(feeder.at("bin/python3"), feeder.at("bin/base-python3")).unwrap();
    feeder.script(
        "python3",
        r#"
case "$*" in
    *'cli route'*'AAA-1'*'--role implement'*) printf '{"legs":[{"model":"fixture-alternate","id":"alternate-leg","family":"alternate","harness":"fixture"}]}' ;;
    *'cli route'*'AAA-2'*'--role implement'*) printf 'routed\n' >> "$HOME/second-route"; printf '{"legs":[]}' ;;
    *'cli route'*'--role review'*) printf '{"legs":[{"family":"independent"}]}' ;;
    *) exec "$HOME/bin/base-python3" "$@" ;;
esac
"#,
    );
    feeder.write(policy_path, format!("batch_max_items = 1\n{policy}"));
    let row = trial(&feeder);
    assert_eq!(row["writer_selection"]["chosen_model"], "fixture-alternate");
    assert!(row["waiting_pick"].is_null(), "{row}");
    assert!(!feeder.at("second-route").exists());

    feeder.write(policy_path, format!("batch_max_items = 2\n{policy}"));
    let row = trial(&feeder);
    assert_eq!(
        row["waiting_pick"]["items"],
        json!(["plangraph:AAA-2"]),
        "{row}"
    );
    assert!(feeder.at("second-route").exists());
    assert!(
        row["skipped"].as_array().unwrap().iter().any(|skip| {
            skip["item_key"] == "plangraph:AAA-1" && skip["reason"] == "trial_pick_ineligible"
        }),
        "{row}"
    );
}

/// A higher-priority item that cannot be picked leaves the one slot available.
#[test]
fn an_ineligible_item_leaves_the_only_pick_slot_available() {
    let feeder = trial_feeder();
    let mut first = item();
    first.as_object_mut().unwrap().remove("note");
    let mut second = item();
    second["key"] = json!("plangraph:AAA-2");
    second["priority"] = json!(10);
    let inventory = json!({"items":[first, second]}).to_string();
    feeder.write("ready.json", &inventory);
    feeder.write("snapshot.json", inventory);
    let policy = fs::read_to_string(feeder.at("deploy/feeder/policy.toml")).unwrap();
    feeder.write("deploy/feeder/policy.toml", format!("{policy}\n[[writer_models]]\nmodel = 'gpt-6.2-sol'\nquota_provider = 'codex'\nremaining_floor_percent = 10.0\n"));
    fs::rename(feeder.at("bin/python3"), feeder.at("bin/base-python3")).unwrap();
    feeder.script(
        "python3",
        r#"
case "$*" in
    *'cli route'*'--role review'*)
        for arg; do case "$arg" in '{'*) printf '%s\n' "$arg" >> "$HOME/routes" ;; esac; done
        printf '{"legs":[{"family":"independent"}]}' ;;
    *) exec "$HOME/bin/base-python3" "$@" ;;
esac
"#,
    );
    let row = trial(&feeder);
    assert_eq!(
        row["waiting_pick"]["items"],
        json!(["plangraph:AAA-2"]),
        "{row}"
    );
    assert_eq!(row["would_start"].as_array().unwrap().len(), 1, "{row}");
    let routes: Vec<Value> = fs::read_to_string(feeder.at("routes"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(routes.len(), 2, "{routes:?}");
    assert_eq!(routes[0]["files"], json!(["src/one.rs", "src/two.rs"]));
    assert_eq!(routes[1]["files"], json!(["src/two.rs"]));
    assert!(
        row["skipped"].as_array().unwrap().iter().any(|skip| {
            skip["item_key"] == "plangraph:AAA-1" && skip["reason"] == "pick_wish_missing"
        }),
        "{row}"
    );
}

#[test]
fn an_expired_pick_is_not_started() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let path = pick_path(&id);
    let mut row: Value = serde_json::from_slice(&fs::read(feeder.at(&path)).unwrap()).unwrap();
    row["created"] = json!("2026-01-01T00:00:00Z");
    row["expires"] = json!("2026-01-01T01:00:00Z");
    feeder.write(&path, row.to_string());
    refuses_pick(&feeder, &id, "pick_expired");
    assert_ne!(pending(&feeder), id);
}

#[test]
fn a_changed_item_refuses_the_start() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let mut row = item();
    row["title"] = json!("Fixture item changed.");
    inventory(&feeder, row);
    refuses_pick(&feeder, &id, "item_changed");
    assert_ne!(pending(&feeder), id);
}

/// An edit that restores the selected content still changes the Keeper revision.
#[test]
fn a_restored_item_at_a_new_revision_refuses_the_first_start() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let mut restored = item();
    restored["updated_at"] = json!("2026-01-02T00:00:00Z");
    inventory(&feeder, restored);
    refuses_pick(&feeder, &id, "item_changed");
    assert_ne!(pending(&feeder), id);
}

#[test]
fn a_claimed_item_refuses_the_start() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let mut row = item();
    row["state"] = json!("claimed");
    row["updated_at"] = json!("2026-01-02T00:00:00Z");
    inventory(&feeder, row);
    refuses_pick(&feeder, &id, "item_claimed");
    assert!(trial(&feeder)["waiting_pick"].is_null());
}

#[test]
fn explicit_pick_refusals_name_the_gate() {
    let feeder = trial_feeder();
    refuses_pick(
        &feeder,
        "run-unknown",
        "This pick is not stored on this computer.",
    );
    for (tag, reason) in [
        ("secret", "touches_secrets"),
        ("secrets", "touches_secrets"),
        ("credentials", "touches_secrets"),
        ("auth", "touches_access"),
        ("network", "touches_network"),
        ("permissions", "touches_permissions"),
        ("live-step", "waits_for_owner"),
    ] {
        let feeder = trial_feeder();
        let id = pending(&feeder);
        feeder.write(
            "docs/specs/AAA-1.card.yaml",
            json!({"cards":{"AAA-1":{"write_set":["src/one.rs"],"risk_tags":[tag]}}}).to_string(),
        );
        land_specs(&feeder.at(""));
        refuses_pick(&feeder, &id, reason);
    }
    let feeder = trial_feeder();
    let id = pending(&feeder);
    let mut row = item();
    row["operator"] = json!(1);
    inventory(&feeder, row);
    refuses_pick(&feeder, &id, "waits_for_owner");
}

#[test]
fn a_changed_brief_needs_a_new_pick() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    feeder.write("deploy/feeder/house-rules.md", "new instructions");
    refuses_pick(&feeder, &id, "pick_digest_changed");
}

#[test]
fn explicit_pick_still_checks_the_switch_quota_and_first_writer() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    feeder.write(".config/plangraph/feeder.off", "");
    refuses_pick(&feeder, &id, "kill_switch");
    fs::remove_file(feeder.at(".config/plangraph/feeder.off")).unwrap();

    feeder.write("quota-left", "1");
    refuses_pick(&feeder, &id, "provider_quota");
    fs::remove_file(feeder.at("quota-left")).unwrap();

    let policy_path = feeder.at("deploy/feeder/policy.toml");
    let policy = fs::read_to_string(&policy_path)
        .unwrap()
        .replace("fixture-writer = 1", "fixture-writer = 2");
    fs::write(policy_path, policy).unwrap();
    feeder.write(
        "runs.json",
        json!({"runs":[{"role":"implement","status":"running","run_id":"run-hand",
            "host":HOST,"writer_place_released":true}]})
        .to_string(),
    );
    refuses_pick(&feeder, &id, "canary_in_progress");
}

/// An indented Markdown question holds the pick at proposal and again at authorization.
#[test]
fn indented_open_questions_hold_a_trial_pick() {
    for indent in [" ", "  ", "   "] {
        let feeder = trial_feeder();
        let id = pending(&feeder);
        feeder.write(
            "docs/specs/AAA-1.md",
            format!(
                "# Fixture\n{indent}## Open questions\n\nWhich option does the owner choose?\n"
            ),
        );
        land_specs(&feeder.at(""));
        refuses_pick(&feeder, &id, "waits_for_owner");
        let row = trial(&feeder);
        assert!(row["waiting_pick"].is_null(), "{row}");
    }
}

/// A heading inside a `None` list item cannot hide an owner question.
#[test]
fn a_list_heading_does_not_close_open_questions() {
    let feeder = trial_feeder();
    let id = pending(&feeder);
    feeder.write(
        "docs/specs/AAA-1.md",
        "# Fixture\n\n## Open questions\n\n- None.\n\n  ## Rollout\n\n  Which option does the owner choose?\n",
    );
    land_specs(&feeder.at(""));
    refuses_pick(&feeder, &id, "waits_for_owner");
    let row = trial(&feeder);
    assert!(row["waiting_pick"].is_null(), "{row}");
}

/// Late Setext headings and headings concealed by raw blocks still hold a pick.
#[test]
fn concealed_question_headings_hold_the_pick() {
    for text in [
        "# Fixture\n\nIntro.\n\nOpen questions\n--------------\n\nWhich option?\n",
        "# Fixture\n\n<div>\n## Open questions\nWhich option?\n</div>\n",
        "# Fixture\n\n```markdown\n## Open questions\nWhich option?\n",
    ] {
        let feeder = trial_feeder();
        let id = pending(&feeder);
        feeder.write("docs/specs/AAA-1.md", text);
        land_specs(&feeder.at(""));
        refuses_pick(&feeder, &id, "waits_for_owner");
    }
    let feeder = trial_feeder();
    feeder.write(
        "docs/specs/AAA-1.md",
        "# Fixture\n\n```markdown\n## Open questions\nWhich option?\n```\n",
    );
    land_specs(&feeder.at(""));
    assert!(!pending(&feeder).is_empty());
}

/// A working-tree change to either half of the spec packet cannot authorize a pick.
#[test]
fn unlanded_spec_changes_refuse_a_pick() {
    for (path, text) in [
        ("docs/specs/AAA-1.md", "# Fixture\n\nNew work.\n"),
        (
            "docs/specs/AAA-1.card.yaml",
            "cards:\n  AAA-1:\n    write_set: [src/new.rs]\n",
        ),
    ] {
        let feeder = trial_feeder();
        let id = pending(&feeder);
        feeder.write(path, text);
        refuses_pick(&feeder, &id, "spec_not_on_main");
        let row = trial(&feeder);
        assert!(row["waiting_pick"].is_null(), "{row}");
    }
}

/// A landed card's estimate and generated map paths are valid pick inputs.
#[test]
fn a_real_landed_spec_with_an_estimate_and_map_paths_can_be_picked() {
    let feeder = trial_feeder();
    let card = include_str!("../../../../docs/specs/FEEDER-TICK-DEADLINE-ONE-CLOCK.card.yaml");
    assert!(card.contains("estimate_tokens") && card.contains("docs-map.d/"));
    feeder.write("docs/specs/FEEDER-TICK-DEADLINE-ONE-CLOCK.card.yaml", card);
    feeder.write(
        "docs/specs/FEEDER-TICK-DEADLINE-ONE-CLOCK.md",
        include_str!("../../../../docs/specs/FEEDER-TICK-DEADLINE-ONE-CLOCK.md"),
    );
    land_specs(&feeder.at(""));
    let mut row = item();
    row["key"] = json!("plangraph:FEEDER-TICK-DEADLINE-ONE-CLOCK");
    inventory(&feeder, row);
    assert!(!pending(&feeder).is_empty());
}

/// The trial keeps a one-item pick even when related work would fit a larger feeder batch.
#[test]
fn trial_pick_contains_one_item() {
    let feeder = trial_feeder();
    let mut second = item();
    second["key"] = json!("plangraph:AAA-2");
    second["priority"] = json!(10);
    for file in ["ready.json", "snapshot.json"] {
        feeder.write(file, json!({"items":[item(), second]}).to_string());
    }
    let row = trial(&feeder);
    assert_eq!(
        row["would_start"][0]["item_keys"],
        json!(["plangraph:AAA-1", "plangraph:AAA-2"]),
        "{row}"
    );
    assert_eq!(
        row["waiting_pick"]["items"],
        json!(["plangraph:AAA-1"]),
        "{row}"
    );
}

#[test]
fn a_trial_tick_stores_one_pick_with_its_wish() {
    let feeder = trial_feeder();
    let result = trial(&feeder);
    assert_eq!(result["decision"], "would_spawn", "{result}");
    assert_eq!(result["waiting_pick"]["wish"], WISH, "{result}");
    let readback = feeder
        .feed_command()
        .args(FIXED_FACTS)
        .arg("--readback")
        .output()
        .unwrap();
    assert!(readback.status.success(), "{readback:?}");
    let row: Value = serde_json::from_slice(&readback.stdout).unwrap();
    assert_eq!(row["waiting_pick"]["wish"], "WISH-TRIAL-WRITER", "{row}");
    assert_eq!(row["waiting_pick"]["items"], json!(["plangraph:AAA-1"]));
    assert!(row["waiting_pick"]["id"].is_string());
    assert!(!feeder.at("spawns").exists());
    assert!(!feeder.at("claims").exists());
}

#[path = "picks/admission.rs"]
mod admission;
