//! Book, join and credit one split review through the daemon and the installed outbox.
#![cfg(target_os = "linux")]

#[path = "common/binary.rs"]
mod binary;
mod common;
#[path = "../../test_support/review_registry.rs"]
mod review_registry;
#[path = "../../test_support/python.rs"]
#[allow(dead_code)]
mod test_python;

use common::{ChildGuard, McpClient, TempDir};
use pg_worker_core::executable_test_support::write_private_executable;
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, time::Duration};

const ITEMS: [(&str, &str); 2] = [("demo:ONE", "one.rs"), ("demo:TWO", "two.rs")];

/// Commit one path per item, each under its own trailer.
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
    fs::write(repo.join(".gitignore"), include_str!("../../../.gitignore")).unwrap();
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
    (base, git(&["rev-parse", "HEAD"]))
}

/// Run a split review whose Claude family passes. The second family has no fast-check stamp,
/// so admission refuses it and it gives no vote.
/// No Keeper listens, so a published request stays pending in the installed outbox.
fn split(pair: bool) -> (TempDir, Value) {
    let fixture = TempDir::new();
    let root = fixture.path();
    let repo = root.join("repo");
    let state = root.join("state");
    let bin = root.join("bin");
    for directory in [&repo, &state, &bin] {
        common::create_private_dir(directory).unwrap();
    }
    common::create_private_dir(&root.join("proof")).unwrap();
    let (base, head) = commits(&repo);
    let config = root.join("config");
    review_registry::write(&config, "local", &state, &repo);
    fs::write(
        config.join("plangraph/reliability.json"),
        r#"{"review_parts":{"max_changed_lines":1}}"#,
    )
    .unwrap();

    let legs = json!([
        {"id":"claude-sonnet-5-5-high","family":"anthropic","model":"claude-sonnet-5-6",
         "harness":"claude","tool_mode":"tools","reasoning_effort":"high"},
        {"id":"opencode-go-deepseek-v4-flash","family":"deepseek","model":"fixture",
         "harness":"opencode","tool_mode":"tools"},
    ]);
    let route = root.join("route");
    let plan = json!({"first_leg":legs[0],"legs":legs});
    write_private_executable(&route, format!("#!/bin/sh\nprintf '%s' '{plan}'\n"));

    let init = json!({"type":"system","subtype":"init","model":"claude-sonnet-5-6"});
    let answer =
        format!("FILES READ: one.rs, two.rs\nHEAD: {head}\nVERDICT: PASS\nTEST_GAMING: no\n");
    let done = json!({"type":"result","subtype":"success","is_error":false,"result":answer});
    let command = r#"cat >/dev/null; printf '%s\n' "$FIXTURE_INIT" "$FIXTURE_RESULT""#;
    let spec = json!({"argv":["/bin/sh","-c",command,"claude","--tools","Read",
            "--allowedTools","Read","--disallowedTools","Write"],
        "cwd":repo,"prompt":"review","stdin":"review",
        "env":{"FIXTURE_INIT":init.to_string(),"FIXTURE_RESULT":done.to_string()}});
    fs::write(root.join("spec.json"), spec.to_string()).unwrap();
    let launch = root.join("launch");
    write_private_executable(
        &launch,
        format!(
            "#!/bin/sh\ncat >/dev/null\ncat '{}/spec.json'\n",
            root.display()
        ),
    );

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
    let token = root.join("token");
    fs::write(&token, "fixture").unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();

    let socket = root.join("socket");
    let child = Command::new(binary::spawnd())
        .args(["serve", "--no-scope", "--host-id", "local", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(&state)
        .env("XDG_CONFIG_HOME", &config)
        .env("PATH", path)
        .env("PG_SPAWND_ADAPTER", &route)
        .env("PG_SPAWND_LAUNCH_CMD", &launch)
        .env("PG_PART_REVIEW_PROOF_ROOT", root.join("proof"))
        .env("PG_URL", "http://127.0.0.1:1")
        .env("PG_TOKEN_FILE", &token)
        .env("PG_OUTBOX", root.join("outbox.jsonl"))
        .env("PLANGRAPH_ENV_FILE", root.join("no-env"))
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env_remove("PG_SPAWND_INSTALLED_LAUNCHER")
        .spawn()
        .unwrap();
    let _daemon = ChildGuard { child };
    let mut client = McpClient::connect(&socket);
    client.set_response_timeout(Duration::from_secs(120));
    client.initialize();
    let reply = client.request(
        "tools/call",
        json!({"name":"plangraph_agent_spawn","arguments":{
            "role":"review","prompt":"review","wait_seconds":90,"writer_families":["openai"],
            "verbose":true,"card":{"item_key":ITEMS[0].0,"item_keys":[ITEMS[0].0, ITEMS[1].0],
            "estimate_tokens":1000,"review_parts":true,"required_review_pair":pair,"review_read_only":true,
            "review_checkout":repo,"cwd":repo,
            "diff_ref":{"repo":repo,"base":base,"head":head}}}}),
    );
    let text = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    (fixture, serde_json::from_str(text).unwrap())
}

/// Read the immutable generation the publisher wrote for this review.
fn history(fixture: &TempDir, joined: &Value) -> Value {
    let key = joined["part_credit_history"]["key"]
        .as_str()
        .unwrap_or_else(|| panic!("no credit history: {joined}"));
    let path = fixture.path().join("state/review-parts").join(key);
    serde_json::from_slice(&fs::read(path.join("full.json")).unwrap()).unwrap()
}

/// The one family a default review books is enough for every covered item.
#[test]
fn default_split_review_publishes_one_family_credit_for_every_item() {
    let (fixture, joined) = split(false);
    assert_eq!(joined["verdict"], "PASS", "{joined}");
    assert_eq!(joined["required_review_pair"], false);
    let full = history(&fixture, &joined);
    assert_eq!(full["holds"], json!({}), "{joined}");
    let requests = full["requests"].as_array().unwrap();
    assert_eq!(requests.len(), ITEMS.len(), "{joined}");
    for (request, (item, _)) in requests.iter().zip(ITEMS) {
        assert_eq!(request["key"], item);
        let families = request["families"].as_array().unwrap();
        assert_eq!(families.len(), 1, "{request}");
        assert_eq!(families[0]["family"], "anthropic");
        assert_eq!(families[0]["verdict"], "PASS");
    }
    // The installed outbox accepted both requests and waits only for the absent Keeper.
    let gap = &joined["part_credit_gap"];
    assert_eq!(gap["kind"], "item_delivery_unsettled", "{joined}");
    let deliveries = gap["deliveries"].as_array().unwrap();
    assert_eq!(deliveries.len(), ITEMS.len(), "{gap}");
    assert!(deliveries.iter().all(|row| row["result"] == "pending"));
}

/// A card pair still holds every item when only one of its families votes.
#[test]
fn pair_split_review_with_one_voting_family_holds_every_item() {
    let (fixture, joined) = split(true);
    assert_eq!(joined["required_review_pair"], true, "{joined}");
    assert_eq!(joined["passed"], false, "{joined}");
    let full = history(&fixture, &joined);
    assert_eq!(full["requests"], json!([]), "{joined}");
    assert_eq!(
        joined["part_credit_gap"]["items"],
        json!({"demo:ONE":"insufficient_item_coverage","demo:TWO":"insufficient_item_coverage"}),
        "{joined}"
    );
}
