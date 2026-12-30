//! Offline homes and commands for the work-place integration tests.
use std::{fs, path::Path, process::Command};
#[path = "setup_work_places_release_tests.rs"]
mod release_tests;

pub(super) struct Fixture {
    pub(super) home: tempfile::TempDir,
    pub(super) writers: std::path::PathBuf,
    pub(super) build: std::path::PathBuf,
    pub(super) settings: std::path::PathBuf,
}

impl Fixture {
    /// Make an isolated home with an initially usable site declaration.
    pub(super) fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let writers = home.path().join("writers");
        let build = home.path().join("build");
        let settings = home.path().join(".config/plangraph/hand-writer-reaper.env");
        for directory in [&writers, &build] {
            fs::create_dir(directory).unwrap();
        }
        let fixture = Self {
            home,
            writers,
            build,
            settings,
        };
        fixture.site(&fixture.build, &[]);
        fixture
    }

    /// Change only the site build choice and exclusion boundaries.
    pub(super) fn site(&self, build: &Path, blocked: &[&Path]) {
        fs::write(
            self.home.path().join("site.toml"),
            format!(
                "[work_places]\nhand_writer_root = {:?}\nbuild_root = {build:?}\nmust_not_grow = {blocked:?}\n",
                self.writers,
            ),
        ).unwrap();
    }

    /// Spawn the binary with fixture paths and no inherited configuration.
    pub(super) fn cli(&self, args: &[&str]) -> Command {
        let home = self.home.path();
        let mut command = Command::new(env!("CARGO_BIN_EXE_plangraph"));
        command
            .args(args)
            .env_clear()
            .current_dir(home)
            .env("HOME", home)
            .env("PATH", home)
            .env("PLANGRAPH_HOST_NAME", "fixture-host")
            .env("PLANGRAPH_SITE_CONFIG", home.join("site.toml"));
        command
    }

    /// Project an offline local registry for general setup and managed-seat tests.
    pub(super) fn registry(&self, repos: serde_json::Value) {
        let config = self.settings.parent().unwrap();
        fs::create_dir_all(config).unwrap();
        fs::write(config.join("hosts.json"), serde_json::json!({
            "version": 1, "self": "fixture-host", "hosts": [{
                "id": "fixture-host", "aliases": [], "transport": "local", "os": "linux",
                "state_dir": self.home.path().join("state"),
                "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1024},
                "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1024,
                "roles": [], "repos": repos
            }]
        }).to_string()).unwrap();
    }

    /// The operator's already installed work-place assignments.
    pub(super) fn installed(&self) -> String {
        format!(
            "PLANGRAPH_HAND_WRITER_ROOT={}\nPLANGRAPH_HAND_WRITER_ROOTS={}\nPLANGRAPH_CARGO_TARGET_DIR={}\n",
            self.writers.display(), self.writers.display(), self.build.display()
        )
    }

    /// Run an explicit work-place check or apply.
    pub(super) fn component(&self, mode: &str) -> Command {
        self.cli(&["setup", mode, "--component", "work-places"])
    }

    /// Preview the same writer that explicit apply uses.
    pub(super) fn preview(&self) -> Command {
        self.cli(&["setup", "apply", "--component", "work-places", "--dry-run"])
    }
}

/// Return the CLI status and diagnostics without consulting the operator's configuration.
pub(super) fn result(command: &mut Command) -> (i32, String) {
    let output = command.output().unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

/// Check a setup diagnostic without relying on unrelated row ordering.
pub(super) fn check_rows(rows: &str, diagnostic: &str) {
    assert!(rows.contains(diagnostic), "{rows}");
}

/// Verify the exact refusal and the absence of any promised additions.
pub(super) fn refused(command: &mut Command, diagnostic: &str) {
    let (code, rows) = result(command);
    assert_eq!(code, 1, "{rows}");
    assert!(rows.contains(diagnostic), "{rows}");
    assert!(!rows.contains("would-add"), "{rows}");
}

#[test]
fn operator_checkout_root_is_not_scanned_when_cleaner_is_disabled() {
    let fixture = Fixture::new();
    let target = fixture.writers.join("cargo");
    fs::create_dir(&target).unwrap();
    fixture.site(&target, &[]);
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    let saved = format!(
        "PLANGRAPH_HAND_WRITER_ROOT={}\nPLANGRAPH_HAND_WRITER_ROOTS=\n",
        fixture.writers.display()
    );
    fs::write(&fixture.settings, &saved).unwrap();
    let override_file = fixture.settings.with_file_name("disk-hygiene-service.env");
    fs::write(
        &override_file,
        format!(
            "PLANGRAPH_HAND_WRITER_ROOTS={}\n",
            fixture.writers.display()
        ),
    )
    .unwrap();
    refused(&mut fixture.preview(), "cargo-inside-writer-root");
    fs::remove_file(override_file).unwrap();
    let (code, rows) = result(&mut fixture.component("apply"));
    assert_eq!(code, 1, "{rows}");
    let installed = fs::read_to_string(&fixture.settings).unwrap();
    assert_eq!(
        installed,
        format!("{saved}PLANGRAPH_CARGO_TARGET_DIR={}\n", target.display()),
        "{rows}"
    );
}

/// A fixture package probe changes the release target after the initial work-place check.
#[test]
fn full_apply_revalidates_release_override() {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    let fixture = Fixture::new();
    fixture.registry(serde_json::json!({}));
    let service = fixture.settings.with_file_name("host-sync.env");
    fs::write(
        &service,
        format!(
            "CARGO_TARGET_DIR={}\nPLANGRAPH_CARGO_TARGET_DIR={}\n",
            fixture.build.display(),
            fixture.build.display()
        ),
    )
    .unwrap();
    let operator = fixture.home.path().join("operator");
    fs::create_dir(&operator).unwrap();
    let mut probe = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o700)
        .open(fixture.home.path().join("dpkg-query"))
        .unwrap();
    probe.write_all(b"#!/bin/sh\nprintf 'CARGO_TARGET_DIR=%s\\nPLANGRAPH_CARGO_TARGET_DIR=%s\\n' \"$RELEASE_OVERRIDE\" \"$RELEASE_OVERRIDE\" > \"$HOME/.config/plangraph/host-sync.env\"\nexit 2\n").unwrap();
    drop(probe);
    let (_, rows) = result(
        fixture
            .cli(&["setup", "apply"])
            .env("RELEASE_OVERRIDE", &operator),
    );
    let release = fs::read_to_string(service).unwrap();
    assert!(release.contains(operator.to_str().unwrap()), "{rows}");
    check_rows(&rows, "rust-build");
    let shared = fs::read_to_string(&fixture.settings).unwrap();
    assert!(shared.contains("PLANGRAPH_HAND_WRITER_ROOTS="), "{rows}");
    assert!(
        !shared.contains("PLANGRAPH_CARGO_TARGET_DIR="),
        "{rows}\n{shared}"
    );
}

/// A configured release must name the same explicit target Cargo placement will use.
#[test]
fn checks_release_explicit_cargo_target() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    let service = fixture.settings.with_file_name("host-sync.env");
    fs::write(&service, "").unwrap();
    refused(&mut fixture.preview(), "release-cargo-target-missing");
    fs::write(
        &service,
        format!("CARGO_TARGET_DIR={}\n", fixture.writers.display()),
    )
    .unwrap();
    refused(&mut fixture.preview(), "release-cargo-target-differs");
    fs::write(
        &service,
        format!("CARGO_TARGET_DIR={}\n", fixture.build.display()),
    )
    .unwrap();
    assert_eq!(result(&mut fixture.preview()).0, 0);
}

/// Omit defaults if an explicit operator target disappeared.
#[test]
fn refuses_missing_operator_build_directory() {
    let fixture = Fixture::new();
    let missing = fixture.build.join("missing");
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    let existing = format!("PLANGRAPH_CARGO_TARGET_DIR={}\n", missing.display());
    fs::write(&fixture.settings, &existing).unwrap();
    refused(
        &mut fixture.component("apply"),
        "PLANGRAPH_CARGO_TARGET_DIR missing-directory",
    );
    assert_eq!(fs::read_to_string(&fixture.settings).unwrap(), existing);
}

/// A profile can name managed worktrees before any unit file contains its mount list.
#[test]
fn rejects_profile_worktree_root_overlap() {
    use pg_worker_core::host_profile::HostProfile;
    let fixture = Fixture::new();
    let checkout = fixture.home.path().join("checkout");
    fixture.registry(serde_json::json!({"plangraph": {
        "root": checkout, "worktrees_root": fixture.home.path().join("seats"),
        "remote": "origin", "import_roots": [], "cache_env": {}
    }}));
    let profile = HostProfile::path_in(&checkout, "fixture-host");
    fs::create_dir_all(profile.parent().unwrap()).unwrap();
    fs::write(
        &profile,
        format!(
            "host = 'fixture-host'\n[[drives]]\npath = {:?}\nroles = ['worktree']\norder = 1\n",
            fixture.writers
        ),
    )
    .unwrap();
    refused(&mut fixture.preview(), "managed-worktree-overlap");
}

/// The lock guard must reject a second hard link before proposing any additions.
#[test]
fn dry_run_and_apply_reject_hardlinked_lock() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    let other = fixture.home.path().join("other");
    fs::write(&other, "fixture").unwrap();
    fs::hard_link(
        &other,
        fixture.settings.with_extension("env.plangraph-lock"),
    )
    .unwrap();
    for mut command in [fixture.preview(), fixture.component("apply")] {
        let (code, rows) = result(&mut command);
        assert_eq!(code, 2, "{rows}");
        check_rows(&rows, "invalid-settings-lock");
        assert!(!rows.contains("would-add"), "{rows}");
        assert!(!fixture.settings.exists());
    }
    assert_eq!(fs::read_to_string(other).unwrap(), "fixture");
}

/// A locked merge must report different values that arrive after preflight.
#[test]
fn concurrent_operator_value_is_not_reported_as_success() {
    for change in [
        Change::Target,
        Change::Mounts,
        Change::Release,
        Change::Cleaner,
    ] {
        concurrent_place_change(change);
    }
}

enum Change {
    Target,
    Mounts,
    Release,
    Cleaner,
}

/// Hold the atomic writer's fixture lock until setup has finished preflight.
fn concurrent_place_change(change: Change) {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    let cleaner = format!(
        "PLANGRAPH_HAND_WRITER_ROOTS={}\n",
        fixture.writers.display()
    );
    if matches!(change, Change::Cleaner) {
        fs::write(&fixture.settings, &cleaner).unwrap();
    }
    let lock = plangraph_cli::atomic::lock(&fixture.settings).unwrap();
    let lock_path = fixture.settings.with_extension("env.plangraph-lock");
    let child = fixture
        .component("apply")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let fds = format!("/proc/{}/fd", child.id());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let saw_lock = loop {
        if fs::read_dir(&fds)
            .into_iter()
            .flatten()
            .flatten()
            .any(|fd| fs::read_link(fd.path()).is_ok_and(|path| path == lock_path))
        {
            break true;
        }
        if std::time::Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    let service = fixture.settings.with_file_name("disk-hygiene-service.env");
    let mut service_override = None;
    let competing = match change {
        Change::Cleaner => {
            let operator = fixture.home.path().join("operator");
            fs::create_dir(&operator).unwrap();
            let value = format!("PLANGRAPH_HAND_WRITER_ROOTS={}\n", operator.display());
            fs::write(&service, &value).unwrap();
            service_override = Some(value);
            None
        }
        Change::Mounts => Some(format!(
            "{}PLANGRAPH_BUILD_MOUNTS={}\n",
            fixture.installed(),
            fixture.build.display()
        )),
        Change::Target => Some(fixture.installed().replace(
            fixture.build.to_str().unwrap(),
            fixture.home.path().to_str().unwrap(),
        )),
        Change::Release => {
            let operator = fixture.home.path().join("operator");
            fs::create_dir(&operator).unwrap();
            fs::write(
                fixture.settings.with_file_name("host-sync.env"),
                format!(
                    "CARGO_TARGET_DIR={}\nPLANGRAPH_CARGO_TARGET_DIR={}\n",
                    operator.display(),
                    operator.display()
                ),
            )
            .unwrap();
            None
        }
    };
    if let Some(competing) = &competing {
        fs::write(&fixture.settings, competing).unwrap();
    }
    drop(lock);
    let output = child.wait_with_output().unwrap();
    assert!(saw_lock, "setup never opened the fixture lock: {output:?}");
    assert!(!output.status.success(), "{output:?}");
    let rows = String::from_utf8(output.stdout).unwrap();
    if let Some(original_override) = service_override {
        check_rows(&rows, "PLANGRAPH_HAND_WRITER_ROOTS operator-value");
        check_rows(&rows, "PLANGRAPH_HAND_WRITER_ROOTS kept");
        let installed = fs::read_to_string(&fixture.settings).unwrap();
        assert!(installed.starts_with(&cleaner), "{rows}");
        assert!(installed.contains("PLANGRAPH_CARGO_TARGET_DIR="), "{rows}");
        assert_eq!(fs::read_to_string(service).unwrap(), original_override);
    } else {
        check_rows(&rows, "settings-changed");
        assert_eq!(fs::read_to_string(&fixture.settings).ok(), competing);
    }
}

/// A generated pinned policy takes precedence over the legacy fallback order.
#[test]
fn configured_pinned_policy_forbids_fallback() {
    let fixture = Fixture::new();
    let missing = fixture.home.path().join("detached");
    let primary = fixture.build.join("plangraph/cargo-target");
    fs::create_dir_all(&primary).unwrap();
    fixture.site(&primary, &[]);
    let mounts = std::env::join_paths([&missing, &fixture.build]).unwrap();
    let mut command = fixture.preview();
    command
        .env("PG_TEST_BUILD_MOUNT", &fixture.build)
        .env("PLANGRAPH_BUILD_MOUNTS", mounts)
        .env("PLANGRAPH_BUILD_MOUNT_SELECTION", "ordered")
        .env("PLANGRAPH_BUILD_DRIVE_POLICY", "pinned:0:0");
    refused(&mut command, "build-placement-unavailable");
}
