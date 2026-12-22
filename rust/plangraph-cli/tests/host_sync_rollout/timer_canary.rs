use super::*;

/// A follower uses the staged candidate's schema only after the exact canary receipt arrives.
#[test]
fn timer_installs_future_manifest_with_staged_candidate() {
    let mut fixture = Fixture::new();
    candidate_cli(&mut fixture);
    fixture.configure("second", "first");
    let held = fixture.run();
    assert!(held.status.success(), "{held:?}");
    assert!(String::from_utf8_lossy(&held.stdout).contains("waiting for the canary receipt"));
    assert!(!fixture.home.join("candidate-builds").exists());
    let shared = fixture.shared.join("example~fixture");
    fs::write(
        shared.join(format!("{}.first.good", fixture.tip)),
        &fixture.tip,
    )
    .unwrap();
    let preview = fixture.command(&[
        "host-sync",
        "run",
        "--dry-run",
        fixture.config.to_str().unwrap(),
    ]);
    assert!(preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout)
        .contains("candidate planning and hook verification require staged artifacts"));
    assert!(!fixture.home.join("candidate-builds").exists());
    let applied = fixture.run();
    assert!(applied.status.success(), "{applied:?}");
    assert!(String::from_utf8_lossy(&applied.stdout).contains("RELEASE HANDOFF v1"));
    assert!(shared
        .join(format!("{}.second.good", fixture.tip))
        .is_file());
    assert!(fixture
        .home
        .join(".config/systemd/user/handoff-fixture.service")
        .is_file());
    let repeat = fixture.run();
    assert!(repeat.status.success(), "{repeat:?}");
    assert_eq!(
        fs::read_to_string(fixture.home.join("candidate-builds")).unwrap(),
        "build\n"
    );
}

/// A manual refresh uses the same staged CLI before advancing main.
#[test]
fn refresh_uses_staged_candidate_to_plan_units() {
    let mut fixture = Fixture::new();
    candidate_cli(&mut fixture);
    let refreshed = fixture.command(&[
        "host-sync",
        "--refresh-main",
        fixture.repo.to_str().unwrap(),
    ]);
    assert!(refreshed.status.success(), "{refreshed:?}");
    assert!(String::from_utf8_lossy(&refreshed.stdout).contains("RELEASE HANDOFF v1"));
    assert!(fixture
        .home
        .join(".config/systemd/user/handoff-fixture.service")
        .is_file());
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.tip
    );
}

/// Offer a minimal future release with a real candidate CLI and a manifest extension.
fn candidate_cli(fixture: &mut Fixture) {
    super::manifest_units::write_systemctl(fixture);
    let roles = fixture.home.join(".config/plangraph/host-roles");
    fs::create_dir_all(roles.parent().unwrap()).unwrap();
    fs::write(roles, "worker\n").unwrap();
    fs::write(fixture.home.join(".config/plangraph/handoff.json"), "{}\n").unwrap();
    super::unit_regressions::release_units(
        fixture,
        r#"
[[unit]]
name = "handoff-fixture"
files = ["handoff-fixture.service"]
hosts = ["all"]
config_files = ["handoff.json"]
first_run = "fixture starts"
"#,
        &["handoff-fixture.service"],
    );
    Fixture::git_at(&fixture.repo, &["merge", "--ff-only", &fixture.tip]);
    fs::create_dir(fixture.repo.join("rust/plangraph-cli")).unwrap();
    fs::write(
        fixture.repo.join("rust/plangraph-cli/Cargo.toml"),
        "# candidate schema fixture\n",
    )
    .unwrap();
    Fixture::git_at(&fixture.repo, &["add", "rust"]);
    Fixture::git_at(
        &fixture.repo,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "candidate CLI",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    Fixture::git_at(&fixture.repo, &["push", "-q", "origin", "main"]);
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    fixture.checks(Some("success"));
    let cli = fixture.home.join("candidate-cli");
    let stripped = Command::new("strip")
        .arg("-o")
        .arg(&cli)
        .arg(env!("CARGO_BIN_EXE_plangraph"))
        .output()
        .unwrap();
    assert!(stripped.status.success(), "{stripped:?}");
    write_executable(
        fixture.tools.join("cargo"),
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
  printf '{"packages":[{"name":"plangraph-cli","metadata":{"plangraph":{"host-binaries":["plangraph"]}},"targets":[{"name":"plangraph","kind":["bin"]}]}]}\n'
else
  mkdir -p "$CARGO_TARGET_DIR/release"
  /usr/bin/ln -f "$HOME/candidate-cli" "$CARGO_TARGET_DIR/release/plangraph"
  printf 'build\n' >> "$HOME/candidate-builds"
fi
"#,
    );
}

/// The systemd command loads the default policy and waits for the exact canary receipt.
#[test]
fn timer_waits_for_exact_canary_receipt_on_each_follower() {
    let unit = include_str!("../../../../deploy/systemd/plangraph-host-sync.service");
    let command: Vec<_> = unit
        .lines()
        .find_map(|line| line.strip_prefix("ExecStart="))
        .unwrap()
        .split_whitespace()
        .skip(1)
        .collect();
    assert_eq!(command, ["host-sync", "run"]);

    for host in ["second", "third"] {
        let fixture = Fixture::new();
        fixture.checks(Some("success"));
        fixture.configure(host, "first");
        let policy = fixture.home.join(".config/plangraph/host-sync.json");
        fs::create_dir_all(policy.parent().unwrap()).unwrap();
        fs::rename(&fixture.config, policy).unwrap();
        let fleet = fixture.shared.join("example~fixture");
        fs::create_dir_all(&fleet).unwrap();
        let current = fleet.join(format!("{}.first.good", fixture.tip));
        fs::write(
            fleet.join(format!("{}.first.good", fixture.base)),
            &fixture.base,
        )
        .unwrap();
        for contents in [None, Some(&fixture.base)] {
            if let Some(contents) = contents {
                fs::write(&current, contents).unwrap();
            }
            let output = fixture.command(&command);
            assert!(output.status.success(), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stdout).contains("waiting for the canary receipt"),
                "{output:?}"
            );
            assert_eq!(
                Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
                fixture.base
            );
            assert!(!fixture.home.join(".local/bin/fixture-bin").exists());
        }
        fs::write(&current, &fixture.tip).unwrap();
        let output = fixture.command(&command);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
            fixture.tip
        );
        assert!(fleet.join(format!("{}.{host}.good", fixture.tip)).is_file());
    }
}
