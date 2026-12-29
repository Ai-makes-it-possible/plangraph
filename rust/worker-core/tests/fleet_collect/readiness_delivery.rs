use super::{admission, fleet_collect, json, observed, writer_host, HostRegistry};
use serde_json::Value;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, process::Command};

const READY: &str = ".local/state/plangraph/host-ready";

/// A receiving host uses its own installation and local fleet collector configuration.
fn worker(home: &Path, id: &str) -> HostRegistry {
    let bin = home.join(".local/bin");
    let config = home.join(".config/plangraph");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(home.join(READY)).unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_pg-fleet-series"),
        bin.join("pg-fleet-series"),
    )
    .unwrap();
    let registry = json!({"version":1,"self":id,"hosts":[writer_host(home, id, "local")]});
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    HostRegistry::from_json_str(&registry.to_string()).unwrap()
}

/// Project the worker's local report and evaluate the same request used by feeder placement.
fn placement(home: &Path, registry: &HostRegistry) -> Option<String> {
    let now = fleet_collect::now();
    fleet_collect::publish(
        home,
        registry,
        || now,
        |host| Ok(observed(&host.id, now)),
        |host| fleet_collect::readiness(home, registry, host),
    )
    .unwrap();
    let request = admission::shadow::read(home, "implement", now, || Ok(registry.clone()))
        .unwrap()
        .unwrap();
    admission::decide(&request).unwrap().host
}

/// Exercise both SSH routes, the real receiver, and placement with missing, stale, PASS and FAIL.
#[test]
fn delivers_sweep_verdicts_to_placement_without_replacing_newer_reports() {
    let root = tempfile::tempdir().unwrap();
    let controller = root.path().join("controller");
    let worker_home = root.path().join("worker");
    let wsl_home = root.path().join("guest");
    let local = worker(&worker_home, "heather");
    let wsl = worker(&wsl_home, "juniper");
    let config = controller.join(".config/plangraph");
    let source = controller.join(READY);
    fs::create_dir_all(&config).unwrap();
    fs::create_dir_all(&source).unwrap();
    let mut keeper = writer_host(&controller, "fern", "local");
    keeper["aliases"] = json!(["fern-box"]);
    keeper["ssh_target"] = json!("fern");
    keeper["env"] = json!({"PG_HOST_ROLES":"keeper,worker"});
    let mut guest = writer_host(&controller, "juniper", "ssh");
    guest["wsl_distro"] = json!("Fixture");
    guest["ssh_target"] = json!("juniper");
    fs::write(
        config.join("hosts.json"),
        json!({"version":1,"self":"fern-box","hosts":[keeper,
            writer_host(&controller, "cedar", "ssh"),
            writer_host(&controller, "heather", "ssh"), guest]})
        .to_string(),
    )
    .unwrap();
    let bin = root.path().join("bin");
    fs::create_dir(&bin).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        bin.join("ssh"),
        r#"#!/bin/sh
case "$6" in
    heather) export HOME="$WORKER_HOME"; exec /bin/sh -c "$7" ;;
    juniper)
        [ "$7 $8 $9 ${10} ${11} ${12}" = 'wsl.exe --distribution Fixture --exec sh -c' ] || exit 8
        script=${13}; script=${script#\"}; script=${script%\"}
        export HOME="$GUEST_HOME"; exec /bin/sh -c "$script" ;;
    *) exit 9 ;;
esac
"#,
    );
    let at = fleet_collect::now() as i64;
    let report = |host, age: i64, ok, failures| {
        let checked = chrono::DateTime::from_timestamp(at - age, 0).unwrap();
        json!({"host":host,"checked_at":checked.to_rfc3339(),"ok":ok,"failures":failures,
            "run_root_ok":true,"sandbox_ok":true,"tools_ok":true,"tokens_ok":true,
            "trust_ok":true,"keeper_ok":true,"disk_free_gb":300})
    };
    let good = |host, age| report(host, age, true, json!([]));
    let send = |batch: &[Value]| {
        let snapshot = controller.join("sweep.json");
        fs::write(&snapshot, serde_json::to_vec(batch).unwrap()).unwrap();
        for row in batch {
            let id = row["host"].as_str().unwrap();
            fs::write(source.join(format!("{id}.json")), row.to_string()).unwrap();
        }
        Command::new(env!("CARGO_BIN_EXE_pg-fleet-series"))
            .env_clear()
            .env("HOME", &controller)
            .env("PATH", &bin)
            .env("WORKER_HOME", &worker_home)
            .env("GUEST_HOME", &wsl_home)
            .arg("deliver-readiness")
            .arg(snapshot)
            .output()
            .unwrap()
    };
    let plain_file = worker_home.join(READY).join("heather.json");
    let guest_file = wsl_home.join(READY).join("juniper.json");
    fs::write(&guest_file, good("juniper", 900).to_string()).unwrap();
    assert_eq!(placement(&worker_home, &local), None);
    assert_eq!(placement(&wsl_home, &wsl), None);

    let plain = good("heather", 30);
    let guest = good("juniper", 30);
    let self_report = good("fern", 30);
    let output = send(&[
        good("cedar", 30),
        plain.clone(),
        guest.clone(),
        self_report.clone(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let errors = String::from_utf8(output.stderr).unwrap();
    assert!(
        errors.contains("HOST-READY-DELIVERY-FAILED cedar "),
        "{errors}"
    );
    assert!(!errors.contains("fern"), "{errors}");
    assert_eq!(
        fs::read(source.join("fern.json")).unwrap(),
        self_report.to_string().as_bytes()
    );
    assert_eq!(fs::read(&plain_file).unwrap(), plain.to_string().as_bytes());
    assert_eq!(fs::read(&guest_file).unwrap(), guest.to_string().as_bytes());
    assert_eq!(
        fs::metadata(&plain_file).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(placement(&worker_home, &local).as_deref(), Some("heather"));
    assert_eq!(placement(&wsl_home, &wsl).as_deref(), Some("juniper"));

    let fail = report("heather", 20, false, json!(["doctor: failed"]));
    assert!(!send(std::slice::from_ref(&fail)).status.success());
    assert_eq!(placement(&worker_home, &local), None);
    let output = send(&[plain]);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read(&plain_file).unwrap(), fail.to_string().as_bytes());
    assert_eq!(placement(&worker_home, &local), None);
}
