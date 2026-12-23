use super::running_units::Running;
use super::*;
use pg_worker_core::executable_test_support::write_executable;

/// The scheduled cycle holds, restarts once, and rolls a failed Keeper restart back.
#[test]
fn keeper_restart_runs_inside_the_rollout_and_rolls_back() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    super::controller_cli::release_controller_cli(&fixture, super::controller_cli::GATE_CLI);
    let config = fixture.home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("host-roles"), "keeper\n").unwrap();
    let mut policy: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    policy["restart_keeper"] =
        json!({"incident_key": "demo:KEEPER", "quiet_wait_secs": 1, "ready_wait_secs": 1});
    fs::write(&fixture.config, policy.to_string()).unwrap();
    let keeper = Running::start(&fixture, "old-keeper");
    let guard = fixture.home.join(".local/state/plangraph-keeper");
    fs::create_dir_all(&guard).unwrap();
    fs::write(
        guard.join("keeper-quiet.json"),
        json!({"pid": keeper.0.id(), "schema": 0}).to_string(),
    )
    .unwrap();
    write_executable(
        fixture.tools.join("systemctl"),
        format!(
            r#"#!/bin/sh
if [ "$2" = show ] && [ "$4" = plangraph-keeper.service ]; then
  printf 'MainPID={}\nNRestarts=0\nInvocationID=one\nWorkingDirectory={}\n'
elif [ "$2" = restart ]; then
  echo restart >> "$HOME/restarts"
fi
"#,
            keeper.0.id(),
            fixture.repo.display()
        ),
    );
    write_executable(
        fixture.tools.join("fixture-whoami"),
        "#!/bin/sh\necho \"$*\" >> \"$HOME/keeper-calls\"\n",
    );
    let restarts = || fs::read_to_string(fixture.home.join("restarts")).unwrap_or_default();
    let held = |reason: &str| {
        let output = fixture.run();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(reason),
            "{reason}: {output:?}"
        );
        assert_eq!(
            Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
            fixture.base
        );
        assert!(!fixture.home.join(".local/bin/plangraph").exists());
        assert!(!fixture
            .shared
            .join("example~fixture")
            .join(format!("{}.first.good", fixture.tip))
            .exists());
    };

    held("BLOCKED backup");
    assert_eq!(restarts(), "");

    let backups = fixture.home.join(".local/share/plangraph/backups");
    fs::create_dir_all(&backups).unwrap();
    fs::write(
        backups.join("keeper-schema-seq1-20260101T0000Z.dump"),
        "dump",
    )
    .unwrap();
    held("Keeper readback failed");
    // One restart of the release, one back to the restored one.
    assert_eq!(restarts(), "restart\nrestart\n");
    let calls = fs::read_to_string(fixture.home.join("keeper-calls")).unwrap();
    assert_eq!(
        calls.matches("incident demo:KEEPER --text").count(),
        1,
        "{calls}"
    );

    held("BLOCKED attempt");
    assert_eq!(restarts(), "restart\nrestart\n");

    // Without the switch the release installs and nothing touches the Keeper.
    policy.as_object_mut().unwrap().remove("restart_keeper");
    fs::write(&fixture.config, policy.to_string()).unwrap();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(restarts(), "restart\nrestart\n");
}
