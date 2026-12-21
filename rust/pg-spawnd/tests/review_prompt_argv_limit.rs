#![cfg(target_os = "linux")]

mod common;
#[path = "../../test_support/python.rs"]
mod test_python;

use common::{ChildGuard, McpClient, TempDir};
use serde_json::{json, Value};
use std::{fs, path::Path, process::Command, time::Duration};

/// A real Agy child must receive both large review prompts in full through stdin.
#[test]
fn test_real_review_child_reaches_leg() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    // Affected CI builds this CLI to produce its plan. Full CI carries it in the Rust archive.
    let policy = test_python::cargo_binary("plangraph").expect(
        "build the checkout's plangraph binary with cargo build -p plangraph-cli --bin plangraph",
    );
    let fixture = TempDir::new();
    let dir = fixture.path();
    let repo = dir.join("repo");
    fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let result = pg_worker_core::git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        String::from_utf8(result.stdout).unwrap().trim().to_owned()
    };
    git(&["init", "-q"]);
    git(&["commit", "--allow-empty", "-qm", "base"]);
    fs::write(repo.join("example.txt"), "example\n").unwrap();
    git(&["add", "example.txt"]);
    git(&["commit", "-qm", "change"]);
    let head = git(&["rev-parse", "HEAD"]);
    let stamps = repo.join(".git/fast-checks");
    fs::create_dir(&stamps).unwrap();
    fs::write(stamps.join(&head), "green").unwrap();

    let leg = json!({"id":"agy-gemini-4-hydrogen-high", "model":"gemini-4-hydrogen-high", "harness":"agy", "family":"gemini"});
    let route = dir.join("route");
    let executable = pg_worker_core::executable_test_support::write_private_executable;
    executable(
        &route,
        format!(
            "#!/bin/sh\nprintf '%s\\n' '{}'\n",
            json!({"first_leg":leg, "legs":[leg]})
        ),
    );
    let agy = dir.join("agy");
    let response = json!({"event":"result", "result":{"status":"SUCCESS", "response":format!("FILES READ: example.txt\nHEAD: {head}\nVERDICT: PASS\nTEST_GAMING: no\n")}});
    executable(&agy, format!("#!/bin/sh\nset -eu\ncase \" $* \" in *' --input-format stream-json '*) ;; *) exit 2;; esac\ndir=${{0%/*}}\ncat > \"$dir/received\"\ntest \"$CARGO_TARGET_DIR\" = \"$CARGO_BUILD_BUILD_DIR\"\nprintf '%s' \"$CARGO_TARGET_DIR\" > \"$dir/cargo-target\"\nprintf '%s\\n' '{response}'\n"));

    let socket = dir.join("socket");
    let state = dir.join("state");
    let cargo = dir.join("shared-cargo");
    let spawnd = Path::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    std::os::unix::fs::symlink(spawnd, dir.join("pg-spawnd")).unwrap();
    let path = std::env::join_paths([dir, Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let child = Command::new(spawnd)
        .args(["serve", "--no-scope", "--socket"])
        .arg(&socket)
        .arg("--state")
        .arg(&state)
        .env_clear()
        .env("PATH", path)
        .env("HOME", dir)
        .env("PYTHONPATH", root.join("src"))
        .env("PG_SPAWND_PYTHON", test_python::command().get_program())
        .env("PG_SPAWND_ADAPTER", route)
        .env("PLANGRAPH_AGY_BIN", agy)
        .env("PLANGRAPH_BIN", policy)
        .env("CARGO_TARGET_DIR", &cargo)
        .env("CARGO_BUILD_BUILD_DIR", &cargo)
        .env("PLANGRAPH_CARGO_TARGET_DIR", &cargo)
        .env("PLANGRAPH_BUILD_MOUNTS", dir.join("missing-build-mount"))
        .env("PLANGRAPH_OMNIROUTE_LEG_STATE", "0")
        .env("PLANGRAPH_RELIABILITY_LEG_REF", "on")
        .spawn()
        .unwrap();
    let _guard = ChildGuard { child };
    let mut client = McpClient::connect(&socket);
    client.set_response_timeout(Duration::from_secs(45));
    client.initialize();
    for size in [200 * 1024, 300 * 1024] {
        let line = format!("Review note é {}\n", "x".repeat(512));
        let brief = format!(
            "Review this change.\n{}End of review brief.",
            line.repeat(size / line.len() + 1)
        );
        let reply = client.request("tools/call", json!({"name":"plangraph_agent_spawn", "arguments":{
            "role":"review", "writer_families":["gpt"], "prompt":brief, "leg":"agy-cli",
            "card":{"estimate_tokens":1000, "cwd":repo, "diff_ref":{"repo":repo, "base":"HEAD~1", "head":head}},
            "wait_seconds":20, "verbose":true
        }}));
        let record: Value = serde_json::from_str(
            reply["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_else(|| panic!("{reply}")),
        )
        .unwrap();
        assert_eq!(record["status"], "completed", "{size}: {record}");
        assert_eq!(record["attempts"][0]["status"], "completed");
        assert_eq!(record["chosen_leg"]["id"], leg["id"]);
        assert_eq!(record["verdict"], "pass");
        let target = fs::read_to_string(dir.join("cargo-target")).unwrap();
        let target = Path::new(&target);
        assert!(target.starts_with(state.join("launch")));
        assert_ne!(target, cargo);
        assert_eq!(target.file_name().unwrap(), "cargo-target");
        assert!(
            !target.exists(),
            "terminal review left its private Cargo target"
        );
        let received: Value =
            serde_json::from_slice(&fs::read(dir.join("received")).unwrap()).unwrap();
        let prompt = received["message"]["content"].as_str().unwrap();
        assert!(
            prompt.contains(&brief),
            "the {size}-byte brief did not reach the reviewer intact"
        );
        let run_dir = Path::new(record["seat_dir"].as_str().unwrap())
            .parent()
            .unwrap();
        assert!(
            prompt == fs::read_to_string(run_dir.join("prompt.txt")).unwrap(),
            "the {size}-byte review prompt differs from the recorded prompt"
        );
        let saved: Value =
            serde_json::from_slice(&fs::read(run_dir.join("record.json")).unwrap()).unwrap();
        assert_eq!(saved["status"], "completed");
        assert_eq!(saved["exit_code"], 0);
    }
}
