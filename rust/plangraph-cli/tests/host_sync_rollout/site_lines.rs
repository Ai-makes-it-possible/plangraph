use super::*;
use pg_worker_core::executable_test_support::write_executable;

const OLD: &str = "[Unit]\nDescription=check\n\n[Service]\nType=oneshot\nEnvironment=MODE=release\nExecStart=/usr/bin/python3 -m check\n";
const NEW: &str = "[Unit]\nDescription=check v2\n\n[Service]\nType=oneshot\nEnvironment=MODE=release\nExecStart=/usr/bin/python3 -m check --all\n";

/// A fixture whose two releases ship `OLD` and then `NEW` as `fixture.service`.
fn units() -> Fixture {
    let mut fixture = Fixture::new();
    let commit = |fixture: &Fixture, unit: &str| {
        fs::write(fixture.repo.join("deploy/systemd/fixture.service"), unit).unwrap();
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
                "unit",
            ],
        );
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"])
    };
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.tip]);
    fixture.base = commit(&fixture, OLD);
    fixture.tip = commit(&fixture, NEW);
    let origin = fixture.temp.path().join("origin");
    Fixture::git_at(
        &origin,
        &["fetch", "-q", fixture.repo.to_str().unwrap(), "main:main"],
    );
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    fixture.checks(Some("success"));
    fixture
}

/// Put a unit file in place as this computer has it and return its path.
fn installed(fixture: &Fixture, contents: &str) -> PathBuf {
    let path = fixture.home.join(".config/systemd/user/fixture.service");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, contents).unwrap();
    path
}

/// Everything the command printed.
fn printed(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// Added environment lines and another interpreter survive in a drop-in, by name only.
#[test]
fn lines_of_this_computer_move_into_a_drop_in() {
    let fixture = units();
    let unit = installed(
        &fixture,
        &OLD.replace(
            "ExecStart=/usr/bin/python3 -m check\n",
            "Environment=DB_PASSWORD=hunted\nEnvironmentFile=/etc/p.env\nExecStart=/opt/v/py -m check\n",
        ),
    );
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&unit).unwrap(), NEW);
    let drop_in = unit
        .with_file_name("fixture.service.d")
        .join("50-host.conf");
    let kept = fs::read_to_string(&drop_in).unwrap();
    assert_eq!(
        kept,
        "[Service]\nEnvironment=DB_PASSWORD=hunted\nEnvironmentFile=/etc/p.env\nExecStart=\nExecStart=/opt/v/py -m check\n"
    );
    let report = printed(&output);
    assert!(report.contains("Environment DB_PASSWORD"), "{report}");
    for value in ["hunted", "p.env", "/opt/v"] {
        assert!(!report.contains(value), "{report}");
    }
    let repeat = fixture.run();
    assert!(repeat.status.success(), "{repeat:?}");
    assert_eq!(fs::read_to_string(drop_in).unwrap(), kept);
}

/// A release's own file is replaced; a change a drop-in cannot express keeps the file.
#[test]
fn an_unchanged_unit_is_replaced_and_an_unclear_one_is_kept_and_named() {
    let fixture = units();
    let unit = installed(&fixture, OLD);
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(fs::read_to_string(&unit).unwrap(), NEW);
    assert!(!unit.with_file_name("fixture.service.d").exists());

    let fixture = units();
    let changed = OLD.replace("Environment=MODE=release\n", "").replace(
        "Description=check\n",
        "Description=check\nAfter=site-secret.service\n",
    );
    let unit = installed(&fixture, &changed);
    for _ in 0..2 {
        let output = fixture.run();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(&unit).unwrap(), changed);
    }
    assert!(!unit.with_file_name("fixture.service.d").exists());
    let checked = fixture.command(&[
        "host-sync",
        "--check-release",
        fixture.repo.to_str().unwrap(),
        &fixture.tip,
    ]);
    assert!(checked.status.success(), "{checked:?}");
    let receipt: Value = serde_json::from_slice(&checked.stdout).unwrap();
    let record = &receipt["units"]["explicit:copies"]["fixture.service"];
    assert_eq!(record["installed"], false, "{record}");
    let reason = record["skipped"].as_str().unwrap();
    assert!(
        reason.contains("After") && reason.contains("Environment MODE"),
        "{reason}"
    );
    assert!(!reason.contains("site-secret"), "{reason}");
}

/// A timer's oneshot that ran before and fails with the new file gets its old file back.
#[test]
fn a_oneshot_that_fails_after_the_install_gets_its_old_file_back() {
    let fixture = units();
    let unit = installed(&fixture, OLD);
    fs::write(unit.with_extension("timer"), "[Timer]\n").unwrap();
    write_executable(
        fixture.tools.join("systemctl"),
        r#"#!/bin/sh
if [ "$2" = show ] && [ "$3" = --property=Result,ExecMainStartTimestampMonotonic,ActiveState ]; then
  result=success started=1
  if [ -f "$HOME/started" ]; then
    started=2
    case "$(cat "$HOME/.config/systemd/user/fixture.service")" in *--all*) result=exit-code ;; esac
  fi
  printf 'Result=%s\nExecMainStartTimestampMonotonic=%s\nActiveState=inactive\n' "$result" "$started"
elif [ "$2" = start ]; then
  : > "$HOME/started"
fi
"#,
    );
    for _ in 0..2 {
        let output = fixture.run();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(fs::read_to_string(&unit).unwrap(), OLD);
    }
    assert!(fixture.home.join("started").is_file());
}
