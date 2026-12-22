//! Drive the real split-review producer and Keeper against disposable services.
use super::fixture::{copy_runtime, fixture_base, git, Keeper};
#[path = "../../../test_support/review_registry.rs"]
mod review_registry;
#[path = "../../../test_support/spawnd_socket.rs"]
mod spawnd_socket;
use pg_worker_core::{
    executable_test_support::write_private_executable, run::record_io::atomic_write_private,
};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Daemon(Child);
impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Gateway {
    url: String,
    done: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            if !thread::panicking() {
                result.expect("gateway witness fixture failed");
            }
        }
    }
}

/// Serve response-side telemetry for the exact request tags used by the review owner.
fn gateway(state: PathBuf) -> Gateway {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let done = Arc::new(AtomicBool::new(false));
    let stopped = Arc::clone(&done);
    let worker = thread::spawn(move || {
        while !stopped.load(Ordering::Acquire) {
            let (mut stream, _) = match listener.accept() {
                Ok(socket) => socket,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("gateway accept: {error}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut request = String::new();
            let mut reader = BufReader::new(&mut stream);
            reader.read_line(&mut request).unwrap();
            let target = request.split_ascii_whitespace().nth(1).unwrap_or("");
            let reply = target.split_once("sessionTag=").and_then(|(_, query)| {
                let tag = query.split('&').next()?;
                let (run, _) = tag.strip_prefix("plangraph-")?.split_once("-job-")?;
                if !pg_worker_core::run::record::valid_run_id(run) {
                    return None;
                }
                let record: Value = serde_json::from_slice(&fs::read(state.join("runs").join(run).join("record.json")).ok()?).ok()?;
                let attempt = record["attempts"].as_array()?.last()?;
                let model = attempt["leg"]["model"].as_str()?;
                Some(json!([{"sessionTag":tag,"model":model,"status":200,"finishReason":"stop"}]))
            }).unwrap_or_else(|| json!([]));
            let bytes = serde_json::to_vec(&reply).unwrap();
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).unwrap() == 0 || header == "\r\n" {
                    break;
                }
            }
            drop(reader);
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", bytes.len()).unwrap();
            stream.write_all(&bytes).unwrap();
        }
    });
    Gateway {
        url,
        done,
        worker: Some(worker),
    }
}

/// Start a real spawner configured to use only disposable harnesses and the test dispatcher.
fn route(
    keeper: &Keeper,
    state: &Path,
    checkout: &Path,
    gateway: &Gateway,
) -> (spawnd_socket::StderrLog, Daemon, PathBuf) {
    let root = keeper.root.path();
    let config = root.join("route-config/plangraph");
    review_registry::write(config.parent().unwrap(), "owner", state, checkout);
    fs::write(
        config.join("reliability.json"),
        json!({"review_parts":{"max_changed_lines":1}}).to_string(),
    )
    .unwrap();
    let route = root.join("routing-fixture");
    let launch = root.join("launch-fixture");
    let program = root.join("reviewer-fixture");
    write_private_executable(
        &program,
        "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' \"$REVIEW_FIXTURE_FRAME\"\n",
    );
    let specs = [
        ("opencode-go-muse-ember", "muse", "opencode-go/muse-ember"),
        (
            "opencode-go-deepseek-v4-flash",
            "deepseek",
            "opencode-go/deepseek-v4-flash",
        ),
    ];
    let legs = specs.map(|(id, family, model)| {
        json!({"id":id,"family":family,"model":model,
        "reasoning_effort":"max","effort":"max","harness":"opencode","tool_mode":"tools"})
    });
    let plan = json!({"first_leg":legs[0],"legs":legs});
    write_private_executable(&route, format!("#!/bin/sh\nprintf '%s' '{plan}'\n"));
    let provider =
        json!({"provider":{"opencode-go":{"options":{"baseURL":format!("{}/v1", gateway.url)}}}});
    let result = |model: &str, dissent: bool| {
        let verdict = if dissent {
            "FINDING: HIGH negative/sample.rs:1 - fixture dissent\nVERDICT: REQUEST_CHANGES"
        } else {
            "VERDICT: PASS"
        };
        let answer = format!("FILES READ: negative/sample.rs, positive/sample.rs\nHEAD: {}\n{verdict}\nTEST_GAMING: no\n", keeper.head);
        let frame = json!({"type":"result","subtype":"success","is_error":false,"result":answer});
        json!({"argv":[program,"--model",model],"cwd":checkout,"stdin":"review","prompt":"review",
            "env":{"OPENCODE_CONFIG_CONTENT":provider.to_string(),"REVIEW_FIXTURE_FRAME":frame.to_string()}})
    };
    let muse_negative = result(specs[0].2, true);
    let muse_positive = result(specs[0].2, false);
    let deepseek = result(specs[1].2, false);
    write_private_executable(&launch, format!("#!/bin/sh\nrequest=$(cat)\ncase \"$request\" in *muse-ember*) case \"$request\" in *positive/sample.rs*) printf '%s' '{muse_positive}';; *negative/sample.rs*) printf '%s' '{muse_negative}';; *) printf '%s' '{muse_positive}';; esac;; *) printf '%s' '{deepseek}';; esac\n"));
    let token = root.join("route.token");
    atomic_write_private(&token, keeper.dispatcher.as_bytes()).unwrap();
    let installed = Path::new(env!("CARGO_BIN_EXE_plangraph"));
    let bin = installed.parent().unwrap();
    let binary: OsString =
        std::env::var_os("PG_SPAWND_BIN").unwrap_or_else(|| bin.join("pg-spawnd").into());
    let python = super::super::test_python::command();
    let runtime_path = python
        .get_envs()
        .find_map(|(key, value)| {
            (key == "PATH")
                .then_some(value)
                .flatten()
                .map(OsString::from)
        })
        .or_else(|| std::env::var_os("PATH"))
        .unwrap_or_default();
    let path = std::env::join_paths(
        std::iter::once(bin.to_owned()).chain(std::env::split_paths(&runtime_path)),
    )
    .unwrap();
    let socket = spawnd_socket::private_socket(root);
    let mut command = Command::new(binary);
    copy_runtime(&python, &mut command);
    command
        .args(["serve", "--no-scope", "--host-id", "owner", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(state)
        .env("PG_SPAWND_PYTHON", python.get_program())
        .env("XDG_CONFIG_HOME", config.parent().unwrap())
        .env("PATH", path)
        .env("PG_SPAWND_ADAPTER", route)
        .env("PG_SPAWND_LAUNCH_CMD", launch)
        .env("PG_PART_REVIEW_PROOF_ROOT", root.join("proof"))
        .env("PG_URL", format!("http://{}", keeper.address))
        .env("PG_TOKEN_FILE", token)
        .env("PG_OUTBOX", root.join("outbox.jsonl"))
        .env("PLANGRAPH_ENV_FILE", root.join("no-env"))
        .env("OMNIROUTE_BASE_URL", &gateway.url)
        .env("PLANGRAPH_GATEWAY_LOG_TOKEN", "fixture")
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env_remove("PG_SPAWND_INSTALLED_LAUNCHER");
    let (stderr, child) = spawnd_socket::spawn(&mut command, &socket);
    (stderr, Daemon(child), socket)
}

/// Call the daemon over its production MCP socket with a bounded response wait.
fn split(
    socket: &Path,
    daemon: &mut Daemon,
    stderr: &spawnd_socket::StderrLog,
    checkout: &Path,
    keeper: &Keeper,
) -> Value {
    let stream = spawnd_socket::wait_connect(
        socket,
        Duration::from_secs(10),
        Some((&mut daemon.0, stderr)),
    );
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .unwrap();
    let mut client = BufReader::new(stream);
    let mut exchange = |request: Value| -> Value {
        writeln!(client.get_mut(), "{request}").unwrap();
        if request.get("id").is_none() {
            return Value::Null;
        }
        loop {
            let mut line = String::new();
            assert!(client.read_line(&mut line).unwrap() > 0, "MCP returned EOF");
            let reply: Value = serde_json::from_str(&line).unwrap();
            if reply["id"] == request["id"] {
                return reply;
            }
        }
    };
    let init = exchange(
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
        "protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"credit-fixture","version":"1"}}}),
    );
    assert!(init["result"].is_object(), "{init}");
    exchange(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
    let reply = exchange(
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
        "name":"plangraph_agent_spawn","arguments":{"role":"review","prompt":"review","wait_seconds":95,
            "writer_families":["openai"],"verbose":true,"card":{"item_key":"demo:REVIEW","item_keys":["demo:REVIEW","demo:PASS"],
            "estimate_tokens":1000,"review_parts":true,"review_checkout":checkout,"cwd":checkout,
            "diff_ref":{"repo_id":"demo","base_sha":keeper.base,"head_sha":keeper.head}}}}}),
    );
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    serde_json::from_str(text).unwrap()
}

/// The detached review checkout inherits the base commit's artifact ignore rule.
#[test]
fn routed_checkout_ignores_the_patch_artifact() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("repo");
    let checkout = tmp.path().join("checkout");
    let base = fixture_base(&repo, true);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "--detach",
            checkout.to_str().unwrap(),
            &base,
        ],
    );
    git(
        &checkout,
        &[
            "check-ignore",
            "--quiet",
            "--",
            "out/plangraph-review-fixture.patch",
        ],
    );
}

/// Check the stored exact source runs across one negative and one independently accepted item.
pub(super) fn records_two_scoped_decisions() {
    let mut keeper = Keeper::start_routed();
    let root = keeper.root.path();
    let checkout = root.join("review-checkout");
    git(
        &root.join("repo"),
        &[
            "worktree",
            "add",
            "--detach",
            checkout.to_str().unwrap(),
            &keeper.head,
        ],
    );
    let state = root.join("route-state");
    fs::create_dir(&state).unwrap();
    let gateway = gateway(state.clone());
    let (stderr, mut daemon, socket) = route(&keeper, &state, &checkout, &gateway);
    let joined = split(&socket, &mut daemon, &stderr, &checkout, &keeper);
    assert!(joined["part_credit_gap"].is_null(), "{joined}");
    let key = joined["part_credit_history"]["key"]
        .as_str()
        .expect("protected routed generation");
    let bundle = state.join("review-parts").join(key);
    let full: Value = serde_json::from_slice(&fs::read(bundle.join("full.json")).unwrap()).unwrap();
    let checked = full["checked_results"].as_array().unwrap();
    assert!(checked
        .iter()
        .any(|run| run["verdict"] == "REQUEST_CHANGES"));
    assert!(checked.iter().any(|run| run["verdict"] == "PASS"));
    drop(daemon);
    let replay = keeper.deliver_output(&bundle);
    assert!(
        replay.status.success(),
        "{}",
        String::from_utf8_lossy(&replay.stderr)
    );
    let replay: Vec<Value> = serde_json::from_slice(&replay.stdout).unwrap();
    assert_eq!(replay.len(), 2, "{replay:?}");
    let keys = replay
        .iter()
        .map(|row| row["reply"]["key"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(keys, ["demo:REVIEW", "demo:PASS"].into());
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let (status, page) = keeper.post(
        "part_review_receipts",
        &keeper.router,
        &json!({"project":"demo","since":now.saturating_sub(600),"until":now+60}),
    );
    assert_eq!(status, 200, "{page}");
    let records = page["window"]["records"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    for row in replay {
        assert_eq!(row["result"], "ok", "{row}");
        let receipt = &row["reply"];
        assert_eq!(receipt["head"], keeper.head);
        assert_eq!(receipt["epoch"], 2);
        assert_eq!(receipt["round"], 3);
        assert!(records.iter().any(|record| record["receipt"] == *receipt));
        let item = receipt["key"].as_str().unwrap();
        let expected = if item == "demo:REVIEW" {
            "claimed"
        } else {
            "done"
        };
        let state = keeper
            .db
            .query_one("SELECT state FROM items WHERE key=$1", &[&item])
            .unwrap();
        assert_eq!(state.get::<_, String>(0), expected);
        assert_eq!(receipt["head_acceptance"].is_null(), item == "demo:REVIEW");
        let families = receipt["families"].as_array().unwrap();
        assert_eq!(
            families
                .iter()
                .any(|family| family["disposition"] == "changes_requested"),
            item == "demo:REVIEW"
        );
        for family in families {
            for run in family["source_run_ids"].as_array().unwrap() {
                let result = checked
                    .iter()
                    .find(|result| result["run_id"] == *run)
                    .expect("real checked seat");
                if item == "demo:PASS" {
                    assert_eq!(result["verdict"], "PASS");
                }
                if family["disposition"] == "changes_requested" {
                    assert_eq!(result["verdict"], "REQUEST_CHANGES");
                }
            }
        }
    }
}
