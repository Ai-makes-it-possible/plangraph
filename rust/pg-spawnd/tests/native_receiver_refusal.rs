//! Detached native startup rejects a queued admission before assigning drives or a writer.
#![cfg(target_os = "linux")]

#[path = "../../test_support/build_host.rs"]
mod build_host;
#[path = "common/spawnd_env.rs"]
mod spawnd_env;
#[path = "../../test_support/python.rs"]
mod test_python;

use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

#[path = "native_receiver_refusal/record.rs"]
mod record;

/// Exercise the native-writer entry point with a busy CPU sample and private launch records.
#[test]
fn native_receiver_proves_only_its_unreserved_capacity_refusal() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let proc = root.join("proc");
    fs::create_dir_all(proc.join("pressure")).unwrap();
    fs::write(proc.join("pressure/cpu"), "some avg60=20.00 total=1\n").unwrap();
    for case in [
        "owned",
        "manual",
        "wrongrun",
        "wrongrepo",
        "wrongdigest",
        "cancelled",
        "reserved",
        "oldmap",
        "oldarray",
        "wrongtick",
    ] {
        let id = format!("run-{case}");
        let dir = root.join("runs").join(&id);
        fs::create_dir_all(&dir).unwrap();
        let record_path = dir.join("record.json");
        let request_path = dir.join(if case == "manual" {
            "request.json"
        } else {
            "native-request.json"
        });
        let record = json!({"run_id":id, "role":"implement", "run_kind":"native-codex",
            "status":"running", "started":1.0, "host":"fixture", "repo":root,
            "item_key":"demo:ONE", "item_keys":["demo:ONE"]});
        let mut saved = record.clone();
        match case {
            "wrongrun" => saved["run_id"] = json!("run-other"),
            "wrongrepo" => saved["repo"] = json!(root.join("another-repo")),
            "wrongdigest" => saved["native_request_sha256"] = json!("00".repeat(32)),
            "cancelled" => {
                saved["status"] = json!("cancelled");
                saved["ended"] = json!(2.0);
            }
            "reserved" => saved["cargo_build"] = json!({"primary":"fixture-target"}),
            "oldmap" | "oldarray" => {
                saved["status"] = json!("refused");
                saved["ended"] = json!(2.0);
                saved["reason"] = json!("cpu_short: prior receiver");
                saved["receiver_capacity_refused"] = if case == "oldmap" {
                    json!({"demo:ONE":17})
                } else {
                    json!([17])
                };
            }
            "wrongtick" => {
                let adapter = std::process::id();
                let start =
                    pg_worker_core::run::group_unix::proc_start_time(Path::new("/proc"), adapter)
                        .unwrap();
                saved["supervisor_pid"] = json!(adapter);
                saved["supervisor_pid_start"] = json!(start + 1);
            }
            _ => (),
        }
        fs::write(&record_path, saved.to_string()).unwrap();
        let card = json!({"lane_admitted":true, "item_keys":["demo:ONE"],
            "claim_epochs":{"demo:ONE":17}, "writer_status_path":root.join("status.txt")});
        fs::write(
            &request_path,
            json!({"record":record, "record_path":record_path,
            "card":card, "prompt":"fixture"})
            .to_string(),
        )
        .unwrap();
        let output = Command::new(spawnd_env::spawnd_binary())
            .env_clear()
            .env("HOME", &root)
            .env("PATH", "/usr/bin:/bin")
            .env("PLANGRAPH_PROC_ROOT", &proc)
            .args(["native-writer", request_path.to_str().unwrap()])
            .output()
            .unwrap();
        assert!(!output.status.success(), "{case}: {output:?}");
        if case == "wrongdigest" {
            assert!(String::from_utf8_lossy(&output.stderr)
                .contains("native request changed after receiver startup was bound"));
        }
        let row: Value = serde_json::from_slice(&fs::read(&record_path).unwrap()).unwrap();
        if matches!(case, "owned" | "manual") {
            assert_eq!(output.status.code(), Some(3));
            assert_eq!(row["status"], "refused", "{row}");
            assert_eq!(
                row["reason"].as_str().unwrap().split(':').next(),
                Some("cpu_short")
            );
            assert!(row["receiver_capacity_refused"].is_null());
            assert_eq!(row["writer_status_path"], card["writer_status_path"]);
            assert!(
                row["ended"].is_number() && row["cargo_build"].is_null() && row["pid"].is_null()
            );
        } else {
            assert_eq!(row, saved, "{case}");
        }
        assert!(!dir.join("worktree").exists());
    }
}

/// Start through the real detached Python adapter, then replay its exact request on idle CPU.
#[test]
fn spawn_adapter_pins_its_pid_and_cannot_replay_the_receiver_refusal() {
    detached_refusal(false, false, None);
}

/// Preserve the measured reason and fence replay when the public checkout is scrubbed.
#[test]
fn spawn_adapter_keeps_measured_diagnostic_for_a_scrubbed_checkout() {
    detached_refusal(true, false, None);
}

/// An extra grant cannot produce evidence for an admitted one-item roster.
#[test]
fn spawn_adapter_omits_epoch_evidence_for_an_extra_grant() {
    detached_refusal(false, true, None);
}

/// The current adapter reaches drive reservation with the real base binary and idle CPU.
#[test]
#[ignore = "requires an ordinary base pg-spawnd and a real build mount"]
fn spawn_adapter_launches_with_the_base_binary() {
    let base = std::env::var_os("PG_TEST_BASE_SPAWND").expect("base pg-spawnd fixture");
    detached_refusal(false, false, Some(Path::new(&base)));
}

/// Exercise the actual terminal rewrite, then replay matching and changed requests.
fn detached_refusal(redacted_repo: bool, extra_epoch: bool, base: Option<&Path>) {
    use std::os::unix::fs::symlink;

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let checkout_fixture = pg_worker_core::git_test_support::main_checkout();
    let mut repo = checkout_fixture.path().to_owned();
    if redacted_repo {
        repo = root.join("build_key=fixture/repo");
        fs::create_dir_all(repo.parent().unwrap()).unwrap();
        fs::rename(checkout_fixture.path(), &repo).unwrap();
    }
    let public_repo = if redacted_repo {
        root.join("build_key=[REDACTED]")
    } else {
        repo.clone()
    };
    let bin = root.join("bin");
    let state = root.join("spawn");
    let proc = root.join("proc");
    let pressure = proc.join("pressure/cpu");
    fs::create_dir(&bin).unwrap();
    fs::create_dir_all(pressure.parent().unwrap()).unwrap();
    let avg = if base.is_some() { "0.00" } else { "20.00" };
    fs::write(&pressure, format!("some avg60={avg} total=1\n")).unwrap();
    let daemon = base
        .map_or_else(spawnd_env::spawnd_binary, Path::to_path_buf)
        .canonicalize()
        .unwrap();
    symlink(&daemon, bin.join("pg-spawnd")).unwrap();
    symlink("/usr/bin/git", bin.join("git")).unwrap();
    for tool in ["codex", "cargo"] {
        symlink("/bin/true", bin.join(tool)).unwrap();
    }

    let checkout = test_python::cargo_manifest::manifest_dir().join("../..");
    let host = root.join("host");
    let mut command = test_python::command();
    command.env_clear();
    let mount = if base.is_some() {
        let mount = std::env::var_os("PG_TEST_BASE_BUILD_MOUNT").expect("real build mount");
        let mount = std::path::PathBuf::from(mount);
        assert!(mount.is_dir(), "missing real build mount: {mount:?}");
        mount
    } else {
        root.join("build")
    };
    build_host::configure(&mut command, &host, "fixture", Some(&mount));
    if base.is_some() {
        command.env_remove("PG_TEST_BUILD_MOUNT");
    }
    let registry = host.join("config/plangraph/hosts.json");
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    hosts["hosts"][0]["caps"] = json!({"mem_floor_mb":0});
    hosts["hosts"][0]["warmup"] = json!({"ramp_mb":{"implement":1}});
    fs::write(&registry, hosts.to_string()).unwrap();
    let profile = host.join("configuration/hosts/fixture.toml");
    let previous = fs::read_to_string(&profile).unwrap();
    fs::write(&profile, format!("writer_places = 1\n{previous}")).unwrap();
    let status = root.join("writer-status-é.txt");
    let slices = root.join("paths_key=fixture/writer-slices.txt");
    let item = "demo:MERGE-CLOSE-NAMED-KEYS-PASS";
    let mut card = json!({"repo":repo, "run_kind":"native-codex", "item_key":item,
        "claim_epochs":{(item):17}, "writer_status_path":status, "writer_slices_path":slices});
    if extra_epoch {
        card["claim_epochs"]["demo:OTHER"] = json!(25);
    }
    let output = command
        .current_dir(&repo)
        .env("HOME", &root)
        .env("PATH", &bin)
        .env("PYTHONPATH", checkout.join("src"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("PLANGRAPH_PROC_ROOT", &proc)
        .args(["-m", "plangraph.spawner.cli", "--state"])
        .arg(&state)
        .args(["spawn", "--card", &card.to_string(), "--wait", "30"])
        .arg(format!("Plan item: {item}"))
        .output()
        .unwrap();
    let run: Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|_| panic!("{output:?}"));
    if base.is_some() {
        assert!(run["cargo_build"].is_object(), "{run}");
        assert!(run["receiver_capacity_refused"].is_null(), "{run}");
        return;
    }
    let dir = state.join("runs").join(run["run_id"].as_str().unwrap());
    let path = dir.join("record.json");
    let pid = u32::try_from(run["supervisor_pid"].as_u64().unwrap()).unwrap();
    let start = run["supervisor_pid_start"].as_u64().unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !pg_spawnd::unix_process::pid_gone(pid, Some(start)) {
        assert!(
            std::time::Instant::now() < deadline,
            "adapter did not exit: {run}"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let saved_bytes = fs::read(&path).unwrap();
    let saved: Value = serde_json::from_slice(&saved_bytes).unwrap();
    assert_eq!(saved["repo"], json!(public_repo));
    assert!(saved["receiver_capacity_refused"].is_null());
    fs::write(&pressure, "some avg60=0.00 total=1\n").unwrap();
    let request = dir.join("native-request.json");
    let replay = || {
        Command::new(&daemon)
            .env_clear()
            .env("HOME", &root)
            .env("PATH", &bin)
            .env("XDG_CONFIG_HOME", host.join("config"))
            .env("PLANGRAPH_BUILD_MOUNTS", &mount)
            .env("PG_TEST_BUILD_MOUNT", &mount)
            .env("PLANGRAPH_PROC_ROOT", &proc)
            .arg("native-writer")
            .arg(&request)
            .output()
            .unwrap()
    };
    if redacted_repo {
        assert_eq!(saved["status"], "failed", "{saved}");
        let reason = saved["reason"].as_str().unwrap();
        assert!(reason.contains("native capacity refusal unconfirmed:"));
        assert!(reason.contains("cpu_short:"));
        assert!(reason.contains("some avg60 20.00"));
        assert!(reason.contains("receiver admission changed before capacity refusal"));
        assert!(saved["pid"].is_null() && saved["cargo_build"].is_null());
        let mut changed: Value = serde_json::from_slice(&fs::read(&request).unwrap()).unwrap();
        for alternate in [false, true] {
            if alternate {
                changed["record"]["repo"] = json!(root.join("build_key=unrelated/repo"));
                changed["card"]["repo"] = changed["record"]["repo"].clone();
                fs::write(&request, changed.to_string()).unwrap();
            }
            let blocked = replay();
            assert_eq!(blocked.status.code(), Some(2), "{blocked:?}");
            assert_eq!(
                String::from_utf8_lossy(&blocked.stderr).trim_end(),
                reason.trim_end()
            );
            assert_eq!(fs::read(&path).unwrap(), saved_bytes);
        }
        assert!(!dir.join("worktree").exists());
        return;
    }
    assert_eq!(run["status"], "refused", "{run}");
    assert_eq!(saved["exit_code"], 3, "{saved}");
    assert_eq!(saved["status"], "refused");
    assert!(saved["reason"].as_str().unwrap().starts_with("cpu_short:"));
    assert_eq!(saved["item_keys"], json!([item]));
    assert_eq!(saved["writer_status_path"], status.to_str().unwrap());
    let public_slices = json!(root.join("paths_key=[REDACTED]"));
    assert_eq!(saved["writer_slices_path"], public_slices);
    assert_eq!(run["repo"], json!(public_repo));
    assert_eq!(run["writer_slices_path"], public_slices);
    // Rust serializes this character as UTF-8. The adapter's terminal save escapes it.
    assert!(std::str::from_utf8(&saved_bytes)
        .unwrap()
        .contains(r"\u00e9"));
    let journaled = fs::read_dir(state.join("run-lifecycle"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .map(|path| serde_json::from_slice::<Value>(&fs::read(path).unwrap()).unwrap())
        .find(|row| row["record"]["status"] == "refused")
        .unwrap();
    assert_eq!(journaled["record"]["repo"], json!(public_repo));
    assert_eq!(journaled["record"]["writer_slices_path"], public_slices);
    assert!(journaled["record"]["receiver_capacity_refused"].is_null());
    assert!(saved["pid"].is_null() && saved["cargo_build"].is_null());
    assert!(saved["supervisor_pid"].as_u64().is_some_and(|pid| pid > 1));
    assert!(saved["supervisor_pid_start"]
        .as_u64()
        .is_some_and(|start| start > 0));
    assert_eq!(
        saved["receiver_refusal_adapter"],
        json!({"pid": saved["supervisor_pid"], "start": saved["supervisor_pid_start"]})
    );

    let same = replay();
    assert_eq!(same.status.code(), Some(3), "{same:?}");
    assert!(String::from_utf8_lossy(&same.stderr).contains("cpu_short:"));
    assert_eq!(fs::read(&path).unwrap(), saved_bytes);

    let mut changed: Value = serde_json::from_slice(&fs::read(&request).unwrap()).unwrap();
    changed["record"]["repo"] = json!(root.join("build_key=unrelated/repo"));
    changed["card"]["repo"] = changed["record"]["repo"].clone();
    fs::write(&request, changed.to_string()).unwrap();
    let mismatch = replay();
    assert!(!mismatch.status.success(), "{mismatch:?}");
    assert!(String::from_utf8_lossy(&mismatch.stderr)
        .contains("native request changed after receiver startup was bound"));

    let other_path = root
        .join("other-state/runs")
        .join(run["run_id"].as_str().unwrap())
        .join("record.json");
    changed["record_path"] = json!(other_path);
    fs::write(&request, changed.to_string()).unwrap();
    let redirected = replay();
    assert!(!redirected.status.success(), "{redirected:?}");
    assert!(String::from_utf8_lossy(&redirected.stderr)
        .contains("native receiver request does not name its saved run"));
    assert!(!other_path.exists());
    assert_eq!(fs::read(&path).unwrap(), saved_bytes);
    assert!(!dir.join("worktree").exists());
}
