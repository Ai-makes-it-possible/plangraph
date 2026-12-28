//! Drive registration and claim maintenance across process boundaries with the native Keeper client.
use super::*;
use crate::keeper_postgres;
use pg_worker_core::test_process::{self, Streams};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::OpenOptionsExt,
    time::Duration,
};

const CHILD: &str = "PG_LEASE_FIXTURE_CHILD";
const ARGS: &str = "PG_LEASE_FIXTURE_ARGS";
const ROOT: &str = "PG_LEASE_FIXTURE_ROOT";
const EXE: &str = "PG_LEASE_FIXTURE_EXE";
const OTHER_RUN: &str = "run-second";
const ITEM: &str = "demo:ONE";

/// A fresh l1 registration can use its working pg client in either Keeper mode.
#[test]
fn l1_batch_claim_uses_legacy_client_with_either_keeper_setting() {
    for enabled in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let tools = path.join("bin");
        fs::create_dir(&tools).unwrap();
        write_keeper_fixtures(&tools);
        item(&tools, "fixture-holder", 7, LEASE);
        fs::write(tools.join("item"), r#"{"work_exists":{"lanes":[]}}"#).unwrap();
        write_private_executable(tools.join("plangraph"), "#!/bin/sh\nexit 91\n");
        let mut environment = crate::test_python::command();
        configure_client(path, &mut environment);
        environment
            .env(FIXTURE, &tools)
            .env("PG_LAUNCH_CLAIM_RUN_BOUND", if enabled { "1" } else { "0" })
            .env("PG_LAUNCH_CLAIM_ROLE", "l1")
            .env("PG_TOKEN_FILE", tools.join("token"));
        let _repo = seed_batch(path);
        run_phase(path, &environment, "http://127.0.0.1", "claim");
        assert_eq!(
            fs::read_to_string(tools.join("lease-calls")).unwrap(),
            "claim-batch \n"
        );
        let receipt = chain_record::read::<Admission>(&path.join("state"), RUN)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.detail.epochs[ITEM], 7);
        assert!(!receipt.detail.run_bound);
    }
}

/// Verify the saved run ID reaches the child commands even when loopback is unavailable.
#[test]
fn batch_lease_commands_keep_the_run_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let tools = path.join("bin");
    fs::create_dir(&tools).unwrap();
    write_keeper_fixtures(&tools);
    item(&tools, "fixture-holder", 7, LEASE);
    fs::write(tools.join("item"), r#"{"work_exists":{"lanes":[]}}"#).unwrap();
    let mut environment = crate::test_python::command();
    configure_client(path, &mut environment);
    environment
        .env(FIXTURE, &tools)
        .env("PG_LAUNCH_CLAIM_RUN_BOUND", "1")
        .env("PG_LAUNCH_CLAIM_ROLE", "spawner")
        .env("PG_TOKEN_FILE", tools.join("token"));
    run_batch(path, &environment, "http://127.0.0.1");
    assert_eq!(
        fs::read_to_string(tools.join("lease-calls")).unwrap(),
        format!("claim-batch {RUN}\nheartbeat-batch {RUN}\nrelease {RUN}\n")
    );
}

/// Capture the actual HTTP bodies across independent registration and maintenance processes.
#[test]
fn batch_lease_requests_keep_the_run_after_restart() {
    let Some(listener) = loopback() else {
        return;
    };
    let url = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let keeper = std::thread::spawn(move || capture_requests(listener));
    let fixture = tempfile::tempdir().unwrap();
    let runtime = seed_client(
        fixture.path(),
        "fixture-token",
        &crate::test_python::command(),
    );
    run_batch(fixture.path(), &runtime, &url);
    assert_eq!(
        keeper.join().unwrap(),
        [
            ("claim_batch".into(), json!({"keys":[ITEM],"run_id":RUN})),
            (
                "heartbeat_batch".into(),
                json!({"claims":[{"key":ITEM,"epoch":7}],"run_id":RUN})
            ),
            ("release".into(), json!({"key":ITEM,"epoch":7,"run_id":RUN})),
        ]
    );
}

/// Verify the same spawner's client against the enabled native PostgreSQL Keeper.
#[test]
fn postgres_spawner_batch_claims_renews_and_releases_after_restart() {
    let Some(database) = keeper_postgres::command() else {
        return;
    };
    if loopback().is_none() {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("keeper.json");
    let ready = root.path().join("ready.json");
    let cursor = root.path().join("cursor.json");
    let schema = pg_worker_core::run::record::new_run_id().replace('-', "_");
    let settings = json!({
        "bind":"127.0.0.1:0","pg_schema":schema,"spawner_claims_enabled":true
    });
    let file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&config)
        .unwrap();
    serde_json::to_writer(file, &settings).unwrap();
    let admin = |args: &[&str]| {
        let mut command = Command::new(database.get_program());
        crate::test_python::copy_command_env(&database, &mut command);
        let output = execute(
            command
                .args(["-m", "plangraph.keeper.cli", "--config"])
                .arg(&config)
                .arg("admin")
                .args(args),
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .find_map(|line| {
                line.split_once("token (shown once): ")
                    .map(|(_, value)| value.to_owned())
            })
            .expect("fixture login was minted")
    };
    let router = admin(&["init", "--router", "fixture-router"]);
    let login = admin(&[
        "add-principal",
        "fixture-holder",
        "--role",
        "spawner",
        "--projects",
        "demo",
    ]);
    let runtime = seed_client(root.path(), &login, &database);
    let mut command = child("keeper");
    crate::test_python::copy_command_env(&database, &mut command);
    command.env(
        ARGS,
        [
            "serve-merge-refresh",
            "--config",
            config.to_str().unwrap(),
            "--cursor-state",
            cursor.to_str().unwrap(),
            "--ready-file",
            ready.to_str().unwrap(),
            "--python",
            database.get_program().to_str().unwrap(),
        ]
        .join("\n"),
    );
    let start_daemon = || {
        let mut daemon = test_process::start(&command, Streams::Live).unwrap();
        let until = Instant::now() + Duration::from_secs(25);
        while !ready.is_file() {
            assert!(!daemon.exited().unwrap(), "Keeper exited before readiness");
            test_process::checkpoint(until).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        }
        let endpoint: Value = serde_json::from_slice(&fs::read(&ready).unwrap()).unwrap();
        let url = format!("http://127.0.0.1:{}", endpoint["port"].as_u64().unwrap());
        (daemon, url)
    };
    let (mut daemon, url) = start_daemon();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let authorization = format!("Bearer {router}");
    let show = |url: &str| -> Value {
        let mut response = agent
            .get(format!("{url}/v1/show?key={ITEM}&fmt=json"))
            .header("Authorization", &authorization)
            .call()
            .unwrap();
        serde_json::from_reader(response.body_mut().as_reader()).unwrap()
    };
    let definition = json!({"items":[{"project":"demo","id":"ONE","title":"Fixture",
            "description":"Why: test an acquisition.\nHow: run a batch.",
            "done_criteria":"The original lease was returned."}]});
    agent
        .post(format!("{url}/v1/create_items?fmt=json"))
        .header("Authorization", &authorization)
        .header("Content-Type", "application/json")
        .send(definition.to_string())
        .unwrap();
    let repo = seed_batch(root.path());
    run_phase(root.path(), &runtime, &url, "claim");
    run_phase(root.path(), &runtime, &url, "competing");
    daemon.stop().unwrap();
    fs::remove_file(&ready).unwrap();
    let mut disabled = settings;
    disabled["spawner_claims_enabled"] = json!(false);
    fs::write(&config, disabled.to_string()).unwrap();
    let (mut daemon, url) = start_daemon();

    let worker = admin(&[
        "add-principal",
        "fixture-writer",
        "--role",
        "worker",
        "--projects",
        "demo",
    ]);
    drop(worker);
    for (verb, body) in [
        ("delegate", json!({"key":ITEM,"worker":"fixture-writer"})),
        (
            "add_evidence",
            json!({"key":ITEM,"epoch":1,"kind":"decision","ref":{"id":"D-1"}}),
        ),
        (
            "heartbeat",
            json!({"key":ITEM,"epoch":1,"run_id":OTHER_RUN}),
        ),
    ] {
        let result = agent
            .post(format!("{url}/v1/{verb}?fmt=json"))
            .header("Authorization", format!("Bearer {login}"))
            .header("Content-Type", "application/json")
            .send(body.to_string());
        assert!(
            matches!(result, Err(ureq::Error::StatusCode(403))),
            "{verb}: {result:?}"
        );
    }
    let admission = chain_record::read::<Admission>(&root.path().join("state"), RUN)
        .unwrap()
        .unwrap();
    let before = show(&url);
    assert_eq!(before["epoch"], admission.detail.epochs[ITEM]);
    let lease = |item: &Value| {
        chrono::DateTime::parse_from_rfc3339(item["lease_until"].as_str().unwrap()).unwrap()
    };
    // Keeper records leases at whole-second resolution.
    std::thread::sleep(Duration::from_secs(1));
    run_phase(root.path(), &runtime, &url, "renew");
    let renewed = show(&url);
    assert_eq!(renewed["epoch"], admission.detail.epochs[ITEM]);
    assert!(lease(&renewed) > lease(&before), "{before} -> {renewed}");
    run_phase(root.path(), &runtime, &url, "release");
    drop(repo);
    assert_eq!(show(&url)["state"], "open");
    daemon.stop().unwrap();
}

/// Use the linked production Keeper entry or perform one spawner lifecycle phase.
#[test]
#[ignore = "isolated child for the batch lease fixtures"]
fn lease_fixture_child() {
    let phase = std::env::var(CHILD).unwrap();
    if phase == "keeper" {
        let args = std::env::var(ARGS)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        std::process::exit(plangraph_cli::keeper_policy::run(&args));
    }
    let root = PathBuf::from(std::env::var_os(ROOT).unwrap());
    let state = root.join("state");
    let path = run_dir(&state, RUN).unwrap().join("record.json");
    let saved_card: Value =
        serde_json::from_slice(&fs::read(root.join("card.json")).unwrap()).unwrap();
    match phase.as_str() {
        "claim" => {
            register(&state, &saved_card, PROMPT, RUN).unwrap();
        }
        "competing" => {
            let receipt = chain_record::read::<Admission>(&state, RUN)
                .unwrap()
                .unwrap();
            let service = services(
                receipt.common.repository,
                &receipt.common.batch_id,
                receipt.detail.base_commit,
                OTHER_RUN,
                state,
            );
            let answer = service
                .request_claim(&[ITEM.into()], &Services::new_claim_request(true), None)
                .unwrap();
            assert!(answer.grants.is_empty());
            assert!(answer.refusal.is_some_and(|refusal| matches!(
                refusal,
                crate::native_writer_host::batch_services::ClaimRefusal::Collision(_)
            )));
        }
        "renew" | "release" => {
            let mut record = pg_spawnd::record_file::read_json(&path).unwrap();
            if phase == "renew" {
                record["pid"] = json!(std::process::id());
            } else {
                record["status"] = json!("cancelled");
                record["ended"] = json!(chrono::Utc::now().timestamp());
            }
            fs::write(&path, record.to_string()).unwrap();
            crate::native_writer_host::claim_watch::maintain_batch_claim(&state, RUN, &path)
                .unwrap();
            let receipt = chain_record::read::<Admission>(&state, RUN)
                .unwrap()
                .unwrap();
            assert_eq!(
                receipt.common.state,
                if phase == "renew" {
                    "admitted"
                } else {
                    "released"
                }
            );
        }
        _ => panic!("unknown lease fixture phase"),
    }
}

/// Select a single child phase with all process-local Keeper state freshly initialized.
fn child(phase: &str) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    let module = module_path!().split_once("::").unwrap().1;
    command
        .args([
            "--ignored",
            "--nocapture",
            "--exact",
            &format!("{module}::lease_fixture_child"),
        ])
        .env(CHILD, phase);
    command
}

/// Point both client entry points at the real embedded Keeper CLI.
fn seed_client(root: &Path, token: &str, runtime: &Command) -> Command {
    let tools = root.join("bin");
    fs::create_dir(&tools).unwrap();
    let module = module_path!().split_once("::").unwrap().1;
    write_private_executable(
        tools.join("plangraph"),
        format!(
            r#"#!/bin/sh
test "$1" = keeper-policy || exit 89
shift
PG_LEASE_FIXTURE_ARGS=$(printf '%s\n' "$@")
export PG_LEASE_FIXTURE_ARGS PG_LEASE_FIXTURE_CHILD=keeper
output=$(mktemp)
"$PG_LEASE_FIXTURE_EXE" --ignored --nocapture --exact '{module}::lease_fixture_child' >"$output"
rc=$?
sed '1,2d' "$output"
rm -f "$output"
exit "$rc"
"#
        ),
    );
    write_private_executable(
        tools.join("pg"),
        "#!/bin/sh\nexec \"${0%/*}/plangraph\" keeper-policy client -- \"$@\"\n",
    );
    let token_file = root.join("lease-login");
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&token_file)
        .unwrap();
    file.write_all(token.as_bytes()).unwrap();
    let mut environment = Command::new(runtime.get_program());
    crate::test_python::copy_command_env(runtime, &mut environment);
    configure_client(root, &mut environment);
    environment
        .env("PG_KEEPER_PYTHON", runtime.get_program())
        .env("PG_TOKEN_FILE", token_file);
    environment
}

/// Isolate fixture commands and login selection from the host.
fn configure_client(root: &Path, environment: &mut Command) {
    let inherited = environment
        .get_envs()
        .find_map(|(key, value)| (key == "PATH").then_some(value).flatten())
        .unwrap();
    let path = std::env::join_paths(
        [root.join("bin")]
            .into_iter()
            .chain(std::env::split_paths(inherited)),
    )
    .unwrap();
    environment
        .env("PATH", path)
        .env(EXE, std::env::current_exe().unwrap())
        .env("PLANGRAPH_HOST_NAME", "fixture-worker")
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env_remove("PG_CONFIG")
        .env_remove("PG_CLAIM_RUN_ID")
        .env_remove("PLANGRAPH_BUILD_MOUNTS");
}

/// Register once, then run each watcher pass in a new process against the same saved receipt.
fn run_batch(root: &Path, environment: &Command, url: &str) {
    let _repo = seed_batch(root);
    for phase in ["claim", "renew", "release"] {
        run_phase(root, environment, url, phase);
    }
}

fn seed_batch(root: &Path) -> tempfile::TempDir {
    let repo = git_test_support::main_checkout();
    fs::write(root.join("card.json"), card(repo.path()).to_string()).unwrap();
    repo
}

fn run_phase(root: &Path, environment: &Command, url: &str, phase: &str) {
    let mut command = child(phase);
    crate::test_python::copy_command_env(environment, &mut command);
    let output = execute(command.env("PG_URL", url).env(ROOT, root));
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(report.contains("1 passed"), "{phase}: {report}");
}

/// Keep command timeouts and child cleanup local to the fixture.
fn execute(command: &mut Command) -> std::process::Output {
    let output = test_process::execute(
        command,
        Instant::now() + Duration::from_secs(35),
        Streams::Capture,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// Report the sandbox's socket refusal without masking unexpected network errors.
fn loopback() -> Option<TcpListener> {
    match TcpListener::bind("127.0.0.1:0") {
        Ok(listener) => Some(listener),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            eprintln!("SKIP batch lease HTTP fixture: {error}");
            None
        }
        Err(error) => panic!("bind batch lease HTTP fixture: {error}"),
    }
}

/// Record lease writes and answer the production client's registration and watcher requests.
fn capture_requests(listener: TcpListener) -> Vec<(String, Value)> {
    let until = Instant::now() + Duration::from_secs(35);
    let mut writes = Vec::new();
    let grant = json!({"key":ITEM,"epoch":7,"state":"claimed","claimed_by":"fixture-holder",
        "lease_until":LEASE,"updated_at":"r1","work_exists":{"lanes":[]}});
    while writes.len() < 3 {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                test_process::checkpoint(until).unwrap();
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(error) => panic!("accept lease fixture request: {error}"),
        };
        let (verb, body, mut stream) = read_request(stream);
        let response = match verb.as_str() {
            "health" => json!({"claim_preflight_s":5}),
            "show" => json!({"work_exists":{"lanes":[]}}),
            "whoami" => json!({"name":"fixture-holder","role":"spawner"}),
            "snapshot" => json!({"items":[grant]}),
            "claim_batch" => {
                let mut claim = grant.clone();
                claim["run_id"] = json!(RUN);
                json!({"results":[claim]})
            }
            "heartbeat_batch" => json!({"results":[grant]}),
            "release" => json!({"key":ITEM,"state":"open"}),
            _ => panic!("unexpected fixture request {verb}"),
        }
        .to_string();
        if let Some(body) = body {
            writes.push((verb, body));
        }
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
    }
    writes
}

/// Read the serialized JSON body and route from one actual HTTP request.
fn read_request(stream: TcpStream) -> (String, Option<Value>, TcpStream) {
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut request = BufReader::new(stream);
    let mut line = String::new();
    request.read_line(&mut line).unwrap();
    let verb = line
        .split_whitespace()
        .nth(1)
        .unwrap()
        .split('?')
        .next()
        .unwrap()
        .strip_prefix("/v1/")
        .unwrap()
        .to_owned();
    let mut length = 0;
    loop {
        line.clear();
        assert!(request.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" {
            break;
        }
        if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().unwrap();
            }
        }
    }
    let mut bytes = vec![0; length];
    request.read_exact(&mut bytes).unwrap();
    let body = (!bytes.is_empty()).then(|| serde_json::from_slice(&bytes).unwrap());
    (verb, body, request.into_inner())
}
