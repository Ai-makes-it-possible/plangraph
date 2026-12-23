use super::*;
use pg_worker_core::executable_test_support::write_executable;

/// A controller CLI that answers the gate command exactly as the installed one does.
pub(super) const GATE_CLI: &str = r#"#!/bin/sh
case "$*" in
  "routing-policy required-seats")
    read -r request || exit 7
    [ "$request" = '{"families":["xiaomi","gpt"],"writers":["google"]}' ] || exit 7
    echo '[0,1]' ;;
  --version|whoami) echo controller ;;
  *) exit 9 ;;
esac
"#;

/// Make the release build `plangraph` from `$HOME/controller-cli` beside the fixture binary.
pub(super) fn release_controller_cli(fixture: &Fixture, script: &str) {
    write_executable(fixture.home.join("controller-cli"), script);
    write_executable(
        fixture.tools.join("cargo"),
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
  printf '{"packages":[{"name":"fixture","metadata":{"plangraph":{"host-binaries":["fixture-bin","plangraph"]}},"targets":[{"name":"fixture-bin","kind":["bin"]},{"name":"plangraph","kind":["bin"]}]}]}\n'
else
  mkdir -p "$CARGO_TARGET_DIR/release"
  printf '#!/bin/sh\nexit 0\n' > "$CARGO_TARGET_DIR/release/fixture-bin"
  cat "$HOME/controller-cli" > "$CARGO_TARGET_DIR/release/plangraph"
  chmod 755 "$CARGO_TARGET_DIR/release/fixture-bin" "$CARGO_TARGET_DIR/release/plangraph"
fi
"#,
    );
}

/// The success receipt this host published for the candidate.
fn receipt(fixture: &Fixture) -> PathBuf {
    fixture
        .shared
        .join("example~fixture")
        .join(format!("{}.first.good", fixture.tip))
}

/// The installed CLI's digest is in the readback; a CLI without the gate command is refused.
#[test]
fn controller_cli_readback_reports_verified_platform_digest() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    release_controller_cli(&fixture, GATE_CLI);
    let output = fixture.run();
    assert!(output.status.success(), "{output:?}");
    let checked = fixture.command(&[
        "host-sync",
        "--check-release",
        fixture.repo.to_str().unwrap(),
        &fixture.tip,
    ]);
    assert!(checked.status.success(), "{checked:?}");
    let checked: Value = serde_json::from_slice(&checked.stdout).unwrap();
    let installed = fs::read(fixture.home.join(".local/bin/plangraph")).unwrap();
    assert_eq!(installed, GATE_CLI.as_bytes());
    assert_eq!(
        checked["binaries"]["plangraph"],
        format!("{:x}", <sha2::Sha256 as sha2::Digest>::digest(installed))
    );

    for broken in [
        GATE_CLI.replace("echo '[0,1]'", "echo '[1,0]'"),
        GATE_CLI.replace("echo '[0,1]'", "exit 3"),
        "#!/bin/sh\n[ \"$*\" = --version ] || exit 2\n".to_owned(),
    ] {
        let fixture = Fixture::new();
        fixture.checks(Some("success"));
        release_controller_cli(&fixture, &broken);
        let output = fixture.run();
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("routing-policy required-seats"),
            "{output:?}"
        );
        assert!(!receipt(&fixture).exists());
    }
}

/// An older CLI first on the probe's PATH fails the rollout; the installed one then passes.
#[test]
fn controller_cli_shadowed_in_probe_path_aborts_rollout() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    release_controller_cli(&fixture, GATE_CLI);
    let mut policy: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    policy["whoami"] = json!(["plangraph", "whoami"]);
    fs::write(&fixture.config, policy.to_string()).unwrap();
    let shadow = fixture.tools.join("plangraph");
    write_executable(&shadow, "#!/bin/sh\necho stale controller\n");

    let refused = fixture.run();
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        stderr.contains("controller-cli") && stderr.contains("not the installed controller CLI"),
        "{stderr}"
    );
    assert!(!receipt(&fixture).exists());
    assert_eq!(
        Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
        fixture.base
    );

    fs::remove_file(&shadow).unwrap();
    std::os::unix::fs::symlink(fixture.home.join(".local/bin/plangraph"), &shadow).unwrap();
    let retried = fixture.run();
    assert!(retried.status.success(), "{retried:?}");
    assert!(receipt(&fixture).is_file());
}

/// A release that ships the controller CLI cannot be read back without its artifact row.
#[test]
fn controller_cli_missing_from_receipt_refuses_readback() {
    let mut fixture = Fixture::new();
    super::timer_canary::candidate_cli_with_hook(&mut fixture, "plangraph");
    let installed = fixture.run();
    assert!(installed.status.success(), "{installed:?}");
    let record = fixture
        .home
        .join(".local/state/plangraph/release-built-tree.json");
    let mut release: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    // Recorded under another name, so every remaining row still matches its file.
    let rows = release["binaries"].as_object_mut().unwrap();
    let row = rows.remove("plangraph").unwrap();
    rows.insert("renamed".into(), row);
    let bin = fixture.home.join(".local/bin");
    write_executable(
        bin.join("renamed"),
        fs::read(bin.join("plangraph")).unwrap(),
    );
    fs::write(&record, release.to_string()).unwrap();

    let checked = fixture.command(&[
        "host-sync",
        "--check-release",
        fixture.repo.to_str().unwrap(),
        &fixture.tip,
    ]);
    assert_eq!(checked.status.code(), Some(1), "{checked:?}");
    assert!(
        String::from_utf8_lossy(&checked.stderr).contains("lacks the artifact plangraph"),
        "{checked:?}"
    );
}

/// A release that ships the spawner fails when its receipt has no `pg-spawnd` artifact.
#[test]
fn a_release_that_ships_the_spawner_requires_its_artifact() {
    let mut fixture = Fixture::new();
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.tip]);
    fs::create_dir_all(fixture.repo.join("rust/pg-spawnd")).unwrap();
    fs::write(
        fixture.repo.join("rust/pg-spawnd/Cargo.toml"),
        "[package]\nname = \"pg-spawnd\"\n",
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
            "ship the spawner",
        ],
    );
    fixture.tip = Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]);
    let origin = fixture.temp.path().join("origin");
    Fixture::git_at(
        &origin,
        &["fetch", "-q", fixture.repo.to_str().unwrap(), "main:main"],
    );
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    fixture.checks(Some("success"));

    let output = fixture.run();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("lacks the artifact pg-spawnd"),
        "{output:?}"
    );
    assert!(!receipt(&fixture).exists());
}
