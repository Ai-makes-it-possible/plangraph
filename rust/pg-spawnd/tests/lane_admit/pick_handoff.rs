//! Exercise the feeder and the placed receiver with a dropped spawn response.
use super::*;
use crate::feeder_safety_support::Feeder;
use std::env;

const HOST: &str = "fixture-controller";
const OWNER: &str = "fixture-owner";
const KEY: &str = "plangraph:AAA-1";

/// Start the public feeder or the placed launcher as a fixture-owned child process.
#[test]
fn fixture_process() {
    if env::var_os("PICK_FIXTURE_ADMIT").is_some() {
        std::process::exit(plangraph_cli::feeder::admit_batch(
            &env::vars().collect(),
            &[],
        ));
    }
    if env::var_os("PICK_FIXTURE_RECEIVE").is_some() {
        let root = env::current_dir().unwrap();
        let state = root.join("owner");
        let card: Value = serde_json::from_slice(&fs::read("staged-card").unwrap()).unwrap();
        let prompt = fs::read_to_string("staged-brief").unwrap();
        let build = state.join("build");
        fs::create_dir(&build).unwrap();
        let tools = owner_path(&state);
        let launch = json!({"card":card,"prompt":prompt,"launch":{"places":1,
            "record":{"run_id":RUN,"run_kind":"native-codex","status":"running","role":"implement",
                "repo":card["repo"],"base_ref":card["base_ref"],"host":OWNER,"tool_path":tools.to_str()}}});
        check_pick_size(&root, &state, &launch);
        let response = lane_request_with(&state, launch, |cmd| {
            configure_owner(cmd, &state, KEY);
        })
        .unwrap();
        assert_eq!(response["registration"][1], true);
        if root.join("fail-supervisor").exists() {
            let mut row = response["registration"][0].clone();
            row["status"] = json!("failed");
            row["ended"] = json!(1);
            // A classified host fault can replace the generic error in the run row.
            row["reason"] = json!("fixture_launch_fault");
            lane_request_with(&state, json!({"launch":{"abort":row}}), |cmd| {
                configure_owner(cmd, &state, KEY);
            })
            .unwrap();
        } else {
            // The real supervisor publishes its PID before the fixture refuses its live claim check.
            let mut supervisor = Command::new(binary::spawnd());
            configure_owner(&mut supervisor, &state, KEY);
            let output = supervisor
                .env("PLANGRAPH_BUILD_MOUNTS", &build)
                .env("PG_TEST_BUILD_MOUNT", &build)
                .arg("native-writer")
                .arg(state.join("runs").join(RUN).join("native-request.json"))
                .output()
                .unwrap();
            let page = lifecycle::page(&state, 0).unwrap();
            assert!(
                page["rows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|row| { row["run_id"] == RUN && row["supervisor_started"] == true }),
                "{output:?}\n{page}"
            );
        }
        let page = lifecycle::page(&state, 0).unwrap();
        fs::write(
            "owner-pages.json",
            json!({"local":{"rows":[],"more":false},
            "hosts":{OWNER:page}})
            .to_string(),
        )
        .unwrap();
        return;
    }
    if let Ok(args) = env::var("PICK_FIXTURE_FEED") {
        let args: Vec<String> = serde_json::from_str(&args).unwrap();
        let home = env::var_os("HOME").unwrap();
        std::process::exit(plangraph_cli::feeder::run(
            Path::new(&home),
            &env::vars().collect(),
            &args,
        ));
    }
}

/// Submit the staged card to the same batch admission that the spawn transport invokes.
fn batch_admission(card: &Value) -> std::process::Output {
    let mut child = Command::new(env::current_exe().unwrap())
        .args([
            "--exact",
            &format!(
                "{}::fixture_process",
                module_path!().split_once("::").unwrap().1
            ),
            "--nocapture",
        ])
        .env("PICK_FIXTURE_ADMIT", "1")
        .env_remove("PICK_FIXTURE_RECEIVE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(card.to_string().as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// Both admission boundaries require one item and the batch steps of the authorized pick.
fn check_pick_size(root: &Path, state: &Path, launch: &Value) {
    let card = &launch["card"];
    let output = batch_admission(card);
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
    let output = batch_admission(card);
    fs::write(&receipt_path, &stored).unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");

    let mut other_pick: chain_record::Receipt<chain_record::Pick> =
        serde_json::from_value(card["chain_pick"].clone()).unwrap();
    other_pick.common.items[0].key = "plangraph:AAA-2".into();
    let mut stored_other: Value = serde_json::from_slice(&stored).unwrap();
    stored_other["items"][0]["key"] = json!("plangraph:AAA-2");
    fs::write(&receipt_path, stored_other.to_string()).unwrap();
    let output = batch_admission(card);
    fs::write(&receipt_path, stored).unwrap();
    assert_eq!(output.status.code(), Some(2), "{output:?}");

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
        let output = batch_admission(&invalid["card"]);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
    }
    let mut no_receipt = launch.clone();
    no_receipt["card"]
        .as_object_mut()
        .unwrap()
        .remove("chain_pick");
    let mut other_item = launch.clone();
    other_item["card"]["pick_digest"] = json!(other_pick.pick_digest());
    other_item["card"]["chain_pick"] = json!(other_pick);
    for invalid in [no_steps, changed_steps, two_items, no_receipt, other_item] {
        let result = lane_request_with(state, invalid, |cmd| configure_owner(cmd, state, KEY));
        assert!(result.is_err(), "{result:?}");
    }
    assert!(!state.join("claims").exists());
}

/// Capture the public feeder reply with an isolated checkout and transport.
fn feed(feeder: &Feeder, args: &[&str]) -> (i32, Value) {
    let test = env::current_exe().unwrap();
    let path = module_path!().split_once("::").unwrap().1;
    let output = feeder
        .command_for(test.as_os_str())
        .args([
            "--exact",
            &format!("{path}::fixture_process"),
            "--nocapture",
        ])
        .env("PICK_FIXTURE_FEED", json!(args).to_string())
        .env("PICK_FIXTURE_TEST", test)
        .env("PICK_FIXTURE_PATH", path)
        .env(
            "PLANGRAPH_BATCH_CI_CLASS_COMMAND",
            feeder.at("bin/ci-provider").canonicalize().unwrap(),
        )
        .env(
            "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND",
            feeder.at("bin/train-provider").canonicalize().unwrap(),
        )
        .output()
        .unwrap();
    let result = String::from_utf8_lossy(&output.stdout);
    let row = serde_json::from_str(result.lines().last().unwrap())
        .unwrap_or_else(|_| panic!("{output:?}"));
    (output.status.code().unwrap(), row)
}

/// Lose the first answer at the transport boundary and read the real owner's lifecycle page.
#[test]
fn lost_reply_uses_the_pick_written_by_the_placed_launcher() {
    for failed in [false, true] {
        let feeder = Feeder::new(HOST);
        feeder.script("ci-provider", "exit 1");
        feeder.script("train-provider", "exit 1");
        assert!(git_test_support::command(&feeder.at(""))
            .args([
                "remote",
                "add",
                "origin",
                "https://example.invalid/demo/project"
            ])
            .status()
            .unwrap()
            .success());
        fs::create_dir_all(feeder.at("deploy/feeder")).unwrap();
        feeder.write(
            "deploy/feeder/policy.toml",
            fs::read(feeder.at("policy.toml")).unwrap(),
        );
        feeder.write("deploy/feeder/house-rules.md", "fixture rules");
        let inventory = json!({"head_seq":10,"items":[{"key":KEY,"state":"open",
            "updated_at":EDITED,"epoch":6,"priority":20,"note":"wish: WISH-FIXTURE"},
            {"key":"plangraph:AAA-2","state":"open","updated_at":EDITED,"epoch":1,
             "priority":10,"note":"wish: WISH-FIXTURE"}]});
        for file in ["ready.json", "snapshot.json"] {
            feeder.write(file, inventory.to_string());
        }
        if failed {
            feeder.write("fail-supervisor", []);
        }
        let state = feeder.at("owner");
        fs::create_dir(&state).unwrap();
        install_keeper(&state, KEY);
        std::os::unix::fs::symlink(binary::spawnd(), feeder.at("bin/pg-spawnd")).unwrap();
        fs::write(state.join("before"), inventory.to_string()).unwrap();
        let mut after: Value =
            serde_json::from_slice(&fs::read(state.join("after")).unwrap()).unwrap();
        after["items"][0]["priority"] = inventory["items"][0]["priority"].clone();
        fs::write(state.join("after"), after.to_string()).unwrap();
        feeder.script("python3", r#"
case "$*" in
    *'cli ps'*) /bin/cat "$HOME/runs.json" ;;
    *'cli runs'*) /bin/cat "$HOME/owner-pages.json" ;;
    *'cli spawn'*)
        for arg do
            if [ "$previous" = --prompt-file ]; then /bin/cp "$arg" "$HOME/staged-brief"; fi
            case "$arg" in @*) /bin/cp "${arg#@}" "$HOME/staged-card" ;; esac
            previous=$arg
        done
        printf 'spawn\n' >> "$HOME/spawns"
        PICK_FIXTURE_RECEIVE=1 "$PICK_FIXTURE_TEST" --exact "$PICK_FIXTURE_PATH::fixture_process" --nocapture > "$HOME/receiver-log" 2>&1
        exit 1 ;;
    *fetch_snapshot_rows*)
        printf '[{"provider":"codex","window_key":"w","remaining_percentage":80,"created_at":%s}]' "$FIXTURE_TIME" ;;
    *) exit 1 ;;
esac
"#);
        let (_, trial) = feed(
            &feeder,
            &["--once", "--live-facts", "--dry-run", "--record-shadow"],
        );
        let id = trial["waiting_pick"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{trial}"));
        let args = ["--once", "--start-pick", id];
        assert_eq!(
            feed(&feeder, &args).1["reason"],
            "pick_launch_outcome_unknown"
        );
        let page: Value = serde_json::from_slice(
            &fs::read(feeder.at("owner-pages.json")).unwrap_or_else(|_| {
                panic!("{}", fs::read_to_string(feeder.at("receiver-log")).unwrap())
            }),
        )
        .unwrap();
        assert_eq!(
            page["hosts"][OWNER]["rows"][0]["chain"]["pick.json"]["start_given_by"],
            "fixture"
        );
        if !failed {
            let dir = state.join("runs").join(RUN);
            let read = |path: &Path| -> Value {
                serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
            };
            let card = read(&feeder.at("staged-card"));
            let pins = &card["batch_steps"];
            let inputs = read(&dir.join("batch-steps-inputs.json"));
            assert_eq!(inputs["repo_slug"], pins["repo"]);
            for key in ["base", "batch_key", "origin"] {
                assert_eq!(inputs[key], pins[key], "{key}");
            }
            for key in ["ci_class_command", "train_join_command"] {
                assert_eq!(inputs["files"][key], pins[key], "{key}");
            }
            assert_eq!(inputs["items"], card["item_keys"]);
            assert_eq!(
                read(&dir.join("record.json"))["batch_steps_file"],
                json!(dir.join("batch-steps.json"))
            );
        }
        let (code, answer) = feed(&feeder, &args);
        if failed {
            assert_eq!(code, 2, "{answer}");
            assert_eq!(answer["reason"], "native worker launch failed");
            assert!(!state.join("held").exists());
            feeder.write(".config/plangraph/feeder.off", []);
            let (code, refused) = feed(&feeder, &args);
            assert_eq!(code, 2, "{refused}");
            assert_eq!(refused["reason"], "kill_switch", "{refused}");
        } else {
            assert_eq!(code, 0, "{answer}");
            assert_eq!(answer["run"]["run_id"], RUN);
            assert_eq!(answer["run"]["computer"], OWNER);
            assert_eq!(answer["run"]["pick_id"], id);
            assert_eq!(feed(&feeder, &args), (code, answer));
        }
        if !failed {
            let second = json!({"items":[{"key":"plangraph:AAA-2","state":"open",
                "updated_at":EDITED,"priority":20,"note":"wish: WISH-FIXTURE"}]});
            for file in ["ready.json", "snapshot.json"] {
                feeder.write(file, second.to_string());
            }
            let (_, trial) = feed(
                &feeder,
                &["--once", "--live-facts", "--dry-run", "--record-shadow"],
            );
            let next = trial["waiting_pick"]["id"]
                .as_str()
                .unwrap_or_else(|| panic!("{trial}"));
            assert_ne!(next, id);
            feeder.write(
                ".config/plangraph/feeder-live.toml",
                "live = true\ndecision = \"D-1\"\nstarts_per_hour = 1\nwriters = 1\nprojects = [\"plangraph\"]\n",
            );
            let (code, refused) = feed(&feeder, &["--once", "--start-pick", next]);
            assert_eq!(code, 2, "{refused}");
            assert_eq!(refused["reason"], "starts_per_hour:1/1", "{refused}");
        }
        assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    }
}
