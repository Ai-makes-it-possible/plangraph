//! Protected renewal through host-sync with real fixture processes.
use super::restart::{run_without_setting, running_host};
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

/// With renewal off, Keeper and shadow processes stay put and share the incident deadline.
#[test]
fn host_sync_protected_renewal_defaults_off_and_reports_after_thirty_minutes() {
    let units = [(KEEPER, "plangraph"), (IDLE, "plangraph")];
    let host = running_host(&units, &["mute".into()]);
    host.install("plangraph");
    let before = units.map(|(unit, _)| host.pid(unit));
    let config = host.fixture.config.to_str().unwrap().to_owned();
    for extra in [&[][..], &[("PLANGRAPH_RESTART_STALE_SERVICES", "0")][..]] {
        let run = host
            .fixture
            .command_with(extra, &["host-sync", "run", &config]);
        assert!(run.status.success(), "{run:?}");
        assert_eq!(not_live(&run), [KEEPER, IDLE]);
        assert_eq!(units.map(|(unit, _)| host.pid(unit)), before);
        assert_eq!(host.seen(), [KEEPER, IDLE]);
    }
    for age in [29, 31, 32] {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let first = now - age * 60;
        fs::write(
            host.sightings(),
            json!({ KEEPER: first, IDLE: first }).to_string(),
        )
        .unwrap();
        let later = run_without_setting(&host);
        assert_eq!(later.status.success(), age == 29, "{later:?}");
        assert_eq!(host.findings("open").len(), usize::from(age > 30), "{age}");
        assert_eq!(units.map(|(unit, _)| host.pid(unit)), before);
    }
    let preview = host
        .fixture
        .command_with(&[], &["host-sync", "run", "--dry-run", &config]);
    let log = text(&preview.stdout);
    assert!(log.contains(&format!("PLAN restart {IDLE}")), "{log}");
}

/// The ordinary checked renewal brings an idle state-shadow onto the installed image.
#[test]
fn host_sync_protected_renewal_replaces_an_idle_state_shadow() {
    let host = running_host(&[(IDLE, "plangraph")], &["mute".into()]);
    let old = host.pid(IDLE);
    host.install("plangraph");
    let replaced = fs::read_link(format!("/proc/{old}/exe")).unwrap();
    assert!(replaced.to_string_lossy().ends_with(" (deleted)"));

    let result = host.fixture.run();
    assert!(result.status.success(), "{result:?}");
    assert!(text(&result.stdout).contains(&format!("RESTARTED {IDLE}")));
    assert!(not_live(&result).is_empty(), "{result:?}");
    assert_ne!(host.pid(IDLE), old);
    host.assert_runs(IDLE, "plangraph");
}

/// A killed rollout leaves evidence that its now-stopped shadow was due for renewal.
#[test]
fn host_sync_protected_renewal_records_shadow_before_the_restart() {
    let host = running_host(&[(IDLE, "plangraph")], &["mute".into()]);
    host.install("plangraph");
    let systemctl = host.fixture.tools.join("systemctl");
    let original = fs::read_to_string(&systemctl).unwrap();
    let marker = "    halt; boot\n";
    assert_eq!(original.matches(marker).count(), 1);
    write_executable(
        &systemctl,
        original.replace(marker, "    halt; kill -9 $PPID; exit 1\n"),
    );
    let killed = host.fixture.run();
    assert_eq!(killed.status.code(), None, "{killed:?}");
    assert!(!host
        .path("units")
        .join(IDLE)
        .with_extension("service.pid")
        .exists());
    assert_eq!(host.seen(), [IDLE]);
}

/// A checked refusal reports the command's words and prevents the later shadow restart.
#[test]
fn host_sync_protected_renewal_keeper_refusal_stops_renewals() {
    let host = running_host(
        &[(KEEPER, "plangraph"), (IDLE, "plangraph")],
        &["mute".into()],
    );
    let old = [host.pid(KEEPER), host.pid(IDLE)];
    let policy = &host.fixture.config;
    let mut config: serde_json::Value = serde_json::from_slice(&fs::read(policy).unwrap()).unwrap();
    let deploy = host.path("keeper-deploy.json");
    config["keeper_renewal"] = json!(deploy);
    fs::write(policy, config.to_string()).unwrap();
    let path = host.path(".local/bin/plangraph");
    fs::remove_file(&path).unwrap();
    write_executable(
        path,
        r#"#!/bin/sh
[ "$1" = keeper-restart ] && [ "$2" = --deploy ] && [ "$3" = "$HOME/keeper-deploy.json" ] && [ "$#" = 3 ] || exit 99
echo 'keeper-restart: Keeper schema changed; use the protected migration restart' >&2
exit 1
"#,
    );
    let result = host.fixture.run();
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(
        text(&result.stderr)
            .contains("keeper-restart: Keeper schema changed; use the protected migration restart"),
        "{result:?}"
    );
    assert_eq!(not_live(&result), [KEEPER, IDLE]);
    assert_eq!([host.pid(KEEPER), host.pid(IDLE)], old);
    assert!(host.findings("open").is_empty());
}

/// A Keeper refusal still completes a spawner handover that left its unit stopped.
#[test]
fn host_sync_protected_renewal_keeper_refusal_resumes_spawner() {
    let host = running_host(
        &[(KEEPER, "plangraph"), (SPAWND, "pg-spawnd")],
        &["mute".into()],
    );
    host.manager(&["stop", SPAWND]);
    host.manager(&["disable", SPAWND]);
    // The manager still has the old stop job when the next rollout looks.
    host.touch("stopping");
    host.touch("job-ends");
    let handover = host.path(".local/state/plangraph/spawnd-handover.json");
    fs::create_dir_all(handover.parent().unwrap()).unwrap();
    let previous = host.transient(SPAWND);
    let definition = "[Service]\nExecStart=%h/.local/bin/pg-spawnd serve\n";
    fs::write(
        &handover,
        json!({"files": [[previous, definition]]}).to_string(),
    )
    .unwrap();
    let policy = &host.fixture.config;
    let mut config: serde_json::Value = serde_json::from_slice(&fs::read(policy).unwrap()).unwrap();
    config["keeper_renewal"] = json!(host.path("keeper-deploy.json"));
    fs::write(policy, config.to_string()).unwrap();
    write_executable(
        host.path(".local/bin/plangraph"),
        "#!/bin/sh\necho 'Keeper fixture refused' >&2\nexit 1\n",
    );
    let result = host.fixture.run();
    assert_eq!(result.status.code(), Some(1), "{result:?}");
    assert!(
        text(&result.stderr).contains("Keeper fixture refused"),
        "{result:?}"
    );
    host.assert_runs(SPAWND, "pg-spawnd");
    assert!(previous.exists());
    assert!(!handover.exists());
}
