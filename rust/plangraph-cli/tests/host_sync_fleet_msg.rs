//! A release puts a `fleet-msg` beside the other tools that starts from any folder.
#![cfg(unix)]

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The binaries this crate marks for a host, as its manifest names them.
fn marked() -> Vec<String> {
    let manifest: toml::Value = toml::from_str(include_str!("../Cargo.toml")).unwrap();
    let list = &manifest["package"]["metadata"]["plangraph"]["host-binaries"];
    let names = list.as_array().unwrap().iter();
    names
        .map(|name| name.as_str().unwrap().to_owned())
        .collect()
}

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["-c", "user.name=Fixture"])
        .args(["-c", "user.email=fixture@example.invalid"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
}

/// A repository to release and a fake cargo that "builds" this test run's programs.
fn fixture(home: &Path) -> PathBuf {
    let repo = home.join("repo");
    fs::create_dir_all(repo.join("rust")).unwrap();
    fs::create_dir_all(repo.join("deploy")).unwrap();
    git(&repo, &["init", "-q"]);
    fs::write(repo.join("rust/test.rs"), "// fixture\n").unwrap();
    fs::write(repo.join("deploy/manifest.toml"), "# fixture manifest\n").unwrap();
    git(&repo, &["add", "rust", "deploy"]);
    git(&repo, &["commit", "-qm", "fixture"]);
    git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    fs::create_dir_all(home.join("tools")).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        home.join("tools/cargo"),
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then cat "$HOME/metadata.json"; exit 0; fi
mkdir -p "$CARGO_TARGET_DIR/release"
while [ "$#" -gt 0 ]; do
  if [ "$1" = --bin ]; then
    shift
    artifact="$CARGO_TARGET_DIR/release/$1"
    case "$1" in
      plangraph) printf '#!/bin/sh\nexec "$FIXTURE_CLI" "$@"\n' > "$artifact" ;;
      fleet-msg) cp "$FIXTURE_FLEET_MSG" "$artifact" ;;
      *) printf '#!/bin/sh\nexit 0\n' > "$artifact" ;;
    esac
    chmod +x "$artifact"
  fi
  shift
done
"#,
    );
    let targets: Vec<_> = marked()
        .iter()
        .map(|name| serde_json::json!({"name": name, "kind": ["bin"]}))
        .collect();
    let metadata = serde_json::json!({"packages": [{
        "name": "plangraph-cli",
        "targets": targets,
        "metadata": {"plangraph": {"host-binaries": marked()}},
    }]});
    fs::write(home.join("metadata.json"), metadata.to_string()).unwrap();
    repo
}

fn release(home: &Path, repo: &Path) -> Output {
    let path = std::env::join_paths([
        home.join(".local/bin"),
        home.join("tools"),
        "/usr/bin".into(),
        "/bin".into(),
    ])
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_host-sync"))
        .env_clear()
        .env("HOME", home)
        .env("TMPDIR", home)
        .env("PATH", path)
        .env("CARGO_TARGET_DIR", home.join("artifacts"))
        .env("PLANGRAPH_CARGO_TARGET_DIR", home.join("artifacts"))
        .env("FIXTURE_CLI", env!("CARGO_BIN_EXE_plangraph"))
        .env("FIXTURE_FLEET_MSG", env!("CARGO_BIN_EXE_fleet-msg"))
        .env("PG_HOST_ROLES", "worker")
        // A setting of the account that is not Unicode stops nothing.
        .env(
            "PG_FIXTURE_BYTES",
            <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff"),
        )
        .arg("--install-release")
        .arg(repo)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output
}

#[test]
fn a_release_installs_a_fleet_msg_that_starts_from_any_folder() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let repo = fixture(home);
    let checkout = home.join("code/plangraph/tools/fleet-msg");
    let named = format!("fleet-msg client is missing at {}", checkout.display());

    let first = release(home, &repo);
    let installed = home.join(".local/bin/fleet-msg");
    assert!(installed.is_file(), "{first:?}");
    let status = String::from_utf8_lossy(&first.stdout);
    assert!(status.contains(&named), "{status}");

    let elsewhere = tempfile::tempdir().unwrap();
    let send = || {
        Command::new(&installed)
            .current_dir(elsewhere.path())
            .env_clear()
            .env("HOME", home)
            .args(["send", "overseer", "two words"])
            .output()
            .unwrap()
    };
    let without = send();
    assert_eq!(without.status.code(), Some(1), "{without:?}");
    let error = String::from_utf8_lossy(&without.stderr);
    assert!(error.contains(&named), "{error}");

    fs::create_dir_all(checkout.parent().unwrap()).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        &checkout,
        "#!/bin/sh\nprintf '%s|' \"$@\"\n",
    );
    let sent = send();
    assert!(sent.status.success(), "{sent:?}");
    assert_eq!(
        String::from_utf8_lossy(&sent.stdout),
        "send|overseer|two words|"
    );

    let identity = || {
        let found = fs::metadata(&installed).unwrap();
        (
            found.ino(),
            found.mtime_nsec(),
            fs::read(&installed).unwrap(),
        )
    };
    let before = identity();
    let second = release(home, &repo);
    assert!(before == identity(), "a second release changes nothing");
    let status = String::from_utf8_lossy(&second.stdout);
    assert!(!status.contains("fleet-msg client"), "{status}");
}

/// The rollout's health probe asks every installed program for `--version` with an empty
/// environment and an empty home, where no checkout holds a client.
#[test]
fn the_installed_program_passes_the_health_probe_without_a_checkout() {
    let home = tempfile::tempdir().unwrap();
    let probe = Command::new(env!("CARGO_BIN_EXE_fleet-msg"))
        .arg("--version")
        .current_dir(home.path())
        .env_clear()
        .env("HOME", home.path())
        .env("USERPROFILE", home.path())
        .output()
        .unwrap();
    assert!(probe.status.success(), "{probe:?}");
    let version = String::from_utf8_lossy(&probe.stdout);
    assert!(version.starts_with("fleet-msg "), "{version}");
}

/// Setup names the fixture host, repairs a missing launcher and detects a launcher that fails.
#[cfg(target_os = "linux")]
#[test]
fn setup_checks_the_alarm_sender_and_repairs_a_missing_launcher() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let config = home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    let registry = serde_json::json!({
        "version": 1, "self": "fixture",
        "hosts": [{
            "id": "fixture", "aliases": [], "transport": "local", "os": "linux",
            "state_dir": home.join("state"),
            "caps": {"max_runs":1,"max_writers":1,"max_seats":1,"max_sessions":1,"mem_floor_mb":1024},
            "warmup": {"warmup_s":1,"ramp_mb":{}}, "session_mb":1024,
            "roles":["implement"],"repos":{}
        }]
    });
    fs::write(config.join("hosts.json"), registry.to_string()).unwrap();
    let client = home.join("code/plangraph/tools/fleet-msg");
    fs::create_dir_all(client.parent().unwrap()).unwrap();
    pg_worker_core::executable_test_support::write_executable(
        &client,
        "#!/bin/sh\n[ \"$1\" = --help ]\n",
    );
    let setup = |verb| {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .env_clear()
            .env("HOME", home)
            .env("PG_HOST_ROLES", "worker")
            .args(["setup", verb, "--component", "fleet-msg"])
            .output()
            .unwrap()
    };
    let missing = setup("check");
    assert_eq!(missing.status.code(), Some(1), "{missing:?}");
    let report = String::from_utf8_lossy(&missing.stdout);
    assert!(
        report.contains("fixture") && report.contains("missing"),
        "{report}"
    );
    assert!(setup("apply").status.success());
    assert!(setup("check").status.success());
    let launcher = home.join(".local/bin/fleet-msg");
    assert!(launcher.symlink_metadata().unwrap().file_type().is_file());
    fs::remove_file(&launcher).unwrap();
    std::os::unix::fs::symlink(home.join("missing-launcher"), &launcher).unwrap();
    assert!(setup("apply").status.success());
    assert!(launcher.symlink_metadata().unwrap().file_type().is_file());
    let non_unicode = Command::new(&launcher)
        .env_clear()
        .env("HOME", home)
        .arg("--help")
        .arg(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"\xff"))
        .output()
        .unwrap();
    assert!(non_unicode.status.success(), "{non_unicode:?}");
    assert!(setup("check").status.success());
    pg_worker_core::executable_test_support::write_executable(&client, "#!/missing/interpreter\n");
    let broken = setup("check");
    assert_eq!(broken.status.code(), Some(1), "{broken:?}");
    assert!(String::from_utf8_lossy(&broken.stdout).contains("startup exited"));
}
