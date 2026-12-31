//! Drive registration and claim maintenance across process boundaries with the native Keeper client.
use super::*;
use crate::keeper_postgres;
use pg_worker_core::test_process::{self, Streams};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::OpenOptionsExt,
    sync::mpsc,
    time::Duration,
};

const CHILD: &str = "PG_LEASE_FIXTURE_CHILD";
const ARGS: &str = "PG_LEASE_FIXTURE_ARGS";
const ROOT: &str = "PG_LEASE_FIXTURE_ROOT";
const EXE: &str = "PG_LEASE_FIXTURE_EXE";
const OTHER_RUN: &str = "run-second";
const ITEM: &str = "demo:ONE";
const SURVIVOR: &str = "demo:TWO";

#[path = "batch_lease_http_regression_tests.rs"]
mod http_regressions;

#[path = "batch_claim_maintenance_tests.rs"]
mod maintenance;

/// An l1 batch uses its legacy client throughout the lease lifecycle in either Keeper mode.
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
        for phase in ["renew", "release"] {
            run_phase(path, &environment, "http://127.0.0.1", phase);
        }
        assert_eq!(
            fs::read_to_string(tools.join("lease-calls")).unwrap(),
            "claim-batch \nheartbeat-batch \nrelease \n"
        );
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
    let item_path = tools.join("item");
    let mut live: Value = serde_json::from_slice(&fs::read(&item_path).unwrap()).unwrap();
    fs::write(item_path, r#"{"work_exists":{"lanes":[]}}"#).unwrap();
    let live_path = tools.join("live-item");
    let mut environment = crate::test_python::command();
    configure_client(path, &mut environment);
    environment
        .env(FIXTURE, &tools)
        .env("PG_LAUNCH_CLAIM_RUN_BOUND", "1")
        .env("PG_LAUNCH_CLAIM_ROLE", "spawner")
        .env("PG_TOKEN_FILE", tools.join("token"));
    let _repo = seed_batch(path);
    let url = "http://127.0.0.1";
    live["claim_run_id"] = json!(OTHER_RUN);
    fs::write(&live_path, live.to_string()).unwrap();
    run_phase(path, &environment, url, "refused-claim");
    assert_eq!(
        fs::read_to_string(tools.join("lease-calls")).unwrap(),
        format!("claim-batch {RUN}\nrelease {RUN}\n")
    );
    live["claim_run_id"] = json!(RUN);
    fs::write(&live_path, live.to_string()).unwrap();
    fs::remove_file(tools.join("lease-calls")).unwrap();
    for phase in ["claim", "renew", "release"] {
        run_phase(path, &environment, url, phase);
    }
    assert_eq!(
        fs::read_to_string(tools.join("lease-calls")).unwrap(),
        format!("claim-batch {RUN}\nheartbeat-batch {RUN}\nrelease {RUN}\n")
    );
}

/// Capture the Keeper writes from a single lifecycle or independent batch phases.
fn recorded_lease_requests(
    fail_first_identity: bool,
    redirect: Option<(u16, String)>,
    run: impl FnOnce(&Path, &Command, &str),
) -> Vec<(String, Value)> {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind batch lease HTTP fixture");
    let url = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let keeper =
        std::thread::spawn(move || capture_requests(listener, fail_first_identity, redirect));
    let fixture = tempfile::tempdir().unwrap();
    let runtime = seed_client(
        fixture.path(),
        "fixture-token",
        &crate::test_python::command(),
    );
    run(fixture.path(), &runtime, &url);
    keeper.join().unwrap()
}

/// Capture the actual HTTP bodies across independent registration and maintenance processes.
#[test]
fn batch_lease_requests_keep_the_run_after_restart() {
    assert_eq!(
        recorded_lease_requests(false, None, run_batch),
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

/// The single writer uses the same Keeper client and keeps its ID through renewal and return.
#[test]
fn scope_claim_single_lease_requests_keep_the_run() {
    let claim = json!({"key":ITEM,"run_id":RUN});
    let epoch = json!({"key":ITEM,"epoch":7,"run_id":RUN});
    let expected = [
        ("claim", claim),
        ("heartbeat", epoch.clone()),
        ("release", epoch),
    ];
    let actual = recorded_lease_requests(false, None, |root, runtime, url| {
        let _repo = seed_batch(root);
        run_phase(root, runtime, url, "single");
    });
    assert_eq!(actual, expected.map(|(verb, body)| (verb.into(), body)));
}

/// Verify single and mixed-roster maintenance against the native PostgreSQL Keeper.
#[test]
fn postgres_spawner_batch_claims_renews_and_releases_after_restart() {
    exercise_postgres_watcher(false);
    exercise_postgres_watcher(true);
}

/// Run single and mixed-roster maintenance against the disposable Keeper service.
fn exercise_postgres_watcher(paired: bool) {
    let Some(database) = keeper_postgres::command() else {
        return;
    };
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind PostgreSQL batch lease fixture");
    let root = tempfile::tempdir().unwrap();
    // Keeper's lane guard needs a known branch inventory for demo. Give that
    // checkout no remote so claim preflight stays local.
    let keeper_repo = git_test_support::main_checkout();
    let config = root.path().join("keeper.json");
    let ready = root.path().join("ready.json");
    let cursor = root.path().join("cursor.json");
    let schema = pg_worker_core::run::record::new_run_id().replace('-', "_");
    let settings = json!({
        "bind":"127.0.0.1:0","pg_schema":schema,"spawner_claims_enabled":true,
        "repos":{"demo":{"path":keeper_repo.path(),"ref":"refs/remotes/origin/main"}}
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
        .http_status_as_error(false)
        .build()
        .into();
    let authorization = format!("Bearer {router}");
    let show = |url: &str, key: &str| {
        let path = format!("/v1/show?key={key}&fmt=json");
        let response = agent
            .get(format!("{url}{path}"))
            .header("Authorization", &authorization)
            .call();
        KeeperReply::read(path, response)
    };
    // Keeper validates reachability to a goal when it creates the lane.
    let mut definition = json!({"items":[{
        "project":"demo","id":"ONE","kind":"lane","title":"Fixture batch lane",
        "review_tier":"standard","description":"Why: exercise a batch lease.\nHow: run the batch across a restart.",
        "done_criteria":"The original lease was returned."
    }, {
        "project":"demo","id":"GOAL","kind":"goal","title":"Verify the batch lifecycle",
        "description":"Why: verify lease maintenance.\nHow: complete the fixture lane.",
        "depends_on":[ITEM]
    }]});
    let mut created_keys = vec![ITEM, "demo:GOAL"];
    if paired {
        definition["items"][1]["depends_on"] = json!([ITEM, SURVIVOR]);
        let mut survivor = definition["items"][0].clone();
        survivor["id"] = json!("TWO");
        definition["items"].as_array_mut().unwrap().push(survivor);
        created_keys.push(SURVIVOR);
    }
    let create = "/v1/create_items?fmt=json";
    let response = agent
        .post(format!("{url}{create}"))
        .header("Authorization", &authorization)
        .header("Content-Type", "application/json")
        .send(definition.to_string());
    let created = KeeperReply::read(create.into(), response);
    assert_eq!(
        created.expect_json(200)["created"],
        json!(created_keys),
        "{created}"
    );
    let repo = seed_batch(root.path());
    let run = |url: &str, phase| {
        run_phase_recording(root.path(), &runtime, &listener, &agent, url, phase);
    };
    run(&url, if paired { "claim-pair" } else { "claim" });
    run(&url, "competing");
    if paired {
        run(&url, "maintain-live");
    }
    daemon.stop().unwrap();
    fs::remove_file(&ready).unwrap();
    let mut disabled = settings;
    disabled["spawner_claims_enabled"] = json!(false);
    fs::write(&config, disabled.to_string()).unwrap();
    let (mut daemon, url) = start_daemon();

    admin(&[
        "add-principal",
        "fixture-writer",
        "--role",
        "worker",
        "--projects",
        "demo",
    ]);
    let admission = chain_record::read::<Admission>(&root.path().join("state"), RUN)
        .unwrap()
        .unwrap();
    assert!(
        admission.detail.run_bound,
        "expected a run-bound admission for {RUN}"
    );
    let epoch = admission.detail.epochs[ITEM];
    for (verb, body) in [
        ("delegate", json!({"key":ITEM,"worker":"fixture-writer"})),
        (
            "add_evidence",
            json!({"key":ITEM,"epoch":epoch,"kind":"decision","ref":{"id":"D-1"}}),
        ),
        (
            "heartbeat",
            json!({"key":ITEM,"epoch":epoch,"run_id":OTHER_RUN}),
        ),
    ] {
        let path = format!("/v1/{verb}?fmt=json");
        let response = agent
            .post(format!("{url}{path}"))
            .header("Authorization", format!("Bearer {login}"))
            .header("Content-Type", "application/json")
            .send(body.to_string());
        KeeperReply::read(path, response).expect_json(403);
    }
    let lease = |reply: &KeeperReply| {
        let item = reply.expect_json(200);
        assert_eq!(item["epoch"], epoch, "{reply}");
        item["lease_until"]
            .as_str()
            .and_then(|lease| chrono::DateTime::parse_from_rfc3339(lease).ok())
            .unwrap_or_else(|| panic!("missing or invalid lease_until: {reply}"))
    };
    let before = show(&url, ITEM);
    let before_lease = lease(&before);
    // Keeper records leases at whole-second resolution.
    std::thread::sleep(Duration::from_secs(1));
    run(&url, "renew");
    let renewed = show(&url, ITEM);
    assert!(lease(&renewed) > before_lease, "{before} -> {renewed}");
    if paired {
        let path = "/v1/park?fmt=json";
        let response = agent
            .post(format!("{url}{path}"))
            .header("Authorization", &authorization)
            .header("Content-Type", "application/json")
            .send(json!({"card":ITEM,"epoch":epoch,"exit_class":"check_fail"}).to_string());
        let parked = KeeperReply::read(path.into(), response);
        assert_eq!(parked.status, 204, "{parked}");
        assert_parked(&show(&url, ITEM), epoch);
        let survivor = show(&url, SURVIVOR);
        assert_eq!(survivor.expect_json(200)["claim_run_id"], RUN, "{survivor}");
        run(&url, "maintain-released");
        run_phase(root.path(), &runtime, &url, "maintain-released");
        assert_parked(&show(&url, ITEM), epoch);
        let released = show(&url, SURVIVOR);
        assert_eq!(released.expect_json(200)["state"], "open", "{released}");
        assert_eq!(
            released.expect_json(200)["epoch"],
            admission.detail.epochs[SURVIVOR],
            "{released}"
        );
    } else {
        run(&url, "release");
        let released = show(&url, ITEM);
        assert_eq!(released.expect_json(200)["state"], "open", "{released}");
    }
    drop(repo);
    daemon.stop().unwrap();
}

/// A parked item still has its original epoch and has no current claim binding.
fn assert_parked(reply: &KeeperReply, epoch: u64) {
    let item = reply.expect_json(200);
    assert_eq!(item["state"], "parked", "{reply}");
    assert_eq!(item["epoch"], epoch, "{reply}");
    assert_eq!(item.get("claimed_by"), Some(&Value::Null), "{reply}");
    assert_eq!(item.get("lease_until"), Some(&Value::Null), "{reply}");
    assert!(item.get("claim_run_id").is_none(), "{reply}");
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
    if let Some(expected) = phase.strip_prefix("maintain-") {
        maintenance::run_pass(&state, &path, expected);
        return;
    }
    let saved_card: Value =
        serde_json::from_slice(&fs::read(root.join("card.json")).unwrap()).unwrap();
    match phase.as_str() {
        "retry-identity" => {
            use pg_spawnd::lane_claim::Verb;
            let call = pg_spawnd::lane_keeper::login(Some(RUN)).unwrap();
            assert_eq!(call(Verb::Release(ITEM, 7)).unwrap()["key"], ITEM);
        }
        "single" => {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut record = json!({"run_id":RUN,"run_kind":"native-codex","status":"running"});
            crate::native_writer_host::commands::mark_process(&mut record);
            let card = json!({"lane_admitted":true,"item_keys":[ITEM]});
            let claims =
                crate::native_writer_host::commands::claim_run(&path, &card, &mut record).unwrap();
            fs::write(&path, record.to_string()).unwrap();
            crate::native_writer_host::claim_watch::maintain_single_claim(RUN, &path).unwrap();
            claims.release();
        }
        "claim" => {
            register(&state, &saved_card, PROMPT, RUN).unwrap();
        }
        "claim-pair" => {
            // Launch registration admits one item. Seed a mixed admission from real Keeper grants.
            let base = saved_card["batch_steps"]["base"].as_str().unwrap();
            fs::create_dir_all(&state).unwrap();
            let service = services(
                "example/repo".into(),
                "fixture",
                base.into(),
                RUN,
                state.clone(),
            );
            let items = [ITEM.into(), SURVIVOR.into()];
            let answer = service
                .request_claim(&items, &Services::new_claim_request(true), None)
                .unwrap();
            assert!(answer.refusal.is_none(), "{answer:?}");
            assert_eq!(answer.grants.len(), items.len());
            assert!(answer.grants.iter().all(|grant| grant.run_bound));
            let roster: Vec<_> = answer
                .grants
                .iter()
                .map(|grant| (grant.key.as_str(), grant.epoch))
                .collect();
            maintenance::seed_admission(&state, &roster, base);
        }
        "refused-claim" => {
            let error = register(&state, &saved_card, PROMPT, RUN).unwrap_err();
            assert!(
                error.contains("run differs from the recorded grant"),
                "{error}"
            );
            assert!(chain_record::read::<Admission>(&state, RUN)
                .unwrap()
                .is_none());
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

/// Launch an isolated phase with the configured fixture login and endpoint.
fn phase_command(root: &Path, environment: &Command, url: &str, phase: &str) -> Command {
    let mut command = child(phase);
    crate::test_python::copy_command_env(environment, &mut command);
    command.env("PG_URL", url).env(ROOT, root);
    command
}

/// Require the isolated child to have run exactly the requested phase.
fn run_phase(root: &Path, environment: &Command, url: &str, phase: &str) {
    let output = execute(&mut phase_command(root, environment, url, phase));
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(report.contains("1 passed"), "{phase}: {report}");
}

/// Keep each real Keeper response available when the client drops HTTP details.
fn run_phase_recording(
    root: &Path,
    environment: &Command,
    listener: &TcpListener,
    agent: &ureq::Agent,
    keeper: &str,
    phase: &str,
) {
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let command = phase_command(root, environment, &endpoint, phase);
    let (output, replies) = record_requests(listener, &command, |stream| {
        forward_request(stream, agent, keeper)
    });
    let transcript = replies
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let output = output.unwrap_or_else(|error| panic!("{phase}: {error}\n{transcript}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success()
            && stdout.contains("1 passed")
            && !replies.is_empty()
            && replies.iter().all(|reply| reply.status == 200),
        "{phase}: {}\n{stdout}\n{}\n{transcript}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Serve an isolated watcher child and retain all requests, including on failure.
fn record_requests<T: Send>(
    listener: &TcpListener,
    command: &Command,
    mut respond: impl FnMut(TcpStream) -> T + Send,
) -> (std::io::Result<std::process::Output>, Vec<T>) {
    listener.set_nonblocking(true).unwrap();
    std::thread::scope(|scope| {
        let (running, stop) = mpsc::channel::<()>();
        let relay = scope.spawn(move || {
            let mut replies = Vec::new();
            loop {
                match listener.accept() {
                    Ok((stream, _)) => replies.push(respond(stream)),
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if stop.recv_timeout(Duration::from_millis(10))
                            != Err(mpsc::RecvTimeoutError::Timeout)
                        {
                            return replies;
                        }
                    }
                    Err(error) => panic!("accept Keeper request: {error}"),
                }
            }
        });
        let output = capture(command);
        drop(running);
        (output, relay.join().unwrap())
    })
}

/// Forward the actual JSON requests, including login and retry headers, to Keeper.
fn forward_request(stream: TcpStream, agent: &ureq::Agent, keeper: &str) -> KeeperReply {
    let (request, mut stream) = LeaseRequest::read(stream);
    let mut upstream = ureq::http::Request::builder()
        .method(request.method.as_str())
        .uri(format!("{keeper}{}", request.path));
    for (name, value) in request.headers {
        upstream = upstream.header(name.as_str(), value.as_str());
    }
    let response = agent.run(upstream.body(request.body).unwrap());
    let reply = KeeperReply::read(request.path, response);
    let reason = ureq::http::StatusCode::from_u16(reply.status)
        .unwrap()
        .canonical_reason()
        .unwrap_or("");
    // A timed-out client may close its socket before a reply arrives. Keep the reply either way.
    let _ = write!(
        stream,
        "HTTP/1.1 {} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        reply.status,
        reply.body.len(),
        reply.body
    );
    reply
}

struct KeeperReply {
    path: String,
    status: u16,
    body: String,
}

impl KeeperReply {
    /// Read the body before asserting on the status so a refusal carries its reason.
    fn read(path: String, response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Self {
        let mut response = response.unwrap_or_else(|error| panic!("{path}: {error}"));
        let status = response.status().as_u16();
        let body = response
            .body_mut()
            .read_to_string()
            .unwrap_or_else(|error| panic!("{path}: HTTP {status}: cannot read body: {error}"));
        Self { path, status, body }
    }

    /// Check both the HTTP result and the format of the response payload.
    fn expect_json(&self, status: u16) -> Value {
        assert_eq!(self.status, status, "{self}");
        serde_json::from_str(&self.body).unwrap_or_else(|error| panic!("{self}: {error}"))
    }
}

impl std::fmt::Display for KeeperReply {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(output, "{}: HTTP {}: {}", self.path, self.status, self.body)
    }
}

/// Collect both child streams before interpreting its test result.
fn capture(command: &Command) -> std::io::Result<std::process::Output> {
    test_process::execute(
        command,
        Instant::now() + Duration::from_secs(35),
        Streams::Capture,
    )
}

/// Keep command timeouts and child cleanup local to the fixture.
fn execute(command: &mut Command) -> std::process::Output {
    let output = capture(command).unwrap();
    assert!(
        output.status.success(),
        "{}\n{}\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

/// Record lease writes and answer the production client's registration and watcher requests.
fn capture_requests(
    listener: TcpListener,
    mut fail_first_identity: bool,
    redirect: Option<(u16, String)>,
) -> Vec<(String, Value)> {
    let until = Instant::now() + Duration::from_secs(35);
    let mut writes = Vec::new();
    let grant = json!({"key":ITEM,"epoch":7,"state":"claimed","claimed_by":"fixture-holder","claim_run_id":RUN,
        "lease_until":LEASE,"updated_at":"r1","work_exists":{"lanes":[]}});
    let mut lease = grant.clone();
    lease["run_id"] = json!(RUN);
    loop {
        let stream = match listener.accept() {
            Ok((stream, _)) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                test_process::checkpoint(until).unwrap();
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            Err(error) => panic!("accept lease fixture request: {error}"),
        };
        let (request, mut stream) = LeaseRequest::read(stream);
        let verb = request
            .path
            .split('?')
            .next()
            .unwrap()
            .strip_prefix("/v1/")
            .unwrap();
        if let Some((status, location)) = redirect.as_ref().filter(|_| request.method == "POST") {
            writes.push((verb.into(), serde_json::from_slice(&request.body).unwrap()));
            write!(stream, "HTTP/1.1 {status} Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
            break;
        }
        let response = match verb {
            "whoami" if std::mem::take(&mut fail_first_identity) => {
                stream.write_all(b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
                continue;
            }
            "health" => json!({"claim_preflight_s":5}),
            "show" if writes.is_empty() => json!({"work_exists":{"lanes":[]}}),
            "show" => grant.clone(),
            "whoami" => json!({"name":"fixture-holder","role":"spawner"}),
            "snapshot" => json!({"items":[grant]}),
            "claim" | "heartbeat" => lease.clone(),
            "claim_batch" | "heartbeat_batch" => json!({"results":[lease]}),
            "release" => json!({"key":ITEM,"state":"open"}),
            _ => panic!("unexpected fixture request {verb}"),
        }
        .to_string();
        if !request.body.is_empty() {
            writes.push((verb.into(), serde_json::from_slice(&request.body).unwrap()));
        }
        write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).unwrap();
        if verb == "release" {
            break;
        }
    }
    writes
}

struct LeaseRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl LeaseRequest {
    /// Read one request from the native Keeper client or the snapshot reader.
    fn read(stream: TcpStream) -> (Self, TcpStream) {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = BufReader::new(stream);
        let mut line = String::new();
        request.read_line(&mut line).unwrap();
        let mut parts = line.split_whitespace();
        let method = parts.next().unwrap().to_owned();
        let path = parts.next().unwrap().to_owned();
        let mut headers = Vec::new();
        let mut length = 0;
        loop {
            line.clear();
            assert!(request.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            let (name, value) = line.split_once(':').unwrap();
            let value = value.trim();
            let name = name.to_ascii_lowercase();
            match name.as_str() {
                "content-length" => length = value.parse().unwrap(),
                "authorization" | "content-type" | "idempotency-key" => {
                    headers.push((name, value.to_owned()));
                }
                _ => {}
            }
        }
        let mut body = vec![0; length];
        request.read_exact(&mut body).unwrap();
        (
            Self {
                method,
                path,
                headers,
                body,
            },
            request.into_inner(),
        )
    }
}
