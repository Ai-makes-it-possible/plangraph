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
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::{Duration, Instant},
};

pub(crate) const ITEMS: [(&str, &str); 2] = [("demo:ONE", "one.rs"), ("demo:TWO", "two.rs")];
/// The family a default review books.
pub(crate) const PRIMARY: &str = "claude-sonnet-5-5-high";
/// The family that fills a scope the primary has not covered in time, or completes a pair.
pub(crate) const SPARE: &str = "opencode-go-deepseek-v4-flash";

/// Name a leg's gate and launch files.
fn family(leg: &str) -> &'static str {
    if leg == SPARE {
        "spare"
    } else {
        "primary"
    }
}

/// Commit one path per item, each under its own trailer, and stamp the head for the CLI seat.
fn commits(repo: &Path) -> (String, String) {
    let git = |args: &[&str]| {
        let output = pg_worker_core::git_test_support::command(repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    fs::write(
        repo.join(".gitignore"),
        include_str!("../../../../.gitignore"),
    )
    .unwrap();
    git(&["add", ".gitignore"]);
    git(&["commit", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    for (item, path) in ITEMS {
        fs::write(repo.join(path), "fn fixture() {}\n").unwrap();
        git(&["add", path]);
        git(&[
            "commit",
            "-qm",
            &format!("Fixture\n\nPlan-Item: {item}\nWriter: gpt-5"),
        ]);
    }
    git(&["checkout", "-q", "--detach"]);
    let head = git(&["rev-parse", "HEAD"]);
    fs::create_dir(repo.join(".git/fast-checks")).unwrap();
    fs::write(repo.join(".git/fast-checks").join(&head), "green\n").unwrap();
    (base, head)
}

/// Write the adapters. Every seat waits for its family's gate file, which names its answer.
fn adapters(root: &Path, repo: &Path, head: &str, gateway: &str) -> (PathBuf, PathBuf) {
    let legs = json!([
        {"id":PRIMARY,"family":"anthropic","model":"claude-sonnet-5-6","harness":"claude",
         "tool_mode":"tools","reasoning_effort":"high"},
        {"id":SPARE,"family":"deepseek","model":"opencode-go/deepseek-v4-flash",
         "harness":"opencode","tool_mode":"tools"},
    ]);
    let route = root.join("route");
    let plan = json!({"first_leg":legs[0],"legs":legs,
        "seat_admission":{"legs":{PRIMARY:4,SPARE:4}}});
    write_private_executable(&route, format!("#!/bin/sh\nprintf '%s' '{plan}'\n"));
    let program = root.join("reviewer");
    // Only the seat that reviews `one.rs` alone turns `finding` into a dissent.
    write_private_executable(
        &program,
        r#"#!/bin/sh
input=$(cat)
tries=0
while [ ! -f "$GATE" ] && [ "$tries" -lt 1200 ]; do sleep 0.05; tries=$((tries + 1)); done
answer=$(cat "$GATE")
case "$input" in *"(paths: one.rs)"*) ;; *) [ "$answer" = finding ] && answer=pass ;; esac
case "$answer" in
  pass) printf '%s\n' "$INIT" "$PASS" ;;
  finding) printf '%s\n' "$INIT" "$FINDING" ;;
  *) exit 1 ;;
esac
"#,
    );
    let frame = |verdict: &str| {
        let answer =
            format!("FILES READ: one.rs, two.rs\nHEAD: {head}\n{verdict}\nTEST_GAMING: no\n");
        json!({"type":"result","subtype":"success","is_error":false,"result":answer}).to_string()
    };
    let (pass, finding) = (
        frame("VERDICT: PASS"),
        frame("FINDING: HIGH one.rs:1 - fixture dissent\nVERDICT: REQUEST_CHANGES"),
    );
    let provider =
        json!({"provider":{"opencode-go":{"options":{"baseURL":format!("{gateway}/v1")}}}});
    let init = json!({"type":"system","subtype":"init","model":"claude-sonnet-5-6"}).to_string();
    let spec = |family: &str, extra: &[&str], key: &str, value: String| {
        let mut argv = vec![json!(program)];
        argv.extend(extra.iter().map(|arg| json!(arg)));
        let mut env =
            json!({"GATE":root.join(format!("{family}.go")),"PASS":pass,"FINDING":finding});
        env[key] = json!(value);
        let spec = json!({"argv":argv,"cwd":repo,"env":env,"prompt":"review","stdin":"review"});
        fs::write(root.join(format!("{family}.json")), spec.to_string()).unwrap();
    };
    let claude = [
        "--model",
        "claude-sonnet-5-6",
        "--tools",
        "Read",
        "--allowedTools",
        "Read",
        "--disallowedTools",
        "Write",
    ];
    spec("primary", &claude, "INIT", init);
    let opencode = ["--model", "opencode-go/deepseek-v4-flash"];
    spec(
        "spare",
        &opencode,
        "OPENCODE_CONFIG_CONTENT",
        provider.to_string(),
    );
    let launch = root.join("launch");
    write_private_executable(
        &launch,
        format!(
            "#!/bin/sh\ncase \"$(cat)\" in *{SPARE}*) family=spare ;; *) family=primary ;; esac\ncat '{}'/\"$family\".json\n",
            root.display()
        ),
    );
    (route, launch)
}

pub(crate) struct Review {
    client: McpClient,
    _daemon: ChildGuard,
    _gateway: Gateway,
    keeper: Keeper,
    root: TempDir,
    base: String,
    head: String,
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
        let token = dir.join("token");
        fs::write(&token, "fixture").unwrap();
        let path = std::env::join_paths(
            std::iter::once(bin).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
        )
        .unwrap();
        let socket = dir.join("socket");
        let child = Command::new(binary::spawnd())
            .args(["serve", "--no-scope", "--host-id", "local", "--socket"])
            .arg(&socket)
            .arg("--state")
            .arg(&state)
            .env("XDG_CONFIG_HOME", &config)
            .env("PATH", path)
            .env("PG_SPAWND_ADAPTER", route)
            .env("PG_SPAWND_LAUNCH_CMD", launch)
            .env("PG_PART_REVIEW_PROOF_ROOT", dir.join("proof"))
            .env("PG_URL", &keeper.url)
            .env("PG_TOKEN_FILE", &token)
            .env("PG_OUTBOX", dir.join("outbox.jsonl"))
            .env("PLANGRAPH_ENV_FILE", dir.join("no-env"))
            .env("OMNIROUTE_BASE_URL", &gateway.url)
            .env("PLANGRAPH_GATEWAY_LOG_TOKEN", "fixture")
            .env_remove("PLANGRAPH_BUILD_MOUNTS")
            .env_remove("PG_SPAWND_INSTALLED_LAUNCHER")
            .spawn()
            .unwrap();
        let daemon = ChildGuard { child };
        let mut client = McpClient::connect(&socket);
        client.set_response_timeout(Duration::from_secs(120));
        client.initialize();
        Self {
            client,
            _daemon: daemon,
            _gateway: gateway,
            keeper,
            root,
            base,
            head,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        self.root.path()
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
        let text = reply["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{reply}"));
        serde_json::from_str(text).unwrap()
    }

    /// Start or resume the one review of this fixture.
    pub(crate) fn dispatch(&mut self, pair: bool, wait_seconds: u64) -> Value {
        let repo = self.path().join("repo");
        let arguments = json!({
            "role":"review","prompt":"review","wait_seconds":wait_seconds,
            "writer_families":["openai"],"verbose":true,
            "card":{"item_key":ITEMS[0].0,"item_keys":[ITEMS[0].0, ITEMS[1].0],
                "estimate_tokens":1000,"review_parts":true,"required_review_pair":pair,
                "review_read_only":true,"review_checkout":repo,"cwd":repo,
                "diff_ref":{"repo":repo,"base":self.base,"head":self.head}}});
        self.tool("plangraph_agent_spawn", arguments)
    }

    fn records(&self, leg: &str) -> Vec<Value> {
        fs::read_dir(self.path().join("state/runs"))
            .unwrap()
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

    /// Put the spare slot where another dispatcher has it before its first save: locked, with no
    /// attempt file.
    pub(crate) fn admit_spare_elsewhere(&self) -> pg_worker_core::lockfile::LockGuard {
        let parts = self.path().join("state/review-parts");
        let spares: Vec<_> = self
            .records(SPARE)
            .iter()
            .filter_map(|record| record["run_id"].as_str().map(str::to_owned))
            .collect();
        let slot = fs::read_dir(&parts)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| {
                let name = path.file_name().unwrap().to_string_lossy();
                name.len() == 69
                    && fs::read_to_string(path)
                        .is_ok_and(|text| spares.iter().any(|id| text.contains(id.as_str())))
            })
            .expect("the spare slot's attempt file");
        fs::remove_file(&slot).unwrap();
        pg_worker_core::lockfile::try_lock(&slot.with_extension("lock"))
            .ok()
            .flatten()
            .expect("an idle slot lock")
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
