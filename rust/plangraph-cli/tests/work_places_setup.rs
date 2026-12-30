#![cfg(target_os = "linux")]

#[path = "../src/setup_work_places_test_fixture.rs"]
mod fixture;
use fixture::{check_rows, refused, result, Fixture};
use plangraph_cli::env;
use std::{fs, path::Path, process::Command};

/// The setup CLI projects the site roots once and diagnoses unsafe or missing settings by host.
#[test]
fn work_places_are_installed_from_site_and_operator_values_are_kept() {
    const READBACK: &str = "PG_TEST_SETUP_WORK_PLACES_HOME";
    const READBACK_DONE: &str = "Verified work-place Cargo readback";
    if let Some(home) = std::env::var_os(READBACK) {
        let home = Path::new(&home);
        let target = home.join("build");
        let output = pg_worker_core::rust_build::RustBuild::defaults()
            .env_for_directory(home, None, &Default::default(), |sample| {
                assert_eq!(sample, target);
                Ok(pg_worker_core::disk_runtime::DiskSpace {
                    free: 80 << 30,
                    total: 100 << 30,
                })
            })
            .unwrap();
        for key in ["CARGO_TARGET_DIR", "CARGO_BUILD_BUILD_DIR"] {
            assert!(
                output.contains(&format!("{key}={}", target.display())),
                "{output:?}"
            );
        }
        println!("{READBACK_DONE}");
        return;
    }
    let fixture = Fixture::new();
    let home = fixture.home.path();
    let (settings, writers, build) = (&fixture.settings, &fixture.writers, &fixture.build);
    let blocked = home.join("shared");
    fs::create_dir(&blocked).unwrap();
    fs::remove_dir(build).unwrap();
    fs::remove_file(home.join("site.toml")).unwrap();
    refused(
        &mut fixture.component("check"),
        "fixture-host PLANGRAPH_HAND_WRITER_ROOT missing-site-value",
    );
    let write_site = |target: &Path| fixture.site(target, &[&blocked]);
    write_site(build);
    refused(&mut fixture.preview(), "missing-directory");
    refused(
        &mut fixture.component("check"),
        "fixture-host PLANGRAPH_CARGO_TARGET_DIR missing-directory",
    );
    let denied = blocked.join("build");
    fs::create_dir(&denied).unwrap();
    write_site(&denied);
    refused(
        &mut fixture.component("apply"),
        "fixture-host PLANGRAPH_CARGO_TARGET_DIR must-not-grow",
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
    refused(
        &mut fixture.component("apply"),
        "PLANGRAPH_CARGO_TARGET_DIR operator-value",
    );
    let partial = env::parse(&fs::read_to_string(settings).unwrap()).unwrap();
    assert!(!partial.contains_key("PLANGRAPH_CARGO_TARGET_DIR"));
    fs::remove_file(&plangraph).unwrap();
    assert_eq!(result(&mut fixture.component("apply")).0, 0);
    let original = fs::read_to_string(settings).unwrap();
    assert_eq!(
        env::parse(&original).unwrap(),
        env::parse(&fixture.installed()).unwrap()
    );
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "work_places_are_installed_from_site_and_operator_values_are_kept",
            "--nocapture",
        ])
        .env_clear()
        .env("HOME", home)
        .env(READBACK, home)
        .current_dir(writers)
        .output()
        .unwrap();
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains(READBACK_DONE),
        "{output:?}"
    );
    assert_eq!(result(&mut fixture.component("apply")).0, 0);
    assert_eq!(fs::read_to_string(settings).unwrap(), original);
    assert_eq!(result(&mut fixture.component("check")).0, 0);

    let disk_service = config.join("disk-hygiene-service.env");
    fs::write(
        &disk_service,
        format!("PLANGRAPH_HAND_WRITER_ROOTS={}\n", other.display()),
    )
    .unwrap();
    refused(
        &mut fixture.component("check"),
        "PLANGRAPH_HAND_WRITER_ROOTS operator-value",
    );
    fs::remove_file(&disk_service).unwrap();

    let override_text = original.replace(build.to_str().unwrap(), denied.to_str().unwrap());
    fs::write(settings, &override_text).unwrap();
    let (code, rows) = result(&mut fixture.component("apply"));
    assert_eq!(code, 1, "{rows}");
    check_rows(&rows, "PLANGRAPH_CARGO_TARGET_DIR kept");
    check_rows(&rows, "must-not-grow");
    assert_eq!(fs::read_to_string(settings).unwrap(), override_text);
}

fn check_operator_checkout_root(fixture: &Fixture, path: &Path, diagnostic: &str) -> String {
    let contents = format!("PLANGRAPH_HAND_WRITER_ROOT={}\n", path.display());
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    fs::write(&fixture.settings, &contents).unwrap();
    let (code, rows) = result(&mut fixture.component("apply"));
    assert_eq!(code, 1, "{rows}");
    check_rows(&rows, "PLANGRAPH_HAND_WRITER_ROOT no-placement-reader");
    check_rows(&rows, &format!("PLANGRAPH_HAND_WRITER_ROOT {diagnostic}"));
    let saved = fs::read_to_string(&fixture.settings).unwrap();
    assert!(saved.starts_with(&contents), "{saved}");
    saved
}

#[test]
fn operator_checkout_root_missing_blocks_additions() {
    let fixture = Fixture::new();
    let path = fixture.home.path().join("missing");
    let saved = check_operator_checkout_root(&fixture, &path, "missing-directory");
    assert_eq!(saved.lines().count(), 1, "{saved}");
}

#[test]
fn operator_checkout_root_forbidden_blocks_additions() {
    let fixture = Fixture::new();
    let blocked = fixture.home.path().join("restricted");
    let path = blocked.join("checkouts");
    fs::create_dir_all(&path).unwrap();
    fixture.site(&fixture.build, &[&blocked]);
    let saved = check_operator_checkout_root(&fixture, &path, "must-not-grow");
    assert_eq!(saved.lines().count(), 1, "{saved}");
}

#[test]
fn operator_checkout_root_valid_allows_other_additions() {
    let fixture = Fixture::new();
    let path = fixture.home.path().join("operator");
    fs::create_dir(&path).unwrap();
    let saved = check_operator_checkout_root(&fixture, &path, "operator-value");
    let saved = env::parse(&saved).unwrap();
    for (key, path) in [
        ("PLANGRAPH_HAND_WRITER_ROOT", &path),
        ("PLANGRAPH_HAND_WRITER_ROOTS", &fixture.writers),
        ("PLANGRAPH_CARGO_TARGET_DIR", &fixture.build),
    ] {
        assert_eq!(saved[key], path.to_str().unwrap());
    }
}

/// A successful dry-run reports proposals and leaves the home untouched.
#[test]
fn dry_run_previews_without_writing_and_names_unwired_checkout_setting() {
    let fixture = Fixture::new();
    let (code, rows) = result(&mut fixture.preview());
    assert_eq!(code, 0, "{rows}");
    check_rows(&rows, "PLANGRAPH_CARGO_TARGET_DIR would-add");
    check_rows(&rows, "PLANGRAPH_HAND_WRITER_ROOT no-placement-reader");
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
        let (code, rows) = result(&mut fixture.component("apply"));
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
        fixture.preview().env("PG_TEST_BUILD_MOUNT", &mounted),
        "effective-build-root-differs",
    );
}

/// Setup checks the release unit's mount list and ignores a temporary writer hold.
#[test]
fn checks_release_mounts_without_writer_admission() {
    let fixture = Fixture::new();
    let state = fixture.home.path().join(".local/state/plangraph");
    use pg_worker_core::disk_pressure::{record, require_capacity, Limits};
    record(&state, 1, [(7, 0)].into(), Limits::new(1, 2, 3).unwrap()).unwrap();
    assert_eq!(
        require_capacity(&state).unwrap_err().kind(),
        std::io::ErrorKind::StorageFull
    );
    let config = fixture.settings.parent().unwrap();
    let primary = fixture.build.join("plangraph/cargo-target");
    fs::create_dir_all(&primary).unwrap();
    fixture.site(&primary, &[]);
    fs::create_dir_all(config).unwrap();
    fs::write(
        config.join("host-sync.env"),
        format!(
            "PLANGRAPH_BUILD_MOUNTS={}\nCARGO_TARGET_DIR={}\nPLANGRAPH_SPAWN_STATE={}\n",
            fixture.build.display(),
            primary.display(),
            state.display()
        ),
    )
    .unwrap();
    refused(
        &mut fixture.preview(),
        "plangraph-host-sync build-placement-unavailable",
    );
    let (code, rows) = result(
        fixture
            .preview()
            .env("PG_TEST_BUILD_MOUNT", &fixture.build)
            .env("PLANGRAPH_SPAWN_STATE", &state),
    );
    assert_eq!(code, 0, "{rows}");
}

/// A missing default requires a writable directory and safe lock. An installed file needs neither lock access nor writes.
#[test]
fn setup_write_prerequisites_apply_only_to_additions() {
    let fixture = Fixture::new();
    fs::create_dir_all(fixture.settings.parent().unwrap()).unwrap();
    let lock = fixture.settings.with_extension("env.plangraph-lock");
    let victim = fixture.home.path().join("untouched");
    fs::write(&victim, b"fixture").unwrap();
    std::os::unix::fs::symlink(&victim, &lock).unwrap();
    let (code, rows) = result(&mut fixture.preview());
    assert_eq!(code, 2, "{rows}");
    check_rows(&rows, "invalid-settings-lock");
    assert!(!rows.contains("would-add"), "{rows}");
    fs::write(&fixture.settings, fixture.installed()).unwrap();
    let (code, rows) = result(&mut fixture.component("apply"));
    assert_eq!(code, 0, "{rows}");
    check_rows(&rows, "skipped");
    assert_eq!(fs::read_link(lock).unwrap(), victim);
    assert_eq!(
        fs::read_to_string(&fixture.settings).unwrap(),
        fixture.installed()
    );
}

/// The pool itself is an output root, and registry seat roots are managed worktrees.
#[test]
fn rejects_pool_and_registry_seat_overlap() {
    let mut fixture = Fixture::new();
    fixture.writers = fixture.build.with_file_name("build-pool");
    fs::create_dir(&fixture.writers).unwrap();
    fixture.site(&fixture.build, &[]);
    refused(&mut fixture.preview(), "cargo-inside-writer-root");

    let fixture = Fixture::new();
    fixture.registry(serde_json::json!({"example": {
        "root": fixture.home.path().join("checkout"),
        "worktrees_root": fixture.writers.join("seats"),
        "remote": "origin", "import_roots": [], "cache_env": {}
    }}));
    fs::create_dir(fixture.writers.join("seats")).unwrap();
    refused(&mut fixture.preview(), "managed-worktree-overlap");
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

/// Validate recognizable work-place declarations before full setup proposes repairs.
#[test]
fn general_setup_refuses_unreadable_site_and_broken_header() {
    let fixture = Fixture::new();
    fixture.registry(serde_json::json!({}));
    let site = fixture.home.path().join("site.toml");
    let run = || result(&mut fixture.cli(&["setup", "apply", "--dry-run"]));
    fs::remove_file(&site).unwrap();
    let absent = run();
    check_rows(&absent.1, "rust-build");
    fs::write(&site, "[unrelated]\nvalue = [\n").unwrap();
    assert_eq!(run(), absent);
    let assert_invalid = || {
        let (code, rows) = run();
        assert_eq!(code, 1, "{rows}");
        check_rows(&rows, "invalid-site-config");
        assert!(!rows.contains("rust-build"), "{rows}");
    };
    fs::remove_file(&site).unwrap();
    fs::create_dir(&site).unwrap();
    assert_invalid();
    fs::remove_dir(&site).unwrap();
    for broken in [
        "[work_places",
        "[\"work_places",
        "['work_places",
        "[work_places]\nbuild_root = [",
        "work_places.build_root = [",
    ] {
        fs::write(&site, broken).unwrap();
        assert_invalid();
    }
}
