use super::*;

/// Publish another fixture revision with a role-scoped service and timer.
pub(super) fn with_units() -> Fixture {
    with_units_in("systemd")
}

/// Publish the fixture family from the specified directory under deploy.
fn with_units_in(directory: &str) -> Fixture {
    let mut fixture = Fixture::new();
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    fs::write(
        fixture.repo.join("deploy/manifest.toml"),
        format!(
            r#"
[[unit]]
name = "pg-feeder"
files = ["pg-feeder.service", "pg-feeder.timer"]
dir = "{directory}"
hosts = ["keeper"]
first_run = "observer runs"
"#
        ),
    )
    .unwrap();
    let dir = fixture.repo.join("deploy").join(directory);
    fs::create_dir_all(&dir).unwrap();
    for (name, body) in [
        (
            "pg-feeder.service",
            include_str!("../../../../deploy/systemd/pg-feeder.service"),
        ),
        (
            "pg-feeder.timer",
            include_str!("../../../../deploy/systemd/pg-feeder.timer"),
        ),
    ] {
        fs::write(dir.join(name), body).unwrap();
    }
    Fixture::git_at(&fixture.repo, &["add", "deploy"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "manifest",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(&fixture.repo, &["push", "-q", "origin", "main"]);
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    let pulls = fixture.home.join("pulls");
    let mut pr: Value = serde_json::from_slice(&fs::read(&pulls).unwrap()).unwrap();
    pr["merge_commit_sha"] = json!(fixture.tip);
    fs::write(pulls, pr.to_string()).unwrap();
    let config = fixture.home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    fs::write(config.join("host-roles"), "keeper\n").unwrap();
    write_systemctl(&fixture);
    fixture.checks(Some("success"));
    fixture
}

/// Install the unit manager that records user actions in the fixture home.
pub(super) fn write_systemctl(fixture: &Fixture) {
    write_executable(
        fixture.tools.join("systemctl"),
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/commands"
case "$*" in
  *"list-units --failed"*)
    if [ -e "$HOME/listing-broken" ]; then exit 1; fi
    if [ -e "$HOME/failed-units" ]; then /usr/bin/cat "$HOME/failed-units"; fi
    exit 0 ;;
  *reset-failed*)
    if [ -e "$HOME/reset-broken" ]; then exit 1; fi
    /usr/bin/sed -i "/^$3 /d" "$HOME/failed-units"
    exit 0 ;;
  *daemon-reload*)
    # systemd turns a removed unit into a not-found failed one only once it reloads.
    if [ -e "$HOME/retired-installed" ] && [ ! -e "$HOME/.config/systemd/user/pg-land-train-tick.service" ]; then
      printf 'pg-land-train-tick.service not-found failed failed x\n' >> "$HOME/failed-units"
      /usr/bin/rm "$HOME/retired-installed"
    fi
    exit 0 ;;
  *pg-merge-close*.timer*)
    case "$2" in
      is-enabled) printf 'disabled\n'; exit 1 ;;
      is-active) printf 'inactive\n'; exit 3 ;;
    esac
    exit 0 ;;
  *pg-land-train-tick*)
    case "$2" in
      is-enabled) if [ -e "$HOME/retired-enabled" ]; then printf 'enabled\n'; else printf 'disabled\n'; exit 1; fi ;;
      is-active) if [ -e "$HOME/retired-active" ]; then printf 'active\n'; else printf 'inactive\n'; exit 3; fi ;;
      disable) /usr/bin/rm -f "$HOME/retired-enabled" "$HOME/retired-active" ;;
      stop) /usr/bin/rm -f "$HOME/retired-active" ;;
    esac
    exit 0 ;;
esac
case "$2" in
  enable) if [ ! -e "$HOME/initial-enable-state" ]; then : > "$HOME/enabled"; fi ;;
  disable) /usr/bin/rm -f "$HOME/enabled" "$HOME/initial-enable-state"
           if [ "$3" = --now ]; then /usr/bin/rm -f "$HOME/active"; fi ;;
  start) if [ ! -e "$HOME/start-queued" ]; then : > "$HOME/active"; fi ;;
  stop) /usr/bin/rm -f "$HOME/active" ;;
  is-enabled)
    if [ -e "$HOME/enabled" ]; then printf 'enabled\n'
    elif [ -e "$HOME/initial-enable-state" ]; then cat "$HOME/initial-enable-state"
    else printf 'disabled\n'; exit 1; fi ;;
  is-active)
    if [ -e "$HOME/active" ]; then printf 'active\n'; else printf 'inactive\n'; exit 3; fi ;;
esac
"#,
    );
}

/// Run the release receipt and file verification command.
fn check_release(fixture: &Fixture) -> std::process::Output {
    fixture.command(&[
        "host-sync",
        "--check-release",
        fixture.repo.to_str().unwrap(),
        &fixture.tip,
    ])
}

/// Query the published release receipt including its unit dispositions.
pub(super) fn receipt(fixture: &Fixture) -> Value {
    let output = check_release(fixture);
    assert!(output.status.success(), "{output:?}");
    serde_json::from_slice(&output.stdout).unwrap()
}

/// A role-applicable timer missing on the host is installed, enabled and started.
#[test]
fn release_installs_and_enables_a_missing_manifest_unit() {
    let fixture = with_units();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let units = fixture.home.join(".config/systemd/user");
    assert_eq!(
        fs::read_to_string(units.join("pg-feeder.timer")).unwrap(),
        include_str!("../../../../deploy/systemd/pg-feeder.timer")
    );
    let receipt = receipt(&fixture);
    let timer = &receipt["units"]["pg-feeder"]["pg-feeder.timer"];
    assert_eq!(timer["installed"], true);
    assert_eq!(timer["enabled"], true);
    assert_eq!(
        receipt["units"]["pg-feeder"]["pg-feeder.service"]["installed"],
        true
    );
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(commands.contains("enable pg-feeder.timer\n"), "{commands}");
    assert!(
        commands.contains("start --no-block pg-feeder.timer\n"),
        "{commands}"
    );
}

/// The owner marker overrides timer activation while both dry-run feeder files ship.
#[test]
fn release_installs_a_held_feeder_without_enabling_it() {
    let fixture = with_units();
    fs::write(fixture.home.join(".config/plangraph/feeder.off"), "").unwrap();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let receipt = receipt(&fixture);
    let timer = &receipt["units"]["pg-feeder"]["pg-feeder.timer"];
    assert_eq!(timer["installed"], true);
    assert_eq!(timer["enabled"], false);
    assert_eq!(timer["skipped"], "owner_hold");
    let service =
        fs::read_to_string(fixture.home.join(".config/systemd/user/pg-feeder.service")).unwrap();
    assert!(service.contains("feed --once --dry-run --record-shadow --live-facts"));
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(
        commands.contains("disable --now pg-feeder.timer\n"),
        "{commands}"
    );
    assert!(
        !commands.contains("--user enable pg-feeder.timer"),
        "{commands}"
    );
    assert!(
        !commands.contains("--user start --no-block pg-feeder.timer"),
        "{commands}"
    );
}

/// Remove newly installed definitions and undo activation when release health fails.
#[test]
fn failed_release_restores_manifest_units_and_enablement() {
    let fixture = with_units();
    fs::write(fixture.home.join("broken"), "").unwrap();
    fs::write(fixture.home.join("start-queued"), "").unwrap();
    assert!(!fixture.run().status.success());
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(commands.contains("enable pg-feeder.timer\n"), "{commands}");
    assert!(
        commands.contains("stop --no-block pg-feeder.timer\n"),
        "{commands}"
    );
    assert!(commands.contains("disable pg-feeder.timer\n"), "{commands}");
    assert!(!fixture
        .home
        .join(".config/systemd/user/pg-feeder.timer")
        .exists());
    assert!(!fixture
        .home
        .join(".config/systemd/user/pg-feeder.service")
        .exists());
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );
}

/// Runtime enablement survives rollback, and readback accepts it.
#[test]
fn runtime_enabled_manifest_timer_is_preserved_on_rollback() {
    let fixture = with_units();
    let initial = fixture.home.join("initial-enable-state");
    fs::write(&initial, "enabled-runtime\n").unwrap();
    fs::write(fixture.home.join("broken"), "").unwrap();
    let output = fixture.run();
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("dry-run-spawn"),
        "{output:?}"
    );
    assert_eq!(fs::read_to_string(&initial).unwrap(), "enabled-runtime\n");
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(
        !commands.contains("--user enable pg-feeder.timer"),
        "{commands}"
    );
    assert!(
        !commands.contains("--user disable pg-feeder.timer"),
        "{commands}"
    );
}

/// Recognize units whose existing file state calls for separate activation.
#[test]
fn non_enableable_manifest_timer_has_consistent_install_and_readback() {
    for state in ["static", "alias", "linked"] {
        let fixture = with_units();
        fs::write(fixture.home.join("initial-enable-state"), state).unwrap();
        let output = fixture.run();
        assert!(output.status.success(), "{state}: {output:?}");
        let receipt = receipt(&fixture);
        let timer = &receipt["units"]["pg-feeder"]["pg-feeder.timer"];
        assert_eq!(timer["installed"], true);
        assert_eq!(timer["enabled"], false);
        assert!(timer["skipped"].as_str().unwrap().contains(state));
        assert!(!fs::read_to_string(fixture.home.join("commands"))
            .unwrap()
            .contains("--user enable pg-feeder.timer"));
    }
}

/// The promotion path can inspect an old receipt without user-unit verification.
#[cfg(target_os = "linux")]
#[test]
fn process_reader_promotion_reads_legacy_receipt_with_unit_drift() {
    let fixture = with_units();
    assert!(fixture.run().status.success());
    let path = fixture
        .home
        .join(".local/state/plangraph/release-built-tree.json");
    let mut old: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    old.as_object_mut().unwrap().remove("units");
    fs::write(path, old.to_string()).unwrap();
    fs::remove_file(fixture.home.join(".config/systemd/user/pg-feeder.timer")).unwrap();
    let output = fixture.command(&[
        "host-sync",
        "--promote-process-reader",
        fixture.repo.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("receipt must include the process reader and disk hygiene"),
        "{output:?}"
    );
}

/// The dry run shows the pinned manifest activation even before the checkout advances.
#[test]
fn preview_names_manifest_activation_and_hold_without_mutation() {
    let fixture = with_units();
    fs::write(fixture.home.join(".config/plangraph/feeder.off"), "").unwrap();
    let output = fixture.command(&[
        "host-sync",
        "run",
        "--dry-run",
        fixture.config.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    let output = String::from_utf8_lossy(&output.stdout);
    assert!(output.contains("pg-feeder.service"), "{output}");
    assert!(output.contains("disable --now pg-feeder.timer"), "{output}");
    assert!(output.contains("owner_hold"), "{output}");
    assert!(!fixture
        .home
        .join(".config/systemd/user/pg-feeder.timer")
        .exists());
}

/// Explicit user unit files can be copied even when the manifest skips activation.
#[test]
fn explicit_unit_copy_survives_manifest_role_mismatch() {
    for (directory, copied) in [("systemd", true), ("other-units", false)] {
        let fixture = with_units_in(directory);
        fs::write(
            fixture.home.join(".config/plangraph/host-roles"),
            "worker\n",
        )
        .unwrap();
        let mut config: Value =
            serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
        config["units"] = json!(["pg-feeder.service"]);
        fs::write(&fixture.config, config.to_string()).unwrap();
        let output = fixture.run();
        assert!(output.status.success(), "{directory}: {output:?}");
        let dir = fixture.home.join(".config/systemd/user");
        assert_eq!(dir.join("pg-feeder.service").is_file(), copied);
        assert!(!dir.join("pg-feeder.timer").exists());
        assert_eq!(
            receipt(&fixture)["units"]["pg-feeder"]["pg-feeder.service"]["installed"],
            copied
        );
    }
}

/// Readback detects changes to explicit unit files outside the manifest.
#[test]
fn explicit_unit_readback_detects_unmanifested_file_drift() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let published = receipt(&fixture);
    let unit = fixture.home.join(".config/systemd/user/fixture.service");
    fs::write(unit, "drift").unwrap();
    let output = check_release(&fixture);
    assert!(!output.status.success(), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("fixture.service"), "{stderr}");
    let record = &published["units"]["explicit:copies"]["fixture.service"];
    assert_eq!(record["skipped"], "explicit_copy");
}

/// Publication replaces checkout symlinks without changing what they pointed to.
#[test]
fn release_replaces_symlinked_units_with_committed_files() {
    let fixture = with_units();
    let dir = fixture.home.join(".config/systemd/user");
    fs::create_dir_all(&dir).unwrap();
    let target = fixture.repo.join("operator-copy.service");
    fs::write(&target, "operator bytes").unwrap();
    let installed = dir.join("pg-feeder.service");
    std::os::unix::fs::symlink(&target, &installed).unwrap();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert!(!installed.symlink_metadata().unwrap().is_symlink());
    assert_eq!(fs::read_to_string(target).unwrap(), "operator bytes");
    assert_eq!(
        fs::read_to_string(installed).unwrap(),
        include_str!("../../../../deploy/systemd/pg-feeder.service"),
    );
}

/// Release sync stops and disarms a retired timer already installed on a host.
#[test]
fn release_disarms_installed_retired_landing_timer() {
    let fixture = with_units();
    let dir = fixture.home.join(".config/systemd/user");
    fs::create_dir_all(&dir).unwrap();
    for suffix in ["service", "timer"] {
        fs::write(dir.join(format!("pg-land-train-tick.{suffix}")), "retired").unwrap();
    }
    for marker in ["retired-enabled", "retired-active", "retired-installed"] {
        fs::write(fixture.home.join(marker), "").unwrap();
    }
    fs::write(
        fixture.home.join("failed-units"),
        "pg-gone.service not-found failed failed pg-gone.service\n\
         pg-kept.service loaded failed failed Kept\n\
         other.service not-found failed failed other.service\n",
    )
    .unwrap();
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let commands = fs::read_to_string(fixture.home.join("commands")).unwrap();
    assert!(
        commands.contains("disable --now pg-land-train-tick.timer\n"),
        "{commands}"
    );
    assert!(!fixture.home.join("retired-enabled").exists());
    assert!(!fixture.home.join("retired-active").exists());
    // A removed unit keeps no failed state; a unit that still has its file does.
    for unit in ["pg-gone", "pg-land-train-tick"] {
        assert!(
            commands.contains(&format!("reset-failed {unit}.service\n")),
            "{commands}"
        );
    }
    assert!(!commands.contains("reset-failed pg-kept"), "{commands}");
    assert!(!commands.contains("reset-failed other"), "{commands}");
}

/// A release that cannot clear, or cannot list, a removed unit's failed state reports failure.
#[test]
fn release_fails_while_a_removed_unit_may_stay_failed() {
    for broken in ["listing-broken", "reset-broken"] {
        let fixture = with_units();
        let dir = fixture.home.join(".config/systemd/user");
        fs::create_dir_all(&dir).unwrap();
        let retired = dir.join("pg-land-train-tick.service");
        fs::write(&retired, "retired").unwrap();
        fs::write(fixture.home.join(broken), "").unwrap();
        fs::write(
            fixture.home.join("failed-units"),
            "pg-gone.service not-found failed failed pg-gone.service\n",
        )
        .unwrap();
        let output = fixture.run();
        assert!(!output.status.success(), "{broken}: {output:?}");
        // A retired file stays until its failed state is cleared, so a retry finds it again.
        assert_eq!(retired.exists(), broken == "reset-broken", "{broken}");
    }
}
