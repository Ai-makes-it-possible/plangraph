#![cfg(unix)]

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

#[cfg(target_os = "linux")]
#[path = "host_sync_release/owner_web.rs"]
mod owner_web;
#[path = "host_sync_release/refresh_main.rs"]
mod refresh_main;
#[path = "host_sync_release/restart_plan.rs"]
mod restart_plan;
#[path = "host_sync_release/telemetry.rs"]
mod telemetry;

/// Record the manifest field that an older release decoder refused before reaching Cargo.
#[test]
fn previous_installer_activates_next_manifest() {
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PreviousUnit {
        name: String,
        files: Vec<String>,
        hosts: Vec<String>,
        first_run: String,
    }
    let (old, next) = FUTURE_UNIT.split_once("config_files").unwrap();
    let previous = toml::from_str::<PreviousUnit>(old).unwrap();
    assert_eq!(previous.name, "fixture");
    assert_eq!(previous.files, ["fixture.service"]);
    assert_eq!(previous.hosts, ["all"]);
    assert_eq!(previous.first_run, "fixture starts");
    let error = toml::from_str::<PreviousUnit>(&format!("{old}config_files{next}"))
        .err()
        .expect("old decoder must reject");
    assert!(error.to_string().contains("unknown field `config_files`"));
    // The runner below uses the real candidate binary and artifact verification.
    release_install_fixture(true, None);
}

const FUTURE_UNIT: &str = "name = 'fixture'\nfiles = ['fixture.service']\nhosts = ['all']\nfirst_run = 'fixture starts'\nconfig_files = ['fixture.json']\n";

#[test]
fn release_install_publishes_only_selected_artifact_records() {
    release_install_fixture(false, None);
}

type OwnerWebCheck = fn(&Path, &Path, &Path, &dyn Fn() -> Output, &dyn Fn() -> Output);

/// Drive the direct install fixture with optional candidate CLI staging.
fn release_install_fixture(candidate: bool, owner_web_check: Option<OwnerWebCheck>) {
    #[cfg(target_os = "linux")]
    let extra_manifest = owner_web_check.map_or("", |_| owner_web::MANIFEST);
    #[cfg(not(target_os = "linux"))]
    let extra_manifest = "";
    let root = if candidate {
        fs::create_dir_all(env!("CARGO_TARGET_TMPDIR")).unwrap();
        tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap()
    } else {
        tempfile::tempdir().unwrap()
    };
    let home = root.path();
    let repo = home.join("repo");
    let tools = home.join("tools");
    let bin = home.join(".local/bin");
    let target = home.join("fixture-artifacts");
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    fs::create_dir_all(repo.join("rust")).unwrap();
    fs::create_dir_all(repo.join("deploy")).unwrap();
    git(&["init", "-q"]);
    fs::write(repo.join("rust/test.rs"), "// before\n").unwrap();
    fs::write(
        repo.join("deploy/manifest.toml"),
        format!("{}{extra_manifest}", telemetry::COMPONENT),
    )
    .unwrap();
    git(&["add", "rust", "deploy"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "before",
    ]);
    let base = git(&["rev-parse", "HEAD"]);
    let before = git(&["rev-parse", "HEAD:rust"]);
    git(&["update-ref", "refs/remotes/origin/main", &base]);
    fs::write(repo.join("rust/test.rs"), "// after\n").unwrap();
    if candidate {
        fs::create_dir(repo.join("rust/plangraph-cli")).unwrap();
        fs::write(
            repo.join("rust/plangraph-cli/Cargo.toml"),
            "# candidate CLI fixture\n",
        )
        .unwrap();
        fs::create_dir(repo.join("deploy/systemd")).unwrap();
        fs::write(
            repo.join("deploy/systemd/fixture.service"),
            "[Unit]\nDescription=Candidate fixture\n",
        )
        .unwrap();
        fs::write(
            repo.join("deploy/manifest.toml"),
            format!("[[unit]]\n{FUTURE_UNIT}{}", telemetry::COMPONENT),
        )
        .unwrap();
    }
    git(&["add", "rust", "deploy"]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "after",
    ]);

    let stamp = home.join(".local/state/plangraph/release-built-tree");
    fs::create_dir_all(stamp.parent().unwrap()).unwrap();
    fs::write(&stamp, before).unwrap();
    let cargo = tools.join("cargo");
    fs::create_dir_all(&tools).unwrap();
    if !extra_manifest.is_empty() {
        #[cfg(target_os = "linux")]
        {
            let release = target.join("release");
            fs::create_dir_all(&release).unwrap();
            pg_worker_core::executable_test_support::write_executable(
                release.join("plangraph"),
                fs::read(std::env::current_exe().unwrap()).unwrap(),
            );
        }
        pg_worker_core::executable_test_support::write_executable(
            tools.join("systemctl"),
            "#!/bin/sh\nexit 0\n",
        );
    }
    if candidate {
        pg_worker_core::executable_test_support::write_executable(
            tools.join("systemctl"),
            r#"#!/bin/sh
case "$2" in
  enable) : > "$HOME/enabled" ;;
  start) : > "$HOME/active" ;;
  disable) rm -f "$HOME/enabled" ;;
  stop) rm -f "$HOME/active" ;;
  is-enabled)
    if [ -e "$HOME/enabled" ]; then printf 'enabled\n'; else printf 'disabled\n'; exit 1; fi ;;
  is-active)
    if [ -e "$HOME/active" ]; then printf 'active\n'; else printf 'inactive\n'; exit 3; fi ;;
  show)
    # Answer only what is asked, for the one unit of the fixture, in the precision asked for.
    case " $* " in *" --timestamp=us+utc "*) fraction=.000000 ;; *) fraction= ;; esac
    while [ "$1" != -p ]; do shift; done
    asked=",$2,"
    printf '%s\n' Id=fixture.service LoadState=loaded ActiveState=active UnitFileState=enabled \
      Type=simple Result=success NeedDaemonReload=no \
      "FragmentPath=$HOME/.config/systemd/user/fixture.service" \
      "ExecStart={ path=$HOME/.local/bin/plangraph ; argv[]=plangraph serve ; }" \
      "ExecMainStartTimestamp=Thu 2099-01-01 00:00:00$fraction UTC" |
      while IFS= read -r line; do
        case "$asked" in *",${line%%=*},"*) printf '%s\n' "$line" ;; esac
      done ;;
esac
exit 0
"#
            .replace("  is-active)", telemetry::SYSTEMCTL_CASE),
        );
    }
    // Use small artifacts so the fleet readback's production deadline measures its own work.
    // The installed CLI wrapper still executes the real check-chain command below.
    pg_worker_core::executable_test_support::write_executable(
        &cargo,
        r#"#!/bin/sh
set -eu
if [ "$1" = metadata ]; then
  cat "$FIXTURE_METADATA"
  exit 0
fi
mkdir -p "$CARGO_TARGET_DIR/release"
while [ "$#" -gt 0 ]; do
  if [ "$1" = --bin ]; then
    shift
    artifact="$CARGO_TARGET_DIR/release/$1"
    if [ "$1" = plangraph ]; then
      if [ "$FIXTURE_CANDIDATE" = 1 ]; then
        strip -o "$artifact" "$FIXTURE_RELEASE_CLI"
      elif [ "$FIXTURE_OWNER_WEB" = 1 ]; then
        # Rust has already published the native process fixture.
        shift
        continue
      else
        printf '#!/bin/sh\nexec "$FIXTURE_RELEASE_CLI" "$@"\n' > "$artifact"
      fi
    else
      printf '#!/bin/sh\nexit 0\n# %s\n' "$1" > "$artifact"
    fi
    chmod +x "$artifact"
  fi
  shift
done
"#,
    );
    // The install plan comes from the workspace's cargo metadata: a crate that marks itself
    // (pg-telemetry here) is installed with no change to the installer.
    let metadata = home.join("metadata.json");
    let package = |name: &str, bins: &[&str], mark: &str, list: &[&str]| {
        let targets: Vec<_> = bins
            .iter()
            .map(|bin| serde_json::json!({"name": bin, "kind": ["bin"]}))
            .collect();
        serde_json::json!({
            "name": name,
            "targets": targets,
            "metadata": {"plangraph": {mark: list}},
        })
    };
    fs::write(
        &metadata,
        serde_json::json!({"packages": [
            package("pg-spawnd", &["pg-spawnd", "ci-temporal"], "host-binaries", &["pg-spawnd"]),
            package("plangraph-cli", &["plangraph", "host-sync"], "host-binaries", &["plangraph"]),
            package("pg-worker-core", &["pg-disk-hygiene", "turn-budget-hook", "unit-breaker"], "host-binaries", &["pg-disk-hygiene", "turn-budget-hook"]),
            package("pg-telemetry", &["pg-telemetry"], "host-binaries", &["pg-telemetry"]),
            package("pg-keeper-backup", &["pg-keeper-backup"], "optional-host-binaries", &["pg-keeper-backup"]),
        ]})
        .to_string(),
    )
    .unwrap();
    let path = std::env::join_paths([
        bin.as_path(),
        tools.as_path(),
        Path::new("/usr/bin"),
        Path::new("/bin"),
    ])
    .unwrap();
    // The host role of the following commands.
    let role = std::cell::Cell::new("worker");
    let run_mode = |mode: &str, options: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_host-sync"))
            .env_clear()
            .env("HOME", home)
            .env("TMPDIR", home)
            .env("PATH", &path)
            .env("PLANGRAPH_CARGO_TARGET_DIR", &target)
            .env("CARGO_TARGET_DIR", &target)
            .env("FIXTURE_METADATA", &metadata)
            .env("FIXTURE_CANDIDATE", if candidate { "1" } else { "0" })
            .env(
                "FIXTURE_OWNER_WEB",
                if extra_manifest.is_empty() { "0" } else { "1" },
            )
            .env("FIXTURE_RELEASE_CLI", env!("CARGO_BIN_EXE_plangraph"))
            .env("PG_HOST_ROLES", role.get())
            .arg(mode)
            .arg(&repo)
            .args(options)
            .output()
            .unwrap()
    };
    let run = |options: &[&str]| run_mode("--install-release", options);
    let check_release = |head: &str, options: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_plangraph"))
            .arg("host-sync")
            .env_clear()
            .env("HOME", home)
            .env("PATH", &path)
            .env("PG_HOST_ROLES", role.get())
            .arg("--check-release")
            .arg(&repo)
            .arg(head)
            .args(options)
            .output()
            .unwrap()
    };
    let head = git(&["rev-parse", "HEAD"]);
    assert_eq!(check_release(&head, &[]).status.code(), Some(1));

    let config = home.join(".config/plangraph");
    fs::create_dir_all(&config).unwrap();
    if candidate {
        fs::write(config.join("fixture.json"), "{}\n").unwrap();
    }
    std::os::unix::fs::symlink(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src"),
        repo.join("src"),
    )
    .unwrap();
    let host = |id, transport| {
        serde_json::json!({
            "id": id, "aliases": [], "transport": transport, "os": "linux",
            "state_dir": home.join("state"),
            "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1,
                     "max_sessions": 1, "mem_floor_mb": 1},
            "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1, "roles": ["orchestrate"],
            "repos": {"plangraph": {"root": repo, "worktrees_root": home.join("lanes"),
                                  "remote": "origin", "import_roots": [], "cache_env": {}}}
        })
    };
    let mut guest = host("guest", "ssh");
    guest["ssh_target"] = "windows-hop".into();
    guest["wsl_distro"] = "Ubuntu".into();
    guest["caps"]["mem_floor_mb"] = 4096.into();
    fs::write(
        config.join("hosts.json"),
        serde_json::json!({"version":1,"self":"fixture-current","hosts":[host("fixture-current", "local"), guest]}).to_string(),
    ).unwrap();
    let stale = || {
        fs::write(
            config.join("ps-hosts.json"),
            r#"{"hosts":[{"name":"guest","target":"windows-hop","win_src":"C:/old/src"}]}"#,
        )
        .unwrap()
    };
    let assert_projections = || {
        let read = |name| {
            serde_json::from_slice::<serde_json::Value>(&fs::read(config.join(name)).unwrap())
                .unwrap()
        };
        let ps = read("ps-hosts.json");
        assert_eq!(ps["hosts"][0]["wsl_distro"], "Ubuntu");
        assert!(ps["hosts"][0].get("win_src").is_none());
        assert_eq!(
            read("overflow-hosts.json")["hosts"]["guest"]["wsl_distro"],
            "Ubuntu"
        );
    };
    stale();
    let output = run(&[]);
    assert!(
        output.status.success(),
        "Disk quota exceeded indicates a host scratch quota fault: {output:?}"
    );
    if let Some(verify) = owner_web_check {
        verify(home, &repo, &tools, &|| run(&[]), &|| {
            check_release(&head, &[])
        });
        return;
    }
    assert_projections();
    assert!(bin.join("pg-spawnd").is_file());
    assert!(bin.join("pg-disk-hygiene").is_file());
    assert!(bin.join("pg-telemetry").is_file());
    assert!(String::from_utf8_lossy(&output.stdout).contains("RELEASE INSTALLED"));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("\nsite-check: unmanaged="),
        "{output:?}"
    );
    assert!(!bin.join("unit-breaker").exists());
    assert_eq!(
        fs::read_to_string(&stamp).unwrap().trim(),
        git(&["rev-parse", "HEAD:rust"])
    );
    if candidate {
        assert!(!config.join("throughput.env").exists());
        assert!(!config.join("five-numbers.env").exists());
        assert!(String::from_utf8_lossy(&output.stdout).contains("RELEASE HANDOFF v1"));
        assert!(home.join(".config/systemd/user/fixture.service").is_file());
        let checked = run_mode("--check-release", &[&head]);
        assert!(checked.status.success(), "{checked:?}");
        let receipt: serde_json::Value = serde_json::from_slice(&checked.stdout).unwrap();
        assert_eq!(receipt["head"], head);
        assert_eq!(
            receipt["units"]["fixture"]["fixture.service"]["installed"],
            true
        );
        let artifacts = || {
            Command::new(env!("CARGO_BIN_EXE_host-sync"))
                .args(["--check-release"])
                .arg(&repo)
                .arg(&head)
                .env_clear()
                .env("HOME", home)
                .env("PATH", &path)
                .env("PLANGRAPH_RELEASE_ARTIFACT_RECEIPT", "1")
                .output()
                .unwrap()
        };
        let fleet = artifacts();
        assert!(fleet.status.success());
        let fleet: serde_json::Value = serde_json::from_slice(&fleet.stdout).unwrap();
        assert_eq!(
            fleet["unit_health"]["fixture.service"],
            serde_json::json!({"state": "ok", "on": true, "failed": false,
                               "current": true, "run": "proven"})
        );
        assert!(receipt["unit_health"].is_null());
        fs::write(home.join(".config/systemd/user/fixture.service"), "drift\n").unwrap();
        assert!(!run_mode("--check-release", &[&head]).status.success());
        assert!(artifacts().status.success());
        let installed = fs::read(bin.join("plangraph")).unwrap();
        fs::write(bin.join("plangraph"), "altered").unwrap();
        assert!(!artifacts().status.success());
        fs::write(bin.join("plangraph"), installed).unwrap();
        fs::write(
            home.join(".config/systemd/user/fixture.service"),
            "[Unit]\nDescription=Candidate fixture\n",
        )
        .unwrap();
        fs::write(repo.join("readme.md"), "Documentation-only update\n").unwrap();
        git(&["add", "readme.md"]);
        git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-qm",
            "docs only",
        ]);
        let new_head = git(&["rev-parse", "HEAD"]);
        let readback = run_mode("--check-release", &["--current"]);
        assert!(readback.status.success(), "{readback:?}");
        let receipt: serde_json::Value = serde_json::from_slice(&readback.stdout).unwrap();
        assert_eq!(receipt["head"], new_head);
        assert_eq!(receipt["activated_head"], head);
        role.set("keeper");
        telemetry::verify(home, &repo, &tools, &config, git, run);
        return;
    }
    stale();
    assert!(String::from_utf8_lossy(&run(&[]).stdout).contains("SAME"));
    assert_projections();

    let checked = check_release(&head, &[]);
    assert!(checked.status.success(), "{checked:?}");
    let receipt: serde_json::Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(receipt["status"], "current");
    assert_eq!(receipt["head"], head);
    assert_eq!(receipt["rust_tree"], git(&["rev-parse", "HEAD:rust"]));
    assert_eq!(receipt["binaries"].as_object().unwrap().len(), 5);
    assert_eq!(receipt["binaries"]["pg-spawnd"].as_str().unwrap().len(), 64);
    let current = check_release("--current", &[]);
    assert!(current.status.success(), "{current:?}");
    let current: serde_json::Value = serde_json::from_slice(&current.stdout).unwrap();
    assert_eq!(current["build_head"], head);
    assert_eq!(current["binaries"], receipt["binaries"]);
    let roster = config.join("release-hosts.json");
    fs::write(
        &roster,
        serde_json::json!({
            "version": 1, "self": "fixture-current",
            "hosts": [host("fixture-current", "local"), host("fixture-missing", "keeper")]
        })
        .to_string(),
    )
    .unwrap();
    let fleet = refresh_main::read_fleet(home, &roster);
    assert_eq!(fleet["fixture-current"]["revision"], head);
    assert_eq!(fleet["fixture-current"]["binaries"], receipt["binaries"]);
    assert!(fleet.as_object().unwrap().contains_key("fixture-missing"));
    assert!(fleet["fixture-missing"].is_null());
    restart_plan::verify(home, &repo, &stamp, &head, &base);
    let read_records = |stamp: &Path| {
        serde_json::from_slice::<serde_json::Value>(
            &fs::read(stamp.with_extension("json")).unwrap(),
        )
        .unwrap()
    };
    let records = read_records(&stamp);
    assert_eq!(records["binaries"].as_object().unwrap().len(), 5);
    for name in receipt["binaries"].as_object().unwrap().keys() {
        assert_eq!(
            records["binaries"][name]["sha256"],
            receipt["binaries"][name]
        );
        assert_eq!(
            records["binaries"][name]["release_stamp"]
                .as_str()
                .unwrap()
                .len(),
            64
        );
    }
    assert!(records["binaries"].get("pg-keeper-backup").is_none());

    let artifact = bin.join("pg-telemetry");
    fs::write(&artifact, "replacement").unwrap();
    let mismatch = check_release(&head, &[]);
    assert_eq!(mismatch.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&mismatch.stderr).contains("pg-telemetry"));
    assert_eq!(check_release("--current", &[]).status.code(), Some(1));
    let repaired = run(&[]);
    assert!(repaired.status.success(), "{repaired:?}");
    assert!(String::from_utf8_lossy(&repaired.stdout).contains("RELEASE INSTALLED"));
    assert!(check_release(&head, &[]).status.success());
    assert_eq!(check_release(&base, &[]).status.code(), Some(1));

    // A legacy stamp with the right tree does not attest existing destination bytes.
    let legacy = serde_json::json!({
        "schema": 1, "build_head": head, "rust_tree": git(&["rev-parse", "HEAD:rust"]),
        "binaries": receipt["binaries"],
    });
    fs::write(stamp.with_extension("json"), legacy.to_string()).unwrap();
    fs::write(&artifact, "unverified legacy executable").unwrap();
    assert_eq!(check_release(&head, &[]).status.code(), Some(1));
    let migrated = run(&[]);
    assert!(migrated.status.success(), "{migrated:?}");
    assert!(String::from_utf8_lossy(&migrated.stdout).contains("RELEASE INSTALLED"));
    assert!(check_release(&head, &[]).status.success());

    let lock = pg_worker_core::lockfile::try_lock(&stamp.with_file_name("release-install.lock"))
        .unwrap()
        .unwrap();
    let busy = check_release(&head, &[]);
    assert_eq!(busy.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&busy.stderr).contains("release install"));
    drop(lock);

    let backup = bin.join("pg-keeper-backup");
    assert!(!backup.exists());
    let output = run(&["--with-keeper-backup"]);
    assert!(output.status.success(), "{output:?}");
    assert!(backup.is_file());
    assert!(String::from_utf8_lossy(&run(&["--with-keeper-backup"]).stdout).contains("SAME"));
    let checked = check_release(&head, &["--with-keeper-backup"]);
    assert!(checked.status.success(), "{checked:?}");
    let receipt: serde_json::Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert!(receipt["binaries"]["pg-keeper-backup"].is_string());
    let records = read_records(&stamp.with_file_name("release-keeper-built-tree"));
    assert_eq!(
        records["binaries"]["pg-keeper-backup"]["sha256"],
        receipt["binaries"]["pg-keeper-backup"]
    );

    telemetry::configure_origin(home, &repo, git);
    role.set("keeper");
    fs::remove_file(&backup).unwrap();
    let output = run(&[]);
    assert!(output.status.success(), "{output:?}");
    assert!(backup.is_file());
    assert!(!config.join("throughput.env").exists());
    assert!(check_release(&head, &[]).status.success());
    fs::write(&backup, "an older program").unwrap();
    let stale = check_release(&head, &[]);
    assert_eq!(stale.status.code(), Some(1), "{stale:?}");
    assert!(String::from_utf8_lossy(&stale.stderr).contains("pg-keeper-backup"));
    assert!(run(&[]).status.success());
    assert!(check_release(&head, &[]).status.success());
    role.set("worker");

    let heads = repo.join(".git/plangraph/train-manifests/land/train-fixture.heads");
    let part = git(&["rev-parse", "HEAD"]);
    let tree = git(&["rev-parse", "HEAD^{tree}"]);
    let tip = git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit-tree",
        &tree,
        "-p",
        &base,
        "-p",
        &part,
        "-m",
        "Integrate Rust change",
    ]);
    fs::create_dir_all(heads.parent().unwrap()).unwrap();
    fs::write(&heads, format!("{part}\n")).unwrap();
    git(&["update-ref", "refs/heads/land/train-fixture", &tip]);
    let check = Command::new("/bin/sh")
        .env("PATH", &path)
        .env("FIXTURE_RELEASE_CLI", env!("CARGO_BIN_EXE_plangraph"))
        .args([
            "-c",
            "exec plangraph land-train check-chain --repo \"$1\" --head \"$2\" --heads \"$3\" --branch land/train-fixture",
            "fixture",
        ])
        .arg(&repo)
        .arg(tip)
        .arg(&heads)
        .output()
        .unwrap();
    assert!(check.status.success(), "{check:?}");

    // The timer can advance Git without rebuilding when the Rust tree is unchanged.
    let documentation = "release-fixture-notes.md";
    fs::write(repo.join(documentation), "Documentation").unwrap();
    git(&["add", documentation]);
    git(&[
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "commit",
        "-qm",
        "docs only",
    ]);
    let current = git(&["rev-parse", "HEAD"]);
    let checked = check_release(&current, &[]);
    assert!(checked.status.success(), "{checked:?}");
    let receipt: serde_json::Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(receipt["head"], current);
    assert_eq!(receipt["build_head"], head);
    refresh_main::verify_activation(home, &roster, &stamp, &run, &head, &current);
    let checked = check_release(&current, &[]);
    assert!(checked.status.success(), "{checked:?}");
    let updated: serde_json::Value = serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(updated["build_head"], head);
    assert_eq!(updated["installed_at_ms"], receipt["installed_at_ms"]);
    assert_eq!(check_release(&head, &[]).status.code(), Some(1));
    refresh_main::verify(home, &tools, &git, &run_mode, &head, &current, &receipt);
}

#[test]
fn a_host_binaries_mark_of_the_wrong_type_fails_the_install_before_any_build() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path();
    let repo = home.join("repo");
    let tools = home.join("tools");
    let git = |args: &[&str]| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    fs::create_dir_all(repo.join("rust")).unwrap();
    fs::create_dir_all(repo.join("deploy")).unwrap();
    git(&["init", "-q"]);
    fs::write(repo.join("rust/test.rs"), "// x\n").unwrap();
    fs::write(repo.join("deploy/manifest.toml"), telemetry::COMPONENT).unwrap();
    git(&["add", "rust", "deploy"]);
    git(&["commit", "-qm", "x"]);
    fs::create_dir_all(&tools).unwrap();
    // The fake cargo answers metadata only; a build would write this marker.
    pg_worker_core::executable_test_support::write_executable(
        tools.join("cargo"),
        "#!/bin/sh\nif [ \"$1\" = metadata ]; then cat \"$FIXTURE_METADATA\"; exit 0; fi\ntouch \"$HOME/built\"\n",
    );
    let metadata = home.join("metadata.json");
    fs::write(
        &metadata,
        serde_json::json!({"packages": [{
            "name": "pg-telemetry",
            "targets": [{"name": "pg-telemetry", "kind": ["bin"]}],
            "metadata": {"plangraph": {"host-binaries": "pg-telemetry"}},
        }]})
        .to_string(),
    )
    .unwrap();
    let path =
        std::env::join_paths([tools.as_path(), Path::new("/usr/bin"), Path::new("/bin")]).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_host-sync"))
        .env_clear()
        .env("HOME", home)
        .env("PATH", &path)
        .env("CARGO_TARGET_DIR", home.join("target"))
        .env("FIXTURE_METADATA", &metadata)
        .arg("--install-release")
        .arg(&repo)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("host-binaries must be a list"), "{stderr}");
    assert!(!home.join("built").exists());
    assert!(!home.join(".local/bin/pg-telemetry").exists());
}
