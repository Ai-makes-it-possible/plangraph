use super::*;
use std::collections::BTreeMap;

#[path = "../../../test_support/python.rs"]
mod test_python;

/// Model a prior healthy rollout for the local host.
pub(super) fn known_good_fixture() -> Fixture {
    let fixture = Fixture::new();
    record_receipt(&fixture, "first", &fixture.base);
    fixture
}

/// Publish a fixture receipt in the same format as the rollout.
fn record_receipt(fixture: &Fixture, host: &str, sha: &str) {
    let shared = fixture.shared.join("example~fixture");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join(format!("{sha}.{host}.good")), sha).unwrap();
}

/// Compare file contents and directory entries across the complete fixture.
fn contents(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        let bytes = if kind.is_dir() {
            files.extend(contents(&path));
            Vec::new()
        } else if kind.is_symlink() {
            fs::read_link(&path)
                .unwrap()
                .into_os_string()
                .into_encoded_bytes()
        } else {
            fs::read(&path).unwrap()
        };
        files.insert(path, bytes);
    }
    files
}

/// Name the changed paths without dumping Git objects or fixture files.
fn assert_unchanged(fixture: &Fixture, before: &BTreeMap<PathBuf, Vec<u8>>) {
    let after = contents(fixture.temp.path());
    let changed: Vec<_> = before
        .keys()
        .chain(after.keys())
        .filter(|path| before.get(*path) != after.get(*path))
        .collect();
    assert!(changed.is_empty(), "preview changed {changed:?}");
}

#[test]
fn dry_run_previews_the_exact_release_without_writing_files() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let before = contents(fixture.temp.path());
    let output = fixture.command(&[
        "host-sync",
        "run",
        "--dry-run",
        fixture.config.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{output:?}");
    assert_unchanged(&fixture, &before);
    let preview = String::from_utf8(output.stdout).unwrap();
    for expected in [
        &fixture.tip,
        "checks",
        "canary",
        "schema",
        "snapshot",
        "install",
        "fixture.service",
        "fixture-spawn",
        "fixture-whoami",
        "publish-receipt",
        "rerun eligible units once",
        "observe outstanding reruns read-only",
        "rollback",
    ] {
        assert!(
            preview.contains(expected),
            "missing {expected} in {preview}"
        );
    }

    fixture.checks(Some("failure"));
    let before = contents(fixture.temp.path());
    let failure = fixture.command(&[
        "host-sync",
        "run",
        fixture.config.to_str().unwrap(),
        "--dry-run",
    ]);
    assert_eq!(failure.status.code(), Some(1), "{failure:?}");
    assert!(String::from_utf8_lossy(&failure.stderr).contains("required check ci failed"));
    assert_unchanged(&fixture, &before);

    let shared = fixture.shared.join("example~fixture");
    fs::create_dir(&shared).unwrap();
    fs::write(shared.join(format!("{}.bad", fixture.tip)), "failed health").unwrap();
    let before = contents(fixture.temp.path());
    let fenced = fixture.command(&[
        "host-sync",
        "run",
        "--dry-run",
        fixture.config.to_str().unwrap(),
    ]);
    assert_eq!(fenced.status.code(), Some(1), "{fenced:?}");
    assert!(String::from_utf8_lossy(&fenced.stdout).contains("PLAN revert"));
    assert_unchanged(&fixture, &before);
}

/// Match the full main ref even when the real Git advertisement contains a suffix match.
#[test]
fn review_fix_preview_selects_only_the_exact_main_ref() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let origin = fixture.temp.path().join("origin");
    let suffix_match = "refs/heads/other/refs/heads/main";
    Fixture::git_at(&origin, &["update-ref", suffix_match, &fixture.base]);
    let args = [
        "host-sync",
        "run",
        "--dry-run",
        fixture.config.to_str().unwrap(),
    ];
    let before = contents(fixture.temp.path());
    let preview = fixture.command(&args);
    assert!(preview.status.success(), "{preview:?}");
    let stdout = String::from_utf8(preview.stdout).unwrap();
    assert!(
        stdout.contains(&format!("OK fetch precheck origin main = {}", fixture.tip)),
        "{stdout}"
    );
    assert_unchanged(&fixture, &before);

    Fixture::git_at(&origin, &["update-ref", "-d", "refs/heads/main"]);
    let no_main = fixture.command(&args);
    assert_eq!(no_main.status.code(), Some(1), "{no_main:?}");
    assert!(String::from_utf8_lossy(&no_main.stderr).contains("origin/main has no full revision"));
}

#[test]
fn first_health_failure_restores_without_fencing_even_with_another_hosts_receipt() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    record_receipt(&fixture, "another.first", &fixture.base);
    let shared = fixture.shared.join("example~fixture");
    fs::write(
        shared.join(format!("{}.first.good", fixture.base)),
        "invalid",
    )
    .unwrap();
    let binary = fixture.home.join(".local/bin/fixture-bin");
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    write_executable(&binary, "#!/bin/sh\n# existing binary\nexit 0\n");
    fs::write(fixture.home.join("broken"), "").unwrap();

    for _ in 0..2 {
        let failure = fixture.run();
        assert_eq!(failure.status.code(), Some(1), "{failure:?}");
        let stderr = String::from_utf8_lossy(&failure.stderr);
        assert!(
            stderr.contains("dry-run-spawn") && stderr.contains("restored previous release"),
            "{failure:?}"
        );
        assert_eq!(
            Fixture::git_at(&fixture.repo, &["rev-parse", "HEAD"]),
            fixture.base
        );
        assert!(fs::read_to_string(&binary)
            .unwrap()
            .contains("existing binary"));
        assert!(!shared.join(format!("{}.bad", fixture.tip)).exists());
        assert!(!shared.join(format!("{}.first.good", fixture.tip)).exists());
        assert!(!fixture.home.join("requests").exists());
    }
    let inbox = fixture.command(&["oversight", "inbox", "--role", "attended-impl", "--json"]);
    assert!(
        String::from_utf8_lossy(&inbox.stdout).contains("dry-run-spawn"),
        "{inbox:?}"
    );
}

#[test]
fn spawn_health_fails_without_an_eligible_leg() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let mut config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    config["spawn"] = json!(["fixture-spawn", "spawn", "--role", "implement", "--dry-run"]);
    fs::write(&fixture.config, config.to_string()).unwrap();
    write_executable(
        fixture.tools.join("fixture-spawn"),
        r#"#!/bin/sh
case "$*" in
  spawn*) echo 'disk_low: no admitted cargo target in this launch' >&2; exit 1 ;;
  'route --role research --json --card '*) printf '{"first_leg":null,"legs":[]}\n' ;;
  *) exit 44 ;;
esac
"#,
    );
    let failed = fixture.run();
    assert_eq!(failed.status.code(), Some(1), "{failed:?}");
    assert!(
        String::from_utf8_lossy(&failed.stderr).contains("no eligible research leg"),
        "{failed:?}"
    );
}

/// Run the actual spawner CLI and card validation with an isolated harness and no Cargo target.
#[test]
fn review_fix_spawn_health_submits_a_valid_card_to_the_real_spawner() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let opencode = fixture.tools.join("opencode");
    std::os::unix::fs::symlink("/usr/bin/true", &opencode).unwrap();
    std::os::unix::fs::symlink("/usr/bin/env", fixture.tools.join("env")).unwrap();
    std::os::unix::fs::symlink(
        env!("CARGO_BIN_EXE_plangraph"),
        fixture.tools.join("plangraph"),
    )
    .unwrap();

    let python = test_python::command();
    let python_path = python
        .get_envs()
        .find_map(|(key, value)| (key == "PYTHONPATH").then_some(value).flatten())
        .unwrap()
        .to_str()
        .unwrap();
    let mut config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    config["spawn"] = json!([
        "env",
        "-u",
        "CARGO_TARGET_DIR",
        "-u",
        "PLANGRAPH_CARGO_TARGET_DIR",
        "PLANGRAPH_OMNIROUTE_LEG_STATE=0",
        format!("PLANGRAPH_OPENCODE_BIN={}", opencode.display()),
        format!("PYTHONPATH={python_path}"),
        python.get_program().to_str().unwrap(),
        "-B",
        "-m",
        "plangraph.spawner.cli",
        "spawn",
        "--dry-run"
    ]);
    fs::write(&fixture.config, config.to_string()).unwrap();

    let result = fixture.run();
    assert!(result.status.success(), "{result:?}");
    let receipt = fixture
        .shared
        .join("example~fixture")
        .join(format!("{}.first.good", fixture.tip));
    assert_eq!(fs::read_to_string(receipt).unwrap(), fixture.tip);
}

#[test]
fn exact_build_host_release_installs_without_local_cargo() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let producer = fixture.run();
    assert!(producer.status.success(), "{producer:?}");
    let source_state = fixture.temp.path().join("build-state");
    let source_bin = fixture.temp.path().join("build-bin");
    fs::rename(fixture.home.join(".local/state/plangraph"), &source_state).unwrap();
    fs::rename(fixture.home.join(".local/bin"), &source_bin).unwrap();
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    let mut config: Value = serde_json::from_slice(&fs::read(&fixture.config).unwrap()).unwrap();
    config["build_host"] = json!({"state_dir":source_state, "bin_dir":source_bin});
    fs::write(&fixture.config, config.to_string()).unwrap();
    fs::rename(
        fixture.tools.join("cargo"),
        fixture.tools.join("cargo.saved"),
    )
    .unwrap();
    write_executable(
        fixture.tools.join("cargo"),
        "#!/bin/sh\necho called > \"$HOME/cargo-called\"\nexit 19\n",
    );

    let candidate = source_bin.join("fixture-bin");
    let published = fs::read_to_string(&candidate).unwrap();
    write_executable(&candidate, "#!/bin/sh\n# corrupted\nexit 0\n");
    let corrupt = fixture.run();
    assert_eq!(corrupt.status.code(), Some(1), "{corrupt:?}");
    assert!(
        String::from_utf8_lossy(&corrupt.stderr).contains("installed binary differs"),
        "{corrupt:?}"
    );
    assert!(!fixture.home.join("cargo-called").exists());
    assert!(!fixture.home.join(".local/bin/fixture-bin").exists());

    write_executable(&candidate, &published);
    let before = contents(fixture.temp.path());
    let preview = fixture.command(&[
        "host-sync",
        "run",
        "--dry-run",
        fixture.config.to_str().unwrap(),
    ]);
    assert!(preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout).contains("verified release"));
    assert_unchanged(&fixture, &before);
    let healthy = fixture.run();
    assert!(healthy.status.success(), "{healthy:?}");
    assert_eq!(
        fs::read_to_string(fixture.home.join(".local/bin/fixture-bin")).unwrap(),
        published
    );
    assert!(!fixture.home.join("cargo-called").exists());

    let record = source_state.join("release-built-tree.json");
    let mut stale: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    stale["activated_head"] = json!(fixture.base);
    fs::write(record, stale.to_string()).unwrap();
    write_executable(&candidate, "#!/bin/sh\n# stale\nexit 0\n");
    Fixture::git_at(&fixture.repo, &["reset", "--keep", &fixture.base]);
    fs::remove_file(fixture.home.join(".local/bin/fixture-bin")).unwrap();
    fs::rename(
        fixture.tools.join("cargo.saved"),
        fixture.tools.join("cargo"),
    )
    .unwrap();
    let fallback = fixture.run();
    assert!(fallback.status.success(), "{fallback:?}");
    assert_eq!(
        fs::read_to_string(fixture.home.join(".local/bin/fixture-bin")).unwrap(),
        published
    );
}

/// Preview defers measured disk shortages and real release admission invokes the reaper.
#[cfg(target_os = "linux")]
#[test]
fn release_disk_pressure_previews_and_attempts_real_reclaim() {
    let fixture = Fixture::new();
    fixture.checks(Some("success"));
    let root = fixture.temp.path();
    let mount = root.join("build-mount");
    let target = mount.join("plangraph/cargo-target");
    fs::create_dir_all(&target).unwrap();
    let pins = root.join("pins.json");
    fs::write(&pins, "[]").unwrap();
    let state = root.join("cleanup-state");
    let run = |dry| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .env_clear()
            .env("HOME", &fixture.home)
            .env("PATH", &fixture.tools)
            .env("PG_TEST_BUILD_MOUNT", &mount)
            .env("PLANGRAPH_BUILD_DRIVE_POLICY", "most-free:17179869183")
            .env("PLANGRAPH_SPAWN_STATE", &state)
            .env("PG_PINS", &pins)
            .env("CARGO_TARGET_DIR", &target)
            .env("PLANGRAPH_CARGO_TARGET_DIR", &target)
            .current_dir(root)
            .args(["host-sync", "run", fixture.config.to_str().unwrap()]);
        if dry {
            command.arg("--dry-run");
        }
        command.output().unwrap()
    };
    let before = contents(root);
    let preview = run(true);
    assert!(preview.status.success(), "{preview:?}");
    assert!(
        String::from_utf8_lossy(&preview.stdout).contains("PLAN disk reclaim"),
        "{preview:?}"
    );
    assert_unchanged(&fixture, &before);

    let apply = run(false);
    assert!(!apply.status.success(), "{apply:?}");
    assert!(state.join("automatic-reap.lock").exists(), "{apply:?}");
    assert!(
        String::from_utf8_lossy(&apply.stderr).contains("release disk reclaim"),
        "{apply:?}"
    );
}
