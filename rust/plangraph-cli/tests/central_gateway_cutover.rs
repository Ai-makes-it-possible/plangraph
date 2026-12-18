#![cfg(unix)]
#[path = "central_gateway_cutover/drift_cli.rs"]
mod drift_cli;
#[path = "central_gateway_cutover/rollout_policy.rs"]
mod rollout_policy;
#[path = "../../test_support/python.rs"]
mod test_python;

use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const POLICY: &str = include_str!("../../../src/plangraph/planner/route_policy.json");
const GUIDE: &str = include_str!("../../../deploy/omniroute/README.md");
const COMBOS: &str = include_str!("../../../deploy/omniroute/combos.json");
const GATEWAY: &str = "omniroute-deepseek-flash";
const GO: &str = "opencode-go-muse-ember";
const META: &str = "opencode-meta-muse-ember";
const CONSOLE_META: &str = "opencode-console-muse-spark";
const ROUTE_TOKEN: &str = "fixture-parent";
const CLIENT_KEY: &str = "fixture-child";
const PROVIDERS: &str = "/api/providers";
const COMBO_LIST: &str = "/api/combos";

struct Edge {
    address: SocketAddr,
    requests: mpsc::Receiver<(String, bool)>,
    stop: mpsc::Sender<()>,
}

#[rustfmt::skip]
impl Edge {
    /// Serve one protected endpoint and record whether each HTTP request used the expected bearer.
    fn start(path: &'static str, bearer: &str, status: u16, body: Value) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (observed, requests) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let authorization = format!("Bearer {bearer}");
        thread::spawn(move || {
            for mut stream in listener.incoming().map(Result::unwrap) {
                if stopped.try_recv().is_ok() {
                    break;
                }
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let request = lines.next().unwrap_or_default();
                let Some(target) = request.strip_prefix("GET ").and_then(|line| line.split_whitespace().next()) else {
                    continue;
                };
                let mut authorized = false;
                for header in lines.take_while(|line| !line.is_empty()) {
                    if let Some((key, value)) = header.split_once(':') {
                        authorized |= key.eq_ignore_ascii_case("authorization") && value.trim() == authorization;
                    }
                }
                let (code, response) = match target {
                    "/api/health" => (200, json!({"status": "ok"})),
                    target if target == path && authorized => (status, body.clone()),
                    target if target == path => (401, json!({"error": "unauthorized"})),
                    _ => (404, json!({"error": "unexpected request"})),
                };
                let _ = observed.send((target.to_owned(), authorized));
                let response = response.to_string();
                let _ = write!(stream, "HTTP/1.1 {code} Fixture\r\nContent-Type: application/json\r\n\
                    Content-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len());
            }
        });
        Self { address, requests, stop }
    }
    /// Serve the fixture provider inventory without an available console Meta provider.
    fn route(status: u16) -> Self {
        let connections = ["omniroute", "opencode-go", "meta"]
            .map(|provider| json!({"provider": provider, "isActive": true}));
        Self::start(PROVIDERS, ROUTE_TOKEN, status, json!({ "connections": connections }))
    }
    /// Return the fixture origin resolved by the client or management reader.
    fn url(&self) -> String {
        format!("http://{}", self.address)
    }
    /// Drain the authorization observations since the last read-back.
    fn reads(&self, path: &str) -> Vec<bool> {
        self.requests.try_iter().filter(|(target, _)| target == path).map(|(_, auth)| auth).collect()
    }
}

impl Drop for Edge {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        let _ = TcpStream::connect(self.address);
    }
}

struct Host {
    root: tempfile::TempDir,
    policy: PathBuf,
    endpoint: PathBuf,
    child: PathBuf,
}

#[rustfmt::skip]
impl Host {
    /// Set up independently restorable parent, child, policy and spawner settings.
    fn new(edge: &Edge, console_meta: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        let policy = config.join("policy.json");
        let endpoint = config.join("omniroute-base-url");
        let child = config.join("child.json");
        fs::write(&policy, POLICY).unwrap();
        let overlay = r#"{"providers":{"omniroute":{"settings":{"baseURL":"{env:PLANGRAPH_REVIEW_URL}"}}}}"#;
        fs::write(config.join("providers.json"), overlay).unwrap();
        let console = if console_meta { "console-meta/muse-spark-1.3-contributor" } else { "" };
        let placement = json!({
            "schema": 1, "primary": root.path().join("build"), "skipped": [],
            "mount": null, "device": 1, "inode": 1, "samples": [], "free_bytes": 1 << 30, "total_bytes": 1 << 30
        });
        fs::write(root.path().join("placement.json"), placement.to_string()).unwrap();
        let listing = format!(
            "#!/bin/sh\ncase \"$*\" in\n'host build-target') cat \"$HOME/placement.json\" ;;\n\
             'models --standalone') printf '%s\\n' \
             omniroute/deepseek-v4.1-flash opencode-go/muse-ember-1.1-free \
             opencode-go/subq-savant-1.4-free meta/muse-ember-1.1 {console} ;;\n*) exit 91 ;;\nesac\n"
        );
        write_private_executable(root.path().join("opencode"), &listing);
        write_private_executable(root.path().join("pg-spawnd"), &listing);
        let host = Self { root, policy, endpoint, child };
        host.point(edge, edge);
        host
    }
    /// Set the two endpoint winners independently.
    fn point(&self, parent: &Edge, child: &Edge) {
        fs::write(&self.endpoint, format!("{}/v1\n", parent.url())).unwrap();
        let settings = json!({"providers": {"omniroute": {
            "settings": {"baseURL": format!("{}/v1", child.url())},
            "env": ["AUTOOS_OMNIROUTE_KEY"]
        }}});
        fs::write(&self.child, settings.to_string()).unwrap();
    }
    /// Bind the production CLI and candidate policy binary to this host's private state.
    fn cli(&self) -> Command {
        let root = self.root.path();
        let path = env::join_paths([root, Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
        let mut cmd = test_python::command();
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src");
        cmd.env_clear().env("PATH", path).env("PYTHONPATH", source);
        cmd.envs([
            ("HOME", root.to_owned()),
            ("PLANGRAPH_ENV_FILE", root.join("missing.env")),
            ("PLANGRAPH_PROVIDERS_FILE", root.join(".config/plangraph/providers.json")),
            ("PLANGRAPH_ROUTE_POLICY", self.policy.clone()),
            ("PLANGRAPH_BIN", PathBuf::from(env!("CARGO_BIN_EXE_plangraph"))),
        ]);
        cmd.env("PLANGRAPH_GATEWAY_LOG_TOKEN", ROUTE_TOKEN).env("AUTOOS_OMNIROUTE_KEY", CLIENT_KEY);
        cmd.env("OPENCODE_CONFIG_CONTENT", fs::read_to_string(&self.child).unwrap());
        cmd.args(["-m", "plangraph.spawner.cli", "--state"]).arg(root.join("spawner"));
        cmd
    }
    /// Collect the plan and diagnostics from a fresh route process.
    fn route(&self, role: &str, override_url: Option<&str>) -> (Value, bool) {
        let mut cmd = self.cli();
        cmd.args(["route", "--role", role, "--json", "--card", r#"{"estimate_tokens": 1000}"#]);
        if role == "review" {
            cmd.args(["--exclude-family", "gpt"]);
        }
        if let Some(url) = override_url {
            cmd.env("OMNIROUTE_BASE_URL", url);
        }
        let output = cmd.output().unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        let route = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("route {role}: {} {stderr}", output.status));
        let unreachable = stderr.contains("OmniRouteUnreachable")
            || String::from_utf8_lossy(&output.stdout).contains("OmniRouteUnreachable");
        (route, unreachable)
    }
    /// Prepare a dry-run child through the supervisor's launch door.
    fn launch(&self, leg: &str) -> Output {
        let root = self.root.path();
        let mut cmd = self.cli();
        cmd.arg("launch-spec").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let request = json!({
            "run_id": "run-00000000000000000000000000000001", "job_id": "fixture",
            "role": if leg == CONSOLE_META { "review" } else { "implement" },
            "leg": {"id": leg, "explicit": true}, "prompt": "Check route preparation.",
            "dry_run": true, "writer_families": ["gpt"], "card": {}, "cwd": root,
            "state": root.join("spawner")
        });
        child.stdin.take().unwrap().write_all(request.to_string().as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }
    /// Read the actual child API setting and check its authentication boundary.
    fn check_child(&self, edge: &Edge) {
        let output = self.launch(GATEWAY);
        assert!(output.status.success(), "launch: {}", String::from_utf8_lossy(&output.stderr));
        let payload: Value = serde_json::from_slice(&output.stdout).unwrap();
        let env = &payload["env"];
        assert!(env.get("PLANGRAPH_GATEWAY_LOG_TOKEN").is_none());
        assert!(env["AUTOOS_OMNIROUTE_KEY"] == CLIENT_KEY);
        let config: Value = serde_json::from_str(env["OPENCODE_CONFIG_CONTENT"].as_str().unwrap()).unwrap();
        assert_eq!(config["providers"]["omniroute"]["settings"]["baseURL"], format!("{}/v1", edge.url()));
    }
}

/// Verify a leg survived candidate selection.
fn eligible(route: &Value, id: &str) -> bool {
    let legs = route["legs"].as_array().unwrap();
    legs.iter().any(|leg| leg["id"] == id)
}

/// Read the serialized exclusion for a specific leg.
fn skip<'a>(route: &'a Value, id: &str) -> &'a str {
    let rows = route["skipped"].as_array().unwrap();
    let row = rows.iter().find(|row| row["leg"] == id);
    row.map_or("no skip", |row| row["reason"].as_str().unwrap())
}

/// Exercise the parent endpoint and child override independently.
#[test]
fn central_route_every_host() {
    let (stale, central) = (Edge::route(503), Edge::route(200));
    let host = Host::new(&stale, false);
    host.point(&stale, &central);
    host.check_child(&central);
    assert!(host.route("implement", None).1);
    assert_eq!(stale.reads(PROVIDERS), [true, true]);
    assert!(central.reads(PROVIDERS).is_empty());
    host.point(&central, &central);
    let (route, unreachable) = host.route("implement", None);
    assert!(eligible(&route, GATEWAY) && !unreachable);
    assert!(stale.reads(PROVIDERS).is_empty());
    assert_eq!(central.reads(PROVIDERS), [true]);
    assert!(host.route("implement", Some(&stale.url())).1);
    assert_eq!(stale.reads(PROVIDERS), [true]);
    host.point(&central, &stale);
    host.check_child(&stale);
    assert!(stale.reads(PROVIDERS).is_empty());
    assert_eq!(central.reads(PROVIDERS), [true]);
}

/// Drive all configured roles with both Meta aliases in discovery.
#[test]
fn configured_routes_skip_dead_legs() {
    let central = Edge::route(200);
    let host = Host::new(&central, true);
    rollout_policy::check_prior(&host);
    let (review, _) = host.route("review", None);
    for id in [META, CONSOLE_META] {
        assert_eq!(skip(&review, id), "opencode_tools_denied", "{id}");
    }
    assert!(eligible(&review, GO));
    for role in ["implement", "research"] {
        let (route, _) = host.route(role, None);
        assert_eq!(skip(&route, META), "missing_key: META_API_KEY", "{role}");
        assert!(eligible(&route, GO), "{role}");
    }
    assert!(eligible(&host.route("orchestrate", None).0, GATEWAY));
    let effective: Value = serde_json::from_slice(&fs::read(&host.policy).unwrap()).unwrap();
    let allowed = &effective["paused_harnesses"]["muse"]["allowed_roles"];
    assert_eq!(*allowed, json!([]));
}

/// Restore only the affected host's endpoints and recheck both hosts on resume.
#[test]
fn central_rollout_restart_resumes_by_host() {
    let (prior, central, failed) = (Edge::route(200), Edge::route(200), Edge::route(503));
    let (first, second) = (Host::new(&prior, true), Host::new(&prior, true));
    rollout_policy::check_prior(&first);
    first.check_child(&prior);
    first.point(&central, &central);
    rollout_policy::check_candidate(&first, &central);
    let settings = |host: &Host| {
        [&host.endpoint, &host.child, &host.policy].map(|path| fs::read(path).unwrap())
    };
    let (receipt, rollback) = (settings(&first), settings(&second));
    second.point(&failed, &central);
    assert!(second.route("review", None).1);
    fs::write(&second.endpoint, &rollback[0]).unwrap();
    fs::write(&second.child, &rollback[1]).unwrap();
    assert_eq!(settings(&second), rollback);
    rollout_policy::check_candidate(&second, &prior);
    assert_eq!(settings(&first), receipt);
    rollout_policy::check_candidate(&first, &central);
    second.point(&central, &central);
    rollout_policy::check_candidate(&second, &central);
    assert_eq!(settings(&first), receipt);
}

/// Invoke the exact attended README preflight with an approved export of the fixture inventory.
#[rustfmt::skip]
fn drift(home: &Path, edge: &Edge) -> Command {
    let (_, fenced) = GUIDE.split_once("<!-- central-drift-preflight -->\n```bash\n")
        .expect("README must provide the central drift preflight");
    let (block, _) = fenced.split_once("\n```").unwrap();
    let combos: Value = serde_json::from_str(COMBOS).unwrap();
    let snapshot: serde_json::Map<_, _> = combos["combos"].as_array().unwrap().iter()
        .map(|combo| (combo["name"].as_str().unwrap().to_owned(), combo["models"].clone()))
        .collect();
    let bytes = json!({"combos": snapshot}).to_string();
    let export = home.join("approved.json");
    fs::write(&export, &bytes).unwrap();
    let path = env::var_os("PATH").unwrap();
    let path = env::join_paths(std::iter::once(home.to_owned()).chain(env::split_paths(&path))).unwrap();
    let mut cmd = Command::new("bash");
    cmd.env_clear().env("PATH", path).env("HOME", home);
    cmd.env("DATA_DIR", home.join("data")).env("AUTOOS_KEYS_FILE", home.join("absent-keys.yml"));
    cmd.env("AUTOOS_OMNIROUTE_URL", edge.url()).env("AUTOOS_DRIFT_SNAPSHOT", export);
    cmd.env("APPROVED_EXPORT_SHA256", format!("{:x}", Sha256::digest(bytes.as_bytes())));
    cmd.envs([
        ("OMNIROUTE_API_KEY", "inherited-fixture"),
        ("APPROVED_EXPORT_TIME", "2026-12-17T00:00:00Z"),
        ("APPROVED_EXPORT_REF", "fixture-approval"),
        ("APPROVED_DEPLOYMENT_REV", "deployment"), ("CENTRAL_DEPLOYMENT_REV", "deployment"),
        ("APPROVED_INVENTORY_REV", "inventory"), ("CENTRAL_INVENTORY_REV", "inventory"),
    ]);
    cmd.current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).args(["-c", block]);
    cmd
}

/// Refuse invalid credentials and export bindings before sending any request.
#[test]
#[rustfmt::skip]
fn central_drift_refuses_missing_management_file() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join("data/.env");
    fs::create_dir(file.parent().unwrap()).unwrap();
    let edge = Edge::start(COMBO_LIST, "fixture-unused", 200, json!({}));
    let private = fs::Permissions::from_mode(0o600);
    let world_readable = fs::Permissions::from_mode(0o644);
    for fixture in [None, Some(("", &private)), Some(("OMNIROUTE_API_KEY=''", &private)),
        Some(("OMNIROUTE_API_KEY= # comment\n", &private)),
        Some(("OMNIROUTE_API_KEY=\t  # comment\n", &private)),
        Some(("OMNIROUTE_API_KEY=\" \t \" # comment\n", &private)),
        Some(("OMNIROUTE_API_KEY=fixture-unused", &world_readable))] {
        if let Some((entry, permissions)) = fixture {
            fs::write(&file, entry).unwrap();
            fs::set_permissions(&file, permissions.clone()).unwrap();
        }
        let output = drift(home.path(), &edge).output().unwrap();
        let error = String::from_utf8(output.stderr).unwrap();
        assert_eq!(output.status.code(), Some(2), "{error}");
        assert!(error.contains(file.to_str().unwrap()));
        assert!(error.contains("OP-GATEWAY-MANAGE-CREDENTIAL-PER-HOST"));
    }
    fs::set_permissions(&file, private).unwrap();
    for (setting, value) in [
        ("CENTRAL_INVENTORY_REV", "new"),
        ("CENTRAL_DEPLOYMENT_REV", "other"),
        ("APPROVED_EXPORT_SHA256", "wrong"),
        ("AUTOOS_DRIFT_SNAPSHOT", "missing.json"),
    ] {
        let output = drift(home.path(), &edge).env(setting, value).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{setting}");
    }
    assert!(edge.requests.try_recv().is_err());
}

/// Run both real drift reads with the private management file, then exercise an HTTP 401.
#[test]
#[rustfmt::skip]
fn central_drift_reads_with_management_file() {
    let home = tempfile::tempdir().unwrap();
    drift_cli::install(home.path());
    let file = home.path().join("data/.env");
    fs::create_dir(file.parent().unwrap()).unwrap();
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).unwrap();
    let bearer: String = nonce.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut env_file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&file).unwrap();
    writeln!(env_file, "OMNIROUTE_API_KEY={bearer}").unwrap();
    let edge = Edge::start(COMBO_LIST, &bearer, 200, serde_json::from_str(COMBOS).unwrap());
    let run = |expected| {
        let mut cmd = drift(home.path(), &edge);
        assert!(!cmd.get_args().any(|arg| arg.to_string_lossy().contains(&bearer)));
        let output = cmd.output().unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(!stdout.contains(&bearer) && !stderr.contains(&bearer));
        assert_eq!(output.status.code(), Some(expected), "{stdout}{stderr}");
        stdout
    };
    assert_eq!(run(0).matches("in sync: live combos").count(), 2);
    assert_eq!(edge.reads(COMBO_LIST), [true, true]);
    fs::write(file, "OMNIROUTE_API_KEY=fixture-wrong\n").unwrap();
    assert!(run(3).contains("HTTP 401"));
    assert_eq!(edge.reads(COMBO_LIST), [false]);
}
