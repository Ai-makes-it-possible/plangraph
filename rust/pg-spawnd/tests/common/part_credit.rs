//! A split review through the real daemon and installed outbox, with gated seats and a
//! Keeper stand-in that records every reconciliation request.
use super::{
    binary,
    common::{create_private_dir, ChildGuard, McpClient, TempDir},
    review_gateway::{gateway, Gateway},
    review_registry, test_python,
};
#[path = "part_credit_keeper.rs"]
mod keeper;
use keeper::Keeper;
#[path = "part_credit_setup.rs"]
mod setup;
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use setup::{adapters, commits};
use std::{
    fs,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};

pub(crate) const ITEMS: [(&str, &str); 2] = [("demo:ONE", "one.rs"), ("demo:TWO", "two.rs")];
/// The family a default review books.
pub(crate) const PRIMARY: &str = "claude-sonnet-5-5-high";
/// The family that fills a scope the primary has not covered in time, or completes a pair.
pub(crate) const SPARE: &str = "opencode-go-deepseek-v4-flash";

/// Decode the run view a tool call returned.
fn answered(reply: &Value) -> Value {
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    serde_json::from_str(text).unwrap()
}

/// Name a leg's gate and launch files.
fn family(leg: &str) -> &'static str {
    if leg == SPARE {
        "spare"
    } else {
        "primary"
    }
}

/// Serve the fixture's state directory with its adapters, outbox and stand-ins.
fn serve(dir: &Path, gateway: &str, keeper: &str) -> (ChildGuard, McpClient) {
    let adapters = fs::read_to_string(dir.join("launch.paths"))
        .unwrap()
        .replace("\r\n", "\n");
    let (route, launch) = adapters.split_once('\n').unwrap();
    let path = std::env::join_paths(
        std::iter::once(dir.join("bin"))
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let socket = dir.join("socket");
    let child = Command::new(binary::spawnd())
        .args(["serve", "--no-scope", "--host-id", "local", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(dir.join("state"))
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("PATH", path)
        .env("PG_SPAWND_ADAPTER", route)
        .env("PG_SPAWND_LAUNCH_CMD", launch)
        .env("PG_PART_REVIEW_PROOF_ROOT", dir.join("proof"))
        .env("PG_URL", keeper)
        .env("PG_TOKEN_FILE", dir.join("token"))
        .env("PG_OUTBOX", dir.join("outbox.jsonl"))
        .env("PLANGRAPH_ENV_FILE", dir.join("no-env"))
        .env("OMNIROUTE_BASE_URL", gateway)
        .env("PLANGRAPH_GATEWAY_LOG_TOKEN", "fixture")
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env_remove("PG_SPAWND_INSTALLED_LAUNCHER")
        .spawn()
        .unwrap();
    let daemon = ChildGuard { child };
    let mut client = McpClient::connect(&socket);
    client.set_response_timeout(Duration::from_secs(120));
    client.initialize();
    (daemon, client)
}

pub(crate) struct Review {
    client: McpClient,
    daemon: ChildGuard,
    gateway: Gateway,
    keeper: Keeper,
    root: TempDir,
    base: String,
    head: String,
    checkout: std::path::PathBuf,
}

impl Review {
    pub(crate) fn start() -> Self {
        let root = TempDir::new();
        let dir = root.path();
        let (repo, state, bin) = (dir.join("repo"), dir.join("state"), dir.join("bin"));
        for directory in [&repo, &state, &bin, &dir.join("proof")] {
            create_private_dir(directory).unwrap();
        }
        let (base, head) = commits(&repo);
        let config = dir.join("config");
        review_registry::write(&config, "local", &state, &repo);
        fs::write(
            config.join("plangraph/reliability.json"),
            r#"{"review_parts":{"max_changed_lines":1}}"#,
        )
        .unwrap();
        let gateway = gateway(state.clone());
        let keeper = Keeper::start();
        let (route, launch) = adapters(dir, &repo, &head, &gateway.url);
        let outbox = test_python::cargo_binary("plangraph").expect(
            "build the checkout's plangraph binary with cargo build -p plangraph-cli --bin plangraph",
        );
        write_private_executable(
            bin.join("plangraph"),
            format!(
                "#!/bin/sh\nif [ \"$2\" = part-credit-context ]; then\n  printf '{{\"key\":\"%s\",\"head\":\"{head}\",\"epoch\":2,\"round\":3}}' \"$4\"\nelse\n  exec '{}' \"$@\"\nfi\n",
                outbox.display()
            ),
        );
        fs::write(dir.join("token"), "fixture").unwrap();
        fs::write(
            dir.join("launch.paths"),
            format!("{}\n{}", route.display(), launch.display()),
        )
        .unwrap();
        let (daemon, client) = serve(dir, &gateway.url, &keeper.url);
        let checkout = root.path().join("repo");
        Self {
            client,
            daemon,
            gateway,
            keeper,
            checkout,
            root,
            base,
            head,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        self.root.path()
    }

    pub(crate) fn head(&self) -> &str {
        &self.head
    }

    /// Let every seat of one family answer: `pass`, `finding` or `fail`.
    pub(crate) fn release(&self, leg: &str, answer: &str) {
        let family = family(leg);
        let ready = self.path().join(format!("{family}.tmp"));
        fs::write(&ready, answer).unwrap();
        fs::rename(ready, self.path().join(format!("{family}.go"))).unwrap();
    }

    fn tool(&mut self, name: &str, arguments: Value) -> Value {
        let reply = self
            .client
            .request("tools/call", json!({"name":name,"arguments":arguments}));
        answered(&reply)
    }

    /// The request the released client sends for the one review of this fixture.
    pub(crate) fn request(&self, pair: bool, wait_seconds: u64) -> Value {
        let repo = &self.checkout;
        json!({
            "role":"review","prompt":"review","wait_seconds":wait_seconds,
            "writer_families":["openai"],"verbose":true,
            "card":{"item_key":ITEMS[0].0,"item_keys":[ITEMS[0].0, ITEMS[1].0],
                "estimate_tokens":1000,"review_parts":true,"required_review_pair":pair,
                "review_read_only":true,"review_checkout":repo,"cwd":repo,
                "diff_ref":{"repo":repo,"base":self.base,"head":self.head}}})
    }

    /// Ask for the review from a new worktree of the same head from now on.
    pub(crate) fn fresh_checkout(&mut self) {
        let next = self.path().join(format!(
            "{}-again",
            self.checkout.file_name().unwrap().to_string_lossy()
        ));
        let output = pg_worker_core::git_test_support::command(&self.path().join("repo"))
            .args(["worktree", "add", "--detach", "-q"])
            .arg(&next)
            .arg(&self.head)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        self.checkout = next;
    }

    /// Start or resume the one review of this fixture.
    pub(crate) fn dispatch(&mut self, pair: bool, wait_seconds: u64) -> Value {
        let mut arguments = self.request(pair, wait_seconds);
        arguments["join_protocol"] = json!(2);
        self.tool("plangraph_agent_spawn", arguments)
    }

    /// Send arguments as they are and return the daemon's whole reply.
    pub(crate) fn raw(&mut self, arguments: Value) -> Value {
        self.client.request(
            "tools/call",
            json!({"name":"plangraph_agent_spawn","arguments":arguments}),
        )
    }

    /// Start a dispatch on its own connection without waiting for the answer.
    pub(crate) fn begin(&self, wait_seconds: u64) -> McpClient {
        let mut client = McpClient::connect(&self.path().join("socket"));
        client.set_response_timeout(Duration::from_secs(120));
        client.initialize();
        let mut arguments = self.request(false, wait_seconds);
        arguments["join_protocol"] = json!(2);
        client.send(&json!({"jsonrpc":"2.0","id":99,"method":"tools/call",
            "params":{"name":"plangraph_agent_spawn","arguments":arguments}}));
        client
    }

    /// The answer to a dispatch that `begin` started.
    pub(crate) fn finish(mut client: McpClient) -> Value {
        loop {
            let reply = client.recv();
            if reply["id"] == 99 {
                return answered(&reply);
            }
        }
    }

    /// Kill the daemon, and with it every kernel lock it holds, then serve the same state again.
    pub(crate) fn restart(&mut self) {
        self.daemon.child.kill().unwrap();
        self.daemon.child.wait().unwrap();
        fs::remove_file(self.path().join("socket")).unwrap();
        (self.daemon, self.client) = serve(self.path(), &self.gateway.url, &self.keeper.url);
    }

    /// The run IDs every saved family slot holds, one list per part and slot.
    pub(crate) fn saved_attempts(&self) -> Vec<Vec<String>> {
        fs::read_dir(self.path().join("state/review-parts"))
            .into_iter()
            .flatten()
            .filter_map(|entry| fs::read(entry.unwrap().path()).ok())
            .filter_map(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter_map(|state| state["attempts"].as_array().cloned())
            .flatten()
            .map(|part| {
                part.as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|attempt| attempt["id"].as_str().map(str::to_owned))
                    .collect()
            })
            .filter(|ids: &Vec<String>| !ids.is_empty())
            .collect()
    }

    fn records(&self, leg: &str) -> Vec<Value> {
        fs::read_dir(self.path().join("state/runs"))
            .into_iter()
            .flatten()
            .filter_map(|entry| fs::read(entry.unwrap().path().join("record.json")).ok())
            .filter_map(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .filter(|record| pg_worker_core::review_text::review_leg(record)["id"] == leg)
            .collect()
    }

    /// The run IDs of one family that have not ended.
    pub(crate) fn running(&self, leg: &str) -> Vec<String> {
        self.records(leg)
            .iter()
            .filter(|record| matches!(record["status"].as_str(), Some("queued" | "running")))
            .filter_map(|record| record["run_id"].as_str().map(str::to_owned))
            .collect()
    }

    pub(crate) fn wait_ended(&self, leg: &str) {
        let deadline = Instant::now() + Duration::from_secs(60);
        while !self.running(leg).is_empty() {
            assert!(
                Instant::now() < deadline,
                "{leg} seats did not end: {:?}",
                self.records(leg)
            );
            thread::sleep(Duration::from_millis(50));
        }
    }

    /// Cancel every seat of one family that has not ended, and prove that each was cancelled.
    pub(crate) fn stop(&mut self, leg: &str) {
        let targets = self.running(leg);
        assert!(!targets.is_empty(), "no {leg} seat to stop");
        for run_id in &targets {
            self.tool("plangraph_agent_cancel", json!({"run_id":run_id}));
        }
        self.wait_ended(leg);
        for record in self.records(leg) {
            if targets.iter().any(|id| record["run_id"] == id.as_str()) {
                assert_eq!(record["status"], "cancelled", "{record}");
            }
        }
    }

    /// Let the next pass route the primary family only.
    pub(crate) fn drop_spare_from_route(&self) {
        let route = self.path().join("route");
        let script = fs::read_to_string(&route).unwrap();
        let (head, plan) = script.split_once("printf '%s' '").unwrap();
        let mut plan: Value = serde_json::from_str(plan.trim_end().trim_end_matches('\'')).unwrap();
        plan["legs"]
            .as_array_mut()
            .unwrap()
            .retain(|leg| leg["id"] == PRIMARY);
        write_private_executable(&route, format!("{head}printf '%s' '{plan}'\n"));
    }

    /// Every reconciliation the Keeper has received.
    pub(crate) fn requests(&self) -> Vec<Value> {
        self.keeper.requests.lock().unwrap().clone()
    }

    pub(crate) fn forget_requests(&self) {
        self.keeper.requests.lock().unwrap().clear();
    }

    /// Read the immutable generation the publisher wrote for this pass.
    pub(crate) fn history(&self, joined: &Value) -> Value {
        let key = joined["part_credit_history"]["key"]
            .as_str()
            .unwrap_or_else(|| panic!("no credit history: {joined}"));
        let path = self.path().join("state/review-parts").join(key);
        serde_json::from_slice(&fs::read(path.join("full.json")).unwrap()).unwrap()
    }
}

impl Drop for Review {
    /// End every gated seat before its daemon goes away. A failed write must not abort the binary.
    fn drop(&mut self) {
        for leg in [PRIMARY, SPARE] {
            let gate = self.path().join(format!("{}.go", family(leg)));
            if !gate.exists() {
                let _ = fs::write(gate, "fail");
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
}
