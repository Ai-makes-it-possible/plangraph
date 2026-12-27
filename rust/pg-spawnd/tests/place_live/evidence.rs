use super::*;

#[test]
fn forwarded_session_refuses_missing_registry() {
    let fleet = Fleet::new(&[]);
    let root = fleet.root.path();
    fs::remove_file(root.join("config/plangraph/hosts.json")).unwrap();
    let policy = root.join("policy.json");
    fs::write(
        &policy,
        r#"{"hosts":[{"name":"origin","memory_floor_gib":0}]}"#,
    )
    .unwrap();
    let prompt = root.join("prompt");
    fs::write(&prompt, "Fixture prompt").unwrap();
    let mcp = root.join("mcp.json");
    fs::write(&mcp, "{}").unwrap();
    let result = fleet
        .command(&["session", "review"])
        .arg(root)
        .args(["sonnet", "high"])
        .arg(prompt)
        .arg("--dry-run")
        .arg("--mcp")
        .arg(mcp)
        .env("FLEET_LOCAL_HOST", "origin")
        .env("FLEET_FORWARDED", "1")
        .env("FLEET_HOST_POLICY", policy)
        .env_remove("FLEET_HOST_REGISTRY")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2), "{result:?}");
    assert!(
        String::from_utf8_lossy(&result.stderr)
            .contains("host registry is required for forwarded placement"),
        "{result:?}"
    );
}

/// A pinned checkout can be measured even without a configured worktree mount list.
#[test]
fn probe_measures_the_pinned_checkout_filesystem() {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    let fleet = Fleet::new(&[]);
    let path = fleet.root.path().to_str().unwrap();
    let encoded = URL_SAFE_NO_PAD.encode(path);
    let probe = choice(&mut fleet.command(&[
        "probe",
        "--json",
        "--work-cwd",
        &encoded,
        "--host-id",
        "origin",
    ]));
    assert_eq!(probe["work_drive"], path);
    assert!(probe["work_free_bytes"].is_u64(), "{probe}");

    let resources =
        choice(&mut fleet.command(&["probe", "--json", "--resources-only", "--host-id", "origin"]));
    assert!(resources["cargo_tools_ok"].is_boolean(), "{resources}");
    assert!(resources["work_free_bytes"].is_null(), "{resources}");
    assert!(resources["cargo_free_bytes"].is_null(), "{resources}");
}

/// The local readings and the real probe reply count the same registry-owned runs.
#[test]
#[cfg(target_os = "linux")]
fn place_live_and_refresh_use_the_probe_run_directory() {
    let fleet = Fleet::new(&[]);
    let folder = fleet.root.path().join("registry-state/runs/run-fixture");
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        folder.join("record.json"),
        json!({
            "run_id":"run-fixture","status":"running","run_kind":"native-codex","role":"implement"
        })
        .to_string(),
    )
    .unwrap();
    let abandoned = fleet.root.path().join("registry-state/runs/run-abandoned");
    fs::create_dir_all(&abandoned).unwrap();
    let abandoned = abandoned.join("record.json");
    let record = json!({"run_id":"run-abandoned","status":"running","role":"implement",
        "run_kind":"native-codex","pid":i32::MAX,"pid_start":1})
    .to_string();
    fs::write(&abandoned, &record).unwrap();
    let state = fleet.root.path().join(".local/state/plangraph");
    let command = |args: &[&str]| {
        let mut command = fleet.command(args);
        command
            .env_remove("PLANGRAPH_SPAWN_STATE")
            .env_remove("XDG_STATE_HOME");
        command
    };
    let reply = choice(&mut command(&["probe", "--json", "--host-id", "origin"]));
    assert_eq!(reply["writers_running"], 1, "{reply}");
    assert_eq!(fs::read_to_string(&abandoned).unwrap(), record);
    let live = choice(&mut command(&[
        "place",
        "--live",
        "--class",
        "writer",
        "--hosts",
        "origin",
        "--run-id",
        "run-count",
    ]));
    assert!(
        live["inputs"]["origin"]
            .as_str()
            .unwrap()
            .contains("writers_running=1"),
        "{live}"
    );
    choice(&mut command(&["place", "--refresh"]));
    let path = state.join("placement-shadow/implement-live.json");
    let request: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(
        request["hosts"][0]["writers_running"],
        reply["writers_running"]
    );
    assert_eq!(fs::read_to_string(abandoned).unwrap(), record);
}

/// A failure before probing is recorded as unavailable rather than as a start.
#[test]
fn place_live_logs_an_alarm_for_an_invalid_candidate() {
    let fleet = Fleet::new(&["worker"]);
    let error = fleet
        .place("research", "unknown", "run-fixture")
        .output()
        .unwrap();
    assert!(!error.status.success());
    assert!(String::from_utf8_lossy(&error.stderr).contains("placement_unavailable"));
    let rows = decisions(fleet.root.path());
    assert_eq!(rows[0]["alarm"], "placement_unavailable");
    assert!(rows[0]["decision"]["host"].is_null());
}

/// One invalid profile stays local and an effective disk floor reaches the live command.
#[test]
fn places_with_per_host_profile_limits() {
    let fleet = Fleet::new(&["limited", "broken", "room"]);
    for id in ["limited", "broken", "room"] {
        fleet.host(id, 0.0, 0, 0, Some(80 << 30));
    }
    let root = fleet.root.path();
    let profiles = root.join("configuration/hosts");
    fs::create_dir_all(&profiles).unwrap();
    fs::write(
        profiles.join("limited.toml"),
        "host='limited'\n[limits]\nmin_free_gb=100\n",
    )
    .unwrap();
    fs::write(profiles.join("broken.toml"), "[").unwrap();
    let path = root.join("config/plangraph/hosts.json");
    let mut registry: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    registry["hosts"][0]["repos"]["plangraph"] = json!({
        "root":root,"worktrees_root":root,"remote":"origin","import_roots":[],"cache_env":{}
    });
    fs::write(path, registry.to_string()).unwrap();
    for (id, detail) in [
        ("limited", "work disk"),
        ("broken", "invalid placement profile"),
    ] {
        let refusal = choice(&mut fleet.place("reviewer", id, &format!("run-{id}")));
        assert!(
            refusal["refusals"][0]["reason"]
                .as_str()
                .unwrap()
                .contains(detail),
            "{refusal}"
        );
    }
    assert_eq!(
        choice(&mut fleet.place("reviewer", "room", "run-room"))["host"],
        "room"
    );
}

/// An unwritable optional or default journal still returns its committed admission.
#[test]
fn log_failure_preserves_the_choice() {
    for optional in [true, false] {
        let fleet = Fleet::new(&["worker"]);
        fleet.host("worker", 0.0, 0, 0, Some(80 << 30));
        let mut command = fleet.place("writer", "worker", "run-fixture");
        if optional {
            command.arg("--log").arg(fleet.root.path());
        } else {
            fs::create_dir(fleet.root.path().join("placement")).unwrap();
            fs::create_dir(fleet.root.path().join("placement/decisions.jsonl")).unwrap();
        }
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(answer["host"], "worker");
        assert!(String::from_utf8_lossy(&output.stderr).contains("placement decision journal"));
        assert!(fleet.root.path().join("admission-ledger.json").is_file());
    }
}

/// The seat launch entry point refuses a full fleet and forwards only to a fit worker.
#[test]
fn seat_spawn_uses_live_cpu_placement() {
    let fleet = Fleet::new(&["worker", "backup"]);
    let root = fleet.root.path();
    let registry = root.join("config/plangraph/hosts.json");
    let mut hosts: Value = serde_json::from_slice(&fs::read(&registry).unwrap()).unwrap();
    let repo = root.join("checkout");
    fs::create_dir(&repo).unwrap();
    let extra = root.join("extra-checkout");
    fs::create_dir(&extra).unwrap();
    let worker_checkout = root.join("worker-checkout");
    let worker_probe = base64::Engine::encode(
        &base64::engine::general_purpose::URL_SAFE_NO_PAD,
        worker_checkout.to_str().unwrap(),
    );
    let checkout = json!({
        "root":repo, "worktrees_root":root.join("work"), "remote":"origin",
        "import_roots":[], "cache_env":{}
    });
    for index in 0..3 {
        hosts["hosts"][index]["repos"]["plangraph"] = checkout.clone();
        hosts["hosts"][index]["caps"]["min_free_gb"] = json!(0);
    }
    hosts["hosts"][1]["repos"]["plangraph"]["root"] = json!(worker_checkout);
    for index in [0, 2] {
        hosts["hosts"][index]["repos"]["extra"] = json!({
            "root":extra, "worktrees_root":root.join("extra-work"), "remote":"origin",
            "import_roots":[], "cache_env":{}
        });
    }
    hosts["public_repos"] = json!(["plangraph", "extra"]);
    hosts["hosts"][2]["placement_fallback"] = json!(true);
    fs::write(&registry, hosts.to_string()).unwrap();

    let release = root.join(".local/state/plangraph");
    fs::create_dir_all(&release).unwrap();
    fs::write(
        release.join("release-built-tree.json"),
        json!({
            "schema":2, "activated_head":"0".repeat(40),
            "binaries":{"pg-spawnd":{}}
        })
        .to_string(),
    )
    .unwrap();

    fleet.host("origin", 48.0, 0, 0, Some(80 << 30));
    fleet.host("backup", 48.0, 0, 0, Some(80 << 30));
    let ready = root.join(".local/state/plangraph/host-ready");
    fs::create_dir_all(&ready).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("ssh"),
        r#"#!/bin/sh
for arg do previous=$last; last=$arg; done
case "$previous" in
  --host-id)
    timestamp="s/\"ts_ms\":[0-9]*/\"ts_ms\":$(date +%s)000/"
    if [ "$last" = worker ] && [ -f "$FIXTURE_FLEET/require-checkout" ]; then
        case " $* " in
            *" --work-cwd $FIXTURE_WORKER_PROBE "*) ;;
            *) exec sed -e "$timestamp" -e 's/"work_free_bytes":[0-9]*/"work_free_bytes":0/' "$FIXTURE_FLEET/$last.json" ;;
        esac
    fi
    exec sed "$timestamp" "$FIXTURE_FLEET/$last.json" ;;
esac
case "$last" in
  'mktemp -d')
    if [ "$previous" = worker ] && [ -f "$FIXTURE_FLEET/fail-staging" ]; then exit 1; fi
    printf '%s\n' /fixture/staging ;;
  *PLANGRAPH_RECEIPT_*)
    if [ -f "$FIXTURE_FLEET/require-checkout" ]; then
        case "$last" in
            *"cd $FIXTURE_FLEET/worker-checkout && "*) ;;
            *) exit 1 ;;
        esac
    fi
    begin=$(printf '%s' "$last" | sed -n 's/.*\(PLANGRAPH_RECEIPT_[a-z0-9]*_BEGIN\).*/\1/p')
    end=${begin%_BEGIN}_END
    printf '%s\n' "$previous" >> "$FIXTURE_FLEET/starts"
    printf '%s\n%s\n%s\n' "$begin" '{"run_id":"run-fixture","status":"running","role":"review"}' "$end"
    ;;
esac
"#,
    );
    pg_worker_core::executable_test_support::write_executable(
        root.join("scp"),
        "#!/bin/sh\nexit 0\n",
    );
    std::os::unix::fs::symlink(super::spawnd_env::spawnd_binary(), root.join("real-spawnd"))
        .unwrap();
    pg_worker_core::executable_test_support::write_executable(
        root.join("pg-spawnd"),
        r#"#!/bin/sh
if [ "$1" = probe ]; then exec sed "s/\"ts_ms\":[0-9]*/\"ts_ms\":$(date +%s)000/" "$FIXTURE_FLEET/origin.json"; fi
if [ "$1 $2" = 'native-writer-policy capacity' ]; then touch "$FIXTURE_FLEET/cached-capacity"; fi
if [ "$1 $2" = 'host build-target' ]; then
    printf '{"schema":1,"primary":"%s/cargo","mount":null,"device":null,"inode":null,"samples":[],"free_bytes":null,"total_bytes":null,"skipped":[]}\n' "$FIXTURE_FLEET"
    exit 0
fi
exec "$FIXTURE_FLEET/real-spawnd" "$@"
"#,
    );

    let spawn = |load, subject: &str| {
        fleet.host("worker", load, 0, 0, Some(80 << 30));
        for host in ["origin", "worker", "backup"] {
            let filename = format!("{host}.json");
            let mut report: Value =
                serde_json::from_slice(&fs::read(root.join("host-ready").join(&filename)).unwrap())
                    .unwrap();
            report["checked_at"] = json!(chrono::Utc::now().to_rfc3339());
            report["mem_available_mb"] = json!(30000);
            report["live_runs"] = json!(0);
            if host == "worker" && subject == "unserved harness" {
                report["served_legs_checked_at"] = json!(pg_worker_core::fleet_collect::now());
                report["served_legs"] =
                    json!({"fixture-leg":{"served":false,"reason":"fixture harness unavailable"}});
            }
            let report = report.to_string();
            fs::write(root.join("host-ready").join(&filename), &report).unwrap();
            fs::write(ready.join(filename), report).unwrap();
        }
        let via_overflow = matches!(subject, "overflow checkout" | "check" | "implement");
        let native = subject == "native capacity";
        let card = match subject {
            "check" | "implement" => json!({}),
            "native capacity" => json!({"repo":repo,"run_kind":"native-codex"}),
            _ => json!({"repo":repo, "title":subject}),
        }
        .to_string();
        let fixture = fleet.command(&[]);
        let mut command = super::test_python::command();
        super::test_python::copy_command_env(&fixture, &mut command);
        if subject == "pinned origin" {
            command.env("PLANGRAPH_PLACED_HOST", "origin");
        }
        command
            .current_dir(if via_overflow { &extra } else { &repo })
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PLANGRAPH_SUPERVISOR_SCOPE", "0")
            .env("PLANGRAPH_DISK_FLOOR_GB", "0")
            .env("PLANGRAPH_ADMISSION_WAIT_S", "0")
            .env("FIXTURE_WORKER_PROBE", &worker_probe);
        if via_overflow {
            let card_path = root.join("card.json");
            let prompt = root.join("prompt.txt");
            fs::write(&card_path, &card).unwrap();
            fs::write(&prompt, "fixture").unwrap();
            command.args([
                "-m",
                "plangraph.spawner.overflow",
                "spawn",
                "--repo",
                repo.to_str().unwrap(),
                "--card",
                card_path.to_str().unwrap(),
                "--prompt",
                prompt.to_str().unwrap(),
                "--role",
                if subject == "implement" {
                    "implement"
                } else {
                    "check"
                },
                "--json",
            ]);
        } else {
            command
                .args(["-m", "plangraph.spawner.cli", "--state"])
                .arg(root)
                .args([
                    "spawn",
                    "--json",
                    "--card",
                    &card,
                    "--role",
                    if native { "implement" } else { "review" },
                    "--leg",
                    "fixture-leg",
                    "fixture",
                ]);
        }
        pg_worker_core::host_command::capture_with_environment(
            &mut command,
            Duration::from_secs(30),
        )
        .unwrap_or_else(|error| panic!("{subject}: {error}"))
    };

    let refused = spawn(48.0, "full");
    let log = root.join("placement/decisions.jsonl");
    assert!(log.is_file(), "spawn bypassed live placement: {refused:?}");
    let rows = decisions(root);
    assert!(rows[0]["decision"]["host"].is_null(), "{rows:?}");
    for host in ["origin", "worker"] {
        assert!(
            rows[0]["decision"]["refusals"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["host"] == host
                    && row["reason"].as_str().unwrap().contains("load/core")),
            "{rows:?}"
        );
    }
    assert!(!refused.status.success(), "{refused:?}");
    let refused: Value = serde_json::from_slice(&refused.stdout).unwrap();
    let reason = refused["reason"].as_str().unwrap();
    assert!(
        reason.contains("worker:") && reason.contains("load/core"),
        "{refused}"
    );
    assert!(!root.join("starts").exists());
    let ledger = root.join("admission-ledger.json");
    assert!(!ledger.exists(), "refusal reserved capacity");

    for (subject, reason) in [
        ("pinned origin", "origin:"),
        ("unserved harness", "fixture harness unavailable"),
    ] {
        let refused = spawn(0.0, subject);
        assert!(!refused.status.success(), "{refused:?}");
        assert!(
            String::from_utf8_lossy(&refused.stdout).contains(reason),
            "{refused:?}"
        );
        assert!(!root.join("starts").exists(), "{subject}");
    }

    hosts["public_repos"] = json!([]);
    fs::write(&registry, hosts.to_string()).unwrap();
    let private = spawn(0.0, "private checkout");
    assert!(!private.status.success(), "{private:?}");
    assert!(!root.join("starts").exists(), "{private:?}");
    hosts["public_repos"] = json!(["plangraph", "extra"]);
    fs::write(&registry, hosts.to_string()).unwrap();

    let fail_staging = root.join("fail-staging");
    fs::write(&fail_staging, "").unwrap();
    let rejected = spawn(0.0, "admitted");
    assert!(!rejected.status.success(), "{rejected:?}");
    assert!(
        String::from_utf8_lossy(&rejected.stdout).contains("remote staging failed"),
        "{rejected:?}"
    );
    assert!(!root.join("starts").exists());
    assert!(!ledger.exists(), "refusal reserved capacity");
    fs::remove_file(&fail_staging).unwrap();

    let started = spawn(0.0, "admitted");
    assert!(started.status.success(), "{started:?}");
    let record: Value = serde_json::from_slice(&started.stdout).unwrap();
    assert_eq!(record["host"], "worker", "{record}");
    assert_eq!(record["placement"]["free_mb"], 30000, "{record}");
    assert_eq!(fs::read_to_string(root.join("starts")).unwrap(), "worker\n");

    fleet.host("backup", 0.0, 0, 0, Some(80 << 30));
    fs::write(&fail_staging, "").unwrap();
    let retried = spawn(0.0, "retry");
    assert!(retried.status.success(), "{retried:?}");
    let record: Value = serde_json::from_slice(&retried.stdout).unwrap();
    assert_eq!(record["host"], "backup", "{record}");
    assert_eq!(
        fs::read_to_string(root.join("starts")).unwrap(),
        "worker\nbackup\n"
    );
    fs::remove_file(fail_staging).unwrap();
    fleet.host("backup", 48.0, 0, 0, Some(80 << 30));
    let native = spawn(0.0, "native capacity");
    assert!(!native.status.success(), "{native:?}");
    assert!(
        String::from_utf8_lossy(&native.stdout).contains("no_writer_place"),
        "{native:?}"
    );
    assert!(!root.join("cached-capacity").exists());

    hosts["hosts"][0]["orchestration_only"] = json!(true);
    hosts["public_repos"] = json!(["plangraph"]);
    fs::write(&registry, hosts.to_string()).unwrap();
    fs::write(root.join("require-checkout"), "").unwrap();
    for role in ["check", "implement"] {
        let empty = spawn(0.0, role);
        assert_eq!(empty.status.code(), Some(2), "{empty:?}");
        assert!(
            String::from_utf8_lossy(&empty.stderr).contains("spawn by card; card required"),
            "{empty:?}"
        );
    }
    let checkout = spawn(0.0, "overflow checkout");
    assert!(checkout.status.success(), "{checkout:?}");
    let checkout: Value = serde_json::from_slice(&checkout.stdout).unwrap();
    assert_eq!(checkout["host"], "worker", "{checkout}");
    assert!(!ledger.exists());
}
