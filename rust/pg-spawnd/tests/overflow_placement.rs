#![cfg(unix)]
use serde_json::{json, Value};

#[path = "../../test_support/python.rs"]
mod test_python;

#[test]
fn legacy_overflow_dispatches_an_admitted_local_fallback() {
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path();
    let lookup = home.join("bin");
    let config = home.join("config/plangraph");
    let repo = home.join("repo");
    let mount = home.join("build-mount");
    std::fs::create_dir(&lookup).unwrap();
    std::fs::create_dir(&repo).unwrap();
    std::fs::create_dir(&mount).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let card = home.join("card.json");
    let prompt = home.join("prompt");
    std::fs::write(&card, r#"{"host":"requested-worker"}"#).unwrap();
    std::fs::write(&prompt, "fixture prompt").unwrap();
    for (public, floor) in [(false, 0_u64), (true, 0), (true, 1_000_000_000)] {
        std::fs::write(
            config.join("hosts.json"),
            json!({
                "self":"fixture",
                "public_repos":if public { vec!["plangraph"] } else { vec![] },
                "hosts":[{
                    "id":"fixture", "os":"linux", "transport":"local",
                    "roles":["implement"], "caps":{"mem_floor_mb":floor},
                    "warmup":{"ramp_mb":{"implement":1}},
                    "repos":{"plangraph":{"root":repo}}
                }]
            })
            .to_string(),
        )
        .unwrap();
        let output = pg_worker_core::host_command::capture(
            placement_python(home, &lookup)
                .env("PLANGRAPH_DISK_FLOOR_GB", "0")
                .env("PLANGRAPH_BUILD_MOUNTS", &mount)
                .env("PG_TEST_BUILD_MOUNT", &mount)
                .args(["-m", "plangraph.spawner.overflow", "spawn", "--repo"])
                .arg(&repo)
                .arg("--card")
                .arg(&card)
                .arg("--prompt")
                .arg(&prompt)
                .arg("--state")
                .arg(home.join("runs"))
                // Only the local spawn parser consumes this flag, before starting a run.
                .args(["--wait", "fixture-local-dispatch"]),
            std::time::Duration::from_secs(15),
        )
        .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{output:?}");
        assert_eq!(
            stderr.contains("invalid float value: 'fixture-local-dispatch'"),
            floor == 0,
            "public={public} floor={floor}: {stderr}"
        );
        if floor != 0 {
            let record: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(record["status"], "refused");
        }
    }
}

/// Run the real Python entry point with a fixture transport isolated from live configuration.
fn placement_python(home: &std::path::Path, lookup: &std::path::Path) -> std::process::Command {
    let spawnd = std::path::Path::new(env!("CARGO_BIN_EXE_pg-spawnd"));
    let mut python = test_python::command();
    python
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env(
            "PATH",
            std::env::join_paths([
                lookup,
                spawnd.parent().unwrap(),
                std::path::Path::new("/usr/bin"),
                std::path::Path::new("/bin"),
            ])
            .unwrap(),
        )
        .env("FIXTURE_SPAWND", spawnd)
        .env_remove("PG_JAIL_BIN")
        .env_remove("PLANGRAPH_BUILD_MOUNTS")
        .env_remove("PLANGRAPH_WORKTREE_MOUNTS")
        .env_remove("PLANGRAPH_ADMITTED_CARGO_TARGET")
        .env("PLANGRAPH_CARGO_TARGET_DIR", home.join("cargo"));
    python
}
