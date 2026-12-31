use super::*;

/// Keep the base record reply and require the adapter to publish its startup snapshot.
#[test]
fn writer_record_reply_keeps_the_base_adapter_contract() {
    use std::{io::Write, process::Stdio};

    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let dir = root.join("runs/run-bind");
    let request = dir.join("native-request.json");
    let record = dir.join("record.json");
    let status = root.join("status.txt");
    let mut launch = json!({
        "record_path":record, "prompt":"fixture",
        "record":{"run_id":"run-bind", "role":"implement", "run_kind":"native-codex",
            "status":"running", "repo":root},
        "card":{"lane_admitted":true, "writer_status_path":status, "writer_slices_path":7,
            "claim_epochs":{"demo:ONE":17}}
    });
    let project = |input: &[u8]| {
        let mut child = Command::new(spawnd_env::spawnd_binary())
            .env_clear()
            .args(["native-writer-policy", "record"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    };
    let input =
        |launch: &Value| json!({"places":1, "card":launch["card"], "startup":launch}).to_string();

    let invalid = project(b"{");
    assert!(
        !invalid.status.success() && invalid.stdout.is_empty(),
        "{invalid:?}"
    );
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("invalid native writer policy JSON"));
    let legacy = project(
        json!({"places":1, "card":launch["card"]})
            .to_string()
            .as_bytes(),
    );
    let with_startup = project(input(&launch).as_bytes());
    assert!(legacy.status.success(), "{legacy:?}");
    assert!(with_startup.status.success(), "{with_startup:?}");
    assert_eq!(legacy.stdout, with_startup.stdout);
    let fields: Value = serde_json::from_slice(&legacy.stdout).unwrap();
    assert_eq!(fields["writer_places"], 1);
    assert!(fields.get("native_startup_sha256").is_none());
    assert!(fields.get("writer_status_path").is_none());
    assert!(fields.get("writer_slices_path").is_none());
    assert!(fields.get("claim_epochs").is_none());
    assert!(!request.exists() && !record.exists());
    launch["record"]
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());

    let start = || {
        Command::new(spawnd_env::spawnd_binary())
            .env_clear()
            .arg("native-writer")
            .arg(&request)
            .output()
            .unwrap()
    };
    fs::create_dir_all(&request).unwrap();
    let blocked = start();
    assert!(!blocked.status.success(), "{blocked:?}");
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("native request unreadable"));
    assert!(request.is_dir() && !record.exists());
    fs::remove_dir(&request).unwrap();
    fs::write(&request, launch.to_string()).unwrap();
    let orphan = start();
    assert!(!orphan.status.success(), "{orphan:?}");
    assert!(String::from_utf8_lossy(&orphan.stderr)
        .contains("native receiver admission has not been published"));
    assert!(!record.exists() && !dir.join("worktree").exists());
}

/// Publish the same scrubbed disk refusal in both places while retaining the private request.
#[test]
fn standalone_disk_refusal_scrubs_public_paths() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let proc = root.join("proc");
    fs::create_dir_all(proc.join("pressure")).unwrap();
    fs::write(proc.join("pressure/cpu"), "some avg60=0.00 total=1\n").unwrap();
    let dir = root.join("runs/run-disk");
    fs::create_dir_all(&dir).unwrap();
    let request = dir.join("request.json");
    let record = dir.join("record.json");
    let repo = root.join("label=fixture").join("a1".repeat(24));
    let env_value = "fixture-env-value";
    let status = root.join(env_value).join("status.txt");
    let slices = root.join("PaThS_KeY=fixture)/writer-slices.txt");
    let launch = json!({
        "record_path": record, "prompt": "fixture", "cargo_build": "invalid",
        "record": {"run_id": "run-disk", "run_kind": "native-codex", "repo": repo},
        "card": {"writer_status_path": status, "writer_slices_path": slices},
    });
    let private = launch.to_string();
    fs::write(&request, &private).unwrap();
    let output = Command::new(spawnd_env::spawnd_binary())
        .env_clear()
        .env("HOME", &root)
        .env("FIXTURE_TOKEN", env_value)
        .env("PLANGRAPH_PROC_ROOT", &proc)
        .arg("native-writer")
        .arg(&request)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");

    let saved: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let journaled: Value =
        serde_json::from_slice(&fs::read(root.join("run-lifecycle/1.json")).unwrap()).unwrap();
    assert_eq!(journaled["record"], saved);
    assert_eq!(saved["reason"], "disk_low: invalid admitted cargo target");
    assert_eq!(saved["error"], saved["reason"]);
    assert_eq!(saved["repo"], json!(repo));
    assert_eq!(
        saved["writer_status_path"],
        json!(root.join("[REDACTED]/status.txt"))
    );
    assert_eq!(
        saved["writer_slices_path"],
        json!(root.join("PaThS_KeY=[REDACTED]"))
    );
    assert_eq!(fs::read_to_string(&request).unwrap(), private);
    assert!(!dir.join("worktree").exists());
}

/// A corrected standalone build pin can hit CPU pressure and become terminal.
#[test]
fn standalone_build_pin_retry_records_cpu_refusal() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().canonicalize().unwrap();
    let proc = root.join("proc");
    let pressure = proc.join("pressure/cpu");
    fs::create_dir_all(pressure.parent().unwrap()).unwrap();
    fs::write(&pressure, "some avg60=0.00 total=1\n").unwrap();
    let mount = root.join("build");
    fs::create_dir(&mount).unwrap();
    let dir = root.join("runs/run-pinretry");
    fs::create_dir_all(&dir).unwrap();
    let request = dir.join("request.json");
    let record = dir.join("record.json");
    let journal = root.join("run-lifecycle");
    let command = || {
        let mut command = Command::new(spawnd_env::spawnd_binary());
        command
            .env_clear()
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("PLANGRAPH_BUILD_MOUNTS", &mount)
            .env("PG_TEST_BUILD_MOUNT", &mount)
            .env("PLANGRAPH_PROC_ROOT", &proc);
        command
    };
    let pin = command().args(["host", "build-target"]).output().unwrap();
    assert!(pin.status.success(), "{pin:?}");
    let mut launch = json!({
        "record_path": record, "prompt": "fixture", "cargo_build": "invalid",
        "record": {"run_id": "run-pinretry", "run_kind": "native-codex", "repo": root},
    });
    let invoke = |launch: &Value| {
        fs::write(&request, launch.to_string()).unwrap();
        command()
            .arg("native-writer")
            .arg(&request)
            .output()
            .unwrap()
    };

    let disk = invoke(&launch);
    assert!(disk.status.success(), "{disk:?}");
    let disk_bytes = fs::read(&record).unwrap();
    let disk_record: Value = serde_json::from_slice(&disk_bytes).unwrap();
    assert_eq!(
        disk_record["reason"],
        "disk_low: invalid admitted cargo target"
    );
    let disk_entry = fs::read(journal.join("1.json")).unwrap();
    let journaled: Value = serde_json::from_slice(&disk_entry).unwrap();
    assert_eq!(journaled["record"], disk_record);

    launch["cargo_build"] = serde_json::from_slice(&pin.stdout).unwrap();
    fs::write(&pressure, "some avg60=20.00 total=1\n").unwrap();
    let cpu = invoke(&launch);
    assert_eq!(cpu.status.code(), Some(3), "{cpu:?}");
    let cpu_bytes = fs::read(&record).unwrap();
    let saved: Value = serde_json::from_slice(&cpu_bytes).unwrap();
    let reason = saved["reason"].as_str().unwrap();
    assert!(reason.starts_with("cpu_short:"));
    assert!(reason.contains("some avg60 20.00"));
    assert_eq!(String::from_utf8_lossy(&cpu.stderr).trim_end(), reason);
    assert_eq!(saved["status"], "refused");
    assert_eq!(saved["exit_code"], 3);
    assert_eq!(saved["error"], saved["reason"]);
    assert!(saved["native_build_retry_sha256"].is_null());
    assert!(saved["receiver_capacity_refused"].is_null());
    assert!(saved["receiver_refusal_adapter"].is_null());
    assert!(saved["pid"].is_null() && saved["cargo_build"].is_null());
    assert!(saved["drive_reservation"].is_null());
    let cpu_entry: Value =
        serde_json::from_slice(&fs::read(journal.join("2.json")).unwrap()).unwrap();
    assert_eq!(cpu_entry["record"], saved);
    assert_eq!(fs::read(journal.join("1.json")).unwrap(), disk_entry);

    fs::write(&pressure, "some avg60=0.00 total=1\n").unwrap();
    let replay = invoke(&launch);
    assert_eq!(replay.status.code(), Some(3), "{replay:?}");
    assert_eq!(String::from_utf8_lossy(&replay.stderr).trim_end(), reason);
    launch["cargo_build"] = json!("invalid");
    let changed = invoke(&launch);
    assert_eq!(changed.status.code(), Some(2), "{changed:?}");
    assert!(String::from_utf8_lossy(&changed.stderr)
        .contains("native request changed after receiver startup was bound"));
    assert_eq!(fs::read(&record).unwrap(), cpu_bytes);
    assert!(!journal.join("3.json").exists());
    assert!(!dir.join("worktree").exists());
}
