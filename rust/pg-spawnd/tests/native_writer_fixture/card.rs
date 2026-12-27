use serde_json::json;
use std::{
    env, fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Command,
};

/// Keep the supervisor CLI real and serve fixed probe evidence for a registered fixture.
pub(super) fn install_spawnd(bin: &Path, spawnd: &str, has_probe: bool) {
    if !has_probe {
        std::os::unix::fs::symlink(spawnd, bin.join("pg-spawnd")).unwrap();
        return;
    }
    pg_worker_core::executable_test_support::write_script(
        bin,
        "pg-spawnd",
        r#"#!/bin/sh
if [ "$1" = probe ]; then
    exec sed "s/\"ts_ms\":0/\"ts_ms\":$(date +%s)000/" "$FIXTURE_HOME/probe.json"
fi
exec "$NATIVE_BINARY" "$@"
"#,
    );
}

/// Give sequential fixture launches one local writer place and trusted release and tool evidence.
pub(super) fn write_local_registry(home: &Path, repo: &Path, build_mount: &Path, head: &str) {
    let config = home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let root = repo.parent().unwrap();
    fs::write(
        config.join("hosts.json"),
        json!({
            "version": 1,
            "self": "fixture",
            "public_repos": [],
            "hosts": [{
                "id": "fixture",
                "aliases": [],
                "transport": "local",
                "os": "linux",
                "state_dir": root.join("state"),
                "roles": ["implement"],
                "writer_places": 1,
                "session_mb": 1024,
                "repos": {"plangraph": {"root": repo, "worktrees_root":root.join("work"),
                    "remote":"origin", "import_roots":[], "cache_env":{}}},
                "caps": {"mem_floor_mb": 3000, "max_runs": 8, "max_writers": 1,
                    "max_seats": 1, "max_sessions": 1, "max_load_per_core": 1.0},
                "warmup": {"warmup_s":120, "ramp_mb": {"implement": 2048}}
            }]
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        config.join("plangraph.env"),
        format!("PLANGRAPH_BUILD_MOUNTS={}\n", build_mount.display()),
    )
    .unwrap();
    let state = home.join(".local/state/plangraph");
    fs::create_dir_all(state.join("host-ready")).unwrap();
    fs::write(
        state.join("release-built-tree.json"),
        json!({
            "schema":2, "activated_head":head, "binaries":{"pg-spawnd":{}}
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        state.join("host-ready/fixture.json"),
        json!({
            "host":"fixture", "ok":true, "checked_at":chrono::Utc::now().to_rfc3339(),
            "sandbox_ok":true, "tools_ok":true, "tokens_ok":true, "trust_ok":true,
            "keeper_ok":true, "run_root_ok":true, "target_dir_ok":true
        })
        .to_string(),
    )
    .unwrap();
    fs::write(
        home.join("probe.json"),
        json!({
            "host_id":"fixture", "ts_ms":0, "os":"linux", "cpus":8,
            "load1":0, "load5":0, "mem_total_mb":32768, "mem_available_mb":30000,
            "swap_total_mb":0, "swap_free_mb":0, "swap_in_pages_per_s":0, "psi_mem_avg10":0,
            "work_free_bytes":80_u64 << 30, "work_drive":repo,
            "cargo_free_bytes":80_u64 << 30, "cargo_drive":build_mount, "cargo_tools_ok":true,
            "writer_places":1, "writers_running":0,
            "release":{"launch_protocol":1, "run_record_schema":1, "placement_record_schema":1,
                "activation":"active", "installed_at":chrono::Utc::now().timestamp(), "behind_main":0}
        })
        .to_string(),
    )
    .unwrap();
}

/// Configure the legacy fixture to request card data from this test binary.
pub(super) fn command(test: &str) -> String {
    json!([
        env::current_exe().unwrap(),
        "--exact",
        format!("card_fixture::{test}"),
        "--nocapture"
    ])
    .to_string()
}

/// Report completed fixture work and optionally exercise a stale slice footer.
#[test]
fn write_status() {
    if env::var_os("PG_TEST_FIXTURE_WRITE_STATUS").is_none() {
        return;
    }
    let mut mode = String::new();
    std::io::stdin().read_to_string(&mut mode).unwrap();
    let output = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let head = std::str::from_utf8(&output.stdout).unwrap().trim();
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read("../record.json").unwrap()).unwrap();
    let path = PathBuf::from(record["writer_status_path"].as_str().unwrap());
    let footer = if mode == "stale" {
        "0".repeat(40)
    } else {
        head.to_owned()
    };
    let mut status = String::new();
    for key in record["item_keys"].as_array().unwrap() {
        let key = key.as_str().unwrap();
        if key == "demo:SECOND" {
            status.push_str("SKIPPED demo:SECOND Fixture exercises batch admission only\n");
        } else {
            status.push_str(&format!("DONE {key} {head}\n"));
        }
    }
    status.push_str(&format!(
        "batch DONE\nHEAD: {footer}\nREVIEW: none\nVERDICT: REQUEST_CHANGES\n"
    ));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, status).unwrap();
}

/// Emit one launch card for the requested native writer scenario.
#[test]
fn emit_card() {
    let Some(scenario) = env::var_os("PG_TEST_NATIVE_CARD") else {
        return;
    };
    let dir = PathBuf::from(env::var_os("FIXTURE_DIR").unwrap());
    let mut card = json!({
        "run_kind": "native-codex",
        "repo": dir.join("checkout"),
        "base_ref": "refs/heads/main",
        "base_reason": "Exercise explicitly pinned pushed and host-local fixture refs",
        "item_key": "demo:FIXTURE",
        "review_leg": "claude-sonnet-5-5-high",
        "review_override_reason": "D-6550 fixture credential review"
    });
    match scenario.to_str().unwrap() {
        "stale" | "writer" => {
            let review = dir.join("review");
            card["review_dir"] = json!(review);
            card["writer_status_path"] = json!(review.join(&scenario).with_extension("txt"));
        }
        "lifecycle" => {}
        _ => panic!("unexpected native writer fixture scenario {scenario:?}"),
    }
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "\n{card}").unwrap();
    stdout.flush().unwrap();
    // Keep the JSON as the last line by exiting before libtest prints its footer.
    std::process::exit(0);
}
