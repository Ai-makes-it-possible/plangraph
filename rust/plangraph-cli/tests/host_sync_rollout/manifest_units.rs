use super::*;

/// Publish another fixture revision with a role-scoped service and timer.
fn with_units() -> Fixture {
    let mut fixture = Fixture::new();
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    fs::write(
        fixture.repo.join("deploy/manifest.toml"),
        r#"
[[unit]]
name = "pg-feeder"
files = ["pg-feeder.service", "pg-feeder.timer"]
hosts = ["keeper"]
first_run = "observer runs"
"#,
    )
    .unwrap();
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
        fs::write(fixture.repo.join("deploy/systemd").join(name), body).unwrap();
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
    write_executable(
        fixture.tools.join("systemctl"),
        r#"#!/bin/sh
printf '%s\n' "$*" >> "$HOME/commands"
case "$2" in
  enable) : > "$HOME/enabled" ;;
  disable) /usr/bin/rm -f "$HOME/enabled" ;;
  start) if [ ! -e "$HOME/start-queued" ]; then : > "$HOME/active"; fi ;;
  stop) /usr/bin/rm -f "$HOME/active" ;;
  is-enabled)
    if [ -e "$HOME/enabled" ]; then printf 'enabled\n'; else printf 'disabled\n'; exit 1; fi ;;
  is-active)
    if [ -e "$HOME/active" ]; then printf 'active\n'; else printf 'inactive\n'; exit 3; fi ;;
esac
"#,
    );
    fixture.checks(Some("success"));
    fixture
}

/// Query the published release receipt including its unit dispositions.
fn receipt(fixture: &Fixture) -> Value {
    let output = fixture.command(&[
        "host-sync",
        "--check-release",
        fixture.repo.to_str().unwrap(),
        &fixture.tip,
    ]);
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
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );
}
