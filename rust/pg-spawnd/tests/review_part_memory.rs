#![cfg(target_os = "linux")]

#[path = "common/binary.rs"]
mod binary;
mod common;

use common::{ChildGuard, McpClient, TempDir};
use pg_worker_core::review_split::{
    add_integration_parts, measure_review_patches, plan_review_parts, reusable_part_receipts,
    ReviewLimits, ReviewManifest,
};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, time::Duration};

const PAIR: [(&str, &str); 2] = [
    ("opencode-go-muse-ember", "muse"),
    ("opencode-go-subq-savant", "subq"),
];
const PATCH_PARTS: usize = 36;
const HUNKS_PER_FILE: usize = 32;
const WITNESSES_PER_FAMILY: usize = 12;
const RESPONSE_LIMIT: usize = 4 * 1024 * 1024;

/// Pack a file's separated hunks into one part in both the fixture and the daemon.
fn policy() -> Value {
    json!({"max_changed_lines": HUNKS_PER_FILE, "max_files": 1})
}

/// Create the same long-path files with or without the separated added lines.
fn write_fixture(repo: &Path, changed: bool) {
    let directory = repo
        .join("review-fixture-".repeat(12))
        .join("patch-scope-".repeat(15));
    fs::create_dir_all(&directory).unwrap();
    let added = format!("{}\n", "new content ".repeat(20).trim_end());
    let mut content = String::new();
    for hunk in 0..HUNKS_PER_FILE {
        content.push_str(&format!("context {hunk}\n").repeat(8));
        if changed {
            content.push_str(&added);
        }
    }
    for file in 0..PATCH_PARTS {
        fs::write(directory.join(format!("sample-{file:02}.txt")), &content).unwrap();
    }
}

/// Run Git in the isolated review fixture.
fn git(repo: &Path, args: &[&str]) -> String {
    let output = pg_worker_core::git_test_support::command(repo)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Read the daemon's current and peak resident memory in KiB.
fn rss(pid: u32) -> (u64, u64) {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let field = |name| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap()
            .split_ascii_whitespace()
            .next()
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    (field("VmRSS:"), field("VmHWM:"))
}

/// Start a private server whose adapters cannot call a reviewer.
fn serve(state: &Path, root: &Path) -> (ChildGuard, McpClient) {
    let legs = PAIR.map(|(id, family)| {
        json!({"id":id, "family":family, "model":"fixture",
            "harness":"opencode", "tool_mode":"tools"})
    });
    let route = state.join("route");
    let launch = state.join("launch-adapter");
    let plan = json!({"first_leg":legs[0],"legs":legs});
    for (path, script) in [
        (&route, format!("#!/bin/sh\nprintf '%s' '{plan}'\n")),
        (&launch, "#!/bin/sh\ncat >/dev/null\nexit 1\n".into()),
    ] {
        pg_worker_core::executable_test_support::write_private_executable(path, script);
    }
    let config = root.join("config");
    fs::create_dir_all(config.join("plangraph")).unwrap();
    fs::write(
        config.join("plangraph/reliability.json"),
        json!({"review_parts": policy()}).to_string(),
    )
    .unwrap();
    let socket = root.join("socket");
    let child = Command::new(binary::spawnd())
        .args(["serve", "--no-scope", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(state)
        .env("XDG_CONFIG_HOME", config)
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env("PG_SPAWND_ADAPTER", route)
        .env("PG_SPAWND_LAUNCH_CMD", launch)
        .spawn()
        .unwrap();
    let guard = ChildGuard { child };
    let mut client = McpClient::connect(&socket);
    client.set_response_timeout(Duration::from_secs(90));
    client.initialize();
    (guard, client)
}

/// Supply the first twelve original witnesses for each independent family.
fn history(manifest: &ReviewManifest) -> Value {
    let previous = &manifest.head;
    let digest = manifest.digest();
    let mut seats = Vec::new();
    for (leg, family) in PAIR {
        for (index, part) in manifest.parts.iter().take(WITNESSES_PER_FAMILY).enumerate() {
            seats.push(json!({
                "run_id":format!("run-{:032x}", seats.len()+1),
                "status":"completed", "role":"review", "exit_code":0, "head_sha":previous,
                "served_family":family,"served_model":"fixture","chosen_leg":{"id":leg,"family":family},
                "witness_kind":"response-side-gateway-call-log",
                "review_group":{"head":previous,"manifest_digest":digest,"patch_digest":part.digest,
                    "index":index+1,"paths":part.paths,"total":manifest.parts.len()},
                "stdout_tail":format!("HEAD: {previous}\nFILES READ: {}\nTEST-GAMING: no\nVERDICT: ACCEPT\n", part.paths.join(", "))
            }));
        }
    }
    json!({"manifest":manifest,"seats":seats})
}

/// The previous manifest is sent once even when both families reuse parts.
#[test]
fn large_split_daemon_reuses_one_prior_manifest() {
    let fixture = TempDir::new();
    let root = fixture.path();
    let repo = root.join("repo");
    let state = root.join("state");
    fs::create_dir(&repo).unwrap();
    fs::create_dir_all(state.join("review-parts")).unwrap();
    git(&repo, &["init", "-q"]);
    write_fixture(&repo, false);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "base"]);
    let base = git(&repo, &["rev-parse", "HEAD"]);
    write_fixture(&repo, true);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "previous review"]);
    let previous = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["commit", "--allow-empty", "-qm", "retry head"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);

    let files = measure_review_patches(&repo, &base, &previous, None).unwrap();
    let limits = ReviewLimits::from_policy(&policy(), &Value::Null);
    let mut old = plan_review_parts(
        &base,
        &previous,
        &files,
        limits,
        &Value::Null,
        "",
        false,
        false,
    )
    .unwrap();
    old.manifest.criteria_digest = "fixture".into();
    add_integration_parts(&mut old, &repo, &files, "review", None);
    assert_eq!(old.manifest.parts.len(), PATCH_PARTS + 1);
    old.manifest.require_part_limit().unwrap();
    let manifest_bytes = serde_json::to_vec(&old.manifest).unwrap().len();
    let patch_bytes: usize = old.patches.iter().map(Vec::len).sum();
    // Keep the byte load above the original 1,001 single-line patch scopes.
    assert!(manifest_bytes >= 384 * 1024, "{manifest_bytes}");
    assert!(patch_bytes >= 192 * 1024, "{patch_bytes}");
    let reused_count = PAIR.len() * WITNESSES_PER_FAMILY;
    assert!(manifest_bytes * reused_count > RESPONSE_LIMIT);
    println!("fixture prior_manifest_bytes={manifest_bytes} patch_bytes={patch_bytes}");
    let mut legacy = old.manifest.clone();
    legacy
        .parts
        .resize(41, legacy.parts.last().unwrap().clone());
    let mut current = old.manifest.clone();
    current.head.clone_from(&head);
    assert!(reusable_part_receipts(&current, &history(&legacy)).is_empty());
    fs::write(
        state
            .join("review-parts")
            .join(format!("joined-{previous}.history.json")),
        history(&old.manifest).to_string(),
    )
    .unwrap();

    let (daemon, mut client) = serve(&state, root);
    let pid = daemon.child.id();
    let before = rss(pid).0;
    let reply = client.request(
        "tools/call",
        json!({
            "name":"plangraph_agent_spawn",
            "arguments":{"role":"review","prompt":"review","wait_seconds":0,"verbose":true,
                "card":{"review_parts":true,"review_checkout":repo,
                    "review_previous_head":previous,"review_criteria_digest":"fixture",
                    "diff_ref":{"repo":repo,"base":base,"head":head}}}
        }),
    );
    let (resident, peak) = rss(pid);
    let body = reply["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "split group returned no result at peak {peak} KiB: {}",
                reply["error"]
            )
        });
    let result: Value = serde_json::from_str(body).unwrap();
    println!(
        "split serve RSS KiB idle={before} peak={peak} after={resident}; parts={} reused={} response_bytes={}",
        result["manifest"]["parts"].as_array().unwrap().len(),
        result["reused"].as_array().unwrap().len(),
        body.len()
    );
    let reused = result["reused"].as_array().unwrap();
    assert_eq!(reused.len(), reused_count);
    assert_eq!(
        result["manifest"]["parts"].as_array().unwrap().len(),
        PATCH_PARTS + 1
    );
    assert!(
        body.len() < RESPONSE_LIMIT,
        "response was {} bytes",
        body.len()
    );
    assert_eq!(result["reuse_manifest"], json!(old.manifest));
    assert!(reused.iter().all(|proof| proof.get("manifest").is_none()));
}
