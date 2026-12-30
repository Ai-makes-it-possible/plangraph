#![cfg(target_os = "linux")]

use plangraph_cli::env;
use std::{fs, path::Path, process::Command};

/// The setup CLI projects the site roots once and diagnoses unsafe or missing settings by host.
#[test]
fn work_places_are_installed_from_site_and_operator_values_are_kept() {
    let fixture = Fixture::new();
    let home = fixture.home.path();
    let (settings, writers, build) = (&fixture.settings, &fixture.writers, &fixture.build);
    let blocked = home.join("shared");
    fs::create_dir(&blocked).unwrap();
    fs::remove_dir(build).unwrap();
    fs::remove_file(home.join("site.toml")).unwrap();
    let run = |mode| {
        if mode == "dry-run" {
            result(&mut fixture.preview())
        } else {
            result(&mut fixture.cli(&["setup", mode, "--component", "work-places"]))
        }
    };
    let write_site = |target: &Path| fixture.site(target, &[&blocked]);
    let (code, rows) = run("check");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("fixture-host") && rows.contains("missing-site-value"),
        "{rows}"
    );
    write_site(build);
    let (code, rows) = run("dry-run");
    assert_eq!(code, 1, "{rows}");
    assert!(!rows.contains("would-add"), "{rows}");
    let (code, rows) = run("check");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("fixture-host") && rows.contains("missing-directory"),
        "{rows}"
    );
    let denied = blocked.join("build");
    fs::create_dir(&denied).unwrap();
    write_site(&denied);
    let (code, rows) = run("apply");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("fixture-host") && rows.contains("must-not-grow"),
        "{rows}"
    );
    assert!(!settings.exists());

    fs::create_dir(build).unwrap();
    write_site(build);
    let config = settings.parent().unwrap();
    fs::create_dir_all(config).unwrap();
    let other = home.join("operator");
    fs::create_dir(&other).unwrap();
    let plangraph = config.join("plangraph.env");
    fs::write(
        &plangraph,
        format!("PLANGRAPH_CARGO_TARGET_DIR={}\n", other.display()),
    )
    .unwrap();
    let (code, rows) = run("apply");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("PLANGRAPH_CARGO_TARGET_DIR operator-value"),
        "{rows}"
    );
    let partial = env::parse(&fs::read_to_string(settings).unwrap()).unwrap();
    assert!(!partial.contains_key("PLANGRAPH_CARGO_TARGET_DIR"));
    fs::remove_file(&plangraph).unwrap();
    assert_eq!(run("apply").0, 0);
    let original = fs::read_to_string(settings).unwrap();
    let installed = env::parse(&original).unwrap();
    assert_eq!(
        installed["PLANGRAPH_HAND_WRITER_ROOT"],
        writers.to_str().unwrap()
    );
    assert_eq!(
        installed["PLANGRAPH_HAND_WRITER_ROOTS"],
        writers.to_str().unwrap()
    );
    assert_eq!(
        installed["PLANGRAPH_CARGO_TARGET_DIR"],
        build.to_str().unwrap()
    );
    let output = Command::new(env!("CARGO_BIN_EXE_plangraph"))
        .args(["rust-build", "env"])
        .env_clear()
        .env("HOME", home)
        .env("PLANGRAPH_DISK_MIN_FREE_PERCENT", "1")
        .current_dir(writers)
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let exported = String::from_utf8(output.stdout).unwrap();
    for key in ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"] {
        let expected = format!("{key}={}", build.display());
        assert!(exported.lines().any(|line| line == expected), "{exported}");
    }
    assert_eq!(run("apply").0, 0);
    assert_eq!(fs::read_to_string(settings).unwrap(), original);
    assert_eq!(run("check").0, 0);

    let disk_service = config.join("disk-hygiene-service.env");
    fs::write(
        &disk_service,
        format!("PLANGRAPH_HAND_WRITER_ROOTS={}\n", other.display()),
    )
    .unwrap();
    let (code, rows) = run("check");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("PLANGRAPH_HAND_WRITER_ROOTS operator-value"),
        "{rows}"
    );
    fs::remove_file(&disk_service).unwrap();

    let override_text = original.replace(build.to_str().unwrap(), denied.to_str().unwrap());
    fs::write(settings, &override_text).unwrap();
    let (code, rows) = run("apply");
    assert_eq!(code, 1, "{rows}");
    assert!(
        rows.contains("PLANGRAPH_CARGO_TARGET_DIR") && rows.contains("kept"),
        "{rows}"
    );
    assert!(rows.contains("must-not-grow"), "{rows}");
    assert_eq!(fs::read_to_string(settings).unwrap(), override_text);
}

struct Fixture {
    home: tempfile::TempDir,
    writers: std::path::PathBuf,
    build: std::path::PathBuf,
    settings: std::path::PathBuf,
}

impl Fixture {
    /// Make an isolated home with an initially usable site declaration.
    fn new() -> Self {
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
    fn site(&self, build: &Path, blocked: &[&Path]) {
        fs::write(
            self.home.path().join("site.toml"),
            format!(
                "[work_places]\nhand_writer_root = {:?}\nbuild_root = {build:?}\nmust_not_grow = {blocked:?}\n",
                self.writers,
            ),
        ).unwrap();
    }

    /// Spawn the binary with fixture paths and no inherited configuration.
    fn cli(&self, args: &[&str]) -> Command {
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

    /// Preview the same writer that explicit apply uses.
    fn preview(&self) -> Command {
        self.cli(&["setup", "apply", "--component", "work-places", "--dry-run"])
    }
}

/// Return the CLI status and diagnostics without consulting the operator's configuration.
fn result(command: &mut Command) -> (i32, String) {
    let output = command.output().unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8(output.stdout).unwrap(),
    )
}

/// Verify the exact refusal and the absence of any promised additions.
fn refused(command: &mut Command, diagnostic: &str) {
    let (code, rows) = result(command);
    assert_eq!(code, 1, "{rows}");
    assert!(rows.contains(diagnostic), "{rows}");
    assert!(!rows.contains("would-add"), "{rows}");
}

/// A successful dry-run reports proposals and leaves the home untouched.
#[test]
fn dry_run_previews_without_writing_and_names_unwired_checkout_setting() {
    let fixture = Fixture::new();
    let (code, rows) = result(&mut fixture.preview());
    assert_eq!(code, 0, "{rows}");
    assert!(
        rows.contains("PLANGRAPH_CARGO_TARGET_DIR would-add"),
        "{rows}"
    );
    assert!(
        rows.contains("PLANGRAPH_HAND_WRITER_ROOT no-placement-reader"),
        "{rows}"
    );
    assert!(!fixture.home.path().join(".config").exists());
}

/// Apply and preview share the writer's refusal of a redirected settings directory.
#[test]
fn dry_run_refuses_symlinked_settings_directory() {
    let fixture = Fixture::new();
    let config = fixture.home.path().join(".config");
    fs::create_dir(&config).unwrap();
    let elsewhere = fixture.home.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, config.join("plangraph")).unwrap();
    let (code, rows) = result(&mut fixture.preview());
    assert_ne!(code, 0, "{rows}");
    assert!(!rows.contains("would-add"), "{rows}");
    assert_eq!(fs::read_dir(elsewhere).unwrap().count(), 0);
}

/// A disabled cleaner or a tilde-based Cargo target leaves unrelated additions available.
#[test]
fn preserved_values_use_consumer_path_semantics() {
    for (saved, missing) in [
        (
            "PLANGRAPH_HAND_WRITER_ROOTS=\n",
            "PLANGRAPH_CARGO_TARGET_DIR=",
        ),
        (
            "PLANGRAPH_CARGO_TARGET_DIR=~/operator\n",
            "PLANGRAPH_HAND_WRITER_ROOTS=",
        ),
    ] {
        let fixture = Fixture::new();
        fs::create_dir(fixture.home.path().join("operator")).unwrap();
        fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
        fs::write(&fixture.settings, saved).unwrap();
        let (code, rows) =
            result(&mut fixture.cli(&["setup", "apply", "--component", "work-places"]));
        assert_eq!(code, 1, "{rows}");
        let installed = fs::read_to_string(&fixture.settings).unwrap();
        assert!(installed.contains(missing), "{rows}");
        assert!(installed.starts_with(saved), "{rows}");
    }
}

/// Cargo must not output inside a collection of hand-writer clones or a protected drive.
#[test]
fn rejects_overlapping_output_roots() {
    let fixture = Fixture::new();
    let nested = fixture.writers.join("nested");
    let debug = fixture.build.join("debug");
    for directory in [&nested, &debug] {
        fs::create_dir(directory).unwrap();
    }
    for (target, forbidden, diagnostic) in [
        (&fixture.writers, vec![], "cargo-inside-writer-root"),
        (&nested, vec![], "cargo-inside-writer-root"),
        (&fixture.build, vec![debug.as_path()], "must-not-grow"),
    ] {
        fixture.site(target, &forbidden);
        refused(&mut fixture.preview(), diagnostic);
    }
}

/// Preview refuses both a detached mount and an available mount that shadows the site target.
#[test]
fn mounted_build_placement_must_match_site_target() {
    let fixture = Fixture::new();
    let mounted = fixture.home.path().join("mounted");
    fs::create_dir(&mounted).unwrap();
    let cli_env = fixture.settings.with_file_name("plangraph.env");
    fs::create_dir_all(cli_env.parent().unwrap()).unwrap();
    fs::write(
        &cli_env,
        format!("PLANGRAPH_BUILD_MOUNTS={}\n", mounted.display()),
    )
    .unwrap();
    refused(&mut fixture.preview(), "build-placement-unavailable");
    refused(
        fixture
            .preview()
            .env("PG_TEST_BUILD_MOUNT", &mounted)
            .env("PLANGRAPH_DISK_MIN_FREE_PERCENT", "1"),
        "effective-build-root-differs",
    );
}

/// A hand-writer root must not swallow managed worktrees.
#[test]
fn hand_writer_root_cannot_enclose_managed_worktrees() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.writers.join("plangraph/worktrees")).unwrap();
    refused(
        fixture
            .preview()
            .env("PLANGRAPH_WORKTREE_MOUNTS", &fixture.writers),
        "managed-worktree-overlap",
    );
    refused(
        fixture
            .preview()
            .env("PG_WORKTREES", fixture.writers.join("plangraph/worktrees")),
        "managed-worktree-overlap",
    );
}

/// Full setup validates the applicable site section before it proposes any repair.
#[test]
fn general_setup_preflights_only_applicable_work_places() {
    let fixture = Fixture::new();
    let config = fixture.settings.parent().unwrap();
    fs::create_dir_all(config).unwrap();
    fs::write(config.join("hosts.json"), serde_json::json!({
        "version": 1, "self": "fixture-host", "hosts": [{
            "id": "fixture-host", "aliases": [], "transport": "local", "os": "linux",
            "state_dir": fixture.home.path().join("state"),
            "caps": {"max_runs": 1, "max_writers": 1, "max_seats": 1, "max_sessions": 1, "mem_floor_mb": 1024},
            "warmup": {"warmup_s": 1, "ramp_mb": {}}, "session_mb": 1024,
            "roles": [], "repos": {}
        }]
    }).to_string()).unwrap();
    let site = fixture.home.path().join("site.toml");
    fs::remove_file(&site).unwrap();
    let run = || result(&mut fixture.cli(&["setup", "apply", "--dry-run"]));
    let absent = run();
    assert!(absent.1.contains("rust-build"), "{absent:?}");
    fs::write(&site, "[unrelated]\nvalue = [\n").unwrap();
    assert_eq!(run(), absent);
    for key in ["[work_places]\nbuild_root", "work_places.build_root"] {
        fs::write(&site, format!("{key} = [\n")).unwrap();
        let (code, rows) = run();
        assert_eq!(code, 1, "{rows}");
        assert!(rows.contains("invalid-site-config"), "{rows}");
        assert!(!rows.contains("rust-build"), "{rows}");
    }
}

/// A locked merge must report different values that arrive after preflight.
#[test]
fn concurrent_operator_value_is_not_reported_as_success() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    let lock = plangraph_cli::atomic::lock(&fixture.settings).unwrap();
    let lock_path = fixture.settings.with_extension("env.plangraph-lock");
    let child = fixture
        .cli(&["setup", "apply", "--component", "work-places"])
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
    let competing = format!(
        "PLANGRAPH_HAND_WRITER_ROOT={}\nPLANGRAPH_HAND_WRITER_ROOTS={}\nPLANGRAPH_CARGO_TARGET_DIR={}\n",
        fixture.writers.display(), fixture.writers.display(), fixture.home.path().display()
    );
    fs::write(&fixture.settings, &competing).unwrap();
    drop(lock);
    let output = child.wait_with_output().unwrap();
    assert!(saw_lock, "setup never opened the fixture lock: {output:?}");
    assert!(!output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("settings-changed"),
        "{output:?}"
    );
    assert_eq!(fs::read_to_string(&fixture.settings).unwrap(), competing);
}
