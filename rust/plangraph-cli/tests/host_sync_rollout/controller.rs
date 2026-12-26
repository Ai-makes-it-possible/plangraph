//! The controller programs: the release must hold them, and a probe must run the installed ones.
use super::*;

/// Stands in for the controller CLI: the required-seats smoke and the Keeper probe.
const PLANGRAPH: &str = r#"#!/bin/sh
case "$*" in
  "routing-policy required-seats")
    [ "$(cat; echo .)" = '{"families":["xiaomi","gpt"],"writers":["google"]}
.' ] || exit 9
    if [ -e "$HOME/seats-exit" ]; then echo '[0,1]'; exit 3; fi
    if [ -e "$HOME/seats-answer" ]; then cat "$HOME/seats-answer"; else echo '[0,1]'; fi ;;
  "keeper whoami") echo "$0" >> "$HOME/whoami.calls" ;;
  *) exit 9 ;;
esac
"#;

/// Put both fake controller programs where a fake Cargo build copies them from.
pub(super) fn plant(home: &Path) {
    let dir = home.join("controller-release");
    fs::create_dir_all(&dir).unwrap();
    write_executable(dir.join("plangraph"), PLANGRAPH);
    write_executable(
        dir.join("pg-spawnd"),
        "#!/bin/sh\n[ \"$*\" = \"health probe --json\" ] || exit 9\n",
    );
}

/// A release of the fixture hook binary and both controller programs, behind a fake Cargo.
pub(super) fn write_cargo(tools: &Path, home: &Path) {
    plant(home);
    write_executable(
        tools.join("cargo"),
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
  printf '{"packages":[{"name":"fixture","metadata":{"plangraph":{"host-binaries":["fixture-bin","plangraph","pg-spawnd"]}},"targets":[{"name":"fixture-bin","kind":["bin"]},{"name":"plangraph","kind":["bin"]},{"name":"pg-spawnd","kind":["bin"]}]}]}\n'
else
  mkdir -p "$CARGO_TARGET_DIR/release"
  printf '#!/bin/sh\n# candidate\nexit 0\n' > "$CARGO_TARGET_DIR/release/fixture-bin"
  chmod 755 "$CARGO_TARGET_DIR/release/fixture-bin"
  /usr/bin/cp "$HOME/controller-release/plangraph" "$HOME/controller-release/pg-spawnd" "$CARGO_TARGET_DIR/release/"
fi
"#,
    );
}

/// The read-back of the installed release at the tip.
fn check_release(fixture: &Fixture) -> Output {
    fixture.command(&[
        "host-sync",
        "--check-release",
        fixture.repo.to_str().unwrap(),
        &fixture.tip,
    ])
}

fn receipted(fixture: &Fixture) -> PathBuf {
    fixture
        .shared
        .join("example~fixture")
        .join(format!("{}.first.good", fixture.tip))
}

fn release_receipt(fixture: &Fixture) -> PathBuf {
    fixture
        .home
        .join(".local/state/plangraph/release-built-tree.json")
}

fn installed(fixture: &Fixture, name: &str) -> PathBuf {
    fixture.home.join(".local/bin").join(name)
}

#[test]
fn controller_cli_readback_reports_verified_platform_digest() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let rolled = fixture.run();
    assert!(rolled.status.success(), "{rolled:?}");
    let checked = check_release(&fixture);
    assert!(checked.status.success(), "{checked:?}");
    let report: Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(report["head"], fixture.tip);
    for name in ["plangraph", "pg-spawnd"] {
        let observed = &report["controller"][name];
        assert_eq!(observed["sha256"], report["binaries"][name], "{report}");
        assert_eq!(
            observed["path"],
            installed(&fixture, name).to_str().unwrap()
        );
    }

    // One old controller program on the host: the read-back fails and the rollout repairs it.
    for name in ["plangraph", "pg-spawnd"] {
        let intended = fs::read(installed(&fixture, name)).unwrap();
        write_executable(installed(&fixture, name), "#!/bin/sh\n# old\nexit 0\n");
        let refused = check_release(&fixture);
        assert_eq!(refused.status.code(), Some(1), "{name}: {refused:?}");
        let retried = fixture.run();
        assert!(retried.status.success(), "{name}: {retried:?}");
        assert_eq!(fs::read(installed(&fixture, name)).unwrap(), intended);
    }
}

#[test]
fn controller_cli_missing_from_receipt_refuses_readback() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let rolled = fixture.run();
    assert!(rolled.status.success(), "{rolled:?}");
    let receipt = release_receipt(&fixture);
    let intended = fs::read(&receipt).unwrap();
    for name in ["plangraph", "pg-spawnd"] {
        let mut value: Value = serde_json::from_slice(&intended).unwrap();
        assert!(value["binaries"]
            .as_object_mut()
            .unwrap()
            .remove(name)
            .is_some());
        fs::write(&receipt, value.to_string()).unwrap();
        let refused = check_release(&fixture);
        assert_eq!(refused.status.code(), Some(1), "{name}: {refused:?}");
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(
            stderr.contains(&format!(
                "release receipt lacks the controller program {name}"
            )),
            "{stderr}"
        );
    }
    fs::write(&receipt, intended).unwrap();
    assert!(check_release(&fixture).status.success());
}

#[test]
fn controller_cli_shadowed_in_probe_path_aborts_rollout() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let mut policy: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    policy["whoami"] = json!(["plangraph", "keeper", "whoami"]);
    fs::write(&fixture.config, policy.to_string()).unwrap();
    let name = fixture.tools.join("plangraph");
    write_executable(&name, "#!/bin/sh\nexit 0\n");

    let refused = fixture.run();
    assert_eq!(refused.status.code(), Some(1), "{refused:?}");
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(stderr.contains("controller-path"), "{stderr}");
    assert!(!receipted(&fixture).exists());
    assert!(!fixture.home.join("requests").exists());
    assert!(!fixture.home.join("whoami.calls").exists());

    fs::remove_file(&name).unwrap();
    std::os::unix::fs::symlink(installed(&fixture, "plangraph"), &name).unwrap();
    let retried = fixture.run();
    assert!(retried.status.success(), "{retried:?}");
    assert!(receipted(&fixture).is_file());
    assert_eq!(
        fs::read_to_string(fixture.home.join("whoami.calls")).unwrap(),
        format!("{}\n", installed(&fixture, "plangraph").display())
    );
}

#[test]
fn controller_smoke_requires_the_selected_seats() {
    let healthy = Fixture::new();
    healthy.checks(Some("success"));
    let passed = healthy.run();
    assert!(passed.status.success(), "{passed:?}");
    for (marker, content) in [
        ("seats-answer", "[0,2]\n"),
        ("seats-answer", "plangraph 0.1.0\n"),
        ("seats-exit", ""),
    ] {
        let fixture = Fixture::new();
        fixture.checks(Some("success"));
        fs::write(fixture.home.join(marker), content).unwrap();
        let refused = fixture.run();
        assert_eq!(refused.status.code(), Some(1), "{marker}: {refused:?}");
        let stderr = String::from_utf8_lossy(&refused.stderr);
        assert!(stderr.contains("binary-health"), "{stderr}");
        assert!(!receipted(&fixture).exists(), "{marker}");
    }
}
