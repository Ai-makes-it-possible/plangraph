//! Route-started review seats reach the Keeper as verdicts with no step by hand: the real
//! daemon, the installed outbox and a Keeper stand-in that records every request.
#![cfg(target_os = "linux")]

#[path = "common/binary.rs"]
mod binary;
mod common;
#[path = "seat_verdict_record/keeper.rs"]
mod keeper;
#[path = "../../test_support/review_gateway.rs"]
mod review_gateway;
#[path = "../../test_support/review_registry.rs"]
mod review_registry;
#[path = "../../test_support/python.rs"]
#[allow(dead_code)]
mod test_python;

use common::{create_private_dir, ChildGuard, McpClient, TempDir};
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

const ITEM: &str = "demo:CHECKED";
const CLAUDE: &str = "claude-sonnet-5-6";
const SUBQ: &str = "opencode-go-subq-savant";
const FINDING: &str = "LOW sample.rs:1 - the fixture function has no doc line - add one\n";

struct Route {
    client: McpClient,
    _daemon: ChildGuard,
    _gateway: review_gateway::Gateway,
    keeper: Keeper,
    root: TempDir,
    base: String,
    head: String,
}

impl Route {
    fn start() -> Self {
        let root = TempDir::new();
        let dir = root.path().to_owned();
        let (repo, state, bin, tokens) = (
            dir.join("repo"),
            dir.join("state"),
            dir.join("bin"),
            dir.join("reviewer-tokens"),
        );
        for directory in [&repo, &state, &bin, &tokens] {
            create_private_dir(directory).unwrap();
        }
        let (base, head) = commits(&repo);
        let config = dir.join("config");
        review_registry::write(&config, "local", &state, &repo);
        let gateway = review_gateway::gateway(state.clone());
        let keeper = Keeper::start();
        let outbox = test_python::cargo_binary("plangraph").expect(
            "build the checkout's plangraph binary with cargo build -p plangraph-cli --bin plangraph",
        );
        write_private_executable(
            bin.join("plangraph"),
            format!("#!/bin/sh\nexec '{}' \"$@\"\n", outbox.display()),
        );
        fs::write(dir.join("router-token"), "router-fixture").unwrap();
        for family in ["anthropic", "subq"] {
            fs::write(
                tokens.join(format!("reviewer-{family}.token")),
                format!("{family}-fixture\n"),
            )
            .unwrap();
        }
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
            .env("PG_SPAWND_ADAPTER", dir.join("route"))
            .env("PG_SPAWND_LAUNCH_CMD", dir.join("launch"))
            .env("PG_URL", &keeper.url)
            .env("PG_TOKEN_FILE", dir.join("router-token"))
            .env("PG_REVIEWER_TOKEN_DIR", &tokens)
            .env("PLANGRAPH_ENV_FILE", dir.join("no-env"))
            .env("OMNIROUTE_BASE_URL", &gateway.url)
            .env("PLANGRAPH_GATEWAY_LOG_TOKEN", "fixture")
            .env_remove("PG_OUTBOX")
            .env_remove("PLANGRAPH_BUILD_MOUNTS")
            .env_remove("PG_SPAWND_INSTALLED_LAUNCHER")
            .spawn()
            .unwrap();
        let daemon = ChildGuard { child };
        let mut client = McpClient::connect(&socket);
        client.set_response_timeout(Duration::from_secs(90));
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

    fn path(&self) -> &Path {
        self.root.path()
    }

    /// Route the next review to one leg whose harness prints `findings` and a passing verdict.
    fn adapters(&self, leg: &str, findings: &str) {
        let dir = self.path();
        let answer = format!(
            "FILES READ: sample.rs\nTESTS: cargo test -p fixture: ok\n{findings}TEST-GAMING: no\nHEAD: {}\nVERDICT: PASS\n",
            self.head
        );
        let done = json!({"type":"result","subtype":"success","is_error":false,"result":answer});
        let program = dir.join("reviewer");
        fs::write(dir.join("done.json"), format!("{done}\n")).unwrap();
        let init = json!({"type":"system","subtype":"init","model":CLAUDE});
        fs::write(dir.join("init.json"), format!("{init}\n")).unwrap();
        write_private_executable(
            &program,
            format!(
                "#!/bin/sh\ncat >/dev/null\ncat '{root}/init.json' '{root}/done.json'\n",
                root = dir.display()
            ),
        );
        let repo = dir.join("repo");
        let (leg_doc, argv, env) = if leg == CLAUDE {
            (
                json!({"id":CLAUDE,"family":"anthropic","model":CLAUDE,"harness":"claude",
                       "tool_mode":"tools","reasoning_effort":"high"}),
                json!([program, "--model", CLAUDE, "--input-format", "stream-json"]),
                json!({}),
            )
        } else {
            let model = "opencode-go/subq-savant";
            let provider = json!({"provider":{"opencode-go":{"options":{
                "baseURL":format!("{}/v1", self._gateway.url)}}}});
            (
                json!({"id":SUBQ,"family":"subq","model":model,"harness":"opencode",
                       "tool_mode":"tools"}),
                json!([program, "--model", model]),
                json!({"OPENCODE_CONFIG_CONTENT":provider.to_string()}),
            )
        };
        let plan = json!({"first_leg":leg_doc,"legs":[leg_doc],
            "seat_admission":{"legs":{(leg):4}}});
        write_private_executable(
            dir.join("route"),
            format!("#!/bin/sh\nprintf '%s' '{plan}'\n"),
        );
        // The Claude CLI leg reads one stream-json frame; OpenCode reads plain text.
        let stdin = if leg == CLAUDE {
            let frame = json!({"event":"user","message":{"role":"user","content":"review"}});
            format!("{frame}\n")
        } else {
            "review".to_owned()
        };
        let spec = json!({"argv":argv,"cwd":repo,"env":env,"stdin":stdin,"prompt":"review"});
        fs::write(dir.join("spec.json"), spec.to_string()).unwrap();
        write_private_executable(
            dir.join("launch"),
            format!(
                "#!/bin/sh\ncat >/dev/null\ncat '{}/spec.json'\n",
                dir.display()
            ),
        );
    }

    /// Start one review through the daemon and return its ended run record.
    fn review(&mut self, leg: &str) -> Value {
        let record = self.ended(leg);
        assert_eq!(record["status"], "completed", "{record}");
        record
    }

    fn ended(&mut self, leg: &str) -> Value {
        let reply = self.spawn(leg);
        serde_json::from_str(
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{reply}")),
        )
        .unwrap()
    }

    /// Ask the daemon for one review; the Claude seat runs on the route's CLI leg.
    fn spawn(&mut self, leg: &str) -> Value {
        let repo = self.path().join("repo");
        let mut arguments = json!({
            "role":"review","writer_families":["openai"],"prompt":"review","wait_seconds":60,
            "verbose":true,
            "card":{"item_key":ITEM,"estimate_tokens":1000,"cwd":repo,
                "diff_ref":{"repo_id":"demo","base_sha":self.base,"head_sha":self.head}}});
        if leg == CLAUDE {
            arguments["leg"] = json!("claude-cli");
        }
        self.client.request(
            "tools/call",
            json!({"name":"plangraph_agent_spawn","arguments":arguments}),
        )
    }

    fn run_dir(&self, run: &str) -> PathBuf {
        self.path().join("state/runs").join(run)
    }

    /// Wait until the owner has nothing left to do for this run.
    fn settled(&self, run: &str) {
        let marker = self.path().join("state/seat-verdicts").join(run);
        let deadline = Instant::now() + Duration::from_secs(60);
        while marker.exists() {
            assert!(
                Instant::now() < deadline,
                "seat verdict of {run} did not settle: {:?}; keeper: {:?}",
                fs::read_to_string(self.run_dir(run).join("seat-verdict.json")),
                self.keeper.requests(run)
            );
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn saved(&self, run: &str, name: &str) -> Value {
        serde_json::from_slice(&fs::read(self.run_dir(run).join(name)).unwrap()).unwrap()
    }
}

/// Commit one reviewed file and mark the head as checked.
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
    git(&["commit", "--allow-empty", "-qm", "base"]);
    let base = git(&["rev-parse", "HEAD"]);
    fs::write(repo.join("sample.rs"), "fn witness() {}\n").unwrap();
    git(&["add", "sample.rs"]);
    git(&["commit", "-qm", "Fixture\n\nWriter: gpt-6.2-sol"]);
    let head = git(&["rev-parse", "HEAD"]);
    fs::create_dir(repo.join(".git/fast-checks")).unwrap();
    fs::write(repo.join(".git/fast-checks").join(&head), "green\n").unwrap();
    (base, head)
}

/// Two seats on one head post their own receipts; one meets a busy Keeper and a lost reply.
#[test]
fn route_started_seats_reach_the_keeper_on_their_admitted_head() {
    let mut route = Route::start();
    route.keeper.lose_one_reply();
    route.keeper.busy_once();
    for (leg, family) in [(CLAUDE, "anthropic"), (SUBQ, "subq")] {
        route.adapters(leg, FINDING);
        let record = route.review(leg);
        let run = record["run_id"].as_str().unwrap();
        let binding = json!({"key":ITEM,"epoch":3,"round":2,"head":route.head,"seat_run":run});
        assert_eq!(record["request"]["verdict_binding"], binding, "{record}");
        route.settled(run);

        let delivery = route.saved(run, "seat-verdict-delivery.json");
        assert_eq!(delivery["result"], "ok", "{delivery}");
        let requests = route.keeper.requests(run);
        let receipts: Vec<_> = requests
            .iter()
            .filter(|request| request.route == "write_receipt")
            .collect();
        let last = receipts.last().expect("no receipt was posted");
        assert_eq!(last.token, format!("{family}-fixture"));
        assert_eq!(last.body["verb"], "verdict");
        assert_eq!(last.body["body"]["key"], ITEM);
        assert_eq!(last.body["body"]["ok"], true, "{:?}", last.body);
        assert_eq!(last.body["body"]["binding"], binding);
        let reason = last.body["body"]["reason"].as_str().unwrap();
        assert!(reason.starts_with("seat "), "{reason}");
        assert!(
            reason.contains(&format!(" PASS head {} run {run}", route.head)),
            "{reason}"
        );
        assert!(reason.ends_with("covers: openai"), "{reason}");
        // A repeat after a lost reply is the same request under the same receipt id.
        assert!(receipts.iter().all(|request| request.body == last.body));
        assert_eq!(
            receipts.len(),
            if family == "anthropic" { 3 } else { 1 },
            "{requests:?}"
        );
        assert!(requests
            .iter()
            .any(|request| request.route == "admit_seat_verdict"
                && request.token == "router-fixture"));
        assert!(requests
            .iter()
            .any(|request| request.route == "bind_seat_verdict"
                && request.token == format!("{family}-fixture")));
    }
}

/// A passing answer without one checked finding is a failed review and earns no vote.
#[test]
fn a_zero_finding_review_posts_no_verdict() {
    let mut route = Route::start();
    route.adapters(
        CLAUDE,
        "No findings.\n> LOW sample.rs:1 - quoted example - ignore\n",
    );
    let record = route.ended(CLAUDE);
    assert_eq!(record["status"], "failed", "{record}");
    assert_eq!(record["review_status"], "no_verdict", "{record}");
    assert_eq!(record["review_result"], "no_validated_finding", "{record}");
    let run = record["run_id"].as_str().unwrap();
    route.settled(run);
    let decision = route.saved(run, "seat-verdict.json");
    assert_eq!(decision["no_vote"], "run_not_completed", "{decision}");
    assert!(decision["ok"].is_null(), "{decision}");
    let requests = route.keeper.requests(run);
    assert!(!requests.is_empty(), "the seat was not admitted");
    assert!(requests
        .iter()
        .all(|request| request.route == "admit_seat_verdict"));
}

/// An answer the gateway saw cut at its length limit is no review, whatever it says.
#[test]
fn a_truncated_seat_is_not_enrolled_and_stays_open_for_fallback() {
    let mut route = Route::start();
    fs::write(route.path().join("state/gateway-finish"), "length").unwrap();
    route.adapters(SUBQ, FINDING);
    let record = route.ended(SUBQ);
    assert_eq!(record["status"], "failed", "{record}");
    assert_eq!(record["review_status"], "no_verdict", "{record}");
    assert_eq!(record["review_result"], "length_stop", "{record}");
    assert!(record["completion"].is_null(), "{record}");
    let run = record["run_id"].as_str().unwrap();
    route.settled(run);
    let requests = route.keeper.requests(run);
    assert!(!requests.is_empty(), "the seat was not admitted");
    assert!(requests
        .iter()
        .all(|request| request.route == "admit_seat_verdict"));
}

/// A seat that the Keeper does not admit is not started.
#[test]
fn a_refused_admission_starts_no_seat() {
    let mut route = Route::start();
    route.keeper.refuse_admission();
    route.adapters(CLAUDE, FINDING);
    let reply = route.spawn(CLAUDE);
    let text = reply.to_string();
    assert!(
        text.contains("seat_admission_refused") || text.contains("refused"),
        "{text}"
    );
    let runs: Vec<Value> = fs::read_dir(route.path().join("state/runs"))
        .unwrap()
        .filter_map(|entry| fs::read(entry.unwrap().path().join("record.json")).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
        .collect();
    assert!(!runs.is_empty());
    for run in runs {
        assert_eq!(run["status"], "refused", "{run}");
        assert_eq!(run["reason"], "seat_admission_refused", "{run}");
        assert!(run["pid"].is_null(), "{run}");
    }
}

/// A landed or not yet submitted item can still be reviewed; the run says why it cannot count.
#[test]
fn a_review_of_an_item_outside_review_runs_without_a_vote() {
    let mut route = Route::start();
    route.keeper.close_item();
    route.adapters(CLAUDE, FINDING);
    let record = route.review(CLAUDE);
    assert_eq!(
        record["seat_verdict_skipped"], "the item is done, not in review",
        "{record}"
    );
    assert!(record["request"]["verdict_binding"].is_null(), "{record}");
    let run = record["run_id"].as_str().unwrap();
    route.settled(run);
    assert!(!route.run_dir(run).join("seat-verdict.json").exists());
    assert!(route.keeper.requests(run).is_empty());
}
