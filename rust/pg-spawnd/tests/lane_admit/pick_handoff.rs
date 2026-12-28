//! Start a stored pick through both real commands and the native supervisor.
use super::*;
use crate::feeder_safety_support::{checkout::land_files, Feeder, STATE};
use pg_worker_core::run::record_file::read_json;
use pyo3::{
    exceptions::PySystemExit,
    prelude::*,
    types::{PyCFunction, PyList},
};
use std::{
    env,
    ffi::CString,
    time::{Duration, Instant},
};

use binary::spawnd_env;

const HOST: &str = "fixture-owner";
const KEY: &str = "plangraph:AAA-1";

/// Keep quota and Keeper isolated while the spawner and batch runner execute normally.
fn local_feeder() -> Feeder {
    let feeder = Feeder::new(HOST);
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
    land_files(&feeder.at(""), &["deploy/feeder/house-rules.md"]);
    feeder.write(
        ".config/plangraph/feeder-live.toml",
        "live = false\nstarts_per_hour = 1\nwriters = 1\nprojects = [\"plangraph\"]\n",
    );

    let inventory = json!({"items":[{
        "key":KEY,"state":"open","updated_at":EDITED,"epoch":6,"priority":20,
        "note":"wish: WISH-FIXTURE"
    }]});
    for file in ["ready.json", "snapshot.json"] {
        feeder.write(file, inventory.to_string());
    }
    let state = feeder.at(".local/state/plangraph");
    install_keeper(&state, KEY);
    let owner_input = state.join("token");
    fs::write(&owner_input, "fixture-claim-token").unwrap();
    feeder.write(
        "whoami-claim.json",
        r#"{"name":"fixture-holder","role":"worker","projects":["plangraph"]}"#,
    );
    feeder.write(
        "whoami.json",
        r#"{"name":"fixture-coordinator","role":"reader","projects":[]}"#,
    );
    feeder.write(".local/state/plangraph/before", inventory.to_string());
    fs::rename(feeder.at("bin/curl"), feeder.at("bin/feeder-curl")).unwrap();
    feeder.script(
        "curl",
        r#"
for arg do
    case "$arg" in --write-out) exec "$HOME/bin/feeder-curl" "$@" ;; esac
done
case "$arg" in
    */v1/snapshot)
        if [ -f "$HOME/stop-during-admission" ] && [ -f "$FIXTURE_STATE/held" ]; then
            touch "$HOME/.config/plangraph/feeder.off"
        fi ;;
esac
exec "$FIXTURE_STATE/curl" "$@"
"#,
    );
    std::os::unix::fs::symlink(state.join("pg"), feeder.at("bin/pg")).unwrap();
    std::os::unix::fs::symlink(spawnd_env::spawnd_binary(), feeder.at("bin/pg-spawnd")).unwrap();
    let cli = test_python::cargo_binary("plangraph").expect("build the feeder CLI");
    std::os::unix::fs::symlink(cli, feeder.at("bin/plangraph")).unwrap();
    fs::create_dir_all(feeder.at("spawn-config/plangraph")).unwrap();
    feeder.write(
        "spawn-config/plangraph/hosts.json",
        json!({"self": HOST, "hosts": [{
            "id":HOST, "transport":"local", "os":"linux", "roles":["implement"],
            "writer_places":1, "caps":{"mem_floor_mb":1}, "warmup":{"ramp_mb":{"implement":1}},
            "repos":{"plangraph":{"root":feeder.at("")}}
        }]})
        .to_string(),
    );

    for tool in [
        "cargo",
        "codex",
        "ci-provider",
        "train-provider",
        "mountpoint",
    ] {
        feeder.script(tool, "exit 0\n");
    }
    fs::create_dir_all(feeder.at("drive/plangraph/worktrees")).unwrap();
    feeder.script("ssh", "touch \"$HOME/ssh-called\"\nexit 1\n");
    feeder.script("python3", r#"
case "$*" in
    *fetch_snapshot_rows*)
        printf '[{"provider":"codex","window_key":"w","remaining_percentage":80,"created_at":%s}]' "$FIXTURE_TIME" ;;
    *'cli spawn'*)
        [ "$PG_TOKEN_FILE" = "$FIXTURE_STATE/token" ] || exit 1
        if [ -d "$HOME/owner-proc" ]; then export PLANGRAPH_PROC_ROOT="$HOME/owner-proc"; fi
        for arg; do case "$arg" in @*) cp "${arg#@}" "$HOME/card-at-spawn" ;; esac; done
        if [ -f "$HOME/compete-at-spawn" ]; then
            competitor="$FIXTURE_STATE/runs/run-competitor"
            mkdir -p "$competitor"
            printf '{"run_id":"run-competitor","role":"implement","status":"running","host":"fixture-owner","pid":%s,"item_keys":["plangraph:BUSY"]}' "$$" > "$competitor/record.json"
        fi
        printf 'spawn\n' >> "$HOME/spawns"
        printf '%s\n' "$@" > "$HOME/spawn.args"
        "$PICK_TEST_BIN" --exact "$PICK_PYTHON_CASE" --nocapture > "$HOME/spawn.stdout" 2> "$HOME/spawn.stderr"
        code=$?
        if [ -f "$HOME/spawn-reply.json" ]; then /bin/cat "$HOME/spawn-reply.json"; fi
        exit "$code" ;;
    *) exec "$FIXTURE_PYTHON" "$@" ;;
esac
"#);
    feeder.script("supervisor-python", r#"
if [ "$1" = -I ]; then exec "$FIXTURE_PYTHON" "$@"; fi
PICK_BOOTSTRAP="$2" PICK_LOG="$3" "$PICK_TEST_BIN" --exact "$PICK_PYTHON_CASE" --nocapture > "$HOME/supervisor.stdout"
code=$?
/bin/sed -n '/^{/p' "$HOME/supervisor.stdout"
exit "$code"
"#);
    feeder.with_spawner_login(owner_input.to_str().unwrap())
}

/// A pick that passed the first CPU sample still rechecks the stop file at handoff.
#[test]
fn a_named_pick_stops_when_the_feeder_stops_during_admission() {
    let feeder = local_feeder();
    let build = tempfile::tempdir().unwrap();
    let (code, trial) = feed(
        &feeder,
        build.path(),
        &["--dry-run", "--record-shadow", "--live-facts"],
    );
    assert_eq!(code, 0, "{trial}");
    let id = trial["waiting_pick"]["id"].as_str().unwrap();
    feeder.write("stop-during-admission", []);
    let (code, refusal) = feed(&feeder, build.path(), &["--start-pick", id]);
    assert_eq!(code, 2, "{refusal}; {}", spawn_diagnostic(&feeder));
    assert!(feeder.at(".local/state/plangraph/released").is_file());
    assert!(!feeder.at(".local/state/plangraph/held").exists());
    let operations = budget_operations(&feeder);
    assert_eq!(operations.len(), 3, "{operations:?}");
    assert_eq!(operations[0]["op"], "reserve");
    assert_eq!(operations[1]["op"], "dispatch");
    assert_eq!(operations[2]["op"], "settle");
    assert_eq!(operations[2]["outcome"], "capacity");
    assert_eq!(operations[0]["members"], json!([{"key":KEY,"epoch":7}]));
    assert_eq!(operations[1]["attempt"], operations[0]["attempt"]);
    assert_eq!(operations[2]["attempt"], operations[0]["attempt"]);
}

/// Read the Keeper budget operations received for the owner's exact claim.
fn budget_operations(feeder: &Feeder) -> Vec<Value> {
    fs::read_to_string(feeder.at(".local/state/plangraph/budget-writes"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Use the real feeder command with the integration-test build mount probe.
#[test]
fn fixture_feeder() {
    let Ok(args) = env::var("PICK_FEED_ARGS") else {
        return;
    };
    let args: Vec<String> = serde_json::from_str(&args).unwrap();
    let home = std::path::PathBuf::from(env::var_os("HOME").unwrap());
    let env_file = std::path::PathBuf::from(env::var_os("PLANGRAPH_ENV_FILE").unwrap());
    let settings = plangraph_cli::env::load(&env_file, env::vars()).unwrap();
    std::process::exit(plangraph_cli::feeder::run(&home, &settings, &args));
}

/// Run the real CLI and its detached bootstrap with inline asyncio callbacks in the test sandbox.
#[test]
fn fixture_python_spawner() {
    if env::var_os("PICK_PYTHON_CASE").is_none() {
        return;
    }
    let home = std::path::PathBuf::from(env::var_os("HOME").unwrap());
    let code = Python::attach(|py| -> PyResult<i32> {
        let sys = py.import("sys")?;
        let asyncio = py.import("asyncio")?;
        asyncio.setattr(
            "to_thread",
            PyCFunction::new_closure(py, None, None, |args, kw| {
                let value = args.get_item(0)?.call(args.get_slice(1, args.len()), kw)?;
                args.py()
                    .import("asyncio")?
                    .call_method1("sleep", (0.0, value))
                    .map(Bound::unbind)
            })?,
        )?;
        // Preserve the real tool subprocess and its exit status, with synchronous test I/O.
        asyncio.setattr(
            "create_subprocess_exec",
            PyCFunction::new_closure(py, None, None, |args, kw| {
                let py = args.py();
                let process = py.import("subprocess")?.getattr("run")?.call((args,), kw)?;
                let stdout = process.getattr("stdout")?.unbind();
                let stderr = process.getattr("stderr")?.unbind();
                process.setattr(
                    "communicate",
                    PyCFunction::new_closure(py, None, None, move |args, _| {
                        args.py()
                            .import("asyncio")?
                            .call_method1("sleep", (0.0, (&stdout, &stderr)))
                            .map(Bound::unbind)
                    })?,
                )?;
                py.import("asyncio")?
                    .call_method1("sleep", (0.0, process))
                    .map(Bound::unbind)
            })?,
        )?;
        let result = if let Ok(bootstrap) = env::var("PICK_BOOTSTRAP") {
            let log = env::var("PICK_LOG").unwrap();
            sys.setattr("argv", PyList::new(py, ["-c", log.as_str()])?)?;
            let code = CString::new(bootstrap).unwrap();
            match py.run(&code, None, None) {
                Ok(()) => Ok(0),
                Err(error) if error.is_instance_of::<PySystemExit>(py) => {
                    error.value(py).getattr("code")?.extract()
                }
                Err(error) => Err(error),
            }
        } else {
            sys.setattr(
                "executable",
                home.join("bin/supervisor-python").to_str().unwrap(),
            )?;
            let arguments = fs::read_to_string(home.join("spawn.args")).unwrap();
            let output = py.import("io")?.getattr("StringIO")?.call0()?;
            sys.setattr("stdout", &output)?;
            let result = py
                .import("plangraph.spawner.cli")?
                .call_method1(
                    "main",
                    (PyList::new(
                        py,
                        arguments.lines().skip(2).collect::<Vec<_>>(),
                    )?,),
                )?
                .extract();
            fs::write(
                home.join("spawn-reply.json"),
                output.call_method0("getvalue")?.extract::<String>()?,
            )
            .unwrap();
            result
        };
        let stdout = sys.getattr("stdout")?;
        if !stdout.getattr("closed")?.extract::<bool>()? {
            stdout.call_method0("flush")?;
        }
        result
    })
    .unwrap_or_else(|error| panic!("{error}"));
    std::process::exit(code);
}

/// Run the real feeder with an idle CPU sample until the test's destination override.
fn feed(feeder: &Feeder, build: &Path, args: &[&str]) -> (i32, Value) {
    let python = test_python::command();
    let test_bin = env::current_exe().unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    let args: Vec<_> = std::iter::once("--once")
        .chain(args.iter().copied())
        .collect();
    let mut command = feeder.command_for(test_bin.as_os_str());
    test_python::copy_command_env(&python, &mut command);
    writer_proc::idle(&mut command);
    let state = feeder.at(".local/state/plangraph");
    configure_owner(&mut command, &state, KEY);
    command.env("PG_TOKEN_FILE", feeder.at("token")).env(
        "PG_FEEDER_TOKEN_FILE",
        if feeder.at("use-other-claim-login").exists() {
            feeder.at("token")
        } else {
            state.join("token")
        },
    );
    let path = std::env::join_paths([feeder.at("bin"), "/usr/bin".into(), "/bin".into()]).unwrap();
    let output = command
        .args([
            "--exact",
            &format!("{module}::fixture_feeder"),
            "--nocapture",
        ])
        .env("PICK_FEED_ARGS", json!(args).to_string())
        .env("PATH", path)
        .env("FIXTURE_PYTHON", python.get_program())
        .env("PICK_TEST_BIN", test_bin)
        .env(
            "PICK_PYTHON_CASE",
            format!("{module}::fixture_python_spawner"),
        )
        .env("PLANGRAPH_SUPERVISOR_SCOPE", "0")
        .env("XDG_CONFIG_HOME", feeder.at("spawn-config"))
        .env("PLANGRAPH_SPAWN_STATE", state)
        .env("PLANGRAPH_BUILD_MOUNTS", build)
        .env("PG_TEST_BUILD_MOUNT", build)
        .env(
            "PLANGRAPH_WORKTREE_MOUNTS",
            feeder.at("drive").canonicalize().unwrap(),
        )
        .env(
            "PLANGRAPH_BATCH_CI_CLASS_COMMAND",
            feeder.at("bin/ci-provider"),
        )
        .env(
            "PLANGRAPH_BATCH_TRAIN_JOIN_COMMAND",
            feeder.at("bin/train-provider"),
        )
        .env("PLANGRAPH_DISK_FLOOR_GB", "0")
        .env("PLANGRAPH_DISK_MIN_FREE_PERCENT", "1")
        .env("PLANGRAPH_ADMISSION_WAIT_S", "0")
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .output()
        .unwrap();
    let row = output
        .stdout
        .split(|&byte| byte == b'\n')
        .find_map(|line| serde_json::from_slice(line).ok())
        .unwrap_or_else(|| panic!("{output:?}"));
    (output.status.code().unwrap(), row)
}

fn spawn_diagnostic(feeder: &Feeder) -> String {
    let mut files = vec![
        feeder.at("spawn.stdout"),
        feeder.at("spawn.stderr"),
        feeder.at("supervisor.stdout"),
    ];
    if let Ok(entries) = fs::read_dir(feeder.at(".local/state/plangraph")) {
        files.extend(entries.flatten().map(|entry| entry.path()).filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.starts_with("supervisor-") && name.ends_with(".stderr.log")
                })
        }));
    }
    files
        .iter()
        .filter_map(|path| fs::read_to_string(path).ok())
        .flat_map(|text| {
            text.lines()
                .rev()
                .take(30)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Run one fresh service maintenance pass with the ordinary local spawner settings.
fn claim_service(feeder: &Feeder, socket: &str, outcome: &str) {
    let state = feeder.at(".local/state/plangraph");
    let directory = feeder.at(socket);
    pg_worker_core::run::record_io::create_private_dir(&directory).unwrap();
    let mut command = feeder.command_for(spawnd_env::spawnd_binary().as_os_str());
    configure_owner(&mut command, &state, KEY);
    command
        .args(["serve", "--state"])
        .arg(&state)
        .arg("--socket")
        .arg(directory.join("sock"))
        .env("FIXTURE_CLAIM_SERVICE", "1");
    let mut daemon =
        pg_worker_core::test_process::start(&command, pg_worker_core::test_process::Streams::Live)
            .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !state.join(outcome).is_file() {
        assert!(
            !daemon.exited().unwrap() && Instant::now() < deadline,
            "missing {outcome}; {}",
            spawn_diagnostic(feeder)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Wait for the detached fixture supervisor to write its terminal record.
fn wait_for_run_end(directory: &Path, feeder: &Feeder) {
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let row = read_json(&directory.join("record.json")).unwrap();
        if row["ended"].is_number() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{row}; {}",
            spawn_diagnostic(feeder)
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_named_local_start_runs_the_stored_batch_steps_once() {
    check_named_local_start(false);
}

/// The service's Keeper login can maintain and return the epoch acquired by the named launch.
#[test]
fn a_named_local_start_uses_the_services_keeper_login_through_release() {
    check_named_local_start(true);
}

/// Exercise the recorded start, optionally driving its epoch through real daemon maintenance.
fn check_named_local_start(maintain: bool) {
    let feeder = local_feeder();
    let build = tempfile::tempdir().unwrap();
    let (code, trial) = feed(
        &feeder,
        build.path(),
        &["--live-facts", "--dry-run", "--record-shadow"],
    );
    assert_eq!(code, 0, "{trial}");
    let id = trial["waiting_pick"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{trial}"));
    let saved = feeder.at(&format!("{STATE}/runs/{id}"));
    let input = read_json(&saved.join("pick-input.json")).unwrap();
    let stored = read_json(&saved.join("chain/pick.json")).unwrap();
    assert_eq!(stored["items"], json!([{"key":KEY,"revision":EDITED}]));
    assert!(!feeder.at("spawns").exists());

    let args = ["--start-pick", id];
    feeder.write(".config/plangraph/feeder.off", []);
    assert_eq!(
        feed(&feeder, build.path(), &args).1["reason"],
        "kill_switch"
    );
    assert!(!feeder.at("spawns").exists());
    fs::remove_file(feeder.at(".config/plangraph/feeder.off")).unwrap();

    // Give the feeder a different worker login while retaining the service's original login.
    feeder.write("use-other-claim-login", []);
    feeder.write(
        "whoami.json",
        r#"{"name":"fixture-different","role":"worker","projects":["plangraph"]}"#,
    );
    let (code, refused) = feed(&feeder, build.path(), &args);
    assert_eq!(code, 2, "{refused}");
    assert_eq!(
        refused["reason"],
        "The feeder and the local spawner are configured with different Keeper worker logins."
    );
    assert!(!feeder.at(".local/state/plangraph/claims").exists());
    assert!(!feeder.at("spawns").exists());
    fs::remove_file(feeder.at("use-other-claim-login")).unwrap();
    feeder.write(
        "whoami.json",
        r#"{"name":"fixture-coordinator","role":"reader","projects":[]}"#,
    );

    if maintain {
        feeder.write(".local/state/plangraph/wait-for-service-renew", []);
    }
    let (code, answer) = feed(&feeder, build.path(), &args);
    assert_eq!(code, 0, "{answer}; {}", spawn_diagnostic(&feeder));
    assert_eq!(answer["decision"], "started_pick");
    assert_eq!(answer["run"]["pick_id"], id);
    assert_eq!(answer["run"]["computer"], HOST);
    let starts = fs::read_to_string(feeder.at(&format!("{STATE}/starts.jsonl"))).unwrap();
    assert!(
        starts.contains(r#""live_setting_hold":"setting_off""#),
        "{starts}"
    );
    let run = answer["run"]["run_id"].as_str().unwrap();
    let state = feeder.at(".local/state/plangraph");
    let directory = state.join("runs").join(run);
    if maintain {
        claim_service(&feeder, "renew.sock", "service-renewed");
    }
    wait_for_run_end(&directory, &feeder);
    let stored = read_json(&saved.join("chain/pick.json")).unwrap();
    let owned = chain_record::read::<chain_record::Pick>(&state, run)
        .unwrap()
        .unwrap();
    assert_eq!(owned.common.batch_id, id);
    assert_eq!(owned.detail.start_given_by, "fixture-coordinator");
    assert_eq!(owned.detail.start_given_by, stored["start_given_by"]);
    assert_eq!(owned.detail.brief_digest, stored["brief_digest"]);
    let request = read_json(&directory.join("native-request.json")).unwrap();
    assert_eq!(request["prompt"], input["brief"]);
    assert_eq!(request["card"]["base_ref"], input["card"]["base_ref"]);
    let steps = read_json(&directory.join("batch-steps-inputs.json")).unwrap();
    assert_eq!(steps["items"], json!([KEY]));
    assert_eq!(steps["base"], input["card"]["base_ref"]);
    assert_eq!(steps["batch_key"], id);
    assert!(directory.join("batch-steps.json").is_file());
    let page = lifecycle::page(&state, 0).unwrap();
    assert!(
        page["rows"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["run_id"] == run && row["supervisor_started"] == true),
        "{page}"
    );

    if maintain {
        claim_service(&feeder, "return.sock", "service-returned");
        assert!(!state.join("held").exists());
    }
    let (code, refused) = feed(&feeder, build.path(), &args);
    assert_eq!(code, 2, "{refused}");
    assert_eq!(refused["reason"], "This pick has already started.");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
    assert_eq!(fs::read_to_string(state.join("claims")).unwrap(), "claim\n");
    assert!(!feeder.at("ssh-called").exists());
}

/// Deferred admission holds one named pick and its epoch until the processor has room.
#[test]
fn a_named_pick_keeps_its_claim_while_waiting_for_cpu() {
    let feeder = local_feeder();
    let build = tempfile::tempdir().unwrap();
    let (code, trial) = feed(
        &feeder,
        build.path(),
        &["--dry-run", "--record-shadow", "--live-facts"],
    );
    assert_eq!(code, 0, "{trial}");
    let id = trial["waiting_pick"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{trial}"));
    let args = ["--start-pick", id];
    let state = feeder.at(".local/state/plangraph");
    fs::create_dir_all(feeder.at("owner-proc/pressure")).unwrap();
    feeder.write("owner-proc/pressure/cpu", "some avg60=20.00 total=1\n");

    let run = std::thread::scope(|scope| {
        let start = scope.spawn(|| feed(&feeder, build.path(), &args));
        let deadline = Instant::now() + Duration::from_secs(25);
        let run =
            loop {
                if start.is_finished() {
                    panic!(
                        "named start returned under CPU pressure: {:?}; {}",
                        start.join().unwrap(),
                        spawn_diagnostic(&feeder)
                    );
                }
                let page = lifecycle::page(&state, 0).unwrap();
                if let Some(row) = page["rows"].as_array().unwrap().iter().find(|row| {
                    row["phase"] == "queued" && row["chain"]["pick.json"]["batch_id"] == id
                }) {
                    break row["run_id"].as_str().unwrap().to_owned();
                }
                assert!(Instant::now() < deadline, "{page}");
                std::thread::sleep(Duration::from_millis(20));
            };
        assert!(state.join("held").is_file());
        let admission = chain_record::read::<chain_record::Admission>(&state, &run)
            .unwrap()
            .unwrap();
        assert_eq!(admission.detail.epochs[KEY], 7);
        let record = state.join("runs").join(&run).join("record.json");
        assert!(read_json(&record).unwrap()["cargo_build"].is_null());
        let (code, repeat) = feed(&feeder, build.path(), &args);
        assert_eq!(code, 2, "{repeat}");
        assert_eq!(repeat["reason"], "pick state busy");
        assert!(state.join("held").is_file());
        assert!(!state.join("released").exists());
        assert_eq!(fs::read_to_string(state.join("claims")).unwrap(), "claim\n");
        feeder.write("owner-proc/pressure/cpu", "some avg60=0.00 total=1\n");
        let (code, answer) = start.join().unwrap();
        assert_eq!(code, 0, "{answer}; {}", spawn_diagnostic(&feeder));
        assert_eq!(answer["run"]["run_id"], run);
        let saved = chain_record::read::<chain_record::Admission>(&state, &run)
            .unwrap()
            .unwrap();
        assert_eq!(saved.detail.epochs, admission.detail.epochs);
        run
    });

    let directory = state.join("runs").join(run);
    wait_for_run_end(&directory, &feeder);
    assert!(directory.join("batch-steps.json").is_file());
    assert_eq!(fs::read_to_string(state.join("claims")).unwrap(), "claim\n");
    assert_eq!(fs::read_to_string(feeder.at("spawns")).unwrap(), "spawn\n");
}

/// Recover the real admission left by a launcher killed during its CPU wait.
#[test]
fn a_waiting_pick_takeover_requires_cpu_before_starting() {
    check_waiting_pick_takeover(false);
}

/// Once CPU clearance is durable, the original cutoff and expiry still govern first takeover.
#[test]
fn a_cleared_pick_takeover_rechecks_cutoff_and_expiry() {
    check_waiting_pick_takeover(true);
}

/// Interrupt a real admission and exercise the saved first-start entry point.
fn check_waiting_pick_takeover(cleared: bool) {
    let feeder = local_feeder();
    let build = tempfile::tempdir().unwrap();
    let (code, trial) = feed(
        &feeder,
        build.path(),
        &["--dry-run", "--record-shadow", "--live-facts"],
    );
    assert_eq!(code, 0, "{trial}");
    let id = trial["waiting_pick"]["id"].as_str().unwrap();
    let state = feeder.at(".local/state/plangraph");
    fs::create_dir_all(feeder.at("owner-proc/pressure")).unwrap();
    feeder.write("owner-proc/pressure/cpu", "some avg60=20.00 total=1\n");
    fs::rename(feeder.at("bin/pg-spawnd"), feeder.at("bin/pg-spawnd-real")).unwrap();
    feeder.script(
        "pg-spawnd",
        r#"if [ "$1" = lane-admit ]; then printf '%s\n' "$$" > "$HOME/launcher-pid"; fi
exec "$HOME/bin/pg-spawnd-real" "$@"
"#,
    );

    let directory = std::thread::scope(|scope| {
        let starter = scope.spawn(|| feed(&feeder, build.path(), &["--start-pick", id]));
        let deadline = Instant::now() + Duration::from_secs(25);
        let directory =
            loop {
                let page = lifecycle::page(&state, 0).unwrap();
                if let Some(row) = page["rows"].as_array().unwrap().iter().find(|row| {
                    row["phase"] == "queued" && row["chain"]["pick.json"]["batch_id"] == id
                }) {
                    break state.join("runs").join(row["run_id"].as_str().unwrap());
                }
                assert!(
                    !starter.is_finished() && Instant::now() < deadline,
                    "{page}; {}",
                    spawn_diagnostic(&feeder)
                );
                std::thread::sleep(Duration::from_millis(20));
            };
        let record = read_json(&directory.join("record.json")).unwrap();
        assert_eq!(record["capacity_wait"]["phase"], "writer-start");
        let pid = fs::read_to_string(feeder.at("launcher-pid")).unwrap();
        assert!(Command::new("/bin/kill")
            .args(["-KILL", pid.trim()])
            .status()
            .unwrap()
            .success());
        starter.join().unwrap();
        directory
    });

    let record = directory.join("record.json");
    let request_path = directory.join("native-request.json");
    let request = read_json(&request_path).unwrap();
    assert_eq!(request["start"], true);
    let brief = directory.join("batch-brief.md");
    let steps = directory.join("batch-steps.json");
    fs::write(&brief, request["prompt"].as_str().unwrap()).unwrap();
    let pins = &request["card"]["batch_steps"];
    let mut takeover = feeder.command_for(spawnd_env::spawnd_binary().as_os_str());
    configure_owner(&mut takeover, &state, KEY);
    takeover
        .env("PATH", request["record"]["tool_path"].as_str().unwrap())
        .env("XDG_CONFIG_HOME", feeder.at("spawn-config"))
        .env("PLANGRAPH_SPAWN_STATE", &state)
        .env("PLANGRAPH_PROC_ROOT", feeder.at("owner-proc"))
        .env("PLANGRAPH_BUILD_MOUNTS", build.path())
        .env("PG_TEST_BUILD_MOUNT", build.path())
        .env("PLANGRAPH_WORKTREE_MOUNTS", feeder.at("drive"))
        .env("PLANGRAPH_DISK_FLOOR_GB", "0")
        .env("PLANGRAPH_DISK_MIN_FREE_PERCENT", "1")
        .args(["batch-steps", "--item", KEY]);
    for (flag, value) in [
        ("--repo", request["record"]["repo"].as_str().unwrap()),
        ("--batch-key", pins["batch_key"].as_str().unwrap()),
        ("--base", pins["base"].as_str().unwrap()),
        ("--brief", brief.to_str().unwrap()),
        ("--steps", steps.to_str().unwrap()),
        ("--request", request_path.to_str().unwrap()),
        (
            "--ci-class-command",
            pins["ci_class_command"].as_str().unwrap(),
        ),
        (
            "--train-join-command",
            pins["train_join_command"].as_str().unwrap(),
        ),
    ] {
        takeover.args([flag, value]);
    }

    if cleared {
        let mut prior = read_json(&record).unwrap();
        prior["capacity_wait"] = Value::Null;
        fs::write(&record, prior.to_string()).unwrap();
        let pick_path = directory.join("chain/pick.json");
        let mut pick = read_json(&pick_path).unwrap();
        pick["created"] = json!("2026-01-01T00:00:00Z");
        pick["expires"] = json!("2026-01-01T00:01:00Z");
        fs::write(&pick_path, pick.to_string()).unwrap();
        let refused = takeover.output().unwrap();
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains("pick_expired"),
            "{refused:?}"
        );
        assert!(!steps.exists());
        assert_eq!(read_json(&record).unwrap(), prior);
        prior["registration_work_deadline_ns"] = json!(1);
        fs::write(&record, prior.to_string()).unwrap();
        let refused = takeover.output().unwrap();
        assert_eq!(refused.status.code(), Some(2), "{refused:?}");
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains("writer admission timed out"),
            "{refused:?}"
        );
        assert!(!steps.exists());
        assert_eq!(read_json(&record).unwrap(), prior);
        return;
    }
    let refused = takeover.output().unwrap();
    assert_eq!(refused.status.code(), Some(2), "{refused:?}");
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("writer-start CPU wait"),
        "{refused:?}"
    );
    assert!(!steps.exists());
    let waiting = read_json(&record).unwrap();
    assert_eq!(waiting["capacity_wait"]["phase"], "writer-start");
    assert!(waiting["cargo_build"].is_null());
    assert!(state.join("held").is_file());

    feeder.write("owner-proc/pressure/cpu", "some avg60=0.00 total=1\n");
    let started = takeover.output().unwrap();
    let saved = read_json(&steps).unwrap_or_else(|_| panic!("{started:?}"));
    assert_eq!(saved["rows"][0]["step"]["type"], "claim", "{saved}");
    assert_eq!(
        saved["rows"][0]["step"]["result"]["status"], "completed",
        "{saved}"
    );
    let activated = read_json(&record).unwrap();
    assert!(activated["capacity_wait"].is_null());
    assert_eq!(activated["batch_steps_file"], json!(steps));
    assert!(activated["pid"].is_u64());
    let replay = takeover.output().unwrap();
    let resumed = read_json(&steps).unwrap();
    let claims: Vec<_> = resumed["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["step"]["type"] == "claim")
        .collect();
    assert_eq!(claims, [&saved["rows"][0]], "{replay:?}");
    assert_eq!(fs::read_to_string(state.join("claims")).unwrap(), "claim\n");
}

/// A hand writer that appears after feeder judgment consumes the spawner's canary place.
#[test]
fn a_named_pick_enforces_the_canary_cap_against_an_interleaved_writer() {
    let feeder = local_feeder();
    let policy = fs::read_to_string(feeder.at("deploy/feeder/policy.toml")).unwrap();
    feeder.write(
        "deploy/feeder/policy.toml",
        policy.replace("fixture-owner = 1", "fixture-owner = 2"),
    );
    let registry_path = "spawn-config/plangraph/hosts.json";
    let mut registry = read_json(&feeder.at(registry_path)).unwrap();
    registry["hosts"][0]["writer_places"] = json!(2);
    feeder.write(registry_path, registry.to_string());
    let build = tempfile::tempdir().unwrap();
    let (_, trial) = feed(
        &feeder,
        build.path(),
        &["--dry-run", "--record-shadow", "--live-facts"],
    );
    assert_eq!(trial["capacity"]["writer_limit"], 2, "{trial}");
    let id = trial["waiting_pick"]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{trial}"));
    let input = read_json(&feeder.at(&format!("{STATE}/runs/{id}/pick-input.json"))).unwrap();
    assert_eq!(input["card"]["writer_cap"], 1);
    feeder.write("compete-at-spawn", []);
    let (code, refused) = feed(&feeder, build.path(), &["--start-pick", id]);
    assert_eq!(code, 2, "{refused}; {}", spawn_diagnostic(&feeder));
    assert!(
        refused["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("no_writer_place")),
        "{refused}; {}",
        spawn_diagnostic(&feeder)
    );
    let sent = read_json(&feeder.at("card-at-spawn")).unwrap();
    assert_eq!(sent["batch_steps"]["writer_cap"], 1);
    assert!(!feeder.at(".local/state/plangraph/held").exists());
}
