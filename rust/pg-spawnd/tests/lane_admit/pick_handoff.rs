//! Exercise the feeder and the placed receiver with a dropped spawn response.
use super::*;
use crate::feeder_safety_support::Feeder;
use pg_worker_core::executable_test_support::write_executable;
use std::{env, path::PathBuf};

#[path = "pick_handoff_admission.rs"]
mod admission;
use admission::{check_origin_pick, check_placed_pick};

const HOST: &str = "fixture-controller";
const OWNER: &str = "fixture-owner";
const KEY: &str = "plangraph:AAA-1";

/// Use a synthetic ref with the same suffix length as a placement ref.
fn placement_ref() -> String {
    format!("refs/heads/plangraph-placement/{}", "a".repeat(32))
}

/// Start the public feeder or the placed launcher as a fixture-owned child process.
#[test]
fn fixture_process() {
    if env::var_os("PICK_FIXTURE_ADMIT").is_some() {
        let repo = env::current_dir().unwrap();
        std::process::exit(plangraph_cli::feeder::admit_batch(
            &env::vars().collect(),
            &["--repo".into(), repo.to_str().unwrap().into()],
        ));
    }
    if let Some(owner) = env::var_os("PICK_FIXTURE_FORWARD") {
        forward(Path::new(&owner));
        return;
    }
    if env::var_os("PICK_FIXTURE_RECEIVE").is_some() {
        let root = PathBuf::from(env::var_os("HOME").unwrap());
        let state = root.join("owner");
        assert!(!root.join(crate::feeder_safety_support::STATE).exists());
        let card: Value =
            serde_json::from_slice(&fs::read(root.join("staged-card")).unwrap()).unwrap();
        let prompt = fs::read_to_string(root.join("staged-brief")).unwrap();
        let build = state.join("build");
        fs::create_dir(&build).unwrap();
        let tools = owner_path(&state);
        let launch = json!({"card":card,"prompt":prompt,"launch":{"places":1,
            "start":true,"starter_pid":std::process::id(),
            "record":{"run_id":"run-originattempt","run_kind":"native-codex",
                "status":"running","role":"implement","repo":card["repo"],
                "base_ref":card["base_ref"],"host":OWNER,"tool_path":tools.to_str(),
                "started":pg_worker_core::run::finalize::now()}}});
        check_placed_pick(&state, &launch);
        let failed = root.join("fail-supervisor").exists();
        let directory = state.join("runs").join(RUN);
        if failed {
            fs::create_dir_all(directory.join("writer-supervisor.lock")).unwrap();
        }
        let response = lane_request_with(&state, launch, |cmd| {
            configure_owner(cmd, &state, KEY);
            cmd.env("PG_SPAWND_BATCH_RUN_ID", RUN)
                .env("PLANGRAPH_BUILD_MOUNTS", &build)
                .env("PG_TEST_BUILD_MOUNT", &build);
        })
        .unwrap();
        assert_eq!(response["registration"][1], true);
        assert_eq!(response["registration"][0]["run_id"], RUN);
        assert_eq!(response["handed_off"], !failed, "{response}");
        wait_for_fixture_run(&directory);
        let page = lifecycle::page(&state, 0).unwrap();
        let rows = page["rows"].as_array().unwrap();
        assert_ne!(rows[0]["supervisor_started"], true, "{page}");
        assert_eq!(
            rows.iter()
                .any(|row| row["run_id"] == RUN && row["supervisor_started"] == true),
            !failed,
            "{page}"
        );
        fs::write(
            root.join("owner-pages.json"),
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

/// Wait for the fixture's supervisor to reach the terminal claim check before exporting owner rows.
fn wait_for_fixture_run(directory: &Path) {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let row =
            pg_worker_core::run::record_file::read_json(&directory.join("record.json")).unwrap();
        if row["ended"].is_number() {
            return;
        }
        assert!(Instant::now() < deadline, "{row}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Invoke another stage of the transport in its own test process.
fn fixture_child() -> Command {
    let mut command = Command::new(env::current_exe().unwrap());
    command
        .args([
            "--exact",
            &format!(
                "{}::fixture_process",
                module_path!().split_once("::").unwrap().1
            ),
            "--nocapture",
        ])
        .env_remove("PICK_FIXTURE_FORWARD")
        .env_remove("PICK_FIXTURE_RECEIVE")
        .env_remove("PICK_FIXTURE_FEED");
    command
}

/// Stage the controller's commit and rewrite the launch card as overflow does.
fn forward(owner: &Path) {
    let root = env::current_dir().unwrap();
    let mut card: Value = serde_json::from_slice(&fs::read("staged-card").unwrap()).unwrap();
    check_origin_pick(&root, &card);
    let checkout = owner.join("checkout");
    let base = card["base_ref"].as_str().unwrap();
    let origin = card["batch_steps"]["origin"].as_str().unwrap();
    let placement = placement_ref();
    for args in [
        &["remote", "set-url", "origin", origin][..],
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
        &["update-ref", &placement, base],
    ] {
        let output = git_test_support::command(&checkout)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    card["repo"] = json!(checkout);
    card["base_ref"] = json!(placement);
    card.as_object_mut().unwrap().remove("cargo_build");
    fs::write(owner.join("staged-card"), card.to_string()).unwrap();
    fs::write(
        owner.join("staged-brief"),
        fs::read("staged-brief").unwrap(),
    )
    .unwrap();
    let output = fixture_child()
        .env_clear()
        .env("PICK_FIXTURE_RECEIVE", "1")
        .env("HOME", owner)
        .env("PATH", owner_path(&owner.join("bin")))
        .env("PLANGRAPH_HOST_NAME", OWNER)
        .env("PLANGRAPH_HOST", OWNER)
        .env("PLANGRAPH_PLACED_HOST", OWNER)
        .env("PLANGRAPH_SPAWN_STATE", owner.join("owner"))
        .env("PG_URL", "http://fixture.invalid")
        .env("PG_TOKEN_FILE", owner.join("owner/token"))
        .current_dir(&checkout)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::write(
        "owner-pages.json",
        fs::read(owner.join("owner-pages.json")).unwrap(),
    )
    .unwrap();
}

/// Capture the public feeder reply with an isolated checkout and transport.
fn feed(feeder: &Feeder, owner: &Path, args: &[&str]) -> (i32, Value) {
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
        .env("PICK_FIXTURE_OWNER", owner)
        .env("PICK_FIXTURE_TEST", test)
        .env("PICK_FIXTURE_PATH", path)
        .env(
            "PLANGRAPH_BATCH_CI_CLASS_COMMAND",
            owner.join("bin/ci-provider"),
        )
        .env(
            "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND",
            owner.join("bin/train-provider"),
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
        let receiver = tempfile::tempdir().unwrap();
        let owner = receiver.path();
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
        let clone = git_test_support::command(owner)
            .args(["clone", "--no-local", "--quiet"])
            .arg(feeder.at(""))
            .arg("checkout")
            .output()
            .unwrap();
        assert!(clone.status.success(), "{clone:?}");
        fs::create_dir(owner.join("bin")).unwrap();
        for name in ["ci-provider", "train-provider"] {
            write_ready_script(&owner.join("bin"), name, "#!/bin/sh\nexit 1\n");
        }
        write_executable(
            owner.join("bin/curl"),
            fs::read(feeder.at("bin/curl")).unwrap(),
        );
        fs::write(
            owner.join("snapshot.json"),
            fs::read(feeder.at("snapshot.json")).unwrap(),
        )
        .unwrap();
        std::os::unix::fs::symlink(binary::spawnd(), owner.join("bin/pg-spawnd")).unwrap();
        if failed {
            fs::write(owner.join("fail-supervisor"), []).unwrap();
        }
        let state = owner.join("owner");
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
        PICK_FIXTURE_FORWARD="$PICK_FIXTURE_OWNER" "$PICK_FIXTURE_TEST" --exact "$PICK_FIXTURE_PATH::fixture_process" --nocapture > "$HOME/receiver-log" 2>&1
        exit 1 ;;
    *fetch_snapshot_rows*)
        printf '[{"provider":"codex","window_key":"w","remaining_percentage":80,"created_at":%s}]' "$FIXTURE_TIME" ;;
    *) exit 1 ;;
esac
"#);
        let (_, trial) = feed(
            &feeder,
            owner,
            &["--once", "--live-facts", "--dry-run", "--record-shadow"],
        );
        let id = trial["waiting_pick"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{trial}"));
        let args = ["--once", "--start-pick", id];
        assert_eq!(
            feed(&feeder, owner, &args).1["reason"],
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
            let card = read(&owner.join("staged-card"));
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
            let record = read(&dir.join("record.json"));
            assert_eq!(
                record["batch_steps_file"],
                json!(dir.join("batch-steps.json"))
            );
            assert_eq!(record["repo"], json!(owner.join("checkout")));
            assert_eq!(record["base_ref"], placement_ref());
            let status = dir.join("reviews/status.txt");
            assert_eq!(record["writer_status_path"], json!(status));
            let brief = record["manifest"]["brief"].as_str().unwrap();
            let status_line = format!("STATUS_FILE: {}", status.display());
            assert!(brief.lines().any(|line| line == status_line), "{brief}");
        }
        let (code, answer) = feed(&feeder, owner, &args);
        if failed {
            assert_eq!(code, 2, "{answer}");
            assert_eq!(answer["reason"], "native worker launch failed");
            assert!(!state.join("held").exists());
            feeder.write(".config/plangraph/feeder.off", []);
            let (code, refused) = feed(&feeder, owner, &args);
            assert_eq!(code, 2, "{refused}");
            assert_eq!(refused["reason"], "kill_switch", "{refused}");
        } else {
            assert_eq!(code, 0, "{answer}");
            assert_eq!(answer["run"]["run_id"], RUN);
            assert_eq!(answer["run"]["computer"], OWNER);
            assert_eq!(answer["run"]["pick_id"], id);
            assert_eq!(feed(&feeder, owner, &args), (code, answer));
        }
        if !failed {
            let second = json!({"items":[{"key":"plangraph:AAA-2","state":"open",
                "updated_at":EDITED,"priority":20,"note":"wish: WISH-FIXTURE"}]});
            for file in ["ready.json", "snapshot.json"] {
                feeder.write(file, second.to_string());
            }
            let (_, trial) = feed(
                &feeder,
                owner,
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
            let (code, refused) = feed(&feeder, owner, &["--once", "--start-pick", next]);
            assert_eq!(code, 2, "{refused}");
            assert_eq!(refused["reason"], "starts_per_hour:1/1", "{refused}");
        }
        assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    }
}
