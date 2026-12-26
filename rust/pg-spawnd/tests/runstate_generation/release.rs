use pg_worker_core::{executable_test_support::write_executable, git_test_support};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const FIXTURE_ROLE: &str = "worker";

/// Verify the real install receipt and exercise the launcher with a PATH decoy.
pub(super) fn install_release(home: &Path) -> PathBuf {
    let repo = home.join("release");
    fs::create_dir_all(repo.join("rust")).unwrap();
    fs::create_dir_all(repo.join("deploy")).unwrap();
    let git = |args: &[&str]| {
        let output = git_test_support::command(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = source.join("../../deploy/manifest.toml");
    fs::write(
        repo.join("deploy/manifest.toml"),
        fs::read(&manifest).unwrap(),
    )
    .unwrap();
    let deployment = plangraph_cli::deploy_manifest::Manifest::load(&manifest).unwrap();
    for role in ["keeper", "worker", "wsl"] {
        let roles = [role.to_owned()].into_iter().collect();
        let paths = |name| {
            deployment
                .binary
                .iter()
                .find(|entry| entry.bin == name)
                .unwrap()
                .install_paths_on(&roles)
        };
        assert_eq!(paths("plangraph-spawn"), ["~/.local/bin/plangraph-spawn"]);
        let spawnd = paths("pg-spawnd");
        assert!(spawnd.contains(&"~/.local/bin/pg-spawnd"));
        assert_eq!(spawnd.contains(&"/usr/local/bin/pg-spawnd"), role == "wsl");
    }
    let roles = [FIXTURE_ROLE.to_owned()].into_iter().collect();
    for family in deployment.units_for(&roles) {
        let dir = family.source_dir();
        fs::create_dir_all(repo.join(&dir)).unwrap();
        for file in &family.files {
            write_executable(
                repo.join(&dir).join(file),
                fs::read(source.join("../..").join(&dir).join(file)).unwrap(),
            );
        }
    }
    fs::write(
        repo.join("rust/Cargo.toml"),
        fs::read(source.join("Cargo.toml")).unwrap(),
    )
    .unwrap();
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "fixture"]);
    let head = git(&["rev-parse", "HEAD"]);
    git(&["update-ref", "refs/remotes/origin/main", &head]);

    #[cfg(target_os = "linux")]
    {
        // The fixture reads back an enabled host-sync timer.
        let config = home.join(".config/plangraph");
        fs::create_dir_all(&config).unwrap();
        fs::write(config.join("host-sync.env"), "").unwrap();
        fs::write(
            config.join("host-sync.json"),
            serde_json::json!({
                "repo": repo,
                "shared_state": home.join("rollout"),
                "github_repo": "example/fixture",
                "host": "fixture",
                "canary": "fixture",
                "whoami": ["plangraph", "keeper", "whoami"],
                "spawn": ["plangraph", "spawn", "--dry-run"]
            })
            .to_string(),
        )
        .unwrap();
    }

    let metadata = Command::new(env!("CARGO"))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(source.parent().unwrap())
        .output()
        .unwrap();
    assert!(metadata.status.success(), "{metadata:?}");
    let mut metadata: Value = serde_json::from_slice(&metadata.stdout).unwrap();
    metadata["packages"]
        .as_array_mut()
        .unwrap()
        .retain(|p| p["name"] == "pg-spawnd" || p["name"] == "plangraph-cli");
    // A release must hold the controller program; the other programs of its package stay out.
    for package in metadata["packages"].as_array_mut().unwrap() {
        if package["name"] == "plangraph-cli" {
            package["targets"]
                .as_array_mut()
                .unwrap()
                .retain(|target| target["name"] == "plangraph");
            package["metadata"]["plangraph"]["host-binaries"] = serde_json::json!(["plangraph"]);
        }
    }
    let files = home.join("fixture-tools");
    fs::create_dir(&files).unwrap();
    fs::write(files.join("metadata.json"), metadata.to_string()).unwrap();
    write_executable(files.join("pg-spawnd"), "#!/bin/sh\nexit 99\n");
    write_executable(files.join("plangraph"), "#!/bin/sh\nexit 0\n");
    write_executable(
        files.join("systemctl"),
        r#"#!/bin/sh
set -eu
test "$1" = --user
case "$2" in
    daemon-reload|list-units) ;;
    enable) : > "$FIXTURE_TOOLS/$3.enabled" ;;
    is-enabled)
        if [ -f "$FIXTURE_TOOLS/$3.enabled" ]; then printf 'enabled\n'
        else printf 'disabled\n'; exit 1; fi ;;
    start)
        test "$3" = --no-block
        test -f "$FIXTURE_TOOLS/$4.enabled"
        : > "$FIXTURE_TOOLS/$4.active" ;;
    is-active)
        if [ -f "$FIXTURE_TOOLS/$3.active" ]; then printf 'active\n'
        else printf 'inactive\n'; exit 3; fi ;;
    *) exit 1 ;;
esac
"#,
    );
    write_executable(
        files.join("cargo"),
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
    cat "$FIXTURE_TOOLS/metadata.json"
    exit
fi
mkdir -p "$CARGO_TARGET_DIR/release"
while [ "$#" -gt 0 ]; do
    if [ "$1" = --bin ]; then
        shift
        case "$1" in
            pg-spawnd) cp "$FIXTURE_DAEMON" "$CARGO_TARGET_DIR/release/$1" ;;
            plangraph-spawn) cp "$FIXTURE_LAUNCHER" "$CARGO_TARGET_DIR/release/$1" ;;
            plangraph) cp "$FIXTURE_TOOLS/$1" "$CARGO_TARGET_DIR/release/$1" ;;
            *) exit 1 ;;
        esac
    fi
    shift
done
"#,
    );
    let path =
        std::env::join_paths([files.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let launcher = env!("CARGO_BIN_EXE_plangraph-spawn");
    let run = |mode, checked_head: Option<&str>| {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args(["--exact", "fixture_host_sync_command", "--nocapture"])
            .env_clear()
            .env("HOME", home)
            .env("PG_HOST_ROLES", FIXTURE_ROLE)
            .env("PATH", &path)
            .env("PLANGRAPH_CARGO_TARGET_DIR", home.join("fixture-artifacts"))
            // The disposable cargo stand-in copies the real prebuilt binaries here.
            .env("CARGO_TARGET_DIR", home.join("fixture-artifacts"))
            .env("FIXTURE_HOST_SYNC_MODE", mode)
            .env("FIXTURE_RELEASE_REPO", &repo)
            .env("FIXTURE_TOOLS", &files)
            .env("FIXTURE_DAEMON", env!("CARGO_BIN_EXE_pg-spawnd"))
            .env("FIXTURE_LAUNCHER", launcher)
            .current_dir(home)
            .stdin(Stdio::null());
        if let Some(head) = checked_head {
            cmd.env("FIXTURE_RELEASE_HEAD", head);
        }
        let output = cmd.output().unwrap();
        assert!(output.status.success(), "{mode}: {output:?}");
        output.stdout
    };
    run("--install-release", None);
    let checked = run("--check-release", Some(&head));
    let receipt: Value = String::from_utf8(checked)
        .unwrap()
        .lines()
        .find_map(|line| serde_json::from_str::<Value>(line).ok())
        .expect("release receipt");
    assert_eq!(receipt["status"], "current");
    assert_eq!(receipt["binaries"].as_object().unwrap().len(), 3);
    for binary in ["plangraph", "plangraph-spawn", "pg-spawnd"] {
        assert!(receipt["binaries"][binary].is_string());
    }
    #[cfg(target_os = "linux")]
    {
        let timer = &receipt["units"]["plangraph-host-sync"]["plangraph-host-sync.timer"];
        assert_eq!(timer["installed"], true);
        assert_eq!(timer["enabled"], true);
    }
    let bin = home.join(".local/bin");
    let version = Command::new(bin.join("plangraph-spawn"))
        .arg("--version")
        .env_clear()
        .env("HOME", home)
        .env("PATH", path)
        .current_dir(home)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(version.status.success(), "{version:?}");
    assert_eq!(
        version.stdout,
        concat!("pg-spawnd ", env!("CARGO_PKG_VERSION"), "\n").as_bytes()
    );
    bin
}
